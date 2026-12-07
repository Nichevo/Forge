//! Research pair: one model researches and drafts, a second reviews the
//! draft with suggestions, criticism and a "% complete", the first revises
//! and answers each point, and the rounds go on until both rate it at or
//! above your threshold. Then a finishing run writes the tidy final answer
//! with its sources and a short note on what changed through review.
//!
//! Unlike Two minds (two separate answers merged once), the pair talks back
//! and forth. Each turn is a child step (`minds = ROUND`) that may read the
//! web and its own notes but changes nothing else; the task itself
//! (`minds = ON`) waits for each in turn, and runs as the finish at the end.
//! The loop stops at the threshold, at the round cap, when two rounds go by
//! without the reviewer's % rising, or when the time budget is spent.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::store::{NewTask, Store, Task, TaskStatus};

/// `minds` on the task that has a research pair.
pub const ON: i64 = 3;
/// `minds` on one turn of the pair.
pub const ROUND: i64 = 4;

const SETTING: &str = "research_pair";
fn models_key(id: i64) -> String {
    format!("research_pair:{id}")
}

/// Kinds that plan or check an epic are applied as they come.
const NOT_FOR: &[&str] = &["plan", "replan", "verify"];

/// Settings › Research pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Both must rate the draft at least this % complete.
    pub threshold: u32,
    /// The most reviews before it finishes anyway.
    pub max_rounds: u32,
    /// The most minutes of model time across the rounds.
    pub max_minutes: u32,
    /// The model that writes the final answer; unset: the drafter.
    pub finish_model: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            threshold: 85,
            max_rounds: 4,
            max_minutes: 90,
            finish_model: None,
        }
    }
}

pub fn load(store: &Store) -> Result<Settings> {
    Ok(store
        .get_setting(SETTING)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save(store: &Store, s: &Settings) -> Result<Settings> {
    let s = Settings {
        threshold: s.threshold.clamp(50, 100),
        max_rounds: s.max_rounds.clamp(1, 10),
        max_minutes: s.max_minutes.clamp(5, 600),
        finish_model: s
            .finish_model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string),
    };
    store.set_setting(SETTING, &json!(s))?;
    Ok(s)
}

/// The two models of one pair, and whether the rounds are over.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pair {
    pub drafter: String,
    pub reviewer: String,
    /// Why these two, in words.
    pub why: String,
    /// Set when the rounds stopped: why, in words.
    pub finished: Option<String>,
}

pub fn pair_of(store: &Store, task_id: i64) -> Result<Option<Pair>> {
    Ok(store
        .get_setting(&models_key(task_id))?
        .and_then(|v| serde_json::from_value(v).ok()))
}

pub fn set_pair(store: &Store, task_id: i64, p: &Pair) -> Result<()> {
    store.set_setting(&models_key(task_id), &json!(p))
}

/// May this task have a research pair?
pub fn allowed(task: &Task) -> bool {
    !NOT_FOR.contains(&task.kind.as_str()) && task.minds != 2 && task.minds != ROUND
}

pub fn is_on(task: &Task) -> bool {
    task.minds == ON
}

/// Who a turn is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Who {
    /// The drafter: the first draft, then each revision.
    A,
    /// The reviewer.
    B,
}

/// One turn of the pair, from its child step.
#[derive(Debug, Clone, Serialize)]
pub struct Turn {
    pub who: Who,
    pub round: u32,
    pub task_id: i64,
    pub status: TaskStatus,
    pub model: Option<String>,
    /// The % complete it gave, if it gave one.
    pub percent: Option<u32>,
    pub output: String,
    pub minutes: f64,
}

fn title(who: Who, round: u32, title: &str) -> String {
    let w = if who == Who::A { "A" } else { "B" };
    format!("[pair {w}{round}] {}", title.trim())
}

/// The turn a child's title names, if it is one.
fn parse_title(t: &str) -> Option<(Who, u32)> {
    let rest = t.strip_prefix("[pair ")?;
    let (tag, _) = rest.split_once("] ")?;
    let who = match tag.chars().next()? {
        'A' => Who::A,
        'B' => Who::B,
        _ => return None,
    };
    Some((who, tag[1..].parse().ok()?))
}

/// Strip a pair marker from a title, for scores and matching.
pub fn strip_mark(t: &str) -> &str {
    if parse_title(t).is_some() {
        t.split_once("] ").map_or(t, |x| x.1)
    } else {
        t
    }
}

/// The % complete a turn gave: the last "Complete: NN%" line (or any line
/// naming complete with a %).
pub fn percent(text: &str) -> Option<u32> {
    text.lines().rev().find_map(|l| {
        let lower = l.to_ascii_lowercase();
        if !lower.contains("complete") {
            return None;
        }
        let at = lower.find('%')?;
        let digits: String = lower[..at]
            .chars()
            .rev()
            .skip_while(|c| c.is_whitespace())
            .take_while(char::is_ascii_digit)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        digits.parse::<u32>().ok().filter(|p| *p <= 100)
    })
}

/// The turns so far, in order.
pub fn turns(store: &Store, parent: &Task) -> Result<Vec<Turn>> {
    let mut out = Vec::new();
    for c in store.children_of(parent.id)? {
        if c.minds != ROUND {
            continue;
        }
        let Some((who, round)) = parse_title(&c.title) else {
            continue;
        };
        let runs = store.list_runs(Some(c.id))?;
        let output = runs
            .iter()
            .find(|r| !r.output.trim().is_empty())
            .map(|r| r.output.clone())
            .unwrap_or_default();
        let minutes = runs
            .iter()
            .filter_map(|r| r.finished_at.map(|f| (f - r.started_at).num_seconds()))
            .sum::<i64>() as f64
            / 60.0;
        out.push(Turn {
            who,
            round,
            task_id: c.id,
            status: c.status,
            model: c.model.clone(),
            percent: percent(&output),
            output,
            minutes,
        });
    }
    out.sort_by_key(|t| t.task_id);
    Ok(out)
}

/// What comes next.
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    /// A turn is still going.
    Wait,
    Turn(Who, u32),
    /// The rounds are over, for this reason; the task writes the final answer.
    Finish(String),
}

fn ended(s: TaskStatus) -> bool {
    matches!(
        s,
        TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled
    )
}

/// Decide the next turn from the turns so far.
pub fn decide(turns: &[Turn], s: &Settings) -> Next {
    let Some(last) = turns.last() else {
        return Next::Turn(Who::A, 1);
    };
    if !ended(last.status) {
        return Next::Wait;
    }
    if last.status != TaskStatus::Done {
        let what = if last.who == Who::A {
            "draft"
        } else {
            "review"
        };
        return Next::Finish(format!(
            "the {what} in round {} did not finish, so the answer is written from what there is",
            last.round
        ));
    }
    let minutes: f64 = turns.iter().map(|t| t.minutes).sum();
    let reviews: Vec<&Turn> = turns.iter().filter(|t| t.who == Who::B).collect();
    match last.who {
        // A draft or revision came back: the reviewer looks at it.
        Who::A => {
            if minutes >= f64::from(s.max_minutes) {
                return Next::Finish(budget(minutes, s));
            }
            Next::Turn(Who::B, last.round)
        }
        // A review came back.
        Who::B => {
            let ap = turns
                .iter()
                .rev()
                .find(|t| t.who == Who::A)
                .and_then(|t| t.percent)
                .unwrap_or(0);
            let bp = last.percent.unwrap_or(0);
            if bp >= s.threshold && ap >= s.threshold {
                return Next::Finish(format!(
                    "both rate it complete enough (reviewer {bp}%, drafter {ap}%, threshold {}%)",
                    s.threshold
                ));
            }
            if reviews.len() as u32 >= s.max_rounds {
                return Next::Finish(format!(
                    "it reached the cap of {} reviews (reviewer {bp}%, drafter {ap}%)",
                    s.max_rounds
                ));
            }
            if minutes >= f64::from(s.max_minutes) {
                return Next::Finish(budget(minutes, s));
            }
            // Two rounds without the reviewer's % rising.
            let ps: Vec<u32> = reviews.iter().map(|b| b.percent.unwrap_or(0)).collect();
            let n = ps.len();
            if n >= 3 && ps[n - 1].max(ps[n - 2]) <= ps[n - 3] {
                return Next::Finish(format!(
                    "two rounds went by without the reviewer's % rising ({}% → {}% → {}%)",
                    ps[n - 3],
                    ps[n - 2],
                    ps[n - 1]
                ));
            }
            Next::Turn(Who::A, last.round + 1)
        }
    }
}

fn budget(minutes: f64, s: &Settings) -> String {
    format!(
        "it used its time budget ({:.0} of {} minutes)",
        minutes, s.max_minutes
    )
}

const DRAFT: &str = "You are the drafter in a research pair. Research this task properly (read the \
sources you need, and keep their links) and write a complete draft answer. A second model will review \
it, and you will get the chance to revise. Change no files or settings outside your own notes. \
End with one line: \"Complete: NN%\" and a short reason, where NN is how complete and well-supported \
you think the draft is.";

const REVIEW: &str = "You are the reviewer in a research pair. Below is the task and the drafter's \
latest draft. Check it as an expert would: verify claims and sums yourself, check that the sources \
say what the draft says (look them up), and find what is missing, wrong, unclear or badly supported. \
Give a numbered list of suggestions and criticism, most important first, each specific enough to act \
on. Do not rewrite the draft. Change no files. End with one line: \"Complete: NN%\" and a short reason, \
where NN is how complete and well-supported the draft is now.";

const REVISE: &str = "You are the drafter in a research pair. Below is your latest draft and the \
reviewer's points. Revise the draft. First answer each numbered point on its own line: \"N. fixed: what \
you changed\" or \"N. disagree: why\". Then give the whole revised draft (not just the changes). \
Change no files or settings outside your own notes. End with one line: \"Complete: NN%\" and a short \
reason.";

/// Added to the finishing run's instructions.
pub const FINISH: &str = "A research pair worked on this task: a drafter and a reviewer went back \
and forth, and their turns are below as \"What the earlier steps handed back\" (the latest are last). \
Write the final answer from the latest draft, taking in the review points that hold up. Make it \
tidy and complete, with its sources linked. If the task needs files changed, make the changes now. \
Then end with a short \"What changed through review\" list: the main things the review changed, and \
any point the two still disagree on.";

/// The ask of one turn.
fn turn_spec(parent: &Task, who: Who, round: u32, turns: &[Turn]) -> String {
    let task = format!("The task:\n{}\n{}", parent.title.trim(), parent.spec.trim());
    let cut = |s: &str| crate::tools::truncate_middle(s.trim(), 12_000);
    let last_draft = turns.iter().rev().find(|t| t.who == Who::A);
    let last_review = turns.iter().rev().find(|t| t.who == Who::B);
    match (who, round) {
        (Who::A, 1) => format!("{task}\n\n{DRAFT}"),
        (Who::B, _) => format!(
            "{task}\n\n{REVIEW}\n\n--- The drafter's latest draft (round {round}) ---\n{}",
            last_draft.map_or(String::new(), |t| cut(&t.output))
        ),
        (Who::A, _) => format!(
            "{task}\n\n{REVISE}\n\n--- Your latest draft ---\n{}\n\n--- The reviewer's points (round {}) ---\n{}",
            last_draft.map_or(String::new(), |t| cut(&t.output)),
            round - 1,
            last_review.map_or(String::new(), |t| cut(&t.output))
        ),
    }
}

/// Add the next turn as a child step; the task waits for it.
pub fn add_turn(store: &Store, parent: &Task, pair: &Pair, who: Who, round: u32) -> Result<Task> {
    if !allowed(parent) {
        bail!("a planning or checking step does not get a research pair");
    }
    let turns = turns(store, parent)?;
    let model = if who == Who::A {
        &pair.drafter
    } else {
        &pair.reviewer
    };
    let child = store.add_task(&NewTask {
        project: parent.project.clone(),
        title: title(who, round, &parent.title),
        spec: turn_spec(parent, who, round, &turns),
        kind: Some(parent.kind.clone()),
        model: Some(model.clone()),
        backend: parent.backend.clone(),
        profile: Some("research".into()),
        queued: true,
        epic_id: parent.epic_id,
        sandbox: parent.sandbox.clone(),
        ..Default::default()
    })?;
    store.set_parent(child.id, parent.id)?;
    store.set_task_minds(child.id, ROUND)?;
    let mut wait = parent.wait_for.clone();
    wait.push(child.id);
    store.set_wait_for(parent.id, &wait)?;
    Ok(store.get_task(child.id)?.unwrap_or(child))
}

/// Start the pair on a task: remember its two models and add the first
/// draft.
pub fn start(
    store: &Store,
    parent: &Task,
    drafter: &str,
    reviewer: &str,
    why: &str,
) -> Result<Task> {
    let pair = Pair {
        drafter: drafter.into(),
        reviewer: reviewer.into(),
        why: why.into(),
        finished: None,
    };
    set_pair(store, parent.id, &pair)?;
    let s = load(store)?;
    store.add_note(
        parent.id,
        "forge",
        "message",
        &format!(
            "Research pair: {drafter} drafts and {reviewer} reviews ({why}). They go back and forth until both rate it at least {}% complete, for at most {} reviews or {} minutes, or until two rounds bring no gain. Then the final answer is written here.",
            s.threshold, s.max_rounds, s.max_minutes
        ),
    )?;
    add_turn(store, parent, &pair, Who::A, 1)
}

/// The model for the finishing run: the one Settings name, else the drafter.
pub fn finish_model(store: &Store, task: &Task) -> Option<String> {
    if !is_on(task) {
        return None;
    }
    let pair = pair_of(store, task.id).ok()??;
    pair.finished.as_ref()?;
    load(store).ok()?.finish_model.or(Some(pair.drafter))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(who: Who, round: u32, pct: u32, status: TaskStatus) -> Turn {
        Turn {
            who,
            round,
            task_id: i64::from(round) * 2 + i64::from(who == Who::B),
            status,
            model: None,
            percent: Some(pct),
            output: String::new(),
            minutes: 5.0,
        }
    }
    use TaskStatus::Done;

    #[test]
    fn percent_is_read_from_the_complete_line() {
        assert_eq!(
            percent("Good draft.\nComplete: 72% - sources thin"),
            Some(72)
        );
        assert_eq!(
            percent("Complete: 60%\nmore\n**Complete:** 90 % (ready)"),
            Some(90)
        );
        assert_eq!(percent("Up 40% this year"), None);
        assert_eq!(percent("Complete: 140%"), None);
    }

    #[test]
    fn the_rounds_go_draft_review_revise_until_both_agree() {
        let s = Settings::default();
        assert_eq!(decide(&[], &s), Next::Turn(Who::A, 1));
        let mut t = vec![turn(Who::A, 1, 70, Done)];
        assert_eq!(decide(&t, &s), Next::Turn(Who::B, 1));
        t.push(turn(Who::B, 1, 60, Done));
        assert_eq!(decide(&t, &s), Next::Turn(Who::A, 2));
        t.push(turn(Who::A, 2, 90, TaskStatus::Running));
        assert_eq!(decide(&t, &s), Next::Wait);
        t.last_mut().unwrap().status = Done;
        assert_eq!(decide(&t, &s), Next::Turn(Who::B, 2));
        // The reviewer still says 80: another revision.
        t.push(turn(Who::B, 2, 80, Done));
        assert_eq!(decide(&t, &s), Next::Turn(Who::A, 3));
        t.push(turn(Who::A, 3, 92, Done));
        t.push(turn(Who::B, 3, 88, Done));
        assert!(matches!(decide(&t, &s), Next::Finish(w) if w.contains("both")));
    }

    #[test]
    fn it_stops_at_the_cap_without_gain_or_on_a_failed_turn() {
        let s = Settings {
            max_rounds: 2,
            ..Default::default()
        };
        let t = vec![
            turn(Who::A, 1, 50, Done),
            turn(Who::B, 1, 50, Done),
            turn(Who::A, 2, 60, Done),
            turn(Who::B, 2, 55, Done),
        ];
        assert!(matches!(decide(&t, &s), Next::Finish(w) if w.contains("cap")));
        let s = Settings::default();
        let t = vec![
            turn(Who::A, 1, 50, Done),
            turn(Who::B, 1, 70, Done),
            turn(Who::A, 2, 60, Done),
            turn(Who::B, 2, 65, Done),
            turn(Who::A, 3, 60, Done),
            turn(Who::B, 3, 70, Done),
        ];
        assert!(matches!(decide(&t, &s), Next::Finish(w) if w.contains("without")));
        let t = vec![turn(Who::A, 1, 0, TaskStatus::Failed)];
        assert!(matches!(decide(&t, &s), Next::Finish(w) if w.contains("did not finish")));
        let s = Settings {
            max_minutes: 9,
            ..Default::default()
        };
        let t = vec![
            turn(Who::A, 1, 50, Done),
            turn(Who::B, 1, 50, Done),
            turn(Who::A, 2, 50, Done),
        ];
        assert!(matches!(decide(&t, &s), Next::Finish(w) if w.contains("budget")));
    }

    #[test]
    fn turns_are_child_steps_that_carry_the_draft_and_review() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Compare SQLite and DuckDB".into(),
                spec: "For a small app.".into(),
                ..Default::default()
            })
            .unwrap();
        store.set_task_minds(t.id, ON).unwrap();
        let t = store.get_task(t.id).unwrap().unwrap();
        let a1 = start(&store, &t, "qwen3:32b", "gemma3:27b", "far apart").unwrap();
        assert_eq!(a1.minds, ROUND);
        assert_eq!(a1.title, "[pair A1] Compare SQLite and DuckDB");
        assert_eq!(a1.model.as_deref(), Some("qwen3:32b"));
        assert!(a1.spec.contains("Complete: NN%"));
        assert_eq!(strip_mark(&a1.title), "Compare SQLite and DuckDB");
        let t = store.get_task(t.id).unwrap().unwrap();
        assert_eq!(t.wait_for, vec![a1.id]);
        // A1 answers; B1 gets the draft.
        let run = store.start_run(a1.id, "local", "qwen3:32b", None).unwrap();
        store
            .finish_run(
                run,
                crate::store::RunStatus::Succeeded,
                "SQLite is simpler.\nComplete: 70% ok",
                None,
                None,
            )
            .unwrap();
        store.set_task_status(a1.id, Done).unwrap();
        let ts = turns(&store, &t).unwrap();
        assert_eq!(ts[0].percent, Some(70));
        assert_eq!(decide(&ts, &load(&store).unwrap()), Next::Turn(Who::B, 1));
        let pair = pair_of(&store, t.id).unwrap().unwrap();
        let b1 = add_turn(&store, &t, &pair, Who::B, 1).unwrap();
        assert_eq!(b1.model.as_deref(), Some("gemma3:27b"));
        assert!(b1.spec.contains("SQLite is simpler."));
        assert!(b1.spec.contains("reviewer"));
        let t = store.get_task(t.id).unwrap().unwrap();
        assert_eq!(t.wait_for, vec![a1.id, b1.id]);
        assert!(!allowed(&b1));
    }
}
