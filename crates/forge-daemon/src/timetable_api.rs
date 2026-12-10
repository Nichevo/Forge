//! Tools and runbooks on a timetable: My tools, a project's saved commands
//! (including tools kept as files) and runbooks that run by themselves
//! ("every Sunday at 9am"). A loop looks twice a minute; what is due runs
//! in the Terminal panel (or starts a runbook run), lands in the command
//! history, and a notification says when one fails. Schedules shows them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::Json;
use chrono::{DateTime, Utc};
use forge_core::commands::{self, Saved};
use forge_core::runbooks;
use forge_core::store::Store;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api::ApiResult;
use crate::Shared;

const FIRED: &str = "timetable_fired";

/// When each one last ran by itself, and how it went.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Fired {
    pub at: Option<DateTime<Utc>>,
    /// done, failed, started (runbooks), skipped (already running).
    #[serde(default)]
    pub result: String,
    #[serde(default)]
    pub note: String,
}

fn fired(store: &Store) -> HashMap<String, Fired> {
    store
        .get_setting(FIRED)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

fn keep_fired(store: &Store, key: &str, f: Fired) {
    let mut all = fired(store);
    all.insert(key.to_string(), f);
    let _ = store.set_setting(FIRED, &json!(all));
}

/// One thing on the timetable.
#[derive(Debug, Clone)]
pub enum What {
    /// A tool: My tools (project empty) or a project's saved command.
    Tool {
        project: String,
        root: Option<String>,
        saved: Saved,
    },
    Runbook(runbooks::Runbook),
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub key: String,
    pub cron: String,
    pub what: What,
}

impl Entry {
    fn name(&self) -> String {
        match &self.what {
            What::Tool { saved, .. } => saved.name.clone(),
            What::Runbook(b) => b.name.clone(),
        }
    }
}

/// Everything with a time to run by itself.
pub fn entries(shared: &Shared) -> anyhow::Result<Vec<Entry>> {
    let store = shared.store()?;
    let mut out = Vec::new();
    for s in commands::mine_with_files(&store, &shared.paths.data_dir)? {
        if !s.every.is_empty() {
            out.push(Entry {
                key: format!("tool::{}", s.name.to_lowercase()),
                cron: s.every.clone(),
                what: What::Tool {
                    project: String::new(),
                    root: None,
                    saved: s,
                },
            });
        }
    }
    for p in store.list_projects()? {
        for s in commands::project_with_files(&store, &p.name, p.root.as_deref())? {
            if !s.every.is_empty() {
                out.push(Entry {
                    key: format!("tool:{}:{}", p.name, s.name.to_lowercase()),
                    cron: s.every.clone(),
                    what: What::Tool {
                        project: p.name.clone(),
                        root: p.root.clone(),
                        saved: s,
                    },
                });
            }
        }
    }
    for b in runbooks::load(&store)? {
        if !b.every.is_empty() {
            out.push(Entry {
                key: format!("runbook:{}", b.name.to_lowercase()),
                cron: b.every.clone(),
                what: What::Runbook(b),
            });
        }
    }
    Ok(out)
}

/// When it next runs after it last ran (or after `now` the first time).
fn next_time(cron: &str, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let c = forge_core::schedule::parse_cron(cron).ok()?;
    forge_core::schedule::next_after(&c, after)
}

/// Everything on the timetable with its next and last run, for Schedules.
pub async fn list(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let done = fired(&store);
    let now = Utc::now();
    let rows: Vec<_> = entries(&shared)?
        .into_iter()
        .map(|e| {
            let last = done.get(&e.key).cloned().unwrap_or_default();
            let (kind, project, pc) = match &e.what {
                What::Tool { project, saved, .. } => ("tool", project.clone(), saved.pc.clone()),
                What::Runbook(b) => ("runbook", b.project.clone(), String::new()),
            };
            json!({
                "key": e.key,
                "name": e.name(),
                "kind": kind,
                "project": project,
                "pc": pc,
                "when": forge_core::schedule::describe(&e.cron),
                "next": next_time(&e.cron, last.at.map_or(now, |t| t.max(now))),
                "last": last,
            })
        })
        .collect();
    Ok(Json(json!({ "entries": rows })))
}

/// Run one tool now, by itself; how it went.
async fn run_tool(shared: &Arc<Shared>, project: &str, root: Option<&str>, s: &Saved) -> Fired {
    let source = format!("{} (on its timetable)", s.name);
    let line = match commands::fill(&s.command, &HashMap::new()) {
        Ok(l) => l,
        Err(e) => return failed(format!("{e:#}")),
    };
    let r = if s.pc.is_empty() {
        let mut line = line;
        if !s.conda_env.is_empty() {
            match forge_core::conda::find() {
                Some(c) => line = c.wrap(std::path::Path::new(&s.conda_env), &line),
                None => {
                    return failed(format!(
                        "it runs in the conda environment {}, but conda isn't on this PC",
                        s.conda_env
                    ))
                }
            }
        }
        let dir = root
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| shared.paths.data_dir.clone());
        commands::run_shown(&dir, &line, s.minutes, &source).await
    } else {
        match crate::toolkit_api::run_on_pc(shared, &s.pc, &line, "", s.minutes, &source).await {
            Ok((_, h)) => h.await.map_err(anyhow::Error::from),
            Err(e) => Err(e),
        }
    };
    let where_ = if project.is_empty() {
        "My tools".to_string()
    } else {
        project.to_string()
    };
    match r {
        Ok((Some(0), _, false)) => Fired {
            at: None,
            result: "done".into(),
            note: String::new(),
        },
        Ok((code, out, timed_out)) => {
            let why = if timed_out {
                format!("ran out of its {} minutes", s.minutes)
            } else {
                format!(
                    "ended with exit code {}",
                    code.map_or("?".into(), |c| c.to_string())
                )
            };
            shared.add_notice(
                &format!("{} ({where_}) failed on its timetable", s.name),
                &format!("It {why}. Its output is in This PC › History."),
                "warning",
            );
            failed(format!(
                "{why}: {}",
                forge_core::live::last_line(&shared.env.secrets.redact(&out))
            ))
        }
        Err(e) => {
            shared.add_notice(
                &format!("{} ({where_}) could not run on its timetable", s.name),
                &format!("{e:#}"),
                "warning",
            );
            failed(format!("{e:#}"))
        }
    }
}

fn failed(note: String) -> Fired {
    Fired {
        at: None,
        result: "failed".into(),
        note,
    }
}

/// Start a runbook by itself, unless a run of it is still going.
fn start_book(shared: &Shared, b: &runbooks::Runbook) -> Fired {
    let Ok(store) = shared.store() else {
        return failed("the database is busy".into());
    };
    let going = runbooks::runs(&store)
        .unwrap_or_default()
        .into_iter()
        .any(|r| r.name == b.name && !["done", "stopped"].contains(&r.state.as_str()));
    if going {
        return Fired {
            at: None,
            result: "skipped".into(),
            note: "the last run hasn't finished".into(),
        };
    }
    match runbooks::start(&store, &b.name) {
        Ok(r) => {
            shared.wake_runbooks();
            Fired {
                at: None,
                result: "started".into(),
                note: format!("run {}", r.id),
            }
        }
        Err(e) => failed(format!("{e:#}")),
    }
}

/// Look twice a minute for tools and runbooks that are due.
pub async fn run_timetable(shared: Arc<Shared>) {
    // Tools running now, by key, so a slow one isn't started twice.
    let running_now = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    loop {
        tokio::time::sleep(Duration::from_secs(30)).await;
        let Ok(list) = entries(&shared) else { continue };
        let Ok(store) = shared.store() else { continue };
        let done = fired(&store);
        let now = Utc::now();
        let running = running_now
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for e in list {
            let Some(last) = done.get(&e.key).and_then(|f| f.at) else {
                // First seen: start counting from now, so a new time doesn't
                // fire at once.
                keep_fired(
                    &store,
                    &e.key,
                    Fired {
                        at: Some(now),
                        result: "waiting".into(),
                        note: String::new(),
                    },
                );
                continue;
            };
            let due = next_time(&e.cron, last).is_some_and(|t| t <= now);
            if !due || running.contains(&e.key) {
                continue;
            }
            match e.what {
                What::Runbook(b) => {
                    let mut f = start_book(&shared, &b);
                    f.at = Some(now);
                    keep_fired(&store, &e.key, f);
                }
                What::Tool {
                    project,
                    root,
                    saved,
                } => {
                    keep_fired(
                        &store,
                        &e.key,
                        Fired {
                            at: Some(now),
                            result: "running".into(),
                            note: String::new(),
                        },
                    );
                    running_now
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(e.key.clone());
                    let (sh, key, marks) = (shared.clone(), e.key.clone(), running_now.clone());
                    tokio::spawn(async move {
                        let mut f = run_tool(&sh, &project, root.as_deref(), &saved).await;
                        f.at = Some(now);
                        if let Ok(store) = sh.store() {
                            keep_fired(&store, &key, f);
                        }
                        marks
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .retain(|k| k != &key);
                    });
                }
            }
        }
    }
}
