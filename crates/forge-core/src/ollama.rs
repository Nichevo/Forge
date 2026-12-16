//! A small client for the parts of the Ollama HTTP API that Forge needs.
//!
//! Endpoints used: `GET /api/tags` (installed models), `GET /api/ps` (loaded
//! models and how much of each sits in VRAM) and `POST /api/chat` (streamed
//! chat, one JSON object per line).

use std::time::Duration;

use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

use crate::chat::{parse_arguments, ToolCall, ToolSpec};
pub use crate::chat::{ChatMessage, ChatOptions, ChatResult, ChatStats};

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

/// What `/api/show` says about a model.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ModelFacts {
    pub family: Option<String>,
    pub parameter_size: Option<String>,
    pub quantization: Option<String>,
    pub context_length: Option<u64>,
    /// For example `completion`, `tools`, `vision`, `thinking`.
    pub capabilities: Vec<String>,
    /// Bytes of GPU memory each token of context takes (the KV cache at
    /// 16 bits), when the model's details say; 0 when they do not.
    pub kv_bytes_per_token: Option<u64>,
}

/// Layers that use sliding-window attention keep only the last few
/// thousand tokens whatever the context, so they don't grow with it.
/// When a model says it has a window but not which layers use it, this
/// is the share of layers that see the whole context (Gemma: 1 in 6).
const GLOBAL_LAYERS_GUESS: u64 = 6;

/// KV cache bytes per token of context, from Ollama's `model_info`:
/// for each layer that sees the whole context, KV heads × (key + value
/// width) × 2 bytes. Sliding-window layers are left out: their cache stops
/// at the window, so a long context doesn't make it bigger.
pub fn kv_bytes_per_token(info: &serde_json::Value) -> Option<u64> {
    let info = info.as_object()?;
    let find = |suffix: &str| {
        info.iter()
            .find(|(k, _)| k.ends_with(suffix))
            .map(|(_, v)| v)
    };
    let get = |suffix: &str| -> Option<u64> {
        find(suffix).and_then(|v| {
            v.as_u64()
                // Some models give a value per layer: take the largest.
                .or_else(|| v.as_array()?.iter().filter_map(|x| x.as_u64()).max())
        })
    };
    let layers = get(".block_count")?;
    let heads = get(".attention.head_count")?;
    let width = get(".embedding_length")?;
    let key = get(".attention.key_length").unwrap_or(width / heads.max(1));
    let value = get(".attention.value_length").unwrap_or(key);
    // KV heads, layer by layer when the model lists them.
    let per_layer: Vec<u64> = match find(".attention.head_count_kv") {
        Some(serde_json::Value::Array(a)) => {
            a.iter().map(|x| x.as_u64().unwrap_or(heads)).collect()
        }
        Some(v) => vec![v.as_u64().unwrap_or(heads); layers as usize],
        None => vec![heads; layers as usize],
    };
    // Which layers see the whole context.
    let windowed = get(".attention.sliding_window").is_some_and(|w| w > 0);
    let global: Vec<bool> = match find(".attention.sliding_window_pattern") {
        // true marks a sliding-window layer.
        Some(serde_json::Value::Array(a)) => {
            a.iter().map(|x| !x.as_bool().unwrap_or(false)).collect()
        }
        Some(v) if v.as_u64().is_some_and(|n| n > 1) => {
            let n = v.as_u64().unwrap_or(1) as usize;
            (0..per_layer.len())
                .map(|i| (i + 1).is_multiple_of(n))
                .collect()
        }
        _ if windowed => (0..per_layer.len())
            .map(|i| (i as u64 + 1).is_multiple_of(GLOBAL_LAYERS_GUESS))
            .collect(),
        _ => vec![true; per_layer.len()],
    };
    let kv_heads: u64 = per_layer
        .iter()
        .enumerate()
        .filter(|(i, _)| global.get(*i).copied().unwrap_or(true))
        .map(|(_, h)| (*h).max(1))
        .sum();
    Some(kv_heads.max(1) * (key + value) * 2)
}

impl ModelFacts {
    pub fn from_show(v: &serde_json::Value) -> Self {
        let details = &v["details"];
        let s = |x: &serde_json::Value| x.as_str().map(str::to_string).filter(|t| !t.is_empty());
        let context_length = v["model_info"].as_object().and_then(|info| {
            info.iter()
                .find(|(k, _)| k.ends_with(".context_length"))
                .and_then(|(_, n)| n.as_u64())
        });
        Self {
            family: s(&details["family"]),
            parameter_size: s(&details["parameter_size"]),
            quantization: s(&details["quantization_level"]),
            context_length,
            kv_bytes_per_token: Some(kv_bytes_per_token(&v["model_info"]).unwrap_or(0)),
            capabilities: v["capabilities"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|c| c.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

#[derive(Deserialize)]
struct PsResponse {
    #[serde(default)]
    models: Vec<RunningModel>,
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: Vec<WireMessage>,
    stream: bool,
    options: &'a ChatOptions,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<WireTool<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<&'a serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    keep_alive: Option<&'a str>,
    /// `true`/`false`, or a level for a model that takes one (gpt-oss).
    #[serde(skip_serializing_if = "Option::is_none")]
    think: Option<serde_json::Value>,
}

/// What Ollama's `think` gets: a level for a model that takes one, else
/// on or off.
fn think_value(model: &str, options: &ChatOptions) -> Option<serde_json::Value> {
    match (options.think, options.think_level.as_deref()) {
        (Some(true), Some(level)) if crate::think::takes_levels(model) => {
            Some(serde_json::json!(level))
        }
        (Some(on), _) => Some(serde_json::json!(on)),
        (None, _) => None,
    }
}

/// A message as Ollama's `/api/chat` sends and receives it.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct WireMessage {
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<WireToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    /// A thinking model's thinking, apart from its answer. Sent back only
    /// when the model's tuning keeps it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub thinking: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct WireToolCall {
    pub function: WireFunction,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct WireFunction {
    pub name: String,
    #[serde(default)]
    pub arguments: serde_json::Value,
}

#[derive(Serialize)]
struct WireTool<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    function: &'a ToolSpec,
}

impl From<&ChatMessage> for WireMessage {
    fn from(m: &ChatMessage) -> Self {
        Self {
            role: m.role.clone(),
            content: m.content.clone(),
            tool_calls: m
                .tool_calls
                .iter()
                .map(|c| WireToolCall {
                    function: WireFunction {
                        name: c.name.clone(),
                        arguments: c.arguments.clone(),
                    },
                })
                .collect(),
            tool_name: m.tool_name.clone(),
            images: m
                .images
                .iter()
                .filter_map(|p| std::fs::read(p).ok())
                .map(|b| crate::chat::base64(&b))
                .collect(),
            thinking: m
                .raw
                .as_ref()
                .and_then(|r| r.get("thinking"))
                .and_then(|t| t.as_str())
                .unwrap_or_default()
                .to_string(),
        }
    }
}

/// One line of a streamed `/api/chat` response.
#[derive(Debug, Default, Deserialize)]
pub struct ChatChunk {
    #[serde(default)]
    pub message: Option<WireMessage>,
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

fn stats_from_final_chunk(chunk: &ChatChunk) -> ChatStats {
    ChatStats {
        prompt_tokens: chunk.prompt_eval_count.unwrap_or(0),
        completion_tokens: chunk.eval_count.unwrap_or(0),
        prompt_eval_ns: chunk.prompt_eval_duration.unwrap_or(0),
        eval_ns: chunk.eval_duration.unwrap_or(0),
        load_ns: chunk.load_duration.unwrap_or(0),
        total_ns: chunk.total_duration.unwrap_or(0),
    }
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

    /// Details of one installed model (`/api/show`).
    pub async fn show(&self, model: &str) -> Result<ModelFacts> {
        let resp = self
            .http
            .post(self.url("/api/show"))
            .json(&serde_json::json!({ "model": model }))
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .with_context(|| format!("could not reach Ollama at {}", self.base))?;
        let resp = check_status(resp).await?;
        let v: serde_json::Value = resp.json().await?;
        Ok(ModelFacts::from_show(&v))
    }

    /// Download a model (`/api/pull`). `on_progress` gets Ollama's status
    /// line and, while layers download, bytes done and total.
    pub async fn pull(
        &self,
        model: &str,
        mut on_progress: impl FnMut(&str, Option<u64>, Option<u64>),
    ) -> Result<()> {
        let resp = self
            .http
            .post(self.url("/api/pull"))
            .json(&serde_json::json!({ "model": model, "stream": true }))
            .send()
            .await
            .with_context(|| format!("could not reach Ollama at {}", self.base))?;
        let resp = check_status(resp).await?;
        let mut stream = resp.bytes_stream();
        let mut buf: Vec<u8> = Vec::new();
        let mut handle = |line: &[u8]| -> Result<()> {
            let text = std::str::from_utf8(line).context("Ollama sent invalid UTF-8")?;
            if text.trim().is_empty() {
                return Ok(());
            }
            let v: serde_json::Value =
                serde_json::from_str(text.trim()).context("Ollama sent a line that is not JSON")?;
            if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
                bail!("Ollama could not download {model}: {err}");
            }
            on_progress(
                v.get("status").and_then(|s| s.as_str()).unwrap_or(""),
                v.get("completed").and_then(|n| n.as_u64()),
                v.get("total").and_then(|n| n.as_u64()),
            );
            Ok(())
        };
        while let Some(bytes) = stream.next().await {
            let bytes = bytes.context("reading Ollama's download progress")?;
            buf.extend_from_slice(&bytes);
            while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=pos).collect();
                handle(&line)?;
            }
        }
        handle(&buf)?;
        Ok(())
    }

    /// Remove an installed model (`/api/delete`).
    pub async fn delete(&self, model: &str) -> Result<()> {
        let resp = self
            .http
            .delete(self.url("/api/delete"))
            .json(&serde_json::json!({ "model": model }))
            .timeout(Duration::from_secs(60))
            .send()
            .await
            .with_context(|| format!("could not reach Ollama at {}", self.base))?;
        check_status(resp).await?;
        Ok(())
    }

    /// Turn texts into vectors with an embedding model (`/api/embed`).
    pub async fn embed(&self, model: &str, input: &[String]) -> Result<Vec<Vec<f32>>> {
        #[derive(serde::Deserialize)]
        struct EmbedResponse {
            embeddings: Vec<Vec<f32>>,
        }
        let resp = self
            .http
            .post(self.url("/api/embed"))
            .json(&serde_json::json!({ "model": model, "input": input, "truncate": true }))
            .timeout(Duration::from_secs(300))
            .send()
            .await
            .with_context(|| format!("could not reach Ollama at {}", self.base))?;
        let resp = check_status(resp).await?;
        Ok(resp.json::<EmbedResponse>().await?.embeddings)
    }

    /// Unload a model from memory now (used before an image job needs the GPU).
    pub async fn unload(&self, model: &str) -> Result<()> {
        let resp = self
            .http
            .post(self.url("/api/generate"))
            .json(&serde_json::json!({ "model": model, "keep_alive": 0 }))
            .timeout(Duration::from_secs(60))
            .send()
            .await
            .with_context(|| format!("could not reach Ollama at {}", self.base))?;
        check_status(resp).await?;
        Ok(())
    }

    /// Stream a chat. `on_token` is called with each piece of text as it
    /// arrives; the full reply and Ollama's stats are returned at the end.
    pub async fn chat(
        &self,
        model: &str,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        options: &ChatOptions,
        mut on_token: impl FnMut(&str),
    ) -> Result<ChatResult> {
        // Ollama reloads a model to change its context window. When it is
        // already loaded with a bigger one, use that: a side call (a
        // review, a second opinion) then never makes a running task's
        // model reload.
        let mut opts = options.clone();
        if let Some(want) = opts.num_ctx.filter(|_| opts.reuse_window) {
            if let Ok(loaded) = self.running_models().await {
                if let Some(have) = loaded
                    .iter()
                    .find(|m| m.name == model)
                    .and_then(|m| m.context_length)
                {
                    if have > want as u64 {
                        opts.num_ctx = Some(have.min(u32::MAX as u64) as u32);
                    }
                }
            }
        }
        let body = ChatRequest {
            model,
            messages: messages.iter().map(WireMessage::from).collect(),
            stream: true,
            options: &opts,
            format: options.format.as_ref(),
            keep_alive: options.keep_alive.as_deref(),
            think: think_value(model, options),
            tools: tools
                .iter()
                .map(|t| WireTool {
                    kind: "function",
                    function: t,
                })
                .collect(),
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
        let mut thinking = String::new();
        let mut tool_calls: Vec<ToolCall> = Vec::new();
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
                    thinking.push_str(&msg.thinking);
                    if !msg.content.is_empty() {
                        on_token(&msg.content);
                        content.push_str(&msg.content);
                    }
                    for c in &msg.tool_calls {
                        tool_calls.push(ToolCall {
                            id: format!("call_{}", tool_calls.len() + 1),
                            name: c.function.name.clone(),
                            arguments: parse_arguments(&c.function.arguments),
                        });
                    }
                }
                if chunk.done {
                    stats = Some(stats_from_final_chunk(&chunk));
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
        Ok(ChatResult {
            content,
            tool_calls,
            stats,
            // Kept apart from the answer: the runner sends it back with the
            // model's earlier turns only when its tuning says so.
            raw: (!thinking.is_empty()).then(|| serde_json::json!({ "thinking": thinking })),
        })
    }
}

pub(crate) async fn check_status(resp: reqwest::Response) -> Result<reqwest::Response> {
    if resp.status().is_success() {
        return Ok(resp);
    }
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    let detail = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string))
        .unwrap_or(text);
    bail!("Ollama returned {status}: {}", explain(&detail))
}

/// Ollama's own words, plus what they mean when that is not obvious.
pub fn explain(detail: &str) -> String {
    if detail.to_lowercase().contains("no user query found") {
        format!(
            "{detail}. The conversation grew past the model's context window, so Ollama cut \
             off its start, including the task itself. Run it again: Forge now shortens long \
             tool results to fit. If it keeps happening, raise [models] context in forge.toml \
             or pick a model with a bigger window."
        )
    } else {
        detail.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_task_is_explained() {
        let e = explain("no user query found in messages");
        assert!(e.starts_with("no user query found in messages."));
        assert!(e.contains("context window"));
        assert_eq!(explain("model not found"), "model not found");
    }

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
        let stats = stats_from_final_chunk(&last);
        assert_eq!(stats.completion_tokens, 50);
        assert_eq!(stats.prompt_tokens, 12);
        assert_eq!(stats.tokens_per_second(), Some(50.0));
    }

    #[test]
    fn reads_tool_calls() {
        let chunk = parse_chunk_line(
            r#"{"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"read_file","arguments":{"path":"a.txt"}}}]},"done":false}"#,
        )
        .unwrap()
        .unwrap();
        let calls = &chunk.message.unwrap().tool_calls;
        assert_eq!(calls[0].function.name, "read_file");
        assert_eq!(calls[0].function.arguments["path"], "a.txt");
    }

    #[test]
    fn tool_results_keep_the_tool_name() {
        let call = ToolCall {
            id: "call_1".into(),
            name: "list_dir".into(),
            arguments: serde_json::json!({}),
        };
        let wire = WireMessage::from(&ChatMessage::tool_result(&call, "a\nb"));
        assert_eq!(wire.role, "tool");
        assert_eq!(wire.tool_name.as_deref(), Some("list_dir"));
    }

    #[test]
    fn thinking_is_read_apart_and_sent_back_only_when_kept() {
        let chunk = parse_chunk_line(
            r#"{"message":{"role":"assistant","content":"","thinking":"first read a.txt"},"done":false}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(chunk.message.unwrap().thinking, "first read a.txt");
        let mut m = ChatMessage::assistant("Done.", Vec::new());
        assert_eq!(WireMessage::from(&m).thinking, "");
        m.raw = Some(serde_json::json!({"thinking": "first read a.txt"}));
        let wire = WireMessage::from(&m);
        assert_eq!(wire.thinking, "first read a.txt");
        assert!(serde_json::to_string(&wire)
            .unwrap()
            .contains("\"thinking\""));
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
