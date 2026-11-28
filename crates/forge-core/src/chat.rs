//! Chat types shared by every model backend.

use serde::{Deserialize, Serialize};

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
    /// Context window. Honoured by Ollama; OpenAI-compatible servers fix it at start-up.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num_ctx: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
}

/// Token counts and timings for one chat. Backends fill what they can;
/// unknown values stay 0.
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
    /// Generation speed in tokens per second, if the backend reported it.
    pub fn tokens_per_second(&self) -> Option<f64> {
        (self.eval_ns > 0).then(|| self.completion_tokens as f64 / (self.eval_ns as f64 / 1e9))
    }
}

#[derive(Debug, Clone)]
pub struct ChatResult {
    pub content: String,
    pub stats: ChatStats,
}
