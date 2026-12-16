//! A client for OpenAI-compatible chat servers.
//!
//! Most local servers speak this API: llama.cpp's `llama-server`, LM Studio,
//! vLLM, LocalAI, Jan, and Ollama itself under `/v1`. Hosted APIs that offer
//! an OpenAI-compatible endpoint work the same way with an API key.

use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

use crate::chat::{
    parse_arguments, ChatMessage, ChatOptions, ChatResult, ChatStats, ToolCall, ToolSpec,
};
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
    /// The context window the server runs the model with. vLLM and
    /// SGLang send it; hosted APIs usually don't.
    #[serde(default)]
    pub max_model_len: Option<u64>,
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
    messages: Vec<WireMessage>,
    stream: bool,
    stream_options: StreamOptions,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<WireTool<'a>>,
    /// Thinking off for models served by vLLM or SGLang (their chat
    /// template reads `enable_thinking`). Only sent when asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    chat_template_kwargs: Option<serde_json::Value>,
    /// How hard a reasoning model thinks, when a task picked a level.
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<String>,
}

#[derive(Serialize)]
struct WireTool<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    function: &'a ToolSpec,
}

/// A message in the OpenAI chat format.
#[derive(Debug, Serialize)]
struct WireMessage {
    role: String,
    /// Text, or text and pictures as a list of parts.
    content: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<WireToolCall>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct WireToolCall {
    id: String,
    #[serde(rename = "type")]
    kind: &'static str,
    function: WireFunction,
}

#[derive(Debug, Serialize)]
struct WireFunction {
    name: String,
    /// OpenAI sends and expects arguments as a JSON string.
    arguments: String,
}

/// A message's content: plain text, or text and its pictures as parts,
/// each picture inline as a data URL. A picture that cannot be read is
/// left out with a note, so the model knows it is missing.
fn content_of(m: &ChatMessage) -> serde_json::Value {
    if m.images.is_empty() {
        return serde_json::Value::String(m.content.clone());
    }
    let mut parts = vec![serde_json::json!({"type": "text", "text": m.content})];
    for path in &m.images {
        match std::fs::read(path) {
            Ok(bytes) => {
                let mime = if bytes.starts_with(b"\x89PNG") {
                    "image/png"
                } else {
                    "image/jpeg"
                };
                parts.push(serde_json::json!({"type": "image_url", "image_url": {
                    "url": format!("data:{mime};base64,{}", crate::chat::base64(&bytes))}}));
            }
            Err(e) => parts.push(serde_json::json!({"type": "text",
                "text": format!("(the picture {path} could not be read: {e})")})),
        }
    }
    serde_json::Value::Array(parts)
}

impl From<&ChatMessage> for WireMessage {
    fn from(m: &ChatMessage) -> Self {
        let has_calls = !m.tool_calls.is_empty();
        Self {
            role: m.role.clone(),
            content: (!(has_calls && m.content.is_empty())).then(|| content_of(m)),
            tool_calls: m
                .tool_calls
                .iter()
                .map(|c| WireToolCall {
                    id: c.id.clone(),
                    kind: "function",
                    function: WireFunction {
                        name: c.name.clone(),
                        arguments: c.arguments.to_string(),
                    },
                })
                .collect(),
            tool_call_id: m.tool_call_id.clone(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct Delta {
    #[serde(default)]
    content: Option<String>,
    /// Thinking, sent apart from the answer by servers with a reasoning
    /// parser (SGLang, vLLM: `reasoning_content`; Ollama: `reasoning`).
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    tool_calls: Vec<DeltaToolCall>,
}

#[derive(Debug, Default, Deserialize)]
struct DeltaToolCall {
    #[serde(default)]
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: DeltaFunction,
}

#[derive(Debug, Default, Deserialize)]
struct DeltaFunction {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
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
    /// Thinking before the reply. Not part of the answer, but the model is
    /// writing, so it counts for timing.
    Thinking(String),
    /// Part of a tool call. Arguments arrive in pieces that are joined by `index`.
    Tool {
        index: usize,
        id: Option<String>,
        name: Option<String>,
        arguments: Option<String>,
    },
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
        if let Some(t) = c.delta.reasoning_content.or(c.delta.reasoning) {
            if !t.is_empty() {
                out.push(SseLine::Thinking(t));
            }
        }
        if let Some(t) = c.delta.content {
            if !t.is_empty() {
                out.push(SseLine::Text(t));
            }
        }
        for t in c.delta.tool_calls {
            out.push(SseLine::Tool {
                index: t.index,
                id: t.id,
                name: t.function.name,
                arguments: t.function.arguments,
            });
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
        // Gemini's OpenAI-compatible endpoint has its own version in the
        // path (`.../v1beta/openai`), so `/v1` is not added there.
        let version = if self.base.ends_with("/openai") {
            ""
        } else {
            "/v1"
        };
        let req = self
            .http
            .request(method, format!("{}{version}{}", self.base, path));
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

    /// Turn texts into vectors with an embedding model (`/embeddings`).
    pub async fn embed(&self, model: &str, input: &[String]) -> Result<Vec<Vec<f32>>> {
        #[derive(serde::Deserialize)]
        struct Item {
            embedding: Vec<f32>,
        }
        #[derive(serde::Deserialize)]
        struct EmbedResponse {
            data: Vec<Item>,
        }
        let resp = self
            .request(reqwest::Method::POST, "/embeddings")
            .json(&serde_json::json!({ "model": model, "input": input }))
            .timeout(Duration::from_secs(300))
            .send()
            .await
            .with_context(|| format!("could not reach the server at {}", self.base))?;
        let resp = check_status(resp).await?;
        Ok(resp
            .json::<EmbedResponse>()
            .await?
            .data
            .into_iter()
            .map(|i| i.embedding)
            .collect())
    }

    /// Stream a chat. Speed is measured from the first token to the last,
    /// since these servers do not report generation time.
    pub async fn chat(
        &self,
        model: &str,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        options: &ChatOptions,
        mut on_token: impl FnMut(&str),
    ) -> Result<ChatResult> {
        let started = Instant::now();
        let body = ChatRequest {
            model,
            messages: messages.iter().map(WireMessage::from).collect(),
            stream: true,
            stream_options: StreamOptions {
                include_usage: true,
            },
            temperature: options.temperature,
            top_p: options.top_p,
            tools: tools
                .iter()
                .map(|t| WireTool {
                    kind: "function",
                    function: t,
                })
                .collect(),
            chat_template_kwargs: (options.think == Some(false))
                .then(|| serde_json::json!({"enable_thinking": false})),
            reasoning_effort: (options.think == Some(true))
                .then(|| options.think_level.clone())
                .flatten(),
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
        // (id, name, arguments) per tool-call index.
        let mut calls: Vec<(Option<String>, String, String)> = Vec::new();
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
                    SseLine::Thinking(_) => {
                        first_token.get_or_insert_with(Instant::now);
                        pieces += 1;
                    }
                    SseLine::Tool {
                        index,
                        id,
                        name,
                        arguments,
                    } => {
                        first_token.get_or_insert_with(Instant::now);
                        if calls.len() <= index {
                            calls.resize_with(index + 1, Default::default);
                        }
                        let slot = &mut calls[index];
                        if id.is_some() {
                            slot.0 = id;
                        }
                        if let Some(n) = name {
                            slot.1.push_str(&n);
                        }
                        if let Some(a) = arguments {
                            slot.2.push_str(&a);
                        }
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
        if !done && content.is_empty() && calls.is_empty() {
            bail!("the server closed the stream before replying");
        }
        let tool_calls = calls
            .into_iter()
            .enumerate()
            .filter(|(_, (_, name, _))| !name.is_empty())
            .map(|(i, (id, name, args))| ToolCall {
                id: id.unwrap_or_else(|| format!("call_{}", i + 1)),
                name,
                arguments: parse_arguments(&serde_json::Value::String(args)),
            })
            .collect();

        let finished = Instant::now();
        let (prompt_tokens, completion_tokens) = usage.unwrap_or((0, pieces));
        let eval_ns = first_token
            .map(|t| finished.duration_since(t).as_nanos() as u64)
            .unwrap_or(0);
        Ok(ChatResult {
            content,
            tool_calls,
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
            raw: None,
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

    #[test]
    fn thinking_is_kept_apart_from_the_answer() {
        let line =
            r#"data: {"choices":[{"delta":{"reasoning_content":"Let me see","content":""}}]}"#;
        assert_eq!(
            parse_sse_line(line).unwrap(),
            vec![SseLine::Thinking("Let me see".into())]
        );
        let line = r#"data: {"choices":[{"delta":{"reasoning":"Hmm"}}]}"#;
        assert_eq!(
            parse_sse_line(line).unwrap(),
            vec![SseLine::Thinking("Hmm".into())]
        );
    }

    #[test]
    fn reads_the_servers_context_window() {
        let m: ModelsResponse = serde_json::from_str(
            r#"{"data":[{"id":"qwen3-next-80b-paged","owned_by":"sglang","max_model_len":32768},{"id":"gpt-x"}]}"#,
        )
        .unwrap();
        assert_eq!(m.data[0].max_model_len, Some(32768));
        assert_eq!(m.data[1].max_model_len, None);
    }

    #[test]
    fn pictures_go_as_parts() {
        let dir = std::env::temp_dir().join(format!("forge-oai-pic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("a.png");
        std::fs::write(&png, b"\x89PNG\r\n\x1a\nrest").unwrap();
        let mut m = ChatMessage::user("What is this?");
        m.images = vec![png.to_string_lossy().into_owned()];
        let v = serde_json::to_value(WireMessage::from(&m)).unwrap();
        assert_eq!(v["content"][0]["text"], "What is this?");
        assert!(v["content"][1]["image_url"]["url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,"));
        let v = serde_json::to_value(WireMessage::from(&ChatMessage::user("hi"))).unwrap();
        assert_eq!(v["content"], "hi");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_tool_call_pieces() {
        let line = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"read_file","arguments":"{\"pa"}}]}}]}"#;
        assert_eq!(
            parse_sse_line(line).unwrap(),
            vec![SseLine::Tool {
                index: 0,
                id: Some("c1".into()),
                name: Some("read_file".into()),
                arguments: Some("{\"pa".into()),
            }]
        );
    }

    #[test]
    fn assistant_tool_calls_are_sent_with_string_arguments() {
        let call = ToolCall {
            id: "c1".into(),
            name: "read_file".into(),
            arguments: serde_json::json!({"path": "a"}),
        };
        let wire = WireMessage::from(&ChatMessage::assistant("", vec![call.clone()]));
        let v = serde_json::to_value(&wire).unwrap();
        assert_eq!(v["content"], serde_json::Value::Null);
        assert_eq!(
            v["tool_calls"][0]["function"]["arguments"],
            "{\"path\":\"a\"}"
        );
        let result =
            serde_json::to_value(WireMessage::from(&ChatMessage::tool_result(&call, "x"))).unwrap();
        assert_eq!(result["tool_call_id"], "c1");
    }
}
