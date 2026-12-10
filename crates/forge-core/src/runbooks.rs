//! Runbooks: a job done in steps, saved to do again. Each step is a
//! command (run in the Terminal panel, in the runbook's folder, maybe in a
//! conda environment), something only you can do (it waits for you, for
//! days if need be), or an ask for a model (a task; the runbook waits for
//! it). A run can be paused and picked up again later, and stops on a
//! failed step for you to retry, skip or stop. Library › Runbooks.

use anyhow::{bail, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::store::Store;

const BOOKS: &str = "runbooks";
const RUNS: &str = "runbook_runs";
/// Runs kept.
pub const RUNS_KEPT: usize = 40;
/// Steps a runbook may have.
pub const MAX_STEPS: usize = 30;

/// What a step is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A command Forge runs.
    Command,
    /// Something only you can do; the run waits for you.
    You,
    /// An ask for a model, as a task; the run waits for it.
    Model,
}

/// One step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub kind: Kind,
    /// The command, what you should do, or the ask.
    pub text: String,
    /// A conda environment a command runs in.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub conda_env: String,
    /// Most minutes a command may run.
    #[serde(default = "ten")]
    pub minutes: u64,
    /// Another PC a command runs on (a backend with `forge agent`), in its
    /// home folder; empty for this PC.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pc: String,
}

fn ten() -> u64 {
    10
}

/// A saved runbook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Runbook {
    pub name: String,
    #[serde(default)]
    pub note: String,
    /// The project its model steps belong to and whose folder it runs in.
    #[serde(default)]
    pub project: String,
    /// A folder on this PC its commands run in (else the project's).
    #[serde(default)]
    pub folder: String,
    pub steps: Vec<Step>,
    /// When it starts by itself, as a cron time; empty for only when you
    /// press Start. Saved from plain words ("on the 1st of every month at 9am").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub every: String,
}

/// How a step went in a run.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StepRun {
    /// waiting, running, needs_you, done, failed, skipped.
    pub state: String,
    #[serde(default)]
    pub started: Option<DateTime<Utc>>,
    #[serde(default)]
    pub ended: Option<DateTime<Utc>>,
    #[serde(default)]
    pub exit_code: Option<i32>,
    /// The end of what it printed, the model's answer, or your note.
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub task_id: Option<i64>,
}

/// One run of a runbook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: i64,
    pub name: String,
    pub project: String,
    pub folder: String,
    /// The steps as they were when it started.
    pub steps: Vec<Step>,
    pub results: Vec<StepRun>,
    /// The step it's on.
    pub at: usize,
    /// running, paused, needs_you, failed, done, stopped.
    pub state: String,
    pub started: DateTime<Utc>,
    pub updated: DateTime<Utc>,
}

impl Run {
    pub fn step(&self) -> Option<(&Step, &StepRun)> {
        Some((self.steps.get(self.at)?, self.results.get(self.at)?))
    }
}

pub fn load(store: &Store) -> Result<Vec<Runbook>> {
    Ok(store
        .get_setting(BOOKS)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Save every runbook, checked.
pub fn save(store: &Store, list: &[Runbook]) -> Result<Vec<Runbook>> {
    let mut out: Vec<Runbook> = Vec::new();
    for b in list {
        let name = b.name.trim();
        if name.is_empty() {
            bail!("each runbook needs a name");
        }
        if out.iter().any(|o| o.name.eq_ignore_ascii_case(name)) {
            bail!("two runbooks are called {name}");
        }
        let steps: Vec<Step> = b
            .steps
            .iter()
            .filter(|s| !s.text.trim().is_empty())
            .map(|s| Step {
                kind: s.kind,
                text: s.text.trim().to_string(),
                conda_env: s.conda_env.trim().to_string(),
                minutes: s.minutes.clamp(1, crate::commands::MAX_MINUTES),
                pc: s.pc.trim().to_string(),
            })
            .collect();
        if steps.is_empty() {
            bail!("{name} needs at least one step");
        }
        if steps.len() > MAX_STEPS {
            bail!("{name} has {} steps; {MAX_STEPS} at most", steps.len());
        }
        out.push(Runbook {
            name: name.to_string(),
            note: b.note.trim().to_string(),
            project: b.project.trim().to_string(),
            folder: b.folder.trim().to_string(),
            steps,
            every: if b.every.trim().is_empty() {
                String::new()
            } else {
                crate::schedule::from_words(&b.every)
                    .map_err(|e| anyhow::anyhow!("{name}: when should it start by itself: {e:#}"))?
            },
        });
    }
    store.set_setting(BOOKS, &json!(out))?;
    Ok(out)
}

pub fn runs(store: &Store) -> Result<Vec<Run>> {
    Ok(store
        .get_setting(RUNS)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

fn save_runs(store: &Store, list: &[Run]) -> Result<()> {
    store.set_setting(RUNS, &json!(list))
}

/// One lock for changing runs, so the worker and the window don't write
/// over each other.
static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Change one run and keep it; the run as it is after.
pub fn change(store: &Store, id: i64, f: impl FnOnce(&mut Run) -> Result<()>) -> Result<Run> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut list = runs(store)?;
    let Some(run) = list.iter_mut().find(|r| r.id == id) else {
        bail!("there is no runbook run {id}");
    };
    f(run)?;
    run.updated = Utc::now();
    let out = run.clone();
    save_runs(store, &list)?;
    Ok(out)
}

/// Start a runbook; its run.
pub fn start(store: &Store, name: &str) -> Result<Run> {
    let book = load(store)?
        .into_iter()
        .find(|b| b.name.eq_ignore_ascii_case(name.trim()))
        .ok_or_else(|| anyhow::anyhow!("there is no runbook called {name}"))?;
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut list = runs(store)?;
    let id = list.iter().map(|r| r.id).max().unwrap_or(0) + 1;
    let now = Utc::now();
    let run = Run {
        id,
        name: book.name.clone(),
        project: book.project.clone(),
        folder: book.folder.clone(),
        results: book
            .steps
            .iter()
            .map(|_| StepRun {
                state: "waiting".into(),
                ..Default::default()
            })
            .collect(),
        steps: book.steps,
        at: 0,
        state: "running".into(),
        started: now,
        updated: now,
    };
    list.insert(0, run.clone());
    // Keep the newest, but never drop one still going.
    while list.len() > RUNS_KEPT {
        let Some(i) = list
            .iter()
            .rposition(|r| ["done", "stopped", "failed"].contains(&r.state.as_str()))
        else {
            break;
        };
        list.remove(i);
    }
    save_runs(store, &list)?;
    Ok(run)
}

/// Finish the step it's on, then move to the next (or finish the run).
pub fn finish_step(run: &mut Run, state: &str, output: &str, exit_code: Option<i32>) {
    let at = run.at;
    if let Some(r) = run.results.get_mut(at) {
        r.state = state.into();
        r.ended = Some(Utc::now());
        r.exit_code = exit_code;
        r.output = crate::tools::truncate_middle(output, 6000);
    }
    match state {
        "failed" => run.state = "failed".into(),
        _ => {
            run.at += 1;
            if run.at >= run.steps.len() {
                run.state = "done".into();
            } else if run.state != "paused" {
                run.state = "running".into();
            }
        }
    }
}

/// What you can do to a run from the window.
pub fn apply(run: &mut Run, what: &str, note: &str) -> Result<()> {
    let state = run.state.clone();
    let step = run
        .results
        .get(run.at)
        .map(|r| r.state.clone())
        .unwrap_or_default();
    match what {
        "pause" if state == "running" || state == "needs_you" => run.state = "paused".into(),
        "resume" if state == "paused" => {
            run.state = if step == "needs_you" {
                "needs_you".into()
            } else {
                "running".into()
            }
        }
        "done" if step == "needs_you" => {
            run.state = "running".into();
            finish_step(run, "done", note, None);
        }
        "skip" if !["done", "stopped"].contains(&state.as_str()) && step != "running" => {
            if state == "failed" || state == "needs_you" {
                run.state = "running".into();
            }
            finish_step(run, "skipped", note, None);
        }
        "retry" if state == "failed" => {
            run.state = "running".into();
            if let Some(r) = run.results.get_mut(run.at) {
                *r = StepRun {
                    state: "waiting".into(),
                    ..Default::default()
                };
            }
        }
        "stop" if !["done", "stopped"].contains(&state.as_str()) => run.state = "stopped".into(),
        _ => bail!("can't {what} a run that is {state} (its step is {step})"),
    }
    Ok(())
}

/// A model step's ask, with what the steps before it printed or said.
pub fn model_ask(run: &Run) -> String {
    let mut ask = format!(
        "This is step {} of the runbook \"{}\".\n\n{}",
        run.at + 1,
        run.name,
        run.steps[run.at].text
    );
    let before: Vec<String> = run
        .steps
        .iter()
        .zip(&run.results)
        .take(run.at)
        .enumerate()
        .filter(|(_, (_, r))| !r.output.trim().is_empty())
        .map(|(i, (s, r))| {
            format!(
                "Step {} ({}): {}\n{}",
                i + 1,
                match s.kind {
                    Kind::Command => "command",
                    Kind::You => "the person",
                    Kind::Model => "a model",
                },
                s.text,
                crate::tools::truncate_middle(r.output.trim(), 1500)
            )
        })
        .collect();
    if !before.is_empty() {
        ask.push_str("\n\nWhat the steps before this one gave:\n\n");
        ask.push_str(&before.join("\n\n"));
    }
    ask
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book() -> Runbook {
        let s = |kind, text: &str| Step {
            kind,
            text: text.into(),
            conda_env: String::new(),
            minutes: 5,
            pc: String::new(),
        };
        Runbook {
            name: "Update the image model".into(),
            note: String::new(),
            project: "default".into(),
            folder: String::new(),
            every: String::new(),
            steps: vec![
                s(Kind::Command, "docker pull invokeai"),
                s(Kind::You, "Open InvokeAI and check a picture"),
                s(Kind::Model, "Write what changed"),
            ],
        }
    }

    #[test]
    fn runbooks_are_checked_and_kept() {
        let store = Store::open_in_memory().unwrap();
        let mut b = book();
        b.steps.push(Step {
            kind: Kind::Command,
            text: "  ".into(),
            conda_env: String::new(),
            minutes: 999,
            pc: String::new(),
        });
        let kept = save(&store, &[b]).unwrap();
        assert_eq!(kept[0].steps.len(), 3);
        let mut empty = book();
        empty.steps.clear();
        assert!(save(&store, &[empty]).is_err());
        assert!(save(&store, &[book(), book()]).is_err());
    }

    #[test]
    fn a_run_waits_for_you_pauses_and_carries_on() {
        let store = Store::open_in_memory().unwrap();
        save(&store, &[book()]).unwrap();
        let run = start(&store, "update the image model").unwrap();
        assert_eq!(run.state, "running");
        let run = change(&store, run.id, |r| {
            finish_step(r, "done", "pulled", Some(0));
            r.results[1].state = "needs_you".into();
            r.state = "needs_you".into();
            Ok(())
        })
        .unwrap();
        assert_eq!(run.at, 1);
        let run = change(&store, run.id, |r| apply(r, "pause", "")).unwrap();
        assert_eq!(run.state, "paused");
        assert!(change(&store, run.id, |r| apply(r, "retry", "")).is_err());
        let run = change(&store, run.id, |r| apply(r, "resume", "")).unwrap();
        assert_eq!(run.state, "needs_you");
        let run = change(&store, run.id, |r| apply(r, "done", "looks right")).unwrap();
        assert_eq!(run.at, 2);
        assert_eq!(run.state, "running");
        let ask = model_ask(&run);
        assert!(ask.contains("Write what changed"));
        assert!(ask.contains("pulled"));
        assert!(ask.contains("looks right"));
        let run = change(&store, run.id, |r| {
            finish_step(r, "failed", "model failed", None);
            Ok(())
        })
        .unwrap();
        assert_eq!(run.state, "failed");
        let run = change(&store, run.id, |r| apply(r, "retry", "")).unwrap();
        assert_eq!(run.results[2].state, "waiting");
        let run = change(&store, run.id, |r| apply(r, "skip", "")).unwrap();
        assert_eq!(run.state, "done");
        assert_eq!(runs(&store).unwrap()[0].state, "done");
    }
}
