//! Freehand: a lean way to run strong models. The task gets a short
//! prompt (about 200 words), one general tool (the shell) and a meter of
//! tokens, cost, turns and time after each step, instead of Forge's full
//! guidance and toolset.
//!
//! The Freehand paper (arXiv 2612.02442) found a single general tool and a
//! light loop matched or beat heavier harnesses with strong models. Small
//! local models still need the guidance, so freehand is off unless the
//! bench shows a model does better this way (a tuning trial variant), you
//! turn it on for that model, or you let cloud models run freehand.
//!
//! Kept as settings, so it needs no database change.

use std::time::Instant;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::store::Store;

const KEY: &str = "freehand";

/// Local models this big (billions of parameters) or bigger may try
/// freehand in a tuning trial.
pub const STRONG_B: f64 = 24.0;

/// The tools a freehand run keeps: the shell, and the model's own view of
/// its history and budget.
pub const TOOLS: [&str; 3] = ["run_command", crate::selfview::TOOL, "recall_steps"];

/// The whole system prompt of a freehand run, before the workspace, the
/// time and your rules.
pub const PROMPT: &str = "You are working on a task for the person, on their computer, through Forge. \
You have a shell: run_command runs one command in the task's workspace and gives you its output. \
Use it for everything: read and search files, edit them (with a heredoc, sed, python or similar), \
run programs, tests and builds, and look things up. Work in small steps and look at each result before the next.

After every step Forge adds a meter line: tokens used, cost, turns and time. Stay well inside it: \
read only the parts of big outputs you need (head, grep, sed -n). my_context shows your conversation \
and lets you fold or drop parts you no longer need.

When the task is done, reply with the answer and no tool call: what you did or found, \
what you checked and how, and anything left undone or uncertain. Say what you assumed. \
If something needs the person (a decision, a password, a risky step), say so plainly and stop.";

/// Whether cloud models run freehand.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub cloud: bool,
}

pub fn load(store: &Store) -> Result<Settings> {
    Ok(store
        .get_setting(KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save(store: &Store, s: &Settings) -> Result<()> {
    store.set_setting(KEY, &serde_json::to_value(s)?)
}

/// A model strong enough to try freehand on the bench: a cloud model, or
/// a local one of `STRONG_B` billions of parameters or more.
pub fn strong(billions: Option<f64>, cloud: bool) -> bool {
    cloud || billions.is_some_and(|b| b >= STRONG_B)
}

/// Whether this run goes freehand: its tuning says so (by trial or by
/// you), or it is a cloud model and cloud models run freehand. Planning,
/// checking and merge steps keep their own prompts, and it needs the
/// shell.
pub fn applies(tuning_on: bool, cloud: bool, s: &Settings, kind: &str, has_shell: bool) -> bool {
    has_shell
        && !matches!(kind, "plan" | "replan" | "verify" | "sign-off")
        && (tuning_on || (cloud && s.cloud))
}

/// The system prompt for a freehand run.
pub fn system(ws: Option<&std::path::Path>, now_line: &str, rules: Option<&str>) -> String {
    let mut s = PROMPT.to_string();
    if let Some(ws) = ws {
        s.push_str(&format!(
            "\n\nThe workspace is {}; commands start there.",
            ws.display()
        ));
    }
    s.push_str("\n\n");
    s.push_str(now_line);
    if let Some(r) = rules.filter(|r| !r.trim().is_empty()) {
        s.push_str("\n\n");
        s.push_str(r.trim());
    }
    s
}

/// What a run has used so far, for the meter and my_context.
#[derive(Debug, Clone)]
pub struct Meter {
    pub started: Instant,
    pub tokens: u64,
    /// Tokens in the context now, and the window.
    pub in_context: u64,
    pub window: Option<u32>,
    /// Money so far in your currency (cloud bills only).
    pub cost: f64,
    pub currency: String,
    pub turns: usize,
    pub max_turns: usize,
    /// The epic's budget, as one line, when the task is in an epic that
    /// has one.
    pub epic: Option<String>,
}

impl Meter {
    pub fn new(currency: &str, max_turns: usize, window: Option<u32>) -> Meter {
        Meter {
            started: Instant::now(),
            tokens: 0,
            in_context: 0,
            window,
            cost: 0.0,
            currency: currency.to_string(),
            turns: 0,
            max_turns,
            epic: None,
        }
    }

    /// One line, added after each tool result.
    pub fn line(&self) -> String {
        let secs = self.started.elapsed().as_secs();
        let ctx = match self.window {
            Some(w) if self.in_context > 0 => format!(
                ", context {}% of {}k",
                (self.in_context * 100 / w.max(1) as u64).min(100),
                w / 1024
            ),
            _ => String::new(),
        };
        let cost = if self.cost > 0.0 {
            format!("{:.2} {}", self.cost, self.currency)
        } else {
            "local model (electricity only)".to_string()
        };
        let mut s = format!(
            "[meter] tokens {}{ctx} · cost {cost} · turn {} of {} · time {}:{:02}",
            self.tokens,
            self.turns,
            self.max_turns,
            secs / 60,
            secs % 60
        );
        if let Some(e) = &self.epic {
            s.push_str(" · epic budget ");
            s.push_str(e);
        }
        s
    }
}

/// The epic's budget standing as a short line, if it has a budget.
pub fn epic_line(store: &Store, cfg: &crate::ForgeConfig, epic_id: i64) -> Option<String> {
    let st = crate::epic_budget::standing(store, cfg, epic_id).ok()?;
    if !st.budget.is_set() {
        return None;
    }
    let share = st.share?;
    Some(format!(
        "{}% used (by {})",
        (share * 100.0).round() as i64,
        st.by.unwrap_or("cost")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_is_short() {
        let words = PROMPT.split_whitespace().count();
        assert!((150..=230).contains(&words), "{words} words");
    }

    #[test]
    fn only_strong_models_and_working_steps_go_freehand() {
        let s = Settings { cloud: true };
        assert!(applies(false, true, &s, "task", true));
        assert!(!applies(false, true, &Settings::default(), "task", true));
        assert!(applies(true, false, &Settings::default(), "task", true));
        assert!(!applies(true, false, &s, "plan", true));
        assert!(!applies(true, false, &s, "task", false));
        assert!(strong(Some(32.8), false));
        assert!(strong(None, true));
        assert!(!strong(Some(8.0), false));
        assert!(!strong(None, false));
    }

    #[test]
    fn the_meter_reads_plainly() {
        let mut m = Meter::new("NZD", 40, Some(32_768));
        m.tokens = 12_000;
        m.in_context = 16_384;
        m.turns = 3;
        let l = m.line();
        assert!(
            l.starts_with("[meter] tokens 12000, context 50% of 32k"),
            "{l}"
        );
        assert!(l.contains("turn 3 of 40"), "{l}");
        m.cost = 0.42;
        m.epic = Some("40% used (by cost)".into());
        assert!(m.line().contains("0.42 NZD"));
        assert!(m.line().ends_with("epic budget 40% used (by cost)"));
    }
}
