//! A schedule's state between runs, how a run is judged and the report it gives.

use super::*;

/// Where a schedule is up to. Saved as JSON with the schedule.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// Runs started, skipped ones not counted.
    #[serde(default)]
    pub runs: u32,
    /// Retries used since the last run that worked.
    #[serde(default)]
    pub tries: u32,
    /// Failed runs in a row.
    #[serde(default)]
    pub fail_streak: u32,
    /// When the next run is due, for a retry or the next round; none = by
    /// its kind (cron time, or the start time).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_at: Option<DateTime<Utc>>,
    /// Skip the next timetable run.
    #[serde(default)]
    pub skip_next: bool,
    /// Why it stopped for good, if it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished: Option<String>,
    /// Paused until then; it resumes by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_until: Option<DateTime<Utc>>,
    /// Why it paused itself, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_why: Option<String>,
    /// For rounds: the best score so far and rounds since it rose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best_score: Option<f64>,
    #[serde(default)]
    pub no_gain: u32,
    /// When the first run started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    /// For watch: the condition was met and the full task is next.
    #[serde(default)]
    pub then_stage: bool,
    /// The last run's outcome and what it said, for the next run's brief.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_outcome: Option<Outcome>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_note: String,
    /// Forge's own check: what it saw last (a fingerprint and the text),
    /// when it looked and when that last changed, how many looks and how
    /// many model runs it saved, and what changed for the run it started.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub probe_hash: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub probe_value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_seen_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_changed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub probe_checks: u32,
    #[serde(default)]
    pub probe_skipped: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub probe_change: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub probe_error: String,
}

/// How one run of a schedule went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Running,
    Done,
    NotYet,
    Failed,
    Stuck,
    Skipped,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Running => "running",
            Outcome::Done => "done",
            Outcome::NotYet => "not_yet",
            Outcome::Failed => "failed",
            Outcome::Stuck => "stuck",
            Outcome::Skipped => "skipped",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "running" => Outcome::Running,
            "done" => Outcome::Done,
            "not_yet" => Outcome::NotYet,
            "failed" => Outcome::Failed,
            "stuck" => Outcome::Stuck,
            "skipped" => Outcome::Skipped,
            _ => return None,
        })
    }
}

/// What a task said with report_outcome.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// done, not_yet or stuck.
    pub outcome: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub evidence: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub left: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub next_try: String,
}

impl Report {
    pub fn from_args(a: &Value) -> Result<Self> {
        let text = |k: &str| {
            a.get(k)
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let outcome = text("outcome")
            .to_ascii_lowercase()
            .replace([' ', '-'], "_");
        if !["done", "not_yet", "stuck"].contains(&outcome.as_str()) {
            bail!("outcome must be done, not_yet or stuck");
        }
        let r = Self {
            outcome,
            evidence: crate::tools::truncate_middle(&text("evidence"), 600),
            left: crate::tools::truncate_middle(&text("left"), 600),
            next_try: crate::tools::truncate_middle(&text("next_try"), 400),
        };
        if r.outcome == "done" && r.evidence.is_empty() {
            bail!("say what shows it is done in 'evidence', such as the command you ran and what it printed");
        }
        Ok(r)
    }

    /// One line for history and the next run's brief.
    pub fn line(&self) -> String {
        let mut parts = Vec::new();
        if !self.evidence.is_empty() {
            parts.push(self.evidence.clone());
        }
        if !self.left.is_empty() {
            parts.push(format!("left: {}", self.left));
        }
        if !self.next_try.is_empty() {
            parts.push(format!("try next: {}", self.next_try));
        }
        parts.join("; ")
    }
}

/// What Forge knows about a finished run's task.
#[derive(Debug, Clone, Default)]
pub struct Ended {
    /// The task finished (done or waiting for review), not failed.
    pub worked: bool,
    pub reported: Option<Report>,
    /// The project's check, when it ran.
    pub check_passed: Option<bool>,
    /// The review score, when there is one.
    pub score: Option<f64>,
    /// Why it failed, when it did.
    pub error: String,
}

/// A run's outcome, a line for history, and whether a "done" held up
/// against the check and score (None when nothing could tell).
pub fn judge(plan: &Plan, state: &State, e: &Ended) -> (Outcome, String, Option<bool>) {
    if !e.worked {
        let why = if e.error.trim().is_empty() {
            "the task failed".to_string()
        } else {
            crate::tools::truncate_middle(e.error.trim(), 300)
        };
        return (Outcome::Failed, why, None);
    }
    let score_ok = |min: Option<f64>| match (min, e.score) {
        (Some(min), Some(s)) => Some(s >= min),
        (Some(_), None) => None,
        (None, _) => Some(true),
    };
    if let Some(r) = &e.reported {
        return match r.outcome.as_str() {
            "stuck" => (Outcome::Stuck, r.line(), None),
            "not_yet" => (Outcome::NotYet, r.line(), None),
            _ => {
                if e.check_passed == Some(false) {
                    return (
                        Outcome::NotYet,
                        format!("said done, but the check failed. {}", r.line()),
                        Some(false),
                    );
                }
                if plan.kind == Kind::Rounds && score_ok(plan.min_score) == Some(false) {
                    return (
                        Outcome::NotYet,
                        format!(
                            "said done, but the review score {} is under {}. {}",
                            e.score.map(|s| format!("{s:.1}")).unwrap_or_default(),
                            plan.min_score.unwrap_or_default(),
                            r.line()
                        ),
                        Some(false),
                    );
                }
                let known =
                    e.check_passed.is_some() || (plan.min_score.is_some() && e.score.is_some());
                (Outcome::Done, r.line(), known.then_some(true))
            }
        };
    }
    match plan.kind {
        Kind::Once | Kind::Timetable | Kind::Retry => {
            if e.check_passed == Some(false) && plan.kind == Kind::Retry {
                (Outcome::NotYet, "the check failed".into(), None)
            } else {
                (Outcome::Done, "finished".into(), None)
            }
        }
        Kind::Watch if state.then_stage => (Outcome::Done, "the full task finished".into(), None),
        Kind::Watch => (
            Outcome::NotYet,
            "the check did not report an answer with report_outcome".into(),
            None,
        ),
        Kind::Rounds => {
            let check = e.check_passed.unwrap_or(true);
            match (check, score_ok(plan.min_score)) {
                (true, Some(true)) => (Outcome::Done, "the check passed".into(), None),
                (false, _) => (Outcome::NotYet, "the check failed".into(), None),
                (true, _) => (
                    Outcome::NotYet,
                    match e.score {
                        Some(s) => format!("review score {s:.1}"),
                        None => "no review score yet".into(),
                    },
                    None,
                ),
            }
        }
    }
}
