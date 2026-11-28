//! A small client for the parts of the Ollama HTTP API that Forge needs.
//!
//! Endpoints used: `GET /api/tags` (installed models), `GET /api/ps` (loaded
//! models and how much of each sits in VRAM) and `POST /api/chat` (streamed
//! chat, one JSON object per line).

use std::time::Duration;

use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

/// Default address Ollama listens on.
pub const DEFAULT_OLLAMA_URL: &str = "http://127.0.0.1:11434";

#[derive(Clone)]
pub struct OllamaClient {
    base: String,
    http: reqwest::Client,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ModelDetails {
    #[serde(default)]
    pub family: Option<String>,
    #[serde(default)]
    pub parameter_size: Option<String>,
    #[serde(default)]
    pub quantization_level: Option<String>,
}

/// A model installed in Ollama (`/api/tags`).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ModelInfo {
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub modified_at: Option<String>,
    #[serde(default)]
    pub details: Option<ModelDetails>,
}

#[derive(Deserialize)]
struct TagsResponse {
    #[serde(default)]
    models: Vec<ModelInfo>,
}

/// A model currently loaded in memory (`/api/ps`).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RunningModel {
    pub name: String,
    /// Total bytes the loaded model uses (VRAM plus system RAM).
    #[serde(default)]
    pub size: u64,
    /// Bytes of the model that sit in VRAM.
    #[serde(default)]
    pub size_vram: u64,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub context_length: Option<u64>,
}

impl RunningModel {
    /// Share of the model held in VRAM, from 0.0 to 1.0. Below 1.0 the model
    /// has spilled into system RAM and will run much slower.
    pub fn gpu_fraction(&self) -> f64 {
        if self.size == 0 {
            0.0
        } else {
            (self.size_vram as f64 / self.size as f64).min(1.0)
        }
    }

    /// True when part of the model has been offloaded to system RAM.
    pub fn is_spilled(&self) -> bool {
        self.size > 0 && self.size_vram < self.size
    }
}

#[derive(Deserialize)]
struct PsResponse {
    #[serde(default)]
    models: Vec<RunningModel>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    #[serde(default)]
    pub content: String,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: content.into(),
        }
    }
}

/// Model options sent with a chat request. Only set fields are sent.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ChatOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num_ctx: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: &'a [ChatMessage],
    stream: bool,
    options: &'a ChatOptions,
}

/// One line of a streamed `/api/chat` response.
#[derive(Debug, Default, Deserialize)]
pub struct ChatChunk {
    #[serde(default)]
    pub message: Option<ChatMessage>,
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub prompt_eval_count: Option<u64>,
    #[serde(default)]
    pub prompt_eval_duration: Option<u64>,
    #[serde(default)]
    pub eval_count: Option<u64>,
    #[serde(default)]
    pub eval_duration: Option<u64>,
    #[serde(default)]
    pub load_duration: Option<u64>,
    #[serde(default)]
    pub total_duration: Option<u64>,
}

/// Timing and token counts Ollama reports at the end of a chat.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ChatStats {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub prompt_eval_ns: u64,
    pub eval_ns: u64,
    pub load_ns: u64,
    pub total_ns: u64,
}

impl ChatStats {
    /// Generation speed in tokens per second, if Ollama reported it.
    pub fn tokens_per_second(&self) -> Option<f64> {
        (self.eval_ns > 0).then(|| self.completion_tokens as f64 / (self.eval_ns as f64 / 1e9))
    }

    fn from_final_chunk(chunk: &ChatChunk) -> Self {
        Self {
            prompt_tokens: chunk.prompt_eval_count.unwrap_or(0),
            completion_tokens: chunk.eval_count.unwrap_or(0),
            prompt_eval_ns: chunk.prompt_eval_duration.unwrap_or(0),
            eval_ns: chunk.eval_duration.unwrap_or(0),
            load_ns: chunk.load_duration.unwrap_or(0),
            total_ns: chunk.total_duration.unwrap_or(0),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ChatResult {
    pub content: String,
    pub stats: ChatStats,
}

/// Parse one line of a streamed response. Blank lines return `None`.
pub fn parse_chunk_line(line: &str) -> Result<Option<ChatChunk>> {
    let line = line.trim();
    if line.is_empty() {
        return Ok(None);
    }
    let chunk: ChatChunk = serde_json::from_str(line)
        .with_context(|| format!("unexpected line from Ollama: {line}"))?;
    Ok(Some(chunk))
}

/// Turn an `OLLAMA_HOST`-style value into a base URL.
///
/// Accepts `http://host:port`, `host:port` or `host`, and maps the
/// listen-everywhere address `0.0.0.0` to `127.0.0.1` so a client can connect.
pub fn normalize_base_url(raw: &str) -> String {
    let raw = raw.trim().trim_end_matches('/');
    if raw.is_empty() {
        return DEFAULT_OLLAMA_URL.to_string();
    }
    let with_scheme = if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else {
        format!("http://{raw}")
    };
    let (scheme, rest) = with_scheme.split_once("://").expect("scheme added above");
    let rest = rest.replacen("0.0.0.0", "127.0.0.1", 1);
    let rest = if rest.contains(':') {
        rest
    } else {
        format!("{rest}:11434")
    };
    format!("{scheme}://{rest}")
}

impl OllamaClient {
    pub fn new(base_url: &str) -> Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .context("building HTTP client")?;
        Ok(Self {
            base: normalize_base_url(base_url),
            http,
        })
    }

    /// Client for `OLLAMA_HOST` if set, otherwise the default address.
    pub fn from_env() -> Result<Self> {
        let url = std::env::var("OLLAMA_HOST").unwrap_or_else(|_| DEFAULT_OLLAMA_URL.to_string());
        Self::new(&url)
    }

    pub fn base_url(&self) -> &str {
        &self.base
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    /// Installed models.
    pub async fn list_models(&self) -> Result<Vec<ModelInfo>> {
        let resp = self
            .http
            .get(self.url("/api/tags"))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .with_context(|| format!("could not reach Ollama at {}", self.base))?;
        let resp = check_status(resp).await?;
        Ok(resp.json::<TagsResponse>().await?.models)
    }

    /// Models currently loaded in memory.
    pub async fn running_models(&self) -> Result<Vec<RunningModel>> {
        let resp = self
            .http
            .get(self.url("/api/ps"))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .with_context(|| format!("could not reach Ollama at {}", self.base))?;
        let resp = check_status(resp).await?;
        Ok(resp.json::<PsResponse>().await?.models)
    }

    /// Stream a chat. `on_token` is called with each piece of text as it
    /// arrives; the full reply and Ollama's stats are returned at the end.
    pub async fn chat(
        &self,
        model: &str,
        messages: &[ChatMessage],
        options: &ChatOptions,
        mut on_token: impl FnMut(&str),
    ) -> Result<ChatResult> {
        let body = ChatRequest {
            model,
            messages,
            stream: true,
            options,
        };
        let resp = self
            .http
            .post(self.url("/api/chat"))
            .json(&body)
            .send()
            .await
            .with_context(|| format!("could not reach Ollama at {}", self.base))?;
        let resp = check_status(resp).await?;

        let mut content = String::new();
        let mut stats = None;
        let mut buf: Vec<u8> = Vec::new();
        let mut stream = resp.bytes_stream();

        let mut handle_line = |line: &[u8]| -> Result<()> {
            let text = std::str::from_utf8(line).context("Ollama sent invalid UTF-8")?;
            if let Some(chunk) = parse_chunk_line(text)? {
                if let Some(err) = chunk.error {
                    bail!("Ollama error: {err}");
                }
                if let Some(msg) = &chunk.message {
                    if !msg.content.is_empty() {
                        on_token(&msg.content);
                        content.push_str(&msg.content);
                    }
                }
                if chunk.done {
                    stats = Some(ChatStats::from_final_chunk(&chunk));
                }
            }
            Ok(())
        };

        while let Some(bytes) = stream.next().await {
            let bytes = bytes.context("reading Ollama response")?;
            buf.extend_from_slice(&bytes);
            while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=pos).collect();
                handle_line(&line)?;
            }
        }
        if !buf.is_empty() {
            handle_line(&buf)?;
        }

        let Some(stats) = stats else {
            bail!("Ollama closed the stream before the reply finished");
        };
        Ok(ChatResult { content, stats })
    }
}

async fn check_status(resp: reqwest::Response) -> Result<reqwest::Response> {
    if resp.status().is_success() {
        return Ok(resp);
    }
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let detail = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
        .unwrap_or(text);
    bail!("Ollama returned {status}: {detail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_hosts() {
        assert_eq!(normalize_base_url(""), "http://127.0.0.1:11434");
        assert_eq!(
            normalize_base_url("0.0.0.0:11434"),
            "http://127.0.0.1:11434"
        );
        assert_eq!(
            normalize_base_url("http://gpu-box:11434/"),
            "http://gpu-box:11434"
        );
        assert_eq!(normalize_base_url("gpu-box"), "http://gpu-box:11434");
        assert_eq!(
            normalize_base_url("https://example.com:443"),
            "https://example.com:443"
        );
    }

    #[test]
    fn parses_token_and_final_chunks() {
        let token = parse_chunk_line(
            r#"{"model":"m","message":{"role":"assistant","content":"Hi"},"done":false}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(token.message.unwrap().content, "Hi");
        assert!(!token.done);

        let last = parse_chunk_line(
            r#"{"model":"m","message":{"role":"assistant","content":""},"done":true,"eval_count":50,"eval_duration":1000000000,"prompt_eval_count":12}"#,
        )
        .unwrap()
        .unwrap();
        assert!(last.done);
        let stats = ChatStats::from_final_chunk(&last);
        assert_eq!(stats.completion_tokens, 50);
        assert_eq!(stats.prompt_tokens, 12);
        assert_eq!(stats.tokens_per_second(), Some(50.0));
    }

    #[test]
    fn blank_lines_are_skipped() {
        assert!(parse_chunk_line("   \r").unwrap().is_none());
    }

    #[test]
    fn spilled_models_are_detected() {
        let m = RunningModel {
            name: "big".into(),
            size: 40,
            size_vram: 30,
            expires_at: None,
            context_length: None,
        };
        assert!(m.is_spilled());
        assert_eq!(m.gpu_fraction(), 0.75);
    }
}
