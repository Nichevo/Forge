//! Busy or broken: a check that fails is run again on its own before the
//! work goes back to the model. Passing every time means it failed because
//! the PC was busy (or the test is flaky), not because of the step; failing
//! again means the failure is real. Checks found flaky are kept in a short
//! list with the day they were first and last seen.

use std::time::Duration;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::store::Store;

/// How many times a failed check runs again. It counts as flaky only when
/// it passes every one of them.
pub const RUNS: usize = 3;

/// A first run that took longer than this is not run again: three more
/// would hold up the PC for too long.
pub const MAX_FIRST: Duration = Duration::from_secs(5 * 60);

/// Where the list of flaky checks is kept.
pub const KEY: &str = "flaky_checks";

/// The most entries kept in the list.
const KEEP: usize = 50;

/// Failures that say nothing about load: the code does not build, a
/// program is missing, or no test ran. Running them again would only fail
/// the same way.
const NO_VERDICT: &[&str] = &[
    "error[e",
    "could not compile",
    "syntaxerror",
    "indentationerror",
    "modulenotfounderror",
    "importerror while",
    "no tests ran",
    "collected 0 items",
    "is not recognized as an internal or external command",
    "command not found",
    "can't open file",
    "error ts",
    "cannot find module",
];

/// Whether running a failed check again could tell busy from broken.
pub fn worth_rerunning(output: &str) -> bool {
    let low = output.to_lowercase();
    !NO_VERDICT.iter().any(|p| low.contains(p))
}

/// What running it again showed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rerun {
    /// Runs that passed, out of `runs`.
    pub passes: usize,
    /// Runs made: it stops at the first that fails.
    pub runs: usize,
}

impl Rerun {
    /// Passed every time it ran on its own.
    pub fn flaky(&self) -> bool {
        self.runs == RUNS && self.passes == RUNS
    }

    /// In plain words, for the task and the next try.
    pub fn words(&self) -> String {
        if self.flaky() {
            format!(
                "It failed once, then passed {RUNS} times in a row when run again on its own: it \
                 looks flaky or upset by a busy PC, not broken by this step."
            )
        } else if self.passes == 0 {
            "It failed again when run on its own, so the failure is real.".to_string()
        } else {
            format!(
                "Run again on its own it passed {} of {} times before failing again: it may be \
                 flaky, but it fails often enough to count.",
                self.passes, self.runs
            )
        }
    }
}

/// One check found flaky.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Flaky {
    pub project: String,
    pub command: String,
    /// Days, `YYYY-MM-DD` on this PC.
    pub first: String,
    pub last: String,
    /// How many times it has been found flaky.
    pub times: u32,
    /// The first lines of the failure the last time.
    pub sample: String,
}

/// The checks found flaky, newest first.
pub fn list(store: &Store) -> Result<Vec<Flaky>> {
    let mut l: Vec<Flaky> = store
        .get_setting(KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    l.sort_by(|a, b| b.last.cmp(&a.last).then(b.times.cmp(&a.times)));
    Ok(l)
}

/// Note that a check was found flaky today.
pub fn note(store: &Store, project: &str, command: &str, output: &str) -> Result<Flaky> {
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let sample: String = output
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(6)
        .collect::<Vec<_>>()
        .join("\n");
    let sample = crate::tools::truncate_middle(&sample, 600);
    let mut l = list(store)?;
    let entry = match l
        .iter_mut()
        .find(|f| f.project == project && f.command == command)
    {
        Some(f) => {
            f.last = today;
            f.times += 1;
            f.sample = sample;
            f.clone()
        }
        None => {
            let f = Flaky {
                project: project.to_string(),
                command: command.to_string(),
                first: today.clone(),
                last: today,
                times: 1,
                sample,
            };
            l.push(f.clone());
            f
        }
    };
    l.sort_by(|a, b| b.last.cmp(&a.last));
    l.truncate(KEEP);
    store.set_setting(KEY, &serde_json::to_value(&l)?)?;
    Ok(entry)
}

/// Take a check off the list, once it is fixed.
pub fn clear(store: &Store, project: &str, command: &str) -> Result<()> {
    let mut l = list(store)?;
    l.retain(|f| !(f.project == project && f.command == command));
    store.set_setting(KEY, &serde_json::to_value(&l)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_errors_are_not_run_again() {
        assert!(!worth_rerunning("error[E0425]: cannot find value `x`"));
        assert!(!worth_rerunning(
            "E   ModuleNotFoundError: No module named 'foo'"
        ));
        assert!(!worth_rerunning(
            "collected 0 items\n\nno tests ran in 0.01s"
        ));
        assert!(worth_rerunning(
            "FAILED tests/test_api.py::test_timeout - TimeoutError"
        ));
    }

    #[test]
    fn only_every_pass_counts_as_flaky() {
        let all = Rerun { passes: 3, runs: 3 };
        assert!(all.flaky());
        assert!(all.words().contains("flaky"));
        let some = Rerun { passes: 1, runs: 2 };
        assert!(!some.flaky());
        assert!(some.words().contains("1 of 2"));
        let none = Rerun { passes: 0, runs: 1 };
        assert!(none.words().contains("real"));
    }

    #[test]
    fn the_list_counts_each_check_once() {
        let store = Store::open_in_memory().unwrap();
        note(&store, "app", "pytest", "FAILED test_x\nTimeout").unwrap();
        let f = note(&store, "app", "pytest", "FAILED test_y").unwrap();
        assert_eq!(f.times, 2);
        assert_eq!(f.sample, "FAILED test_y");
        note(&store, "other", "cargo test", "boom").unwrap();
        assert_eq!(list(&store).unwrap().len(), 2);
        clear(&store, "app", "pytest").unwrap();
        let l = list(&store).unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].project, "other");
    }
}
