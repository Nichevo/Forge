//! How hard a thinking model thinks on one task: Off, Low, Medium or
//! High, picked on the ask box or the task page. Unset, Forge decides as
//! before (a thinking model thinks hard on plans, checks and retries).
//!
//! Off turns thinking off (Ollama's `think: false`, `enable_thinking`
//! off on an OpenAI-style server). Low, Medium and High turn it on; a
//! model that takes levels (gpt-oss on Ollama, an OpenAI-style server's
//! `reasoning_effort`) gets the level itself, and every model gets one
//! line in its instructions saying how long to think.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::store::Store;

/// One task's thinking level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Off,
    Low,
    Medium,
    High,
}

impl Level {
    pub fn parse(s: &str) -> Option<Level> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "no" => Some(Level::Off),
            "low" => Some(Level::Low),
            "medium" | "med" => Some(Level::Medium),
            "high" => Some(Level::High),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Level::Off => "off",
            Level::Low => "low",
            Level::Medium => "medium",
            Level::High => "high",
        }
    }

    /// Whether the model thinks at all at this level.
    pub fn thinks(self) -> bool {
        self != Level::Off
    }

    /// The line a model is told about how long to think, if any. Medium is
    /// the model's own usual amount, so it says nothing.
    pub fn instruction(self) -> Option<&'static str> {
        match self {
            Level::Off | Level::Medium => None,
            Level::Low => Some(
                "Thinking: keep your thinking short. Think just enough to choose the next step, then act.",
            ),
            Level::High => Some(
                "Thinking: think this through carefully before each step: weigh the options and check your reasoning.",
            ),
        }
    }
}

fn key(task_id: i64) -> String {
    format!("task_think:{task_id}")
}

/// The level picked for a task, if one was.
pub fn for_task(store: &Store, task_id: i64) -> Result<Option<Level>> {
    Ok(store
        .get_setting(&key(task_id))?
        .and_then(|v| v.as_str().and_then(Level::parse)))
}

/// Pick a task's level, or clear it (Forge decides).
pub fn set_for_task(store: &Store, task_id: i64, level: Option<Level>) -> Result<()> {
    store.set_setting(
        &key(task_id),
        &level.map(|l| json!(l.as_str())).unwrap_or(Value::Null),
    )
}

/// Models that take a level rather than on or off. On Ollama only
/// gpt-oss does today.
pub fn takes_levels(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m.starts_with("gpt-oss") || m.contains("/gpt-oss")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_read_and_say_how_long_to_think() {
        assert_eq!(Level::parse(" High "), Some(Level::High));
        assert_eq!(Level::parse("off"), Some(Level::Off));
        assert_eq!(Level::parse("auto"), None);
        assert!(!Level::Off.thinks());
        assert!(Level::Low.instruction().unwrap().contains("short"));
        assert!(Level::Medium.instruction().is_none());
        assert!(takes_levels("gpt-oss:20b"));
        assert!(!takes_levels("qwen4:35b-a3b"));
    }

    #[test]
    fn a_task_keeps_its_level_until_cleared() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(for_task(&store, 7).unwrap(), None);
        set_for_task(&store, 7, Some(Level::Low)).unwrap();
        assert_eq!(for_task(&store, 7).unwrap(), Some(Level::Low));
        set_for_task(&store, 7, None).unwrap();
        assert_eq!(for_task(&store, 7).unwrap(), None);
    }
}
