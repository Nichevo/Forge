//! The bench (see `forge_core::bench`): its tasks, rounds and pass rate
//! for the window, and the loop that checks finished bench tasks and runs
//! a round each night while you are away.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::Json;
use chrono::Timelike;
use forge_core::bench::{self, BenchTask, Check};
use serde::Deserialize;
use serde_json::json;

use crate::api::ApiResult;
use crate::variety_api::{busy, IDLE_FOR};
use crate::Shared;

/// Everything the Bench page shows.
pub async fn page(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let tasks: Vec<serde_json::Value> = bench::tasks(&store)?
        .into_iter()
        .map(|t| {
            let checks: Vec<String> = t.checks.iter().map(Check::describe).collect();
            json!({"task": t, "checks": checks})
        })
        .collect();
    let rounds: Vec<serde_json::Value> = bench::rounds(&store)?
        .into_iter()
        .take(12)
        .map(|r| {
            json!({"passed": r.passed(), "judged": r.judged(), "total": r.outcomes.len(),
                   "done": r.done(), "summary": bench::summary(&r), "round": r})
        })
        .collect();
    let trend: Vec<serde_json::Value> = bench::trend(&store)?
        .into_iter()
        .map(|(at, passed, judged, label)| {
            json!({"at": at, "passed": passed, "judged": judged, "label": label})
        })
        .collect();
    Ok(Json(json!({
        "settings": bench::settings(&store)?,
        "tasks": tasks,
        "rounds": rounds,
        "trend": trend,
        "hours": shared.env.config.models.trial_hours,
        "lean": forge_core::lean::load(&store)?,
    })))
}

#[derive(Deserialize, Default)]
pub struct RunBody {
    /// Pin every task to this model; empty: the router chooses.
    #[serde(default)]
    pub model: Option<String>,
}

/// Run the bench now.
pub async fn run_now(State(shared): State<Arc<Shared>>, Json(b): Json<RunBody>) -> ApiResult {
    let model = b.model.filter(|m| !m.trim().is_empty());
    let r = bench::start_round(
        &shared.store()?,
        &shared.paths.data_dir,
        if model.is_some() { "model" } else { "manual" },
        model.as_deref(),
        None,
    )?;
    shared.wake.notify_one();
    Ok(Json(json!({"round": r})))
}

#[derive(Deserialize)]
pub struct StopBody {
    pub batch: String,
}

#[derive(Deserialize)]
pub struct SkipBody {
    pub on: bool,
}

/// Skip tonight's bench and model trial, or take that back.
pub async fn skip(State(shared): State<Arc<Shared>>, Json(b): Json<SkipBody>) -> ApiResult {
    let store = shared.store()?;
    let s = if b.on {
        bench::skip_tonight(&store)?
    } else {
        let mut s = bench::settings(&store)?;
        s.skip_until = None;
        bench::save_settings(&store, &s)?;
        s
    };
    Ok(Json(json!({"settings": s})))
}

/// What runs in the background at night, for the one Background line on
/// the Inbox: the bench round now running (with Stop), a model trial
/// waiting and what for, and the switches (Skip tonight, nightly off).
pub(crate) fn background(shared: &Shared) -> anyhow::Result<serde_json::Value> {
    let store = shared.store()?;
    let settings = bench::settings(&store)?;
    let round = bench::rounds(&store)?.into_iter().find(|r| !r.done());
    let scout = forge_core::scout::load(&store)?;
    let waiting: Vec<String> = scout
        .trials
        .iter()
        .filter(|t| t.state == "waiting")
        .map(|t| t.model.clone())
        .collect();
    let downloading = scout
        .trials
        .iter()
        .find(|t| t.state == "downloading")
        .map(|t| json!({"model": t.model, "progress": t.progress}));
    let waiting_for = if waiting.is_empty() || round.is_some() || downloading.is_some() {
        None
    } else {
        crate::scout_api::waiting_for(shared).ok()
    };
    Ok(json!({
        "round": round.map(|r| json!({
            "batch": r.batch, "label": r.label, "model": r.model,
            "done": r.outcomes.iter().filter(|o| o.settled).count(),
            "total": r.outcomes.len(), "started_at": r.started_at,
        })),
        "downloading": downloading,
        "trials_waiting": waiting,
        "waiting_for": waiting_for,
        "nightly": settings.nightly,
        "skip_until": settings.skip_until.filter(|_| settings.skipping()),
    }))
}

pub async fn stop(State(shared): State<Arc<Shared>>, Json(b): Json<StopBody>) -> ApiResult {
    bench::stop_round(&shared.store()?, &b.batch)?;
    Ok(Json(json!({"stopped": true})))
}

pub async fn save_settings(
    State(shared): State<Arc<Shared>>,
    Json(mut s): Json<bench::Settings>,
) -> ApiResult {
    let store = shared.store()?;
    // The nightly switch leaves "Skip tonight" as it was.
    if s.skip_until.is_none() {
        s.skip_until = bench::settings(&store)?.skip_until;
    }
    bench::save_settings(&store, &s)?;
    Ok(Json(json!({"settings": s})))
}

/// Add or change a bench task.
pub async fn put_task(State(shared): State<Arc<Shared>>, Json(t): Json<BenchTask>) -> ApiResult {
    let t = bench::put_task(&shared.store()?, t)?;
    Ok(Json(json!({"task": t})))
}

#[derive(Deserialize)]
pub struct ActiveBody {
    pub active: bool,
}

pub async fn set_active(
    State(shared): State<Arc<Shared>>,
    Path(key): Path<String>,
    Json(b): Json<ActiveBody>,
) -> ApiResult {
    bench::set_active(&shared.store()?, &key, b.active)?;
    Ok(Json(json!({"active": b.active})))
}

pub async fn remove(State(shared): State<Arc<Shared>>, Path(key): Path<String>) -> ApiResult {
    bench::remove_task(&shared.store()?, &key)?;
    Ok(Json(json!({"removed": key})))
}

#[derive(Deserialize, Default)]
pub struct FromTaskBody {
    #[serde(default)]
    pub checks: Vec<Check>,
}

/// "Add to bench" on a task's page.
pub async fn from_task(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    body: Option<Json<FromTaskBody>>,
) -> ApiResult {
    let checks = body.map(|Json(b)| b.checks).unwrap_or_default();
    let t = bench::from_task(&shared.store()?, id, checks)?;
    Ok(Json(json!({"task": t})))
}

/// Check finished bench tasks every minute; start the nightly round in
/// the night hours (the same as model trials) once nothing runs and you
/// have been away for a while.
pub(crate) async fn run_bench(shared: Arc<Shared>) {
    tokio::time::sleep(Duration::from_secs(60)).await;
    loop {
        if let Err(e) = tick(&shared).await {
            shared.error("the bench", &e);
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
        if Arc::strong_count(&shared) == 1 {
            return;
        }
    }
}

async fn tick(shared: &Arc<Shared>) -> anyhow::Result<()> {
    // Checks may run commands: off the async threads.
    let db = shared.paths.db.clone();
    let finished =
        tokio::task::spawn_blocking(move || bench::settle(&forge_core::store::Store::open(&db)?))
            .await??;
    for r in finished {
        shared
            .notify(
                "Bench round finished",
                &format!("{} See Models › Bench.", bench::summary(&r)),
                "bar_chart",
            )
            .await;
    }
    let due = bench::nightly_due(&shared.store()?)?;
    if !due || busy(shared) {
        return Ok(());
    }
    // A model waiting for its trial takes the night: the trial is scored
    // against the last nightly round, and the nightly round runs the
    // night after. Without this the nightly round filled every night and
    // trials never started.
    let scout = forge_core::scout::load(&shared.store()?)?;
    if scout.on
        && scout
            .trials
            .iter()
            .any(|t| matches!(t.state.as_str(), "waiting" | "downloading"))
    {
        return Ok(());
    }
    if !shared
        .env
        .config
        .models
        .in_trial_hours(chrono::Local::now().hour())
    {
        return Ok(());
    }
    if forge_core::resources::idle_seconds().is_some_and(|s| s < IDLE_FOR) {
        return Ok(());
    }
    bench::start_round(
        &shared.store()?,
        &shared.paths.data_dir,
        "nightly",
        None,
        None,
    )?;
    shared.wake.notify_one();
    Ok(())
}

/// Lean tools on or off (see `forge_core::lean`).
pub async fn save_lean(
    State(shared): State<Arc<Shared>>,
    Json(s): Json<forge_core::lean::Settings>,
) -> ApiResult {
    forge_core::lean::save(&shared.store()?, &s)?;
    Ok(Json(json!({"lean": s})))
}
