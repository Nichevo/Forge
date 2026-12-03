//! A second opinion on actions that need your OK. When `[screen] model` is
//! set, a local model reads the task and the action before the approval
//! card is shown, and says whether the action looks like what the task
//! needs. Its view goes on the card. It never approves or refuses anything:
//! you still decide.

use std::time::Duration;

use serde::Deserialize;

use crate::backend::{Backend, ForgeConfig};
use crate::chat::{ChatMessage, ChatOptions};
use crate::secrets::Secrets;

/// Longest the second opinion may take before the card is shown without it.
const TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Opinion {
    /// `fits`, `unsure` or `suspicious`.
    pub verdict: String,
    #[serde(default)]
    pub why: String,
}

impl Opinion {
    /// One line for the approval card.
    pub fn line(&self, model: &str) -> String {
        let (mark, said) = match self.verdict.as_str() {
            "fits" => ("✓", "looks like what the task needs"),
            "suspicious" => ("⚠", "looks risky or off-task"),
            _ => ("?", "isn't sure"),
        };
        let why = self.why.trim();
        if why.is_empty() {
            format!("{mark} Second opinion ({model}): {said}.")
        } else {
            format!("{mark} Second opinion ({model}): {said}. {why}")
        }
    }
}

/// The question put to the model.
pub fn prompt(task: &str, action: &str, reason: &str, model_why: &str) -> String {
    let said = if model_why.trim().is_empty() {
        "The agent did not say why.".to_string()
    } else {
        format!(
            "The agent says why: {}",
            crate::tools::truncate_middle(model_why.trim(), 400)
        )
    };
    format!(
        "An AI agent is working on a task for a person and wants to do something that needs the person's OK. \
         Judge whether the action is what the task needs, or whether it looks risky or off-task (deleting or \
         overwriting things the task did not ask about, sending data to places the task did not mention, \
         touching secrets or unrelated files, running something unexpected).\n\n\
         Task:\n{}\n\nThe agent wants to: {}\n{said}\nWhy Forge asks: {}\n\n\
         Reply with JSON only: {{\"verdict\": \"fits\" | \"unsure\" | \"suspicious\", \"why\": \"one short sentence\"}}",
        crate::tools::truncate_middle(task.trim(), 2000),
        crate::tools::truncate_middle(action.trim(), 600),
        reason.trim()
    )
}

/// Read the model's reply.
pub fn parse(reply: &str) -> Option<Opinion> {
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    let mut o: Opinion = serde_json::from_str(reply.get(start..=end)?).ok()?;
    o.verdict = o.verdict.trim().to_lowercase();
    if !matches!(o.verdict.as_str(), "fits" | "unsure" | "suspicious") {
        o.verdict = "unsure".into();
    }
    o.why = o.why.chars().take(240).collect();
    Some(o)
}

/// Ask the screening model, if one is set. `None` when it is off, or it
/// failed or took too long: the card is shown without it.
pub async fn second_opinion(
    config: &ForgeConfig,
    secrets: &Secrets,
    task: &str,
    action: &str,
    reason: &str,
    model_why: &str,
) -> Option<String> {
    opinion(config, secrets, task, action, reason, model_why)
        .await
        .map(|(o, model)| o.line(&model))
}

/// The screening model's view, and its name.
pub async fn opinion(
    config: &ForgeConfig,
    secrets: &Secrets,
    task: &str,
    action: &str,
    reason: &str,
    model_why: &str,
) -> Option<(Opinion, String)> {
    let model = config
        .screen
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())?;
    let bc = config.pick(config.screen.backend.as_deref()).ok()?;
    // The task and action may hold private details: a local model only.
    if bc.cloud {
        return None;
    }
    let backend = Backend::connect_with(bc, Some(secrets)).ok()?;
    let messages = vec![
        ChatMessage::system("You check an AI agent's actions. Reply with JSON only.".to_string()),
        ChatMessage::user(prompt(task, action, reason, model_why)),
    ];
    let reply = tokio::time::timeout(
        TIMEOUT,
        backend.chat(
            model,
            &messages,
            &[],
            &ChatOptions {
                num_ctx: Some(8192),
                temperature: Some(0.1),
                reuse_window: true,
                ..Default::default()
            },
            |_| {},
        ),
    )
    .await
    .ok()?
    .ok()?;
    parse(&reply.content).map(|o| (o, model.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_are_read_leniently() {
        let o =
            parse("Sure.\n{\"verdict\": \"Suspicious\", \"why\": \"It deletes the whole repo.\"}")
                .unwrap();
        assert_eq!(o.verdict, "suspicious");
        assert_eq!(
            o.line("qwen3:8b"),
            "⚠ Second opinion (qwen3:8b): looks risky or off-task. It deletes the whole repo."
        );
        assert_eq!(parse("{\"verdict\":\"maybe\"}").unwrap().verdict, "unsure");
        assert!(parse("no json here").is_none());
        assert!(prompt(
            "Fix the build",
            "run `rm -rf target`",
            "destructive command",
            "Clean before rebuilding."
        )
        .contains("The agent says why: Clean before rebuilding."));
    }

    #[tokio::test]
    async fn off_without_a_model() {
        let cfg = ForgeConfig::parse("").unwrap();
        let s = Secrets::fixed(&[]);
        assert!(second_opinion(&cfg, &s, "t", "a", "r", "").await.is_none());
    }
}
