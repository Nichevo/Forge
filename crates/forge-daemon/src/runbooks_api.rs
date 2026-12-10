//! Library › Runbooks: saved jobs done in steps (commands, things only you
//! can do, asks for a model), their runs, and the loop that moves each run
//! along (see `forge_core::runbooks`).
//!
//! Reading works from any paired device; saving, starting and changing a
//! run work only on this PC.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::{Extension, Json};
use forge_core::runbooks::{self, Kind, Run, Runbook};
use forge_core::store::{Device, NewTask, TaskStatus};
use forge_core::Locked;
use serde::Deserialize;
use serde_json::json;

use crate::api::{require_local, ApiResult};
use crate::Shared;

/// Every runbook and its latest runs.
pub async fn list(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    Ok(Json(json!({
        "books": runbooks::load(&store)?
            .into_iter()
            .map(|b| {
                let mut v = json!(b);
                if !b.every.is_empty() {
                    v["every_words"] = json!(forge_core::schedule::describe(&b.every));
                }
                v
            })
            .collect::<Vec<_>>(),
        "pcs": crate::toolkit_api::other_pcs(&shared),
        "runs": runbooks::runs(&store)?,
        // The Terminal panel session of each command running now.
        "live": RUNNING
            .locked()
            .iter()
            .filter_map(|(run, step, id)| id.map(|id| json!({"run": run, "step": step, "session": id})))
            .collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct SaveBooks {
    books: Vec<Runbook>,
}

/// Save every runbook, on this PC only.
pub async fn save(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<SaveBooks>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    Ok(Json(json!({"books": runbooks::save(&store, &b.books)?})))
}

#[derive(Deserialize)]
pub struct StartBody {
    name: String,
}

/// Start a runbook, on this PC only.
pub async fn start(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<StartBody>,
) -> ApiResult {
    require_local(&device)?;
    let run = runbooks::start(&shared.store()?, &b.name)?;
    advance(&shared).await;
    Ok(Json(json!({"run": run})))
}

#[derive(Deserialize, Default)]
pub struct ActBody {
    #[serde(default)]
    note: String,
}

/// Pause, resume, say done, skip, retry or stop a run, on this PC only.
pub async fn act(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path((id, what)): Path<(i64, String)>,
    body: Option<Json<ActBody>>,
) -> ApiResult {
    require_local(&device)?;
    let note = body.map(|b| b.0.note).unwrap_or_default();
    let store = shared.store()?;
    // A running command stops with its run.
    if what == "stop" {
        stop_command(id);
    }
    let run = runbooks::change(&store, id, |r| runbooks::apply(r, &what, note.trim()))?;
    advance(&shared).await;
    Ok(Json(json!({"run": run})))
}

/// Commands running now for a run's step, by (run, step), with their
/// Terminal panel session.
type Running = Vec<(i64, usize, Option<u64>)>;
static RUNNING: LazyLock<Mutex<Running>> = LazyLock::new(Mutex::default);

fn stop_command(run: i64) {
    let ids: Vec<u64> = RUNNING
        .locked()
        .iter()
        .filter(|(r, _, _)| *r == run)
        .filter_map(|(_, _, s)| *s)
        .collect();
    for s in ids {
        forge_core::live::stop(s);
    }
}

fn folder_of(shared: &Shared, run: &Run) -> PathBuf {
    let f = PathBuf::from(run.folder.trim());
    if !run.folder.trim().is_empty() && f.is_dir() {
        return f;
    }
    if let Ok(Some(root)) = shared
        .store()
        .and_then(|s| s.get_project(&run.project))
        .map(|p| p.and_then(|p| p.root))
    {
        let p = PathBuf::from(root);
        if p.is_dir() {
            return p;
        }
    }
    shared.paths.data_dir.clone()
}

/// Start a command step: in the Terminal panel, in the run's folder.
fn start_command(shared: &Arc<Shared>, run: &Run) -> anyhow::Result<()> {
    let step = &run.steps[run.at];
    let mut line = step.text.clone();
    let pc = step.pc.clone();
    if !pc.is_empty() && !step.conda_env.is_empty() {
        anyhow::bail!(
            "conda environments are only known on this PC: put the activate step in the command to run it on {pc}"
        );
    }
    if !step.conda_env.is_empty() {
        let c = forge_core::conda::find().ok_or_else(|| {
            anyhow::anyhow!(
                "this step runs in the conda environment {}, but conda isn't on this PC",
                step.conda_env
            )
        })?;
        line = c.wrap(std::path::Path::new(&step.conda_env), &line);
    }
    let folder = folder_of(shared, run);
    let (id, at, minutes) = (run.id, run.at, step.minutes);
    let source = format!("{} · step {}", run.name, at + 1);
    RUNNING.locked().push((id, at, None));
    let sh = shared.clone();
    tokio::spawn(async move {
        let r = if pc.is_empty() {
            forge_core::commands::run_shown(&folder, &line, minutes, &source).await
        } else {
            match crate::toolkit_api::run_on_pc(&sh, &pc, &line, "", minutes, &source).await {
                Ok((_, done)) => done.await.map_err(anyhow::Error::from),
                Err(e) => Err(e),
            }
        };
        RUNNING.locked().retain(|(r, s, _)| !(*r == id && *s == at));
        let Ok(store) = sh.store() else { return };
        let _ = runbooks::change(&store, id, |run| {
            // Only if the run is still on this step and it still runs.
            if run.at != at || run.results[at].state != "running" {
                return Ok(());
            }
            match &r {
                Ok((code, out, timed_out)) => {
                    let ok = *code == Some(0) && !timed_out;
                    runbooks::finish_step(
                        run,
                        if ok { "done" } else { "failed" },
                        &sh.env.secrets.redact(out),
                        *code,
                    );
                }
                Err(e) => runbooks::finish_step(run, "failed", &format!("{e:#}"), None),
            }
            Ok(())
        });
        sh.wake_runbooks();
    });
    // Note its Terminal panel session once it shows, to stop it with the run.
    let src = format!("{} · step {}", run.name, at + 1);
    tokio::spawn(async move {
        for _ in 0..20 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if let Some(s) = forge_core::live::list()
                .into_iter()
                .find(|i| i.source == src && i.ended.is_none())
            {
                for e in RUNNING.locked().iter_mut() {
                    if e.0 == id && e.1 == at {
                        e.2 = Some(s.id);
                    }
                }
                return;
            }
        }
    });
    Ok(())
}

/// Move one run along: start its step, or see whether its model step has
/// finished. True when it changed.
async fn step_run(shared: &Arc<Shared>, run: &Run) -> anyhow::Result<bool> {
    let store = shared.store()?;
    let Some((step, res)) = run.step() else {
        return Ok(false);
    };
    match (res.state.as_str(), step.kind) {
        ("waiting", Kind::Command) => {
            runbooks::change(&store, run.id, |r| {
                r.results[r.at].state = "running".into();
                r.results[r.at].started = Some(chrono::Utc::now());
                Ok(())
            })?;
            if let Err(e) = start_command(shared, run) {
                runbooks::change(&store, run.id, |r| {
                    runbooks::finish_step(r, "failed", &format!("{e:#}"), None);
                    Ok(())
                })?;
            }
            Ok(true)
        }
        ("waiting", Kind::You) => {
            runbooks::change(&store, run.id, |r| {
                r.results[r.at].state = "needs_you".into();
                r.results[r.at].started = Some(chrono::Utc::now());
                r.state = "needs_you".into();
                Ok(())
            })?;
            shared.add_notice(
                &format!("Runbook {} needs you", run.name),
                &format!("Step {}: {}", run.at + 1, step.text),
                "raising_hand",
            );
            Ok(true)
        }
        ("waiting", Kind::Model) => {
            let project = if run.project.trim().is_empty() {
                "inbox".to_string()
            } else {
                run.project.clone()
            };
            let task = store.add_task(&NewTask {
                project,
                title: format!("{} · step {}", run.name, run.at + 1),
                spec: runbooks::model_ask(run),
                queued: true,
                ..Default::default()
            })?;
            runbooks::change(&store, run.id, |r| {
                r.results[r.at].state = "running".into();
                r.results[r.at].started = Some(chrono::Utc::now());
                r.results[r.at].task_id = Some(task.id);
                Ok(())
            })?;
            shared.wake.notify_one();
            Ok(true)
        }
        ("running", Kind::Model) => {
            let Some(t) = res.task_id.and_then(|id| store.get_task(id).ok().flatten()) else {
                runbooks::change(&store, run.id, |r| {
                    runbooks::finish_step(r, "failed", "Its task is gone.", None);
                    Ok(())
                })?;
                return Ok(true);
            };
            let answer = || {
                store
                    .list_notes(t.id)
                    .unwrap_or_default()
                    .into_iter()
                    .rev()
                    .find(|n| n.author != "you" && !n.body.trim().is_empty())
                    .map(|n| n.body)
                    .unwrap_or_default()
            };
            let state = match t.status {
                TaskStatus::Done => "done",
                TaskStatus::Failed | TaskStatus::Cancelled => "failed",
                _ => return Ok(false),
            };
            let out = answer();
            runbooks::change(&store, run.id, |r| {
                runbooks::finish_step(r, state, &out, None);
                Ok(())
            })?;
            Ok(true)
        }
        ("running", Kind::Command) => {
            // Forge restarted while it ran: the command is gone.
            let known = RUNNING
                .locked()
                .iter()
                .any(|(r, s, _)| *r == run.id && *s == run.at);
            if !known {
                runbooks::change(&store, run.id, |r| {
                    runbooks::finish_step(
                        r,
                        "failed",
                        "Forge stopped while this ran, so it didn't finish. Retry runs it again.",
                        None,
                    );
                    Ok(())
                })?;
                return Ok(true);
            }
            Ok(false)
        }
        _ => Ok(false),
    }
}

/// Move every running run along as far as it goes now.
pub(crate) async fn advance(shared: &Arc<Shared>) {
    for _ in 0..(runbooks::MAX_STEPS + 1) {
        let Ok(list) = shared.store().and_then(|s| runbooks::runs(&s)) else {
            return;
        };
        let mut moved = false;
        for run in list.iter().filter(|r| r.state == "running") {
            match step_run(shared, run).await {
                Ok(m) => moved |= m,
                Err(e) => eprintln!("runbook run {}: {e:#}", run.id),
            }
        }
        if !moved {
            return;
        }
    }
}

/// The loop: every few seconds (sooner when woken), move runs along.
pub(crate) async fn run_runbooks(shared: Arc<Shared>) {
    let mut done_marks: HashSet<i64> = HashSet::new();
    loop {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
            _ = shared.runbook_wake.notified() => {}
        }
        if Arc::strong_count(&shared) == 1 {
            return;
        }
        advance(&shared).await;
        // Say when a run finishes or fails, once.
        if let Ok(list) = shared.store().and_then(|s| runbooks::runs(&s)) {
            for r in &list {
                let fresh = chrono::Utc::now() - r.updated < chrono::Duration::minutes(10);
                if fresh && (r.state == "done" || r.state == "failed") && done_marks.insert(r.id) {
                    if r.state == "done" {
                        shared.add_notice(
                            &format!("Runbook {} finished", r.name),
                            "Every step is done.",
                            "white_check_mark",
                        );
                    } else {
                        shared.add_notice(
                            &format!("Runbook {} stopped at step {}", r.name, r.at + 1),
                            "A step failed. Retry it, skip it or stop the run in Library › Runbooks.",
                            "warning",
                        );
                    }
                }
                if r.state == "failed" && !fresh {
                    done_marks.insert(r.id);
                }
                if r.state == "running" {
                    done_marks.remove(&r.id);
                }
            }
        }
    }
}
