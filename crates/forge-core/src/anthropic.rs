//! A client for Claude, through Anthropic's own Messages API.
//!
//! Forge talks to Claude directly rather than through an OpenAI-compatible
//! shim, so tool use, thinking and refusals work as Claude intends. The
//! reply's content blocks, thinking included, are kept with each assistant
//! message and sent back unchanged on the next turn, as the API requires.

use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::chat::{ChatMessage, ChatOptions, ChatResult, ChatStats, ToolCall, ToolSpec};
use crate::ollama::check_status;

pub const DEFAULT_URL: &str = "https://api.anthropic.com";
const API_VERSION: &str = "2026-10-21";
/// Replies may be long; streaming keeps the request from timing out.
const MAX_TOKENS: u32 = 64_000;

#[derive(Clone)]
pub struct AnthropicClient {
    base: String,
    api_key: String,
    effort: String,
    http: reqwest::Client,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AnthropicModel {
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
}

impl AnthropicClient {
    pub fn new(base: &str, api_key: Option<String>, effort: Option<&str>) -> Result<Self> {
        let api_key = api_key.filter(|k| !k.trim().is_empty()).ok_or_else(|| {
            anyhow!("Claude needs an API key: set api_key = \"secret:anthropic\"")
        })?;
        let base = if base.trim().is_empty() {
            DEFAULT_URL
        } else {
            base.trim()
        };
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self {
            base: base.trim_end_matches('/').to_string(),
            api_key,
            effort: effort.unwrap_or("high").to_string(),
            http,
        })
    }

    fn request(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}/v1{}", self.base, path))
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", API_VERSION)
    }

    pub async fn list_models(&self) -> Result<Vec<AnthropicModel>> {
        #[derive(Deserialize)]
        struct Page {
            #[serde(default)]
            data: Vec<AnthropicModel>,
        }
        let resp = self
            .request(reqwest::Method::GET, "/models")
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .context("could not reach the Claude API")?;
        Ok(check_status(resp).await?.json::<Page>().await?.data)
    }

    pub async fn chat(
        &self,
        model: &str,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        _options: &ChatOptions,
        mut on_token: impl FnMut(&str),
    ) -> Result<ChatResult> {
        let started = Instant::now();
        let body = request_body(model, messages, tools, &self.effort);
        let mut req = self.request(reqwest::Method::POST, "/messages");
        if uses_fallbacks(model) {
            req = req.header("anthropic-beta", "server-side-fallback-2026-07-01");
        }
        let resp = req
            .json(&body)
            .send()
            .await
            .context("could not reach the Claude API")?;
        let resp = check_status(resp).await?;

        let mut reply = Reply::default();
        let mut first_token: Option<Instant> = None;
        let mut buf: Vec<u8> = Vec::new();
        let mut stream = resp.bytes_stream();
        while let Some(bytes) = stream.next().await {
            buf.extend_from_slice(&bytes.context("reading the Claude API's reply")?);
            while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=pos).collect();
                let text =
                    std::str::from_utf8(&line).context("invalid UTF-8 from the Claude API")?;
                if let Some(t) = reply.feed(text)? {
                    first_token.get_or_insert_with(Instant::now);
                    on_token(&t);
                }
            }
        }
        if !buf.is_empty() {
            if let Some(t) = reply.feed(&String::from_utf8_lossy(&buf))? {
                on_token(&t);
            }
        }
        let finished = Instant::now();
        let mut result = reply.finish()?;
        result.stats.prompt_eval_ns = first_token
            .map(|t| t.duration_since(started).as_nanos() as u64)
            .unwrap_or(0);
        result.stats.eval_ns = first_token
            .map(|t| finished.duration_since(t).as_nanos() as u64)
            .unwrap_or(0);
        result.stats.total_ns = finished.duration_since(started).as_nanos() as u64;
        Ok(result)
    }
}

/// Models that take server-side fallbacks when a safety classifier declines.
fn uses_fallbacks(model: &str) -> bool {
    [
        "claude-fable-5-2",
        "claude-fable-5-1",
        "claude-opus-5-5",
        "claude-opus-5",
        "claude-sonnet-5-5",
    ]
    .contains(&model)
}

/// The Messages API request for Forge's messages.
pub fn request_body(
    model: &str,
    messages: &[ChatMessage],
    tools: &[ToolSpec],
    effort: &str,
) -> Value {
    let system: Vec<&str> = messages
        .iter()
        .filter(|m| m.role == "system")
        .map(|m| m.content.as_str())
        .collect();
    let mut body = json!({
        "model": model,
        "max_tokens": MAX_TOKENS,
        "stream": true,
        "messages": wire_messages(messages),
        "output_config": {"effort": effort},
    });
    if !system.is_empty() {
        body["system"] = json!(system.join("\n\n"));
    }
    if !tools.is_empty() {
        body["tools"] = tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.parameters,
                })
            })
            .collect();
    }
    if uses_fallbacks(model) {
        body["fallbacks"] = json!("default");
    }
    body
}

/// Forge's messages as Messages API turns. Tool results go back as
/// `tool_result` blocks in one user turn, and turns of the same role are
/// joined, since the API wants them to alternate.
fn wire_messages(messages: &[ChatMessage]) -> Vec<Value> {
    let mut out: Vec<(String, Vec<Value>)> = Vec::new();
    for m in messages {
        let (role, blocks): (&str, Vec<Value>) = match m.role.as_str() {
            "system" => continue,
            "assistant" => {
                let blocks = match m.raw.as_ref().and_then(Value::as_array) {
                    Some(raw) => raw.clone(),
                    None => {
                        let mut b = Vec::new();
                        if !m.content.is_empty() {
                            b.push(json!({"type": "text", "text": m.content}));
                        }
                        for c in &m.tool_calls {
                            b.push(json!({
                                "type": "tool_use",
                                "id": c.id,
                                "name": c.name,
                                "input": if c.arguments.is_object() { c.arguments.clone() } else { json!({}) },
                            }));
                        }
                        b
                    }
                };
                ("assistant", blocks)
            }
            "tool" => (
                "user",
                vec![json!({
                    "type": "tool_result",
                    "tool_use_id": m.tool_call_id.clone().unwrap_or_default(),
                    "content": if m.content.is_empty() { "(no output)" } else { m.content.as_str() },
                })],
            ),
            _ => (
                "user",
                vec![
                    json!({"type": "text", "text": if m.content.is_empty() { "(empty)" } else { m.content.as_str() }}),
                ],
            ),
        };
        if blocks.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some((r, b)) if r == role => {
                // Tool results come first in a user turn.
                if role == "user" && blocks[0]["type"] == "tool_result" {
                    let at = b.iter().take_while(|x| x["type"] == "tool_result").count();
                    for (i, block) in blocks.into_iter().enumerate() {
                        b.insert(at + i, block);
                    }
                } else {
                    b.extend(blocks);
                }
            }
            _ => out.push((role.to_string(), blocks)),
        }
    }
    out.into_iter()
        .map(|(role, content)| json!({"role": role, "content": content}))
        .collect()
}

/// A reply being put together from the event stream.
#[derive(Debug, Default)]
pub struct Reply {
    /// Content blocks by index, as sent, with text and inputs filled in.
    blocks: Vec<Value>,
    /// Tool inputs arrive as pieces of JSON text.
    partial_json: Vec<String>,
    stop_reason: Option<String>,
    refusal: Option<String>,
    input_tokens: u64,
    output_tokens: u64,
    done: bool,
}

impl Reply {
    /// Take one line of the event stream. Returns text to show live.
    pub fn feed(&mut self, line: &str) -> Result<Option<String>> {
        let Some(data) = line.trim().strip_prefix("data:") else {
            return Ok(None);
        };
        let event: Value = serde_json::from_str(data.trim())
            .with_context(|| format!("unexpected line from the Claude API: {}", line.trim()))?;
        let index = event["index"].as_u64().unwrap_or(0) as usize;
        match event["type"].as_str().unwrap_or("") {
            "message_start" => {
                let u = &event["message"]["usage"];
                self.input_tokens = u["input_tokens"].as_u64().unwrap_or(0)
                    + u["cache_read_input_tokens"].as_u64().unwrap_or(0)
                    + u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
            }
            "content_block_start" => {
                if self.blocks.len() <= index {
                    self.blocks.resize(index + 1, Value::Null);
                    self.partial_json.resize(index + 1, String::new());
                }
                self.blocks[index] = event["content_block"].clone();
            }
            "content_block_delta" => {
                let Some(block) = self.blocks.get_mut(index) else {
                    return Ok(None);
                };
                let d = &event["delta"];
                match d["type"].as_str().unwrap_or("") {
                    "text_delta" => {
                        let t = d["text"].as_str().unwrap_or("");
                        let full = format!("{}{t}", block["text"].as_str().unwrap_or(""));
                        block["text"] = json!(full);
                        return Ok(Some(t.to_string()));
                    }
                    "thinking_delta" => {
                        let t = d["thinking"].as_str().unwrap_or("");
                        let full = format!("{}{t}", block["thinking"].as_str().unwrap_or(""));
                        block["thinking"] = json!(full);
                    }
                    "signature_delta" => {
                        block["signature"] = d["signature"].clone();
                    }
                    "input_json_delta" => {
                        self.partial_json[index].push_str(d["partial_json"].as_str().unwrap_or(""));
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                if let Some(block) = self.blocks.get_mut(index) {
                    if block["type"] == "tool_use" && !self.partial_json[index].is_empty() {
                        block["input"] = serde_json::from_str(&self.partial_json[index])
                            .context("Claude sent a tool call that is not valid JSON")?;
                    }
                }
            }
            "message_delta" => {
                if let Some(r) = event["delta"]["stop_reason"].as_str() {
                    self.stop_reason = Some(r.to_string());
                }
                if let Some(d) = event["delta"]["stop_details"].as_object() {
                    self.refusal = d
                        .get("explanation")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
                if let Some(n) = event["usage"]["output_tokens"].as_u64() {
                    self.output_tokens = n;
                }
            }
            "message_stop" => self.done = true,
            "error" => bail!(
                "the Claude API reported an error: {}",
                event["error"]["message"].as_str().unwrap_or("unknown")
            ),
            _ => {}
        }
        Ok(None)
    }

    /// The finished reply.
    pub fn finish(self) -> Result<ChatResult> {
        if !self.done && self.blocks.is_empty() {
            bail!("the Claude API closed the stream before replying");
        }
        if self.stop_reason.as_deref() == Some("refusal") {
            bail!(
                "Claude declined this request{}",
                self.refusal.map(|e| format!(": {e}")).unwrap_or_default()
            );
        }
        let blocks: Vec<Value> = self.blocks.into_iter().filter(|b| !b.is_null()).collect();
        let content = blocks
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("");
        let tool_calls = blocks
            .iter()
            .filter(|b| b["type"] == "tool_use")
            .map(|b| ToolCall {
                id: b["id"].as_str().unwrap_or_default().to_string(),
                name: b["name"].as_str().unwrap_or_default().to_string(),
                arguments: if b["input"].is_object() {
                    b["input"].clone()
                } else {
                    json!({})
                },
            })
            .collect();
        Ok(ChatResult {
            content,
            tool_calls,
            stats: ChatStats {
                prompt_tokens: self.input_tokens,
                completion_tokens: self.output_tokens,
                ..Default::default()
            },
            raw: Some(Value::Array(blocks)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_turns_are_sent_back_with_thinking_kept() {
        let call = ToolCall {
            id: "toolu_1".into(),
            name: "read_file".into(),
            arguments: json!({"path": "a.txt"}),
        };
        let mut said = ChatMessage::assistant("", vec![call.clone()]);
        said.raw = Some(json!([
            {"type": "thinking", "thinking": "", "signature": "sig"},
            {"type": "tool_use", "id": "toolu_1", "name": "read_file", "input": {"path": "a.txt"}}
        ]));
        let msgs = vec![
            ChatMessage::system("Be brief."),
            ChatMessage::user("Read a.txt"),
            said,
            ChatMessage::tool_result(&call, "hello"),
            ChatMessage::user("And then?"),
        ];
        let body = request_body("claude-opus-5-5", &msgs, &[], "high");
        assert_eq!(body["system"], "Be brief.");
        assert_eq!(body["fallbacks"], "default");
        assert!(body.get("temperature").is_none());
        let m = body["messages"].as_array().unwrap();
        assert_eq!(m.len(), 3, "{m:?}");
        assert_eq!(m[1]["content"][0]["type"], "thinking");
        assert_eq!(m[1]["content"][0]["signature"], "sig");
        assert_eq!(m[2]["role"], "user");
        assert_eq!(m[2]["content"][0]["type"], "tool_result");
        assert_eq!(m[2]["content"][0]["tool_use_id"], "toolu_1");
        assert_eq!(m[2]["content"][1]["text"], "And then?");
    }

    #[test]
    fn a_streamed_reply_is_put_together() {
        let lines = [
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":120,"cache_read_input_tokens":30}}}"#,
            r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#,
            r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"abc"}}"#,
            r#"data: {"type":"content_block_stop","index":0}"#,
            r#"data: {"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#,
            r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Let me look."}}"#,
            r#"data: {"type":"content_block_stop","index":1}"#,
            r#"data: {"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_9","name":"read_file","input":{}}}"#,
            r#"data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"path\": "}}"#,
            r#"data: {"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"a.txt\"}"}}"#,
            r#"data: {"type":"content_block_stop","index":2}"#,
            r#"data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":42}}"#,
            r#"data: {"type":"message_stop"}"#,
        ];
        let mut r = Reply::default();
        let mut live = String::new();
        for l in lines {
            if let Some(t) = r.feed(l).unwrap() {
                live.push_str(&t);
            }
            r.feed("event: ping").unwrap();
        }
        let out = r.finish().unwrap();
        assert_eq!(live, "Let me look.");
        assert_eq!(out.content, "Let me look.");
        assert_eq!(out.tool_calls[0].arguments["path"], "a.txt");
        assert_eq!(out.stats.prompt_tokens, 150);
        assert_eq!(out.stats.completion_tokens, 42);
        assert_eq!(out.raw.unwrap()[0]["signature"], "abc");
    }

    #[test]
    fn refusals_are_reported() {
        let mut r = Reply::default();
        r.feed(r#"data: {"type":"message_delta","delta":{"stop_reason":"refusal","stop_details":{"type":"refusal","category":"cyber","explanation":"not this"}},"usage":{"output_tokens":1}}"#).unwrap();
        r.feed(r#"data: {"type":"message_stop"}"#).unwrap();
        let e = r.finish().unwrap_err().to_string();
        assert!(e.contains("declined") && e.contains("not this"), "{e}");
    }
}
