//! The alignment review: a second model checks a task's result against
//! what was asked, before the task counts as done.
//!
//! The reviewer must be a different model from the one that did the work,
//! so the two do not share the same blind spots.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

use crate::backend::Backend;
use crate::chat::{ChatMessage, ChatOptions};
use crate::store::{Note, Task};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Verdict {
    pub accept: bool,
    /// Why, in a sentence or two each.
    #[serde(default)]
    pub reasons: Vec<String>,
    /// Requirements from the spec that the result does not meet.
    #[serde(default)]
    pub unmet: Vec<String>,
}

/// Messages for the reviewer.
pub fn review_messages(
    task: &Task,
    notes: &[Note],
    result: &str,
    changes: Option<&str>,
    prompt: &str,
) -> Vec<ChatMessage> {
    let mut user = format!("## Task\n{}\n\n{}\n", task.title.trim(), task.spec.trim());
    let relevant: Vec<&Note> = notes
        .iter()
        .filter(|n| matches!(n.kind.as_str(), "correction" | "answer" | "message"))
        .filter(|n| n.author == "you")
        .collect();
    if !relevant.is_empty() {
        user.push_str("\n## Notes from the person\n");
        for n in relevant {
            user.push_str(&format!("- ({}) {}\n", n.kind, n.body.trim()));
        }
    }
    user.push_str(&format!(
        "\n## Result\n{}\n",
        crate::tools::truncate_middle(result.trim(), 16_000)
    ));
    if let Some(c) = changes.filter(|c| !c.trim().is_empty()) {
        user.push_str(&format!(
            "\n## File changes\n{}\n",
            crate::tools::truncate_middle(c.trim(), 16_000)
        ));
    }
    vec![ChatMessage::system(prompt), ChatMessage::user(user)]
}

#[derive(Deserialize)]
struct RawVerdict {
    verdict: String,
    #[serde(default)]
    reasons: Vec<String>,
    #[serde(default)]
    unmet: Vec<String>,
}

/// Read the reviewer's reply. Takes the first JSON object in the text, so
/// a model that adds words around it still works.
pub fn parse_verdict(text: &str) -> Result<Verdict> {
    let start = text.find('{');
    let end = text.rfind('}');
    let (Some(s), Some(e)) = (start, end) else {
        bail!("the reviewer did not reply with JSON: {}", text.trim());
    };
    let raw: RawVerdict = serde_json::from_str(&text[s..=e]).map_err(|err| {
        anyhow::anyhow!(
            "the reviewer's JSON could not be read ({err}): {}",
            text.trim()
        )
    })?;
    let accept = match raw
        .verdict
        .trim()
        .to_ascii_lowercase()
        .replace('-', "_")
        .as_str()
    {
        "accept" | "accepted" | "pass" => true,
        "hand_back" | "handback" | "reject" | "fail" => false,
        other => bail!("the reviewer gave an unknown verdict '{other}'"),
    };
    Ok(Verdict {
        accept,
        reasons: raw.reasons,
        unmet: raw.unmet,
    })
}

fn verdict_schema() -> serde_json::Value {
    serde_json::json!({"type": "object", "properties": {
        "verdict": {"type": "string", "enum": ["accept", "hand_back"]},
        "reasons": {"type": "array", "items": {"type": "string"}},
        "unmet": {"type": "array", "items": {"type": "string"}}},
        "required": ["verdict", "reasons", "unmet"]})
}

/// Ask `model` on `backend` to review a result.
#[allow(clippy::too_many_arguments)]
pub async fn review(
    backend: &Backend,
    model: &str,
    author_model: &str,
    task: &Task,
    notes: &[Note],
    result: &str,
    changes: Option<&str>,
    prompt: &str,
) -> Result<Verdict> {
    if model.trim() == author_model.trim() {
        bail!("the reviewer must be a different model from the one that did the work ({model})");
    }
    let messages = review_messages(task, notes, result, changes, prompt);
    let opts = ChatOptions {
        num_ctx: Some(16_384),
        temperature: Some(0.0),
        ..Default::default()
    };
    let reply = backend
        .chat_json(model, &messages, &opts, verdict_schema())
        .await?;
    parse_verdict(&crate::runner::visible(&reply.content))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verdicts_parse_with_extra_words() {
        let v = parse_verdict(
            "Sure!\n```json\n{\"verdict\":\"accept\",\"reasons\":[\"all met\"]}\n```",
        )
        .unwrap();
        assert!(v.accept);
        let v = parse_verdict("{\"verdict\":\"hand-back\",\"unmet\":[\"R2: no tests\"]}").unwrap();
        assert!(!v.accept);
        assert_eq!(v.unmet, vec!["R2: no tests"]);
        assert!(parse_verdict("looks good to me").is_err());
        assert!(parse_verdict("{\"verdict\":\"maybe\"}").is_err());
    }
}
