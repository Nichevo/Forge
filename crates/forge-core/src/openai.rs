//! A client for OpenAI-compatible chat servers.
//!
//! Most local servers speak this API: llama.cpp's `llama-server`, LM Studio,
//! vLLM, LocalAI, Jan, and Ollama itself under `/v1`. Hosted APIs that offer
//! an OpenAI-compatible endpoint work the same way with an API key.

use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

use crate::chat::{ChatMessage, ChatOptions, ChatResult, ChatStats};
use crate::ollama::check_status;

#[derive(Clone)]
pub struct OpenAiClient {
    base: String,
    api_key: Option<String>,
    http: reqwest::Client,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OpenAiModel {
    pub id: String,
    #[serde(default)]
    pub owned_by: Option<String>,
}

#[derive(Deserialize)]
struct ModelsResponse {
    #[serde(default)]
    data: Vec<OpenAiModel>,
}

#[derive(Serialize)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: &'a [ChatMessage],
    stream: bool,
    stream_options: StreamOptions,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
struct Delta {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Choice {
    #[serde(default)]
    delta: Delta,
}

#[derive(Debug, Default, Deserialize)]
struct Usage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
}

#[derive(Debug, Default, Deserialize)]
struct ErrorBody {
    #[serde(default)]
    message: String,
}

#[derive(Debug, Default, Deserialize)]
struct StreamChunk {
    #[serde(default)]
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Option<Usage>,
    #[serde(default)]
    error: Option<ErrorBody>,
}

/// What one server-sent-events line carried.
#[derive(Debug, PartialEq)]
pub enum SseLine {
    /// Text to append to the reply.
    Text(String),
    /// Token usage, usually sent at the end.
    Usage { prompt: u64, completion: u64 },
    /// The stream finished (`data: [DONE]`).
    Done,
    /// Nothing useful (blank line, comment, empty delta).
    Skip,
}

/// Parse one line of an OpenAI-style event stream.
pub fn parse_sse_line(line: &str) -> Result<Vec<SseLine>> {
    let line = line.trim();
    let Some(data) = line.strip_prefix("data:") else {
        return Ok(vec![SseLine::Skip]);
    };
    let data = data.trim();
    if data == "[DONE]" {
        return Ok(vec![SseLine::Done]);
    }
    let chunk: StreamChunk = serde_json::from_str(data)
        .with_context(|| format!("unexpected line from server: {line}"))?;
    if let Some(err) = chunk.error {
        bail!("server error: {}", err.message);
    }
    let mut out = Vec::new();
    for c in chunk.choices {
        if let Some(t) = c.delta.content {
            if !t.is_empty() {
                out.push(SseLine::Text(t));
            }
        }
    }
    if let Some(u) = chunk.usage {
        out.push(SseLine::Usage {
            prompt: u.prompt_tokens,
            completion: u.completion_tokens,
        });
    }
    if out.is_empty() {
        out.push(SseLine::Skip);
    }
    Ok(out)
}

/// Base URL without a trailing `/` or `/v1`, with `http://` added if missing.
pub fn normalize_base_url(raw: &str) -> String {
    let mut s = raw.trim().trim_end_matches('/').to_string();
    if let Some(stripped) = s.strip_suffix("/v1") {
        s = stripped.to_string();
    }
    if !(s.starts_with("http://") || s.starts_with("https://")) {
        s = format!("http://{s}");
    }
    s
}

impl OpenAiClient {
    pub fn new(base_url: &str, api_key: Option<String>) -> Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .context("building HTTP client")?;
        Ok(Self {
            base: normalize_base_url(base_url),
            api_key: api_key.filter(|k| !k.trim().is_empty()),
            http,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let req = self
            .http
            .request(method, format!("{}/v1{}", self.base, path));
        match &self.api_key {
            Some(k) => req.bearer_auth(k),
            None => req,
        }
    }

    pub async fn list_models(&self) -> Result<Vec<OpenAiModel>> {
        let resp = self
            .request(reqwest::Method::GET, "/models")
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .with_context(|| format!("could not reach the server at {}", self.base))?;
        let resp = check_status(resp).await?;
        Ok(resp.json::<ModelsResponse>().await?.data)
    }

    /// Stream a chat. Speed is measured from the first token to the last,
    /// since these servers do not report generation time.
    pub async fn chat(
        &self,
        model: &str,
        messages: &[ChatMessage],
        options: &ChatOptions,
        mut on_token: impl FnMut(&str),
    ) -> Result<ChatResult> {
        let started = Instant::now();
        let body = ChatRequest {
            model,
            messages,
            stream: true,
            stream_options: StreamOptions {
                include_usage: true,
            },
            temperature: options.temperature,
        };
        let resp = self
            .request(reqwest::Method::POST, "/chat/completions")
            .json(&body)
            .send()
            .await
            .with_context(|| format!("could not reach the server at {}", self.base))?;
        let resp = check_status(resp).await?;

        let mut content = String::new();
        let mut first_token: Option<Instant> = None;
        let mut usage: Option<(u64, u64)> = None;
        let mut done = false;
        let mut pieces = 0u64;
        let mut buf: Vec<u8> = Vec::new();
        let mut stream = resp.bytes_stream();

        let mut handle_line = |line: &[u8]| -> Result<()> {
            let text = std::str::from_utf8(line).context("server sent invalid UTF-8")?;
            for item in parse_sse_line(text)? {
                match item {
                    SseLine::Text(t) => {
                        first_token.get_or_insert_with(Instant::now);
                        pieces += 1;
                        on_token(&t);
                        content.push_str(&t);
                    }
                    SseLine::Usage { prompt, completion } => usage = Some((prompt, completion)),
                    SseLine::Done => done = true,
                    SseLine::Skip => {}
                }
            }
            Ok(())
        };

        while let Some(bytes) = stream.next().await {
            let bytes = bytes.context("reading server response")?;
            buf.extend_from_slice(&bytes);
            while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=pos).collect();
                handle_line(&line)?;
            }
        }
        if !buf.is_empty() {
            handle_line(&buf)?;
        }
        if !done && content.is_empty() {
            bail!("the server closed the stream before replying");
        }

        let finished = Instant::now();
        let (prompt_tokens, completion_tokens) = usage.unwrap_or((0, pieces));
        let eval_ns = first_token
            .map(|t| finished.duration_since(t).as_nanos() as u64)
            .unwrap_or(0);
        Ok(ChatResult {
            content,
            stats: ChatStats {
                prompt_tokens,
                completion_tokens,
                prompt_eval_ns: first_token
                    .map(|t| t.duration_since(started).as_nanos() as u64)
                    .unwrap_or(0),
                eval_ns,
                load_ns: 0,
                total_ns: finished.duration_since(started).as_nanos() as u64,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_urls() {
        assert_eq!(
            normalize_base_url("localhost:1234/v1/"),
            "http://localhost:1234"
        );
        assert_eq!(
            normalize_base_url("https://api.example.com/v1"),
            "https://api.example.com"
        );
    }

    #[test]
    fn parses_stream_lines() {
        assert_eq!(parse_sse_line("").unwrap(), vec![SseLine::Skip]);
        assert_eq!(parse_sse_line(": keep-alive").unwrap(), vec![SseLine::Skip]);
        assert_eq!(parse_sse_line("data: [DONE]").unwrap(), vec![SseLine::Done]);
        assert_eq!(
            parse_sse_line(r#"data: {"choices":[{"delta":{"content":"Hi"}}]}"#).unwrap(),
            vec![SseLine::Text("Hi".into())]
        );
        assert_eq!(
            parse_sse_line(
                r#"data: {"choices":[],"usage":{"prompt_tokens":5,"completion_tokens":7}}"#
            )
            .unwrap(),
            vec![SseLine::Usage {
                prompt: 5,
                completion: 7
            }]
        );
        assert!(parse_sse_line(r#"data: {"error":{"message":"bad model"}}"#).is_err());
    }
}
