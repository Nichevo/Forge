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

mod drills;
mod from_args;
mod probe;
mod runs;
mod state;
pub use drills::*;
pub use from_args::*;
pub use probe::*;
pub use runs::*;
pub use state::*;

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
    /// Forge's own check before each timetable run or watch check: the
    /// model runs only when what it sees changed (see `probe.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<Probe>,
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
                    Some(s) if state.best_score.is_none_or(|b| s > b + 0.05) => {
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
            state.runs == 0 && plan.start_at.is_none_or(|t| now >= t)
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
    next.filter(|n| plan.ends.is_none_or(|e| *n < e))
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
    let base = brief_inner(name, plan, state, run_no);
    let change = state.probe_change.trim();
    if change.is_empty() || !needs_probe(plan, state) {
        return base;
    }
    Some(match base {
        Some(b) => format!("{b}\n\n{change}"),
        None => change.to_string(),
    })
}

fn brief_inner(name: &str, plan: &Plan, state: &State, run_no: u32) -> Option<String> {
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
        // Editing a schedule sends its end back as it was, to the minute.
        let (again, _) = plan_from_args(
            &json!({"kind": "watch", "when": "hourly", "done_when": "x", "stop": {"ends": p.ends}}),
            now(),
        )
        .unwrap();
        assert_eq!(again.ends, p.ends);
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

    #[test]
    fn a_news_schedule_with_no_profile_runs_with_the_web() {
        let store = crate::store::Store::open_in_memory().unwrap();
        let template = |spec: &str| crate::store::TaskTemplate {
            project: "inbox".into(),
            title: spec.chars().take(40).collect(),
            spec: spec.into(),
            ..Default::default()
        };
        let plan = Plan::default();
        store
            .add_schedule_with(
                "brief",
                "0 7 * * *",
                &template("Generate a Morning Brief of the news from the last 24 hours."),
                &plan,
            )
            .unwrap();
        store
            .add_schedule_with("haiku", "0 7 * * *", &template("Write a haiku."), &plan)
            .unwrap();
        let later = Utc::now() + Duration::days(2);
        let profile = |name: &str, default: Option<&str>| {
            let mut s = store.get_schedule(name).unwrap().unwrap();
            let f = fire(
                &store,
                &mut s,
                later,
                Duration::zero(),
                default,
                std::path::Path::new("/no-data"),
            )
            .unwrap()
            .expect("due");
            store
                .set_task_status(f.task.id, crate::store::TaskStatus::Done)
                .unwrap();
            f.task.profile
        };
        assert_eq!(profile("brief", None).as_deref(), Some("research"));
        assert_eq!(profile("haiku", None), None);
        // Your default profile wins over the guess.
        store.set_schedule_fired(1, Utc::now()).unwrap();
        assert_eq!(profile("brief", Some("chat")), None);
        // A profile you set on the schedule is kept.
        store.set_schedule_profile("brief", Some("chat")).unwrap();
        store.set_schedule_fired(1, Utc::now()).unwrap();
        assert_eq!(profile("brief", None).as_deref(), Some("chat"));
    }

    #[test]
    fn runs_keep_the_role_and_folder_of_the_task_that_made_the_schedule() {
        let store = crate::store::Store::open_in_memory().unwrap();
        let base = std::env::temp_dir().join(format!("forge-sched-folder-{}", std::process::id()));
        let data = base.join("data");
        let mine = base.join("HDSpaceReview");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&mine).unwrap();
        let mine_s = mine.to_string_lossy().to_string();
        // The task that made it: a coder in a folder of yours, in a
        // project with no folder (as the ask box makes them).
        let maker = store
            .add_task(&crate::store::NewTask {
                project: "disks".into(),
                title: "Make a weekly disk check".into(),
                role: Some("coder".into()),
                ..Default::default()
            })
            .unwrap();
        store.set_task_workspace(maker.id, &mine_s, None).unwrap();
        // Made before 0.95.2: only the ask was kept.
        let plan = Plan {
            made_by_task: Some(maker.id),
            ..Default::default()
        };
        store
            .add_schedule_with(
                "disk",
                "0 18 * * SUN",
                &crate::store::TaskTemplate {
                    project: "disks".into(),
                    title: "Run the disk check".into(),
                    spec: "Run `python disk_check/tool.py`.".into(),
                    ..Default::default()
                },
                &plan,
            )
            .unwrap();
        let mut s = store.get_schedule("disk").unwrap().unwrap();
        let later = Utc::now() + Duration::days(8);
        let f = fire(&store, &mut s, later, Duration::zero(), None, &data)
            .unwrap()
            .expect("due");
        assert_eq!(f.task.role.as_deref(), Some("coder"));
        assert_eq!(f.task.workspace.as_deref(), Some(mine_s.as_str()));
        // Kept on the schedule, so the Schedules page and later runs see it.
        let kept = store.get_schedule("disk").unwrap().unwrap().template;
        assert_eq!(kept.role.as_deref(), Some("coder"));
        assert_eq!(kept.folder.as_deref(), Some(mine_s.as_str()));

        // A folder Forge made for a task is not one to keep.
        let scratch = data.join("workspaces").join("disks-task-1");
        std::fs::create_dir_all(&scratch).unwrap();
        assert_eq!(own_folder(&store, "disks", &scratch, &data), None);
        assert!(own_folder(&store, "disks", &mine, &data).is_some());
        // Nor is one when the project has its own folder.
        store.set_project("disks", Some(&mine_s), None).unwrap();
        assert_eq!(own_folder(&store, "disks", &mine, &data), None);
        let _ = std::fs::remove_dir_all(&base);
    }
}
