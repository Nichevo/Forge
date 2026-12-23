//! The schedule guide for models and the practice drills that check they use it.

use super::*;

/// The short guide tasks with schedule tools get, so even small models
/// pick the right kind. About 150 words.
pub const GUIDE: &str = "Schedules (Forge keeps them itself, not in files):\n\
- \"tonight\", \"in 2 hours\", \"after I log off\": create_schedule kind once.\n\
- \"every weekday\", \"each Monday\", \"daily\": kind timetable.\n\
- A flaky step (a download, the network, a busy service) that should be tried again later: kind retry.\n\
- \"When X is out / changes / is ready, do Y\": kind watch, with done_when = X and then = Y. Each check is cheap; Y runs once.\n\
- \"Until the tests pass\", \"until it's good\": kind rounds, with done_when, check (a command) or min_score.\n\
- Waiting a few minutes on something during this task (a build, CI, a download): call check_back_later instead of sleeping or polling in a command.\n\
- Nothing for Forge to do (\"remind me to…\"): not a schedule. Call remind_me if you have it; otherwise say so.\n\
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
