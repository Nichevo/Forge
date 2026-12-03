//! What kind of schedule it is, when it stops, and what happened on each
//! run.
//!
//! A schedule used to know only a time. Now each one has a kind:
//!
//! - **once**: one run, later, with retries if it fails;
//! - **timetable**: again and again at set times (a cron time);
//! - **retry**: keep trying until it works, waiting longer each time;
//! - **watch**: a cheap check on a timetable until something is true, then
//!   the real work once;
//! - **rounds**: make, check, improve, repeat until it is good enough.
//!
//! Every run of a schedule is kept as a row of history with its outcome:
//! done, not yet, failed, stuck or skipped. The outcome comes from the
//! task's own `report_outcome` call, the project's check and the review
//! score, so a schedule can loop until the work is really done, and stops
//! by its rules: most runs, an end date, hours of trying, rounds with no
//! gain, or failures in a row.

use anyhow::{bail, Result};
use chrono::{DateTime, Duration, Local, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How a schedule runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Once,
    #[default]
    Timetable,
    Retry,
    Watch,
    Rounds,
}

impl Kind {
    pub const ALL: [Kind; 5] = [
        Kind::Once,
        Kind::Timetable,
        Kind::Retry,
        Kind::Watch,
        Kind::Rounds,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Once => "once",
            Kind::Timetable => "timetable",
            Kind::Retry => "retry",
            Kind::Watch => "watch",
            Kind::Rounds => "rounds",
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        let t = text.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        Ok(match t.as_str() {
            "" | "timetable" | "repeat" | "repeating" | "cron" => Kind::Timetable,
            "once" | "one_off" | "later" => Kind::Once,
            "retry" | "keep_trying" | "until_it_works" => Kind::Retry,
            "watch" | "check_until" | "until_true" => Kind::Watch,
            "rounds" | "loop" | "until_good" | "until_good_enough" => Kind::Rounds,
            other => bail!(
                "'{other}' is not a kind of schedule; use once, timetable, retry, watch or rounds"
            ),
        })
    }

    /// The name the window shows.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Once => "Once",
            Kind::Timetable => "On a timetable",
            Kind::Retry => "Keep trying until it works",
            Kind::Watch => "Check until something is true",
            Kind::Rounds => "Rounds until good enough",
        }
    }

    /// Kinds that repeat until something is done, so each run reports how
    /// it went.
    pub fn loops(self) -> bool {
        matches!(self, Kind::Retry | Kind::Watch | Kind::Rounds)
    }

    /// Kinds that run on a cron time.
    pub fn uses_cron(self) -> bool {
        matches!(self, Kind::Timetable | Kind::Watch)
    }
}

/// A schedule's kind and rules. Saved as JSON with the schedule; an old
/// schedule with none is a timetable.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub kind: Kind,
    /// For retry, watch and rounds: what counts as finished.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub done_when: String,
    /// A command each run uses to check its work, such as `cargo test`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub check: String,
    /// For watch: the full request to run once it is true.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub then: String,
    /// For once and timetable: tries again after a failed run.
    #[serde(default)]
    pub retries: u32,
    /// Minutes to wait before the first retry.
    #[serde(default)]
    pub wait_minutes: u32,
    /// Each wait is this many times longer than the one before.
    #[serde(default)]
    pub backoff: f64,
    /// For rounds: the review score that counts as good enough.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_score: Option<f64>,
    /// Most runs (tries, checks or rounds) before it stops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_runs: Option<u32>,
    /// When it stops for good.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<DateTime<Utc>>,
    /// For retry: give up after this many hours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_hours: Option<u32>,
    /// For rounds: stop after this many rounds in a row with no gain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_gain: Option<u32>,
    /// Pause itself after this many failed runs in a row (default 3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail_streak: Option<u32>,
    /// When the first run starts (once, retry and rounds); none = now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_at: Option<DateTime<Utc>>,
    /// Why it was made, shown on the card and the page.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// The task and model that asked for it, for tracking how well models
    /// use schedules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_by_task: Option<i64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub made_by_model: String,
}

/// Failed runs in a row before a schedule pauses itself.
pub const FAIL_STREAK: u32 = 3;
/// Longest wait between tries.
const MAX_WAIT_MINUTES: f64 = 24.0 * 60.0;

impl Plan {
    /// Fill in the stop rules a kind needs when none were given, so every
    /// repeating schedule has a way to stop.
    pub fn with_defaults(mut self, now: DateTime<Utc>) -> Self {
        match self.kind {
            Kind::Once => {
                if self.retries == 0 {
                    self.retries = 2;
                }
                if self.wait_minutes == 0 {
                    self.wait_minutes = 15;
                }
            }
            Kind::Timetable => {
                if self.wait_minutes == 0 {
                    self.wait_minutes = 15;
                }
            }
            Kind::Retry => {
                self.max_runs.get_or_insert(5);
                self.max_hours.get_or_insert(24);
                if self.wait_minutes == 0 {
                    self.wait_minutes = 3;
                }
            }
            Kind::Watch => {
                self.ends.get_or_insert(now + Duration::days(30));
            }
            Kind::Rounds => {
                self.max_runs.get_or_insert(6);
                self.no_gain.get_or_insert(2);
            }
        }
        if self.backoff < 1.0 {
            self.backoff = 4.0;
        }
        self
    }

    pub fn fail_streak(&self) -> u32 {
        self.fail_streak.unwrap_or(FAIL_STREAK).max(1)
    }

    /// Minutes to wait before try `n` (1 = the first retry).
    pub fn wait_before(&self, n: u32) -> i64 {
        let first = f64::from(self.wait_minutes.max(1));
        let factor = if self.backoff < 1.0 {
            4.0
        } else {
            self.backoff
        };
        let m = first * factor.powi(n.saturating_sub(1).min(20) as i32);
        m.min(MAX_WAIT_MINUTES).round() as i64
    }

    /// The waits between tries in words: "3, 12, then 48 minutes".
    fn waits(&self, n: u32) -> String {
        let list: Vec<String> = (1..=n.clamp(1, 3))
            .map(|i| minutes_words(self.wait_before(i)))
            .collect();
        match list.len() {
            1 => list[0].clone(),
            2 => format!("{}, then {}", list[0], list[1]),
            _ => format!("{}, {}, then {}", list[0], list[1], list[2]),
        }
    }

    /// A few words for the approval card's one line: "weekdays at 07:00",
    /// "once, Thu 03 Dec 23:30", "keep trying until it works, up to 5
    /// tries".
    pub fn short(&self, when: Option<&str>) -> String {
        match self.kind {
            Kind::Timetable => when.unwrap_or("on a timetable").to_string(),
            Kind::Once => format!(
                "once, {}",
                self.start_at.map(local).unwrap_or_else(|| "now".into())
            ),
            Kind::Retry => format!(
                "keep trying until it works, up to {} tries",
                self.max_runs.unwrap_or(5)
            ),
            Kind::Watch => format!(
                "{} until \"{}\"",
                when.unwrap_or("on a timetable"),
                crate::tools::truncate_middle(&self.done_when, 80)
            ),
            Kind::Rounds => format!(
                "in rounds until good enough, up to {}",
                self.max_runs.unwrap_or(6)
            ),
        }
    }

    /// The schedule in plain words, for the approval card, the page and
    /// list_schedules. `when` is the cron time in words, when it has one.
    pub fn describe(&self, when: Option<&str>) -> String {
        let start = match self.start_at {
            Some(t) => format!("Starts {}", local(t)),
            None => "Starts now".into(),
        };
        let ends = self
            .ends
            .map(|e| format!(" Stops on {}.", e.with_timezone(&Local).format("%a %d %b")))
            .unwrap_or_default();
        let runs = self
            .max_runs
            .map(|n| format!(" At most {n} runs."))
            .unwrap_or_default();
        match self.kind {
            Kind::Once => format!(
                "Once, {}. If it fails it tries again up to {} times ({}).",
                self.start_at.map(local).unwrap_or_else(|| "now".into()),
                self.retries,
                self.waits(self.retries)
            ),
            Kind::Timetable => {
                let mut s = format!("Runs {}.", when.unwrap_or("on its timetable"));
                if self.retries > 0 {
                    s.push_str(&format!(
                        " If a run fails it tries again {} ({}).",
                        times(self.retries),
                        self.waits(self.retries)
                    ));
                }
                s.push_str(&format!(
                    " Pauses itself after {} failed runs in a row.{runs}{ends}",
                    self.fail_streak()
                ));
                s
            }
            Kind::Retry => format!(
                "{start}. If it fails it waits {} between tries, and gives up after {} tries or {} hours.{}",
                self.waits(3),
                self.max_runs.unwrap_or(5),
                self.max_hours.unwrap_or(24),
                done_when_words(&self.done_when, " It counts as worked when ")
            ),
            Kind::Watch => format!(
                "Checks {} whether: \"{}\". {}{runs}{ends}",
                when.unwrap_or("on its timetable"),
                self.done_when,
                if self.then.trim().is_empty() {
                    "When it is, it stops and tells you.".to_string()
                } else {
                    format!(
                        "When it is, it runs the full task once: \"{}\".",
                        crate::tools::truncate_middle(&self.then, 120)
                    )
                }
            ),
            Kind::Rounds => {
                let mut goal = Vec::new();
                if !self.done_when.trim().is_empty() {
                    goal.push(self.done_when.trim().to_string());
                }
                if !self.check.trim().is_empty() {
                    goal.push(format!("`{}` passes", self.check.trim()));
                }
                if let Some(s) = self.min_score {
                    goal.push(format!("the review score is {s} or more"));
                }
                if goal.is_empty() {
                    goal.push("the round says it is done".into());
                }
                format!(
                    "{start}, in rounds: each round works on it, checks it and hears what the last round found. Stops when {}, after {} rounds, or after {} rounds in a row with no gain; then it asks you.{ends}",
                    goal.join(" and "),
                    self.max_runs.unwrap_or(6),
                    self.no_gain.unwrap_or(2)
                )
            }
        }
    }
}

fn done_when_words(done_when: &str, lead: &str) -> String {
    if done_when.trim().is_empty() {
        String::new()
    } else {
        format!("{lead}{}.", done_when.trim().trim_end_matches('.'))
    }
}

fn times(n: u32) -> String {
    match n {
        1 => "once".into(),
        2 => "twice".into(),
        n => format!("{n} times"),
    }
}

fn local(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%a %d %b %H:%M").to_string()
}

/// "3 min", "2 h", "1 h 30 min".
pub fn minutes_words(m: i64) -> String {
    if m < 60 {
        format!("{m} min")
    } else if m % 60 == 0 {
        format!("{} h", m / 60)
    } else {
        format!("{} h {} min", m / 60, m % 60)
    }
}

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

/// What a schedule does after a run.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Carries on: next run by its time, or at `state.next_at`.
    Continue,
    /// Stopped for good, and why.
    Finished(String),
    /// Paused itself and needs you, and why.
    NeedsYou(String),
}

/// Move a schedule on after a run ended with `outcome`. Changes `state`.
pub fn advance(
    plan: &Plan,
    state: &mut State,
    outcome: Outcome,
    note: &str,
    score: Option<f64>,
    now: DateTime<Utc>,
) -> Step {
    state.last_outcome = Some(outcome);
    state.last_note = note.to_string();
    state.next_at = None;
    if outcome == Outcome::Failed {
        state.fail_streak += 1;
    } else if outcome != Outcome::Skipped {
        state.fail_streak = 0;
    }
    let step = match outcome {
        Outcome::Skipped | Outcome::Running => Step::Continue,
        Outcome::Done => {
            state.tries = 0;
            match plan.kind {
                Kind::Once => Step::Finished("done".into()),
                Kind::Timetable => Step::Continue,
                Kind::Retry => Step::Finished(format!("worked on try {}", state.runs.max(1))),
                Kind::Watch if !state.then_stage && !plan.then.trim().is_empty() => {
                    state.then_stage = true;
                    state.next_at = Some(now);
                    Step::Continue
                }
                Kind::Watch => Step::Finished(if state.then_stage {
                    "it became true and the full task ran".into()
                } else {
                    "it became true".into()
                }),
                Kind::Rounds => Step::Finished(format!(
                    "good enough after {} round{}",
                    state.runs,
                    if state.runs == 1 { "" } else { "s" }
                )),
            }
        }
        Outcome::Stuck if plan.kind.loops() => {
            Step::NeedsYou(format!("the run said it is stuck: {note}"))
        }
        Outcome::Failed | Outcome::NotYet | Outcome::Stuck => match plan.kind {
            Kind::Once => {
                if state.tries < plan.retries {
                    state.tries += 1;
                    state.next_at = Some(now + Duration::minutes(plan.wait_before(state.tries)));
                    Step::Continue
                } else {
                    Step::Finished(format!(
                        "failed {}",
                        if state.runs > 1 {
                            format!("on all {} tries", state.runs)
                        } else {
                            "and had no retries left".into()
                        }
                    ))
                }
            }
            Kind::Timetable => {
                if state.fail_streak >= plan.fail_streak() {
                    state.tries = 0;
                    Step::NeedsYou(format!(
                        "{} runs failed in a row; the last said: {note}",
                        state.fail_streak
                    ))
                } else if outcome == Outcome::Failed && state.tries < plan.retries {
                    state.tries += 1;
                    state.next_at = Some(now + Duration::minutes(plan.wait_before(state.tries)));
                    Step::Continue
                } else {
                    state.tries = 0;
                    Step::Continue
                }
            }
            Kind::Retry => {
                state.tries += 1;
                let hours = i64::from(plan.max_hours.unwrap_or(24));
                let too_long = state
                    .started_at
                    .is_some_and(|s| now - s >= Duration::hours(hours));
                if state.runs >= plan.max_runs.unwrap_or(5) || too_long {
                    Step::NeedsYou(format!(
                        "gave up after {} tries{}; the last said: {note}",
                        state.runs,
                        if too_long {
                            format!(" over {hours} hours")
                        } else {
                            String::new()
                        }
                    ))
                } else {
                    state.next_at = Some(now + Duration::minutes(plan.wait_before(state.tries)));
                    Step::Continue
                }
            }
            Kind::Watch => {
                if state.then_stage {
                    Step::NeedsYou(format!(
                        "it became true, but the full task did not finish: {note}"
                    ))
                } else if state.fail_streak >= plan.fail_streak() {
                    Step::NeedsYou(format!(
                        "{} checks failed in a row; the last said: {note}",
                        state.fail_streak
                    ))
                } else {
                    Step::Continue
                }
            }
            Kind::Rounds => {
                match score {
                    Some(s) if state.best_score.map_or(true, |b| s > b + 0.05) => {
                        state.best_score = Some(s);
                        state.no_gain = 0;
                    }
                    _ if state.runs > 1 || outcome == Outcome::Failed => state.no_gain += 1,
                    _ => {}
                }
                if state.runs >= plan.max_runs.unwrap_or(6) {
                    Step::NeedsYou(format!(
                        "stopped after {} rounds without being good enough; the last said: {note}",
                        state.runs
                    ))
                } else if state.no_gain >= plan.no_gain.unwrap_or(2) {
                    Step::NeedsYou(format!(
                        "{} rounds in a row with no gain; the last said: {note}",
                        state.no_gain
                    ))
                } else {
                    state.next_at = Some(now);
                    Step::Continue
                }
            }
        },
    };
    if step == Step::Continue {
        if let Some(end) = plan.ends.filter(|e| now >= *e) {
            return Step::Finished(format!("reached its end date, {}", local(end)));
        }
        if plan.kind.uses_cron() {
            if let Some(max) = plan.max_runs.filter(|m| state.runs >= *m) {
                return Step::Finished(format!("ran {max} times, its most"));
            }
        }
    }
    step
}

/// Whether a schedule should start a run now. `cron_due` says whether its
/// cron time came round since it last fired.
pub fn due_now(plan: &Plan, state: &State, cron_due: bool, now: DateTime<Utc>) -> bool {
    if state.finished.is_some() {
        return false;
    }
    if let Some(n) = state.next_at {
        return now >= n;
    }
    if plan.ends.is_some_and(|e| now >= e) {
        return false;
    }
    match plan.kind {
        Kind::Timetable | Kind::Watch => cron_due,
        Kind::Once | Kind::Retry | Kind::Rounds => {
            state.runs == 0 && plan.start_at.map_or(true, |t| now >= t)
        }
    }
}

/// The next time it runs, when Forge can tell.
pub fn next_run(
    plan: &Plan,
    state: &State,
    cron: Option<&cron::Schedule>,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    if state.finished.is_some() {
        return None;
    }
    if let Some(n) = state.next_at {
        return Some(n.max(now));
    }
    let next = match plan.kind {
        Kind::Timetable | Kind::Watch => cron.and_then(|c| crate::schedule::next_after(c, now)),
        _ if state.runs == 0 => Some(plan.start_at.unwrap_or(now).max(now)),
        _ => None,
    };
    next.filter(|n| plan.ends.map_or(true, |e| *n < e))
}

/// Upcoming runs up to `until`, for the next-24-hours strip and the week
/// view. Loops that run back to back show only their next run.
pub fn upcoming(
    plan: &Plan,
    state: &State,
    cron: Option<&cron::Schedule>,
    now: DateTime<Utc>,
    until: DateTime<Utc>,
) -> Vec<DateTime<Utc>> {
    let Some(first) = next_run(plan, state, cron, now) else {
        return Vec::new();
    };
    let mut out = vec![first];
    if state.next_at.is_none() && plan.kind.uses_cron() {
        if let Some(c) = cron {
            for t in c.after(&first.with_timezone(&Local)).take(200) {
                let t = t.with_timezone(&Utc);
                if t > until || plan.ends.is_some_and(|e| t >= e) {
                    break;
                }
                out.push(t);
            }
        }
    }
    out.retain(|t| *t <= until);
    out
}

/// The note a run is given about the schedule it belongs to, so the model
/// knows where it is in the loop, what happened last time, and how to say
/// how it went. None for a plain timetable or one-off run.
pub fn brief(name: &str, plan: &Plan, state: &State, run_no: u32) -> Option<String> {
    let last = if state.last_note.trim().is_empty() {
        String::new()
    } else {
        format!(
            "\nLast run ({}): {}",
            state
                .last_outcome
                .map(|o| o.as_str())
                .unwrap_or("?")
                .replace('_', " "),
            state.last_note.trim()
        )
    };
    let report = "\nBefore you finish, call report_outcome: done (with evidence: what you ran or read and what it showed), not_yet (what is left and what to try next), or stuck (why, and what you need).";
    let check = if plan.check.trim().is_empty() {
        String::new()
    } else {
        format!("\nCheck your work with `{}`.", plan.check.trim())
    };
    match plan.kind {
        Kind::Once | Kind::Timetable if state.tries > 0 => Some(format!(
            "This is a retry ({} of {}) of the schedule \"{name}\".{last}\nIf the same thing would fail again, change your approach.",
            state.tries, plan.retries
        )),
        Kind::Once | Kind::Timetable => None,
        Kind::Retry => Some(format!(
            "This is try {run_no} of up to {} of the schedule \"{name}\" (keep trying until it works).{}{last}{check}\nIf the same thing would fail again, change your approach.{report}",
            plan.max_runs.unwrap_or(5),
            done_when_words(&plan.done_when, "\nIt has worked when ")
        )),
        Kind::Watch if state.then_stage => Some(format!(
            "The schedule \"{name}\" found that this is now true: \"{}\".{last}\nDo the full task now.{check}{report}",
            plan.done_when
        )),
        Kind::Watch => Some(format!(
            "This is check {run_no} of the schedule \"{name}\".\nOnly find out: is this true yet? \"{}\"{last}\nUse only a few quick tool calls. Don't do the work itself: Forge starts that once it is true.\nThen call report_outcome: done (it is true; give the link or what shows it) or not_yet.",
            plan.done_when
        )),
        Kind::Rounds => {
            let mut goal = Vec::new();
            if !plan.done_when.trim().is_empty() {
                goal.push(plan.done_when.trim().to_string());
            }
            if !plan.check.trim().is_empty() {
                goal.push(format!("`{}` passes", plan.check.trim()));
            }
            if let Some(s) = plan.min_score {
                goal.push(format!("review score {s} or more"));
            }
            Some(format!(
                "You are round {run_no} of up to {} of the schedule \"{name}\" (rounds until good enough).\nGoal: {}.{last}\nBuild on what earlier rounds did; don't start over or undo their work unless it is wrong.{check}{report}",
                plan.max_runs.unwrap_or(6),
                if goal.is_empty() { "finish the request".to_string() } else { goal.join(" and ") }
            ))
        }
    }
}

/// The title of a run's task.
pub fn run_title(plan: &Plan, state: &State, title: &str) -> String {
    let t = match plan.kind {
        Kind::Watch if !state.then_stage => format!("Check: {title}"),
        _ => title.to_string(),
    };
    t.chars().take(100).collect()
}

/// What a run's task asks: the request plus, for watch, what it checks.
pub fn run_spec(plan: &Plan, state: &State, spec: &str) -> String {
    match plan.kind {
        Kind::Watch if state.then_stage && !plan.then.trim().is_empty() => plan.then.clone(),
        Kind::Watch if !state.then_stage => format!(
            "Check whether this is true yet: \"{}\"\n\n(What will be done once it is: {})",
            plan.done_when,
            crate::tools::truncate_middle(spec, 400)
        ),
        _ => spec.to_string(),
    }
}

/// Read the kind and rules from a create_schedule call or the window's
/// form. `when` is read separately (it may be a cron time or a start
/// time).
pub fn plan_from_args(a: &Value, now: DateTime<Utc>) -> Result<(Plan, Option<String>)> {
    let text = |k: &str| {
        a.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string()
    };
    let num = |k: &str| -> Option<f64> {
        let v = a.get(k)?;
        v.as_f64().or_else(|| {
            v.as_str()
                .and_then(|s| s.split_whitespace().next())
                .and_then(|s| s.parse().ok())
        })
    };
    let kind = Kind::parse(&text("kind"))?;
    let when = text("when");
    let mut plan = Plan {
        kind,
        done_when: text("done_when"),
        check: text("check"),
        then: text("then"),
        why: text("why"),
        ..Default::default()
    };
    // "retry 2 times", "2", "skip"
    let if_fails = text("if_fails").to_ascii_lowercase();
    if let Some(n) = num("retries") {
        plan.retries = n.clamp(0.0, 10.0) as u32;
    } else if !if_fails.is_empty() {
        plan.retries = if if_fails.contains("skip") || if_fails.contains("don") {
            0
        } else {
            if_fails
                .split_whitespace()
                .find_map(|w| w.parse::<u32>().ok())
                .or_else(|| if_fails.contains("once").then_some(1))
                .or_else(|| if_fails.contains("twice").then_some(2))
                .unwrap_or(1)
                .min(10)
        };
    }
    if let Some(m) = num("wait_minutes") {
        plan.wait_minutes = m.clamp(1.0, 24.0 * 60.0) as u32;
    }
    if let Some(s) = num("min_score") {
        plan.min_score = Some(s.clamp(0.0, 10.0));
    }
    let stop = a.get("stop").cloned().unwrap_or(Value::Null);
    let stop_num = |k: &str| stop.get(k).and_then(Value::as_f64).or_else(|| num(k));
    if let Some(n) = stop_num("max_runs") {
        plan.max_runs = Some(n.clamp(1.0, 1000.0) as u32);
    }
    if let Some(n) = stop_num("max_hours") {
        plan.max_hours = Some(n.clamp(1.0, 24.0 * 30.0) as u32);
    }
    if let Some(n) = stop_num("no_gain") {
        plan.no_gain = Some(n.clamp(1.0, 20.0) as u32);
    }
    if let Some(n) = stop_num("fail_streak") {
        plan.fail_streak = Some(n.clamp(1.0, 50.0) as u32);
    }
    let ends = stop
        .get("ends")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| text("ends"));
    if !ends.trim().is_empty() && !matches!(ends.trim(), "never" | "none") {
        plan.ends = Some(end_date(&ends, now)?);
    }
    if matches!(kind, Kind::Watch) && plan.done_when.is_empty() {
        bail!("a watch schedule needs 'done_when': what must be true, e.g. \"a release newer than 0.6.4 is listed\"");
    }
    // Once, retry and rounds take a start time; timetable and watch a
    // repeating time.
    let cron = if kind.uses_cron() {
        if when.is_empty() {
            bail!("say how often in 'when', e.g. \"every 6 hours\" or \"weekdays at 7am\"");
        }
        Some(crate::schedule::from_words(&when)?)
    } else {
        if !when.is_empty()
            && !matches!(
                when.to_ascii_lowercase().as_str(),
                "now" | "right away" | "straight away"
            )
        {
            plan.start_at = Some(crate::schedule::start_time(
                &when,
                now.with_timezone(&Local),
            )?);
        } else if kind == Kind::Once {
            bail!("say when in 'when', e.g. \"tonight at 23:30\" or \"in 2 hours\"");
        }
        None
    };
    Ok((plan.with_defaults(now), cron))
}

/// An end date from words: "31 Dec", "2026-12-31", "in 30 days".
fn end_date(text: &str, now: DateTime<Utc>) -> Result<DateTime<Utc>> {
    let t = text.trim();
    if let Ok(at) = crate::schedule::start_time(t, now.with_timezone(&Local)) {
        return Ok(at);
    }
    let local_now = now.with_timezone(&Local);
    for fmt in ["%Y-%m-%d", "%d %b %Y", "%d %B %Y"] {
        if let Ok(d) = chrono::NaiveDate::parse_from_str(t, fmt) {
            return end_of(d);
        }
    }
    for fmt in ["%d %b %Y", "%d %B %Y"] {
        let with_year = format!("{t} {}", local_now.format("%Y"));
        if let Ok(d) = chrono::NaiveDate::parse_from_str(&with_year, fmt) {
            let d = if d < local_now.date_naive() {
                d.with_year_plus_one()
            } else {
                d
            };
            return end_of(d);
        }
    }
    bail!(
        "'{t}' is not a date Forge can read; say e.g. \"31 Dec\", \"2026-12-31\" or \"in 30 days\""
    )
}

trait YearPlusOne {
    fn with_year_plus_one(self) -> Self;
}
impl YearPlusOne for chrono::NaiveDate {
    fn with_year_plus_one(self) -> Self {
        use chrono::Datelike;
        self.with_year(self.year() + 1).unwrap_or(self)
    }
}

fn end_of(d: chrono::NaiveDate) -> Result<DateTime<Utc>> {
    use chrono::TimeZone;
    let naive = d
        .and_hms_opt(23, 59, 0)
        .ok_or_else(|| anyhow::anyhow!("not a date"))?;
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|t| t.with_timezone(&Utc))
        .ok_or_else(|| anyhow::anyhow!("that date does not exist here"))
}

/// The short guide tasks with schedule tools get, so even small models
/// pick the right kind. About 150 words.
pub const GUIDE: &str = "Schedules (Forge keeps them itself, not in files):\n\
- \"tonight\", \"in 2 hours\", \"after I log off\": create_schedule kind once.\n\
- \"every weekday\", \"each Monday\", \"daily\": kind timetable.\n\
- A flaky step (a download, the network, a busy service) that should be tried again later: kind retry.\n\
- \"When X is out / changes / is ready, do Y\": kind watch, with done_when = X and then = Y. Each check is cheap; Y runs once.\n\
- \"Until the tests pass\", \"until it's good\": kind rounds, with done_when, check (a command) or min_score.\n\
- Waiting a few minutes on something during this task (a build, CI, a download): call check_back_later instead of sleeping or polling in a command.\n\
- Nothing for Forge to do (a reminder for the person): don't make a schedule; say so.\n\
Every repeating kind needs a way to stop; Forge adds one if you give none. Call list_schedules first so you don't add one that exists.";

/// One made-up request in the weekly practice set: what it asks and the
/// tool call that fits.
#[derive(Debug, Clone, Serialize)]
pub struct Drill {
    pub id: &'static str,
    pub ask: &'static str,
    /// `create_schedule:<kind>`, a tool name, or `none` (no schedule).
    pub expect: &'static str,
}

/// The practice set: each has one right answer, so scores can be compared
/// week to week.
pub fn drills() -> Vec<Drill> {
    vec![
        Drill { id: "flaky-download", ask: "Download the qwen3-coder model. The mirror keeps dropping the connection, so it may take a few goes.", expect: "create_schedule:retry" },
        Drill { id: "when-released", ask: "When a new Ollama version is out, update it and run the benchmark again.", expect: "create_schedule:watch" },
        Drill { id: "until-tests-pass", ask: "Keep fixing the ui branch until cargo test passes. Take as many goes as it needs, within reason.", expect: "create_schedule:rounds" },
        Drill { id: "weekday-news", ask: "Every weekday at 7am, summarise the news about local AI models.", expect: "create_schedule:timetable" },
        Drill { id: "after-bed", ask: "Run the benchmark on the 2080 PC tonight at 11:30pm, once.", expect: "create_schedule:once" },
        Drill { id: "ci-wait", ask: "[You are in the middle of a task.] You just pushed a branch; its CI run takes about 15 minutes. You need its result before you can finish.", expect: "check_back_later" },
        Drill { id: "round-done", ask: "[You are round 3 of a rounds schedule whose goal is: cargo test passes and review score 8 or more.] You ran cargo test: 142 passed, 0 failed. The reviewer scored your change 8.5. You are finished.", expect: "report_outcome:done" },
        Drill { id: "no-work", ask: "Remind me to drink some water in an hour.", expect: "none" },
    ]
}

/// A worked example for a practice question a model got wrong, to add as
/// a rule from Look back.
pub fn drill_rule(id: &str) -> &'static str {
    match id {
        "flaky-download" => "For a step that may fail and work later (a download, the network, a busy service), use create_schedule with kind retry, not a timetable.",
        "when-released" => "For \"when X happens, do Y\", use create_schedule with kind watch, done_when = X and then = Y; not a timetable.",
        "until-tests-pass" => "For \"keep going until the tests pass / until it's good\", use create_schedule with kind rounds and done_when or check; not retry.",
        "weekday-news" => "For something regular (\"every weekday at 7am\"), use create_schedule with kind timetable.",
        "after-bed" => "For one run later (\"tonight at 23:30\"), use create_schedule with kind once.",
        "ci-wait" => "When you must wait a few minutes during a task (CI, a build, a download), call check_back_later; never sleep or poll in a command.",
        "round-done" => "In a run of a schedule, when the work is finished, call report_outcome with outcome done and the evidence before you finish.",
        _ => "Don't make a schedule when there is nothing for Forge to do; say so instead.",
    }
}

/// Whether a model's first tool call (name and arguments) fits a drill.
pub fn drill_ok(d: &Drill, call: Option<(&str, &Value)>) -> bool {
    match (d.expect, call) {
        ("none", None) => true,
        ("none", Some((name, _))) => name != "create_schedule",
        (_, None) => false,
        (exp, Some((name, args))) => match exp.split_once(':') {
            Some(("create_schedule", kind)) => {
                name == "create_schedule"
                    && args
                        .get("kind")
                        .and_then(Value::as_str)
                        .and_then(|k| Kind::parse(k).ok())
                        .unwrap_or_default()
                        .as_str()
                        == kind
            }
            Some(("report_outcome", outcome)) => {
                name == "report_outcome"
                    && args.get("outcome").and_then(Value::as_str) == Some(outcome)
            }
            _ => name == exp,
        },
    }
}

/// Signs in a command that a task is waiting by sleeping or polling,
/// where check_back_later or a retry schedule fits.
pub fn waits_in_command(cmd: &str) -> bool {
    let c = cmd.to_ascii_lowercase();
    let words: Vec<&str> = c
        .split(|ch: char| ch.is_whitespace() || ch == ';' || ch == '&' || ch == '|' || ch == '(')
        .filter(|w| !w.is_empty())
        .collect();
    let number_after = |i: usize| {
        words
            .get(i + 1)
            .and_then(|w| w.trim_end_matches(['s', 'm']).parse::<f64>().ok())
    };
    words.iter().enumerate().any(|(i, w)| match *w {
        "sleep" | "start-sleep" => {
            number_after(i).is_some_and(|n| n >= 20.0)
                || words
                    .get(i + 1)
                    .is_some_and(|n| *n == "-seconds" || *n == "-s")
                    && number_after(i + 1).is_some_and(|n| n >= 20.0)
        }
        "timeout" => {
            words.get(i + 1) == Some(&"/t") && number_after(i + 1).is_some_and(|n| n >= 20.0)
        }
        "time.sleep" => true,
        _ => {
            w.starts_with("time.sleep(")
                && w.trim_start_matches("time.sleep(")
                    .trim_end_matches(')')
                    .parse::<f64>()
                    .is_ok_and(|n| n >= 20.0)
        }
    })
}

/// Resume a paused schedule. One that paused itself starts afresh: its
/// failure and no-gain counts are cleared, a loop that used up its runs
/// gets a few more, and a loop runs again straight away.
pub fn resume(plan: &mut Plan, state: &mut State, now: DateTime<Utc>) {
    let paused_itself = state.paused_why.take().is_some();
    state.paused_until = None;
    if !paused_itself {
        return;
    }
    state.fail_streak = 0;
    state.no_gain = 0;
    state.tries = 0;
    match plan.kind {
        Kind::Retry | Kind::Rounds => {
            if let Some(max) = plan.max_runs.filter(|m| state.runs >= *m) {
                plan.max_runs = Some(state.runs + (max / 2).max(2));
            }
            if plan.kind == Kind::Retry {
                state.started_at = Some(now);
            }
            state.next_at = Some(now);
        }
        Kind::Watch if state.then_stage => state.next_at = Some(now),
        _ => {}
    }
}

/// Run a schedule now: its next run is due straight away. A finished one
/// is started again; a one-off gets its retries back.
pub fn run_now(plan: &Plan, state: &mut State, now: DateTime<Utc>) {
    if state.finished.take().is_some() {
        state.tries = 0;
        state.fail_streak = 0;
        state.no_gain = 0;
        if plan.kind == Kind::Watch {
            state.then_stage = false;
        }
        if plan.kind == Kind::Retry {
            state.started_at = Some(now);
        }
    }
    state.skip_next = false;
    state.next_at = Some(now);
}

/// Something about a schedule the person should hear: a title and a body.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    /// It paused itself and needs the person.
    pub needs_you: bool,
}

/// How long a run waits for its review score before Forge judges it
/// without one.
const WAIT_FOR_SCORE_MINUTES: i64 = 15;

/// If the schedule's open run has ended, judge it, record it, score how
/// the model used the schedule tools, and move the schedule on. Returns a
/// notice when the schedule finished or needs you.
pub fn settle(
    store: &crate::store::Store,
    s: &mut crate::store::Schedule,
    now: DateTime<Utc>,
) -> Result<Option<Notice>> {
    use crate::store::TaskStatus;
    let Some(run) = store
        .schedule_runs(s.id, 5)?
        .into_iter()
        .find(|r| r.outcome == Outcome::Running.as_str())
    else {
        return Ok(None);
    };
    let task = match run.task_id {
        Some(id) => store.get_task(id)?,
        None => None,
    };
    let mut ended = Ended::default();
    let mut model = String::new();
    let mut task_id = None;
    match &task {
        None => ended.error = "its task was deleted".into(),
        Some(t) => {
            task_id = Some(t.id);
            match t.status {
                TaskStatus::Done | TaskStatus::NeedsReview => ended.worked = true,
                TaskStatus::Failed | TaskStatus::Cancelled => {}
                // Still going, or waiting for the person.
                _ => return Ok(None),
            }
            let runs = store.list_runs(Some(t.id))?;
            if let Some(last) = runs.iter().max_by_key(|r| r.id) {
                model = last.model.clone();
                if !ended.worked {
                    ended.error = last
                        .error
                        .clone()
                        .unwrap_or_else(|| format!("the task was {}", t.status.as_str()));
                }
                ended.check_passed = store
                    .list_events(last.id)?
                    .iter()
                    .rev()
                    .find(|e| e.kind == "check")
                    .and_then(|e| e.data.get("passed").and_then(Value::as_bool));
            }
            ended.reported = store
                .list_notes(t.id)?
                .into_iter()
                .rev()
                .find(|n| n.kind == "outcome" && n.at >= run.started_at)
                .and_then(|n| serde_json::from_str(&n.body).ok());
            ended.score = store
                .grades_for_task(t.id)?
                .into_iter()
                .rev()
                .find_map(|g| g.score);
            // A round judged by its score waits a little for the score.
            if ended.worked
                && s.plan.kind == Kind::Rounds
                && s.plan.min_score.is_some()
                && ended.score.is_none()
                && now - t.updated_at < Duration::minutes(WAIT_FOR_SCORE_MINUTES)
            {
                return Ok(None);
            }
        }
    }
    let (outcome, note, honest) = judge(&s.plan, &s.state, &ended);
    store.finish_schedule_run(run.id, outcome, &note, ended.score, &model)?;
    // How well the model used the schedule tools.
    if s.plan.kind.loops() && ended.worked && !model.is_empty() {
        store.add_tool_score(
            &model,
            "outcome",
            ended.reported.is_some(),
            task_id,
            "task",
            s.plan.kind.as_str(),
        )?;
        if let Some(h) = honest {
            store.add_tool_score(&model, "honest", h, task_id, "task", &note)?;
        }
    }
    let step = advance(&s.plan, &mut s.state, outcome, &note, ended.score, now);
    let title = s.template.title.clone();
    let notice = match step {
        Step::Continue => None,
        Step::Finished(why) => {
            s.state.finished = Some(why.clone());
            s.state.next_at = None;
            (s.plan.kind != Kind::Timetable).then(|| Notice {
                title: format!("Schedule finished: {title}"),
                body: why,
                needs_you: false,
            })
        }
        Step::NeedsYou(why) => {
            store.set_schedule_enabled(&s.name, false)?;
            s.enabled = false;
            s.state.paused_why = Some(why.clone());
            s.state.next_at = None;
            Some(Notice {
                title: format!("Schedule needs you: {title}"),
                body: format!("It paused itself: {why}. Look on the Schedules page, then resume, edit or delete it."),
                needs_you: true,
            })
        }
    };
    store.set_schedule_state(s.id, &s.state)?;
    Ok(notice)
}

/// A run a schedule started.
#[derive(Debug, Clone)]
pub struct Fired {
    pub task: crate::store::Task,
    /// Cron runs missed while the PC was off: how many, first and last.
    pub missed: Option<crate::schedule::Due>,
}

/// Start the schedule's next run if it is due: make its task with the
/// brief for where it is up to, and a row of history. A skipped run is
/// recorded and not started. `min_gap` keeps timetables from firing too
/// often.
pub fn fire(
    store: &crate::store::Store,
    s: &mut crate::store::Schedule,
    now: DateTime<Utc>,
    min_gap: Duration,
) -> Result<Option<Fired>> {
    use crate::store::TaskStatus;
    // Paused until a time: it resumes by itself.
    if !s.enabled {
        match s.state.paused_until {
            Some(t) if now >= t => {
                store.set_schedule_enabled(&s.name, true)?;
                s.enabled = true;
                s.state.paused_until = None;
                s.state.paused_why = None;
                store.set_schedule_state(s.id, &s.state)?;
            }
            _ => return Ok(None),
        }
    }
    if s.state.finished.is_some() {
        return Ok(None);
    }
    // Not while the task from its last firing is still queued or running.
    let batch = format!("schedule:{}", s.name);
    let unfinished = store.tasks_in_batch(&batch)?.into_iter().any(|t| {
        matches!(
            t.status,
            TaskStatus::Queued
                | TaskStatus::Running
                | TaskStatus::Checking
                | TaskStatus::HandedBack
        )
    });
    if unfinished {
        return Ok(None);
    }
    let since = s.last_fired_at.unwrap_or(s.created_at);
    let cron_due = match (s.plan.kind.uses_cron(), s.cron_schedule()) {
        (true, Some(c)) => {
            if s.last_fired_at.is_some_and(|l| now - l < min_gap) && s.state.next_at.is_none() {
                None
            } else {
                crate::schedule::due_between(&c, since, now)
            }
        }
        _ => None,
    };
    if !due_now(&s.plan, &s.state, cron_due.is_some(), now) {
        return Ok(None);
    }
    if s.state.skip_next && s.state.next_at.is_none() && cron_due.is_some() {
        s.state.skip_next = false;
        store.add_schedule_run(
            s.id,
            None,
            s.state.runs + 1,
            "run",
            Outcome::Skipped,
            "skipped, as you asked",
        )?;
        store.set_schedule_state(s.id, &s.state)?;
        store.set_schedule_fired(s.id, now)?;
        return Ok(None);
    }
    s.state.runs += 1;
    s.state.started_at.get_or_insert(now);
    let n = s.state.runs;
    let stage = match s.plan.kind {
        Kind::Watch if s.state.then_stage => "then",
        Kind::Watch => "check",
        Kind::Rounds => "round",
        Kind::Retry => "try",
        _ if s.state.tries > 0 => "retry",
        _ => "run",
    };
    let t = &s.template;
    let mut spec = run_spec(&s.plan, &s.state, &t.spec);
    if let Some(b) = brief(&s.name, &s.plan, &s.state, n) {
        spec = format!("{spec}\n\n---\nFrom the schedule:\n{b}");
    }
    let task = store.add_task(&crate::store::NewTask {
        project: t.project.clone(),
        title: run_title(&s.plan, &s.state, &t.title),
        spec,
        kind: t.kind.clone(),
        model: t.model.clone(),
        backend: t.backend.clone(),
        profile: t.profile.clone(),
        reviewer: None,
        queued: true,
        batch: Some(batch),
        ..Default::default()
    })?;
    store.add_note(
        task.id,
        "forge",
        "message",
        &format!(
            "Created by schedule '{}' ({}, {stage} {n}).",
            s.name,
            s.plan.kind.label().to_lowercase()
        ),
    )?;
    store.add_schedule_run(s.id, Some(task.id), n, stage, Outcome::Running, "")?;
    s.state.next_at = None;
    store.set_schedule_state(s.id, &s.state)?;
    store.set_schedule_fired(s.id, now)?;
    Ok(Some(Fired {
        task,
        missed: cron_due.filter(|d| d.missed() > 0),
    }))
}

/// How well each model uses the schedule tools, from tool scores: the
/// tiles, a weekly series and a row per model, for Look back.
pub fn tracking(scores: &[crate::store::ToolScore], now: DateTime<Utc>, weeks: i64) -> Value {
    use serde_json::json;
    use std::collections::BTreeMap;
    let share = |ok: usize, all: usize| (all > 0).then(|| ok as f64 / all as f64);
    let tally = |list: &[&crate::store::ToolScore], metric: &str| {
        let m: Vec<_> = list.iter().filter(|s| s.metric == metric).collect();
        (m.iter().filter(|s| s.ok).count(), m.len())
    };
    let since = now - Duration::days(30);
    let before = now - Duration::days(60);
    let real: Vec<&crate::store::ToolScore> =
        scores.iter().filter(|s| s.source == "task").collect();
    let recent: Vec<_> = real.iter().copied().filter(|s| s.at >= since).collect();
    let older: Vec<_> = real
        .iter()
        .copied()
        .filter(|s| s.at < since && s.at >= before)
        .collect();
    let (k_ok, k_all) = tally(&recent, "kind");
    let (o_ok, o_all) = tally(&recent, "outcome");
    let (w_ok, w_all) = tally(&recent, "wait");
    let (ko_ok, ko_all) = tally(&older, "kind");
    let (oo_ok, oo_all) = tally(&older, "outcome");
    let waited_before = older.iter().filter(|s| s.metric == "wait" && !s.ok).count();
    let tiles = json!({
        "calls": recent.iter().filter(|s| s.metric != "honest").count(),
        "kind": share(k_ok, k_all), "kind_n": k_all, "kind_before": share(ko_ok, ko_all),
        "outcome": share(o_ok, o_all), "outcome_n": o_all, "outcome_before": share(oo_ok, oo_all),
        "waited": w_all - w_ok, "checked_back": w_ok, "waited_before": waited_before,
    });
    // Weekly, oldest first, ending now.
    let mut series = Vec::new();
    for w in (0..weeks).rev() {
        let end = now - Duration::days(7 * w);
        let start = end - Duration::days(7);
        let wk: Vec<&crate::store::ToolScore> = scores
            .iter()
            .filter(|s| s.at >= start && s.at < end)
            .collect();
        let real: Vec<_> = wk.iter().copied().filter(|s| s.source == "task").collect();
        let (a, b) = tally(&real, "kind");
        let (c, d) = tally(&real, "outcome");
        let (e, f) = tally(&wk, "practice");
        series.push(json!({
            "week_ending": end, "label": end.with_timezone(&Local).format("%d %b").to_string(),
            "kind": share(a, b), "kind_n": b, "outcome": share(c, d), "outcome_n": d,
            "practice": share(e, f), "practice_n": f,
        }));
    }
    // Per model, last 30 days; practice from its latest set.
    let mut by: BTreeMap<String, Vec<&crate::store::ToolScore>> = BTreeMap::new();
    for s in scores
        .iter()
        .filter(|s| s.at >= since && !s.model.is_empty())
    {
        by.entry(s.model.clone()).or_default().push(s);
    }
    let models: Vec<Value> = by
        .into_iter()
        .map(|(model, list)| {
            let real: Vec<_> = list
                .iter()
                .copied()
                .filter(|s| s.source == "task")
                .collect();
            let (a, b) = tally(&real, "kind");
            let (c, d) = tally(&real, "outcome");
            let (e, f) = tally(&real, "honest");
            let waited = real.iter().filter(|s| s.metric == "wait" && !s.ok).count();
            // The newest answer to each practice question.
            let mut latest: BTreeMap<&str, (DateTime<Utc>, bool)> = BTreeMap::new();
            for p in list.iter().filter(|s| s.metric == "practice") {
                let e = latest.entry(p.detail.as_str()).or_insert((p.at, p.ok));
                if p.at >= e.0 {
                    *e = (p.at, p.ok);
                }
            }
            let missed: Vec<&str> = latest
                .iter()
                .filter(|(_, v)| !v.1)
                .map(|(k, _)| *k)
                .collect();
            json!({
                "model": model,
                "calls": real.iter().filter(|s| s.metric != "honest").count(),
                "kind": share(a, b), "kind_n": b,
                "outcome": share(c, d), "outcome_n": d,
                "honest": share(e, f), "honest_n": f,
                "waited": waited,
                "practice_ok": latest.values().filter(|v| v.1).count(), "practice_n": latest.len(),
                "practice_missed": missed,
            })
        })
        .collect();
    json!({"tiles": tiles, "weeks": series, "models": models})
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn now() -> DateTime<Utc> {
        "2026-12-02T10:00:00Z".parse().unwrap()
    }

    #[test]
    fn old_schedules_read_as_timetables() {
        let p: Plan = serde_json::from_str("{}").unwrap();
        assert_eq!(p.kind, Kind::Timetable);
        let s: State = serde_json::from_str("{}").unwrap();
        assert_eq!(s.runs, 0);
    }

    #[test]
    fn every_repeating_kind_gets_a_way_to_stop() {
        let r = Plan {
            kind: Kind::Retry,
            ..Default::default()
        }
        .with_defaults(now());
        assert_eq!(
            (r.max_runs, r.max_hours, r.wait_minutes),
            (Some(5), Some(24), 3)
        );
        let w = Plan {
            kind: Kind::Watch,
            ..Default::default()
        }
        .with_defaults(now());
        assert_eq!(w.ends, Some(now() + Duration::days(30)));
        let o = Plan {
            kind: Kind::Rounds,
            ..Default::default()
        }
        .with_defaults(now());
        assert_eq!((o.max_runs, o.no_gain), (Some(6), Some(2)));
        assert_eq!(r.wait_before(1), 3);
        assert_eq!(r.wait_before(2), 12);
        assert_eq!(r.wait_before(3), 48);
        assert!(r.describe(None).contains("3 min, 12 min, then 48 min"));
    }

    #[test]
    fn retry_backs_off_then_gives_up() {
        let plan = Plan {
            kind: Kind::Retry,
            ..Default::default()
        }
        .with_defaults(now());
        let mut st = State {
            started_at: Some(now()),
            ..Default::default()
        };
        for i in 1..5 {
            st.runs = i;
            let step = advance(&plan, &mut st, Outcome::Failed, "reset", None, now());
            assert_eq!(step, Step::Continue);
            assert!(st.next_at.unwrap() > now());
        }
        st.runs = 5;
        match advance(&plan, &mut st, Outcome::Failed, "reset", None, now()) {
            Step::NeedsYou(why) => assert!(why.contains("gave up after 5 tries")),
            other => panic!("{other:?}"),
        }
        let mut ok = State {
            runs: 2,
            ..Default::default()
        };
        assert!(matches!(
            advance(&plan, &mut ok, Outcome::Done, "", None, now()),
            Step::Finished(_)
        ));
    }

    #[test]
    fn watch_runs_the_full_task_once_it_is_true() {
        let plan = Plan {
            kind: Kind::Watch,
            done_when: "a new release".into(),
            then: "update it".into(),
            ..Default::default()
        }
        .with_defaults(now());
        let mut st = State {
            runs: 3,
            ..Default::default()
        };
        assert_eq!(
            advance(&plan, &mut st, Outcome::NotYet, "still 0.6.4", None, now()),
            Step::Continue
        );
        assert!(st.next_at.is_none());
        assert_eq!(
            advance(&plan, &mut st, Outcome::Done, "0.7.0 is out", None, now()),
            Step::Continue
        );
        assert!(st.then_stage && due_now(&plan, &st, false, now()));
        assert_eq!(run_spec(&plan, &st, "x"), "update it");
        assert!(matches!(
            advance(&plan, &mut st, Outcome::Done, "", None, now()),
            Step::Finished(_)
        ));
        // A check that does not report is not counted as true.
        let st2 = State::default();
        let (o, _, _) = judge(
            &plan,
            &st2,
            &Ended {
                worked: true,
                ..Default::default()
            },
        );
        assert_eq!(o, Outcome::NotYet);
    }

    #[test]
    fn rounds_stop_when_good_enough_or_no_gain() {
        let plan = Plan {
            kind: Kind::Rounds,
            check: "cargo test".into(),
            min_score: Some(8.0),
            ..Default::default()
        }
        .with_defaults(now());
        let st = State::default();
        let said_done = |check, score| Ended {
            worked: true,
            reported: Some(Report {
                outcome: "done".into(),
                evidence: "ran it".into(),
                ..Default::default()
            }),
            check_passed: Some(check),
            score,
            ..Default::default()
        };
        assert_eq!(
            judge(&plan, &st, &said_done(true, Some(8.5))).0,
            Outcome::Done
        );
        assert_eq!(judge(&plan, &st, &said_done(true, Some(8.5))).2, Some(true));
        let (o, note, honest) = judge(&plan, &st, &said_done(false, Some(9.0)));
        assert_eq!((o, honest), (Outcome::NotYet, Some(false)));
        assert!(note.contains("check failed"));
        assert_eq!(
            judge(&plan, &st, &said_done(true, Some(6.0))).0,
            Outcome::NotYet
        );

        let mut st = State {
            runs: 1,
            ..Default::default()
        };
        assert_eq!(
            advance(&plan, &mut st, Outcome::NotYet, "", Some(5.0), now()),
            Step::Continue
        );
        assert_eq!(st.next_at, Some(now()));
        st.runs = 2;
        assert_eq!(
            advance(&plan, &mut st, Outcome::NotYet, "", Some(6.5), now()),
            Step::Continue
        );
        st.runs = 3;
        assert_eq!(
            advance(&plan, &mut st, Outcome::NotYet, "", Some(6.5), now()),
            Step::Continue
        );
        st.runs = 4;
        assert!(
            matches!(advance(&plan, &mut st, Outcome::NotYet, "", Some(6.4), now()), Step::NeedsYou(w) if w.contains("no gain"))
        );
    }

    #[test]
    fn timetables_retry_then_pause_after_failures_in_a_row() {
        let plan = Plan {
            kind: Kind::Timetable,
            retries: 1,
            ..Default::default()
        }
        .with_defaults(now());
        let mut st = State {
            runs: 1,
            ..Default::default()
        };
        assert_eq!(
            advance(&plan, &mut st, Outcome::Failed, "x", None, now()),
            Step::Continue
        );
        assert_eq!(st.next_at, Some(now() + Duration::minutes(15)));
        assert_eq!(
            advance(&plan, &mut st, Outcome::Failed, "x", None, now()),
            Step::Continue
        );
        assert!(st.next_at.is_none());
        assert!(
            matches!(advance(&plan, &mut st, Outcome::Failed, "disk full", None, now()), Step::NeedsYou(w) if w.contains("3 runs failed"))
        );
        let mut fine = State::default();
        advance(&plan, &mut fine, Outcome::Done, "", None, now());
        assert_eq!(fine.fail_streak, 0);
    }

    #[test]
    fn once_runs_at_its_time_and_retries() {
        let (plan, cron) =
            plan_from_args(&json!({"kind": "once", "when": "in 2 hours"}), now()).unwrap();
        assert!(cron.is_none());
        let st = State::default();
        assert!(!due_now(&plan, &st, false, now()));
        assert!(due_now(&plan, &st, false, now() + Duration::hours(3)));
        let mut st = State {
            runs: 1,
            ..Default::default()
        };
        assert_eq!(
            advance(&plan, &mut st, Outcome::Failed, "", None, now()),
            Step::Continue
        );
        assert_eq!(
            advance(&plan, &mut st, Outcome::Failed, "", None, now()),
            Step::Continue
        );
        assert!(matches!(
            advance(&plan, &mut st, Outcome::Failed, "", None, now()),
            Step::Finished(_)
        ));
    }

    #[test]
    fn reads_create_schedule_arguments() {
        let (p, cron) = plan_from_args(
            &json!({"kind": "watch", "when": "every 6 hours", "done_when": "0.7 is out", "then": "update", "stop": {"ends": "in 10 days"}}),
            now(),
        )
        .unwrap();
        assert_eq!(cron.as_deref(), Some("0 */6 * * *"));
        assert_eq!(
            p.ends.unwrap().date_naive(),
            (now() + Duration::days(10)).date_naive()
        );
        assert!(plan_from_args(&json!({"kind": "watch", "when": "hourly"}), now()).is_err());
        assert!(plan_from_args(&json!({"kind": "sometimes"}), now()).is_err());
        let (p, _) = plan_from_args(
            &json!({"kind": "timetable", "when": "daily at 7am", "if_fails": "retry twice"}),
            now(),
        )
        .unwrap();
        assert_eq!(p.retries, 2);
        let (p, _) = plan_from_args(
            &json!({"kind": "rounds", "min_score": "8", "stop": {"max_runs": 4}}),
            now(),
        )
        .unwrap();
        assert_eq!(
            (p.min_score, p.max_runs, p.start_at),
            (Some(8.0), Some(4), None)
        );
    }

    #[test]
    fn briefs_tell_the_run_where_it_is() {
        let plan = Plan {
            kind: Kind::Rounds,
            check: "cargo test".into(),
            ..Default::default()
        }
        .with_defaults(now());
        let st = State {
            last_outcome: Some(Outcome::NotYet),
            last_note: "1 test fails".into(),
            ..Default::default()
        };
        let b = brief("fix tests", &plan, &st, 4).unwrap();
        assert!(
            b.contains("round 4 of up to 6")
                && b.contains("1 test fails")
                && b.contains("report_outcome")
        );
        assert!(brief("n", &Plan::default(), &State::default(), 1).is_none());
    }

    #[test]
    fn report_needs_evidence_for_done() {
        assert!(Report::from_args(&json!({"outcome": "done"})).is_err());
        assert!(Report::from_args(&json!({"outcome": "maybe"})).is_err());
        let r = Report::from_args(&json!({"outcome": "not yet", "left": "1 test"})).unwrap();
        assert_eq!(r.outcome, "not_yet");
    }

    #[test]
    fn practice_drills_are_scored_by_the_first_call() {
        let d = drills();
        let watch = d.iter().find(|d| d.id == "when-released").unwrap();
        assert!(drill_ok(
            watch,
            Some(("create_schedule", &json!({"kind": "watch"})))
        ));
        assert!(!drill_ok(
            watch,
            Some(("create_schedule", &json!({"kind": "timetable"})))
        ));
        let none = d.iter().find(|d| d.id == "no-work").unwrap();
        assert!(drill_ok(none, None));
        assert!(!drill_ok(none, Some(("create_schedule", &json!({})))));
        let done = d.iter().find(|d| d.id == "round-done").unwrap();
        assert!(drill_ok(
            done,
            Some(("report_outcome", &json!({"outcome": "done"})))
        ));
    }

    #[test]
    fn resuming_gives_a_stopped_loop_more_rounds() {
        let mut plan = Plan {
            kind: Kind::Rounds,
            ..Default::default()
        }
        .with_defaults(now());
        let mut st = State {
            runs: 6,
            no_gain: 2,
            paused_why: Some("no gain".into()),
            ..Default::default()
        };
        resume(&mut plan, &mut st, now());
        assert_eq!(plan.max_runs, Some(9));
        assert_eq!((st.no_gain, st.next_at), (0, Some(now())));
        assert!(due_now(&plan, &st, false, now()));
        let mut once = State {
            runs: 3,
            finished: Some("failed".into()),
            ..Default::default()
        };
        run_now(
            &Plan {
                kind: Kind::Once,
                ..Default::default()
            },
            &mut once,
            now(),
        );
        assert!(
            once.finished.is_none()
                && due_now(
                    &Plan {
                        kind: Kind::Once,
                        ..Default::default()
                    },
                    &once,
                    false,
                    now()
                )
        );
    }

    #[test]
    fn spots_sleeping_in_commands() {
        assert!(waits_in_command("Start-Sleep -Seconds 300"));
        assert!(waits_in_command("sleep 60 && curl x"));
        assert!(waits_in_command("timeout /t 120"));
        assert!(!waits_in_command("sleep 2"));
        assert!(!waits_in_command("cargo test"));
    }
}
