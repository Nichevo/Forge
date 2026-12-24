//! Chat types shared by every model backend.
//!
//! These are Forge's own types. Each backend converts them to and from its
//! server's wire format, so the rest of Forge never depends on one API.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    /// `system`, `user`, `assistant` or `tool`.
    pub role: String,
    #[serde(default)]
    pub content: String,
    /// Tools the assistant asked to call in this message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// For `tool` messages: the call this is the result of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    /// For `tool` messages: the tool's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    /// Pictures for a vision model to look at, as file paths. Backends that
    /// support images read and send them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    /// An assistant message exactly as the backend sent it, for backends
    /// that need it sent back unchanged (Claude's thinking blocks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<Value>,
}

impl ChatMessage {
    fn new(role: &str, content: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_name: None,
            images: Vec::new(),
            raw: None,
        }
    }

    pub fn system(content: impl Into<String>) -> Self {
        Self::new("system", content)
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self::new("user", content)
    }

    pub fn assistant(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            tool_calls,
            ..Self::new("assistant", content)
        }
    }

    /// The result of a tool call, sent back to the model.
    pub fn tool_result(call: &ToolCall, content: impl Into<String>) -> Self {
        Self {
            tool_call_id: Some(call.id.clone()),
            tool_name: Some(call.name.clone()),
            ..Self::new("tool", content)
        }
    }
}

/// A tool the model asked to use.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    /// Id that ties the result to the call. Backends that do not send one
    /// get a generated id.
    pub id: String,
    pub name: String,
    /// Arguments as a JSON object.
    #[serde(default)]
    pub arguments: Value,
}

/// A tool offered to the model: its name, what it does and a JSON Schema for
/// its arguments.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

/// Model options sent with a chat request. Only set fields are sent.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ChatOptions {
    /// Context window. Honoured by Ollama; OpenAI-compatible servers fix it at start-up.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num_ctx: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// Sampling beyond temperature, from the model's tuning (tuning.rs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_k: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_p: Option<f32>,
    /// A JSON schema the reply must follow (Ollama's `format`). Not a
    /// model option, so not sent inside `options`.
    #[serde(skip)]
    pub format: Option<serde_json::Value>,
    /// How long Ollama keeps the model loaded after this request, e.g. `30m`.
    #[serde(skip)]
    pub keep_alive: Option<String>,
    /// Turn a thinking model's thinking on or off (Ollama's `think`). Only
    /// for models that can think: others refuse it.
    #[serde(skip)]
    pub think: Option<bool>,
    /// With `think` on: how hard to think (`low`, `medium`, `high`), for
    /// models that take a level (see `think.rs`). Others just think.
    #[serde(skip)]
    pub think_level: Option<String>,
    /// A side call (a review, a score, a second opinion): if the model is
    /// already loaded with a bigger window, use that, so a running task's
    /// model is not reloaded.
    #[serde(skip)]
    pub reuse_window: bool,
}

/// Token counts and timings for one chat. Backends fill what they can;
/// unknown values stay 0.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatStats {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub prompt_eval_ns: u64,
    pub eval_ns: u64,
    pub load_ns: u64,
    pub total_ns: u64,
}

impl ChatStats {
    /// Generation speed in tokens per second, if the backend reported it.
    pub fn tokens_per_second(&self) -> Option<f64> {
        (self.eval_ns > 0).then_some(self.completion_tokens as f64 / (self.eval_ns as f64 / 1e9))
    }

    /// Add another turn's numbers to this one, for a run made of several turns.
    pub fn add(&mut self, other: &ChatStats) {
        self.prompt_tokens += other.prompt_tokens;
        self.completion_tokens += other.completion_tokens;
        self.prompt_eval_ns += other.prompt_eval_ns;
        self.eval_ns += other.eval_ns;
        self.load_ns += other.load_ns;
        self.total_ns += other.total_ns;
    }
}

#[derive(Debug, Clone)]
pub struct ChatResult {
    pub content: String,
    /// Tools the model wants to call before it carries on.
    pub tool_calls: Vec<ToolCall>,
    pub stats: ChatStats,
    /// The reply as the backend sent it, when it must be sent back as is.
    pub raw: Option<Value>,
}

/// Arguments sometimes arrive as a JSON string rather than an object. Turn
/// either into a JSON value.
pub fn parse_arguments(raw: &Value) -> Value {
    match raw {
        Value::String(s) if s.trim().is_empty() => Value::Object(Default::default()),
        Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| Value::String(s.clone())),
        Value::Null => Value::Object(Default::default()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn arguments_accept_strings_and_objects() {
        assert_eq!(parse_arguments(&json!({"a": 1})), json!({"a": 1}));
        assert_eq!(parse_arguments(&json!("{\"a\":1}")), json!({"a": 1}));
        assert_eq!(parse_arguments(&json!("")), json!({}));
        assert_eq!(parse_arguments(&Value::Null), json!({}));
    }

    #[test]
    fn stats_add_up() {
        let mut a = ChatStats {
            completion_tokens: 10,
            eval_ns: 1_000_000_000,
            ..Default::default()
        };
        a.add(&a.clone());
        assert_eq!(a.completion_tokens, 20);
        assert_eq!(a.tokens_per_second(), Some(10.0));
    }
}

/// Standard base64, for sending images.
pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod base64_tests {
    #[test]
    fn encodes_like_the_standard() {
        assert_eq!(super::base64(b""), "");
        assert_eq!(super::base64(b"f"), "Zg==");
        assert_eq!(super::base64(b"fo"), "Zm8=");
        assert_eq!(super::base64(b"foobar"), "Zm9vYmFy");
    }
}
