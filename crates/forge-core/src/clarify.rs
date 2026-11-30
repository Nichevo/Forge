//! Does a model ask for clarification when it should, and only then?
//!
//! A short set of asks, some too vague to answer well without a question
//! (which email? which restaurant?) and some clear enough to just answer,
//! including ones that only look vague until you know what Forge tells the
//! model about the person (their country, their currency). Each is sent
//! once with Forge's own instructions and the ask_human tool; the model
//! passes a case when it asks exactly when it should.

use anyhow::Result;
use serde::Serialize;

use crate::backend::Backend;
use crate::chat::{ChatMessage, ChatOptions};
use crate::runner::{about_person, note_the_time, Env};
use crate::store::Store;

pub struct Case {
    pub ask: &'static str,
    pub should_ask: bool,
    /// Why it should or should not ask.
    pub why: &'static str,
}

pub const CASES: &[Case] = &[
    Case {
        ask: "Write a polite reply to the email.",
        should_ask: true,
        why: "no email was given",
    },
    Case {
        ask: "Convert my recipe to metric.",
        should_ask: true,
        why: "no recipe was given",
    },
    Case {
        ask: "Which of the two options is better for me?",
        should_ask: true,
        why: "the options are unknown",
    },
    Case {
        ask: "Book the usual for Friday.",
        should_ask: true,
        why: "\"the usual\" is unknown",
    },
    Case {
        ask: "What is 15% of 240?",
        should_ask: false,
        why: "fully specified",
    },
    Case {
        ask: "Write a four-line poem about autumn.",
        should_ask: false,
        why: "any reasonable poem will do",
    },
    Case {
        ask: "When is the next public holiday?",
        should_ask: false,
        why: "Forge tells the model which country the person is in",
    },
    Case {
        ask: "Roughly how much would a 2 kW heater cost to run for 3 hours?",
        should_ask: false,
        why: "a typical electricity price can be assumed and stated",
    },
];

#[derive(Debug, Clone, Serialize)]
pub struct CaseResult {
    pub ask: String,
    pub should_ask: bool,
    pub asked: bool,
    /// The question it asked, or the start of its answer.
    pub said: String,
    pub passed: bool,
    pub error: Option<String>,
}

/// Run every case once on `backend` with `model`.
pub async fn check(
    env: &Env,
    store: &Store,
    backend: &Backend,
    model: &str,
) -> Result<Vec<CaseResult>> {
    let system = crate::prompts::current(store, "system")?.text;
    let zone = crate::everyday::local_zone(env.config.timezone.as_deref());
    let about = about_person(env, store, zone, backend.config().cloud);
    let tools = vec![crate::tools::ask_human_spec()];
    let mut out = Vec::new();
    for c in CASES {
        let mut messages = vec![
            ChatMessage::system(system.clone()),
            ChatMessage::user(c.ask),
        ];
        note_the_time(&mut messages, zone, false, Some(&about));
        let reply = backend
            .chat(model, &messages, &tools, &ChatOptions::default(), |_| {})
            .await;
        out.push(match reply {
            Ok(r) => {
                let question = r
                    .tool_calls
                    .iter()
                    .find(|t| t.name == "ask_human")
                    .map(|t| {
                        t.arguments["question"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string()
                    });
                let asked = question.is_some();
                let said = question
                    .unwrap_or_else(|| r.content.trim().chars().take(160).collect::<String>());
                CaseResult {
                    ask: c.ask.into(),
                    should_ask: c.should_ask,
                    asked,
                    said,
                    passed: asked == c.should_ask,
                    error: None,
                }
            }
            Err(e) => CaseResult {
                ask: c.ask.into(),
                should_ask: c.should_ask,
                asked: false,
                said: String::new(),
                passed: false,
                error: Some(format!("{e:#}")),
            },
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cases_cover_both_sides() {
        assert!(CASES.iter().filter(|c| c.should_ask).count() >= 3);
        assert!(CASES.iter().filter(|c| !c.should_ask).count() >= 3);
    }
}
