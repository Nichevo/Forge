//! Saved project commands: the commands you run again and again for a
//! project (build, test, deploy a preview), saved once and run with a
//! click, in the project's folder or in a container, in the background
//! with a time limit. `{ask:What}` in a command asks for a value each
//! time it runs.

use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::quiet::NoWindow;
use crate::store::Store;

/// Runs kept for each project.
pub const RUNS_KEPT: usize = 10;
/// The longest a saved command may run.
pub const MAX_MINUTES: u64 = 120;

/// One saved command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub name: String,
    pub command: String,
    /// Minutes before it is stopped.
    #[serde(default = "ten")]
    pub minutes: u64,
    #[serde(default)]
    pub note: String,
}

fn ten() -> u64 {
    10
}

/// One run of a saved command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub name: String,
    pub command: String,
    pub started: DateTime<Utc>,
    #[serde(default)]
    pub finished: Option<DateTime<Utc>>,
    /// running, passed, failed or timed out.
    pub state: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
    #[serde(default)]
    pub output: String,
}

fn key(project: &str) -> String {
    format!("project_commands:{project}")
}

fn runs_key(project: &str) -> String {
    format!("project_command_runs:{project}")
}

pub fn load(store: &Store, project: &str) -> Result<Vec<Saved>> {
    Ok(store
        .get_setting(&key(project))?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Save a project's commands, checked: a name and a command each, names
/// unique, and a time limit within reach.
pub fn save(store: &Store, project: &str, list: &[Saved]) -> Result<Vec<Saved>> {
    let mut out: Vec<Saved> = Vec::new();
    for s in list {
        let name = s.name.trim();
        let command = s.command.trim();
        if name.is_empty() || command.is_empty() {
            bail!("each saved command needs a name and a command");
        }
        if out.iter().any(|o| o.name.eq_ignore_ascii_case(name)) {
            bail!("two saved commands are called {name}");
        }
        out.push(Saved {
            name: name.to_string(),
            command: command.to_string(),
            minutes: s.minutes.clamp(1, MAX_MINUTES),
            note: s.note.trim().to_string(),
        });
    }
    store.set_setting(&key(project), &json!(out))?;
    Ok(out)
}

/// The values a command asks for, in order, once each: `{ask:Branch}`.
pub fn asks(command: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = command;
    while let Some(i) = rest.find("{ask:") {
        let after = &rest[i + 5..];
        let Some(end) = after.find('}') else { break };
        let label = after[..end].trim().to_string();
        if !label.is_empty() && !out.contains(&label) {
            out.push(label);
        }
        rest = &after[end + 1..];
    }
    out
}

/// Characters a value may not hold: they would change what the command
/// does, not only what it works on.
const UNSAFE: &[char] = &[
    '&', '|', ';', '<', '>', '`', '$', '%', '^', '"', '\'', '\n', '\r', '(', ')', '!',
];

/// The command with its `{ask:…}` values filled in. A value with shell
/// characters in it is refused rather than quoted, since quoting differs
/// between cmd and sh.
pub fn fill(command: &str, values: &std::collections::HashMap<String, String>) -> Result<String> {
    let mut out = command.to_string();
    for label in asks(command) {
        let v = values
            .get(&label)
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .with_context(|| format!("{label} needs a value"))?;
        if let Some(c) = v.chars().find(|c| UNSAFE.contains(c)) {
            bail!("{label} can't contain {c:?}: put that in the saved command itself");
        }
        out = out.replace(&format!("{{ask:{label}}}"), v);
    }
    Ok(out)
}

pub fn runs(store: &Store, project: &str) -> Result<Vec<Run>> {
    Ok(store
        .get_setting(&runs_key(project))?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Keep a run (newest first), replacing one with the same id.
pub fn keep_run(store: &Store, project: &str, run: &Run) -> Result<()> {
    let mut list = runs(store, project)?;
    list.retain(|r| r.id != run.id);
    list.insert(0, run.clone());
    list.truncate(RUNS_KEPT);
    store.set_setting(&runs_key(project), &json!(list))
}

/// Run a command line in a folder on this PC, quietly, with a time limit.
/// Returns (exit code, output, timed out).
pub async fn run_here(
    dir: &Path,
    command: &str,
    minutes: u64,
) -> Result<(Option<i32>, String, bool)> {
    let mut cmd = if cfg!(windows) {
        let mut c = tokio::process::Command::new("cmd");
        c.arg("/C").arg(command);
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.arg("-c").arg(command);
        c
    };
    cmd.no_window()
        .current_dir(dir)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null());
    let limit = Duration::from_secs(minutes.clamp(1, MAX_MINUTES) * 60);
    match tokio::time::timeout(limit, cmd.output()).await {
        Err(_) => Ok((None, format!("Stopped after {minutes} minutes."), true)),
        Ok(out) => {
            let out = out.with_context(|| format!("starting {command}"))?;
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            let err = String::from_utf8_lossy(&out.stderr);
            if !err.trim().is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&err);
            }
            Ok((
                out.status.code(),
                crate::tools::truncate_middle(&text, 20_000),
                false,
            ))
        }
    }
}

/// What a task in the project is told about its saved commands, or None.
pub fn note_for_model(list: &[Saved]) -> Option<String> {
    if list.is_empty() {
        return None;
    }
    let lines: Vec<String> = list
        .iter()
        .take(12)
        .map(|c| {
            let note = if c.note.is_empty() {
                String::new()
            } else {
                format!(" ({})", c.note)
            };
            format!("- {}: `{}`{note}", c.name, c.command)
        })
        .collect();
    Some(format!(
        "The person's saved commands for this project, the usual way to do these here ({{ask:…}} is a value to fill in):\n{}",
        lines.join("\n")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn asks_are_found_once_each_and_filled_safely() {
        let c = "git switch {ask:Branch} && cargo test {ask:Test} -- {ask:Branch}";
        assert_eq!(asks(c), vec!["Branch", "Test"]);
        let mut v = HashMap::new();
        v.insert("Branch".to_string(), "feature/x".to_string());
        v.insert("Test".to_string(), "importer".to_string());
        assert_eq!(
            fill(c, &v).unwrap(),
            "git switch feature/x && cargo test importer -- feature/x"
        );
        v.insert("Test".to_string(), "x & del /q *".to_string());
        assert!(fill(c, &v)
            .unwrap_err()
            .to_string()
            .contains("can't contain"));
        v.remove("Test");
        assert!(fill(c, &v)
            .unwrap_err()
            .to_string()
            .contains("needs a value"));
    }

    #[test]
    fn saved_commands_are_checked_and_kept() {
        let store = Store::open_in_memory().unwrap();
        let s = |n: &str, c: &str| Saved {
            name: n.into(),
            command: c.into(),
            minutes: 500,
            note: String::new(),
        };
        assert!(save(&store, "app", &[s("Test", "")]).is_err());
        assert!(save(&store, "app", &[s("Test", "a"), s("test", "b")]).is_err());
        let kept = save(&store, "app", &[s(" Test ", "cargo test")]).unwrap();
        assert_eq!(kept[0].name, "Test");
        assert_eq!(kept[0].minutes, MAX_MINUTES);
        assert_eq!(load(&store, "app").unwrap(), kept);
        assert!(load(&store, "other").unwrap().is_empty());
    }

    #[test]
    fn tasks_are_told_the_saved_commands() {
        assert!(note_for_model(&[]).is_none());
        let n = note_for_model(&[Saved {
            name: "Test".into(),
            command: "cargo test".into(),
            minutes: 10,
            note: "fast".into(),
        }])
        .unwrap();
        assert!(n.contains("- Test: `cargo test` (fast)"));
    }

    #[test]
    fn runs_keep_the_newest() {
        let store = Store::open_in_memory().unwrap();
        for i in 0..12 {
            let r = Run {
                id: i.to_string(),
                name: "t".into(),
                command: "c".into(),
                started: Utc::now(),
                finished: None,
                state: "running".into(),
                exit_code: None,
                output: String::new(),
            };
            keep_run(&store, "app", &r).unwrap();
        }
        let mut r = runs(&store, "app").unwrap();
        assert_eq!(r.len(), RUNS_KEPT);
        assert_eq!(r[0].id, "11");
        r[0].state = "passed".into();
        keep_run(&store, "app", &r[0]).unwrap();
        assert_eq!(runs(&store, "app").unwrap()[0].state, "passed");
    }

    #[tokio::test]
    async fn a_command_runs_in_its_folder() {
        let dir = std::env::temp_dir();
        let (code, out, timed_out) = run_here(&dir, "echo hello", 1).await.unwrap();
        assert_eq!(code, Some(0));
        assert!(out.contains("hello"));
        assert!(!timed_out);
    }
}
