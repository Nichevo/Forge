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
use serde_json::{json, Value};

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
            json!({"passed": r.passed(), "passed_every": r.passed_every(), "repeats": r.repeats,
                   "version": r.bench_version, "judged": r.judged(), "total": r.outcomes.len(),
                   "done": r.done(), "summary": bench::summary(&r), "round": r})
        })
        .collect();
    let trend: Vec<serde_json::Value> = bench::trend(&store)?
        .into_iter()
        .map(|(at, passed, judged, label)| {
            json!({"at": at, "passed": passed, "judged": judged, "label": label})
        })
        .collect();
    let list = bench::tasks(&store)?;
    let settings = bench::settings(&store)?;
    let models = crate::lineup_api::installed(&store)?;
    Ok(Json(json!({
        "mode": settings.mode(),
        "next": next_text(&shared, &store, &settings, &models)?,
        "verdicts": forge_core::verdict::all(&store, &models)?,
        "promotions": forge_core::lineup::promotions(&forge_core::lineup::load(&store)?),
        "settings": settings,
        "version": bench::version_of(&list),
        "joining": list.iter().filter(|t| t.joining).count(),
        "candidates": bench::candidates(&store, 8)?,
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
    /// The backend that serves it (an SGLang or vLLM server, say). Empty:
    /// the one the model is installed on, else the default.
    #[serde(default)]
    pub backend: Option<String>,
}

/// In plain words, what the bench does next by itself, for the line under
/// its switch.
fn next_text(
    shared: &Shared,
    store: &forge_core::store::Store,
    s: &bench::Settings,
    models: &[forge_core::store::ModelRecord],
) -> anyhow::Result<String> {
    use forge_core::bench::Mode;
    match s.mode() {
        Mode::Off => {
            return Ok("The bench never runs, not even with a button. The answers below stay as they were, with their dates.".into())
        }
        Mode::Manual => {
            return Ok("Nothing runs by itself: no nightly round, no model or tuning trials, no second looks or check-ups. Run bench now still works.".into())
        }
        Mode::On => {}
    }
    let (a, b) = shared.env.config.models.hours();
    let hour = |h: u32| match h {
        0 => "midnight".to_string(),
        12 => "noon".to_string(),
        h if h < 12 => format!("{h} AM"),
        h => format!("{} PM", h - 12),
    };
    let window = format!("between {} and {} while you are away", hour(a), hour(b));
    let mut parts = Vec::new();
    if let Some(r) = bench::rounds(store)?.into_iter().find(|r| !r.done()) {
        parts.push(format!(
            "A round is running now ({}{}).",
            r.label,
            r.model.map(|m| format!(" on {m}")).unwrap_or_default()
        ));
    }
    if s.skipping() {
        parts.push(format!(
            "You skipped tonight: the next round runs tomorrow night {window}."
        ));
    } else if bench::nightly_due(store)? {
        parts.push(format!(
            "Next round tonight {window} ({} run{} of each task).",
            s.nightly_repeats,
            if s.nightly_repeats == 1 { "" } else { "s" }
        ));
    } else {
        parts.push(format!(
            "Tonight's round has run; the next one is tomorrow night {window}."
        ));
    }
    let waiting: Vec<String> = forge_core::scout::load(store)?
        .trials
        .into_iter()
        .filter(|t| t.state == "waiting")
        .map(|t| t.model)
        .collect();
    if !waiting.is_empty() {
        parts.push(format!("Then the scout's trial of {}.", waiting.join(", ")));
    }
    let more: Vec<String> = forge_core::verdict::all(store, models)?
        .into_iter()
        .filter(|v| v.another_round)
        .map(|v| {
            if v.promoted_for.is_empty() {
                format!("a second look at {}", v.model)
            } else {
                format!("a check-up of {}", v.model)
            }
        })
        .collect();
    if !more.is_empty() {
        parts.push(format!("After that: {}.", more.join(", ")));
    }
    Ok(parts.join(" "))
}

/// The backend a model pinned for a round runs on: the one named, else a
/// model only one non-default backend has goes to that backend.
fn backend_for(
    shared: &Shared,
    store: &forge_core::store::Store,
    model: Option<&str>,
    named: Option<String>,
) -> anyhow::Result<Option<String>> {
    if let Some(name) = named {
        if shared.env.config.find(&name).is_none() {
            anyhow::bail!("there is no backend called {name}; pick one from the list");
        }
        return Ok(Some(name));
    }
    let Some(m) = model else { return Ok(None) };
    let on: Vec<String> = store
        .list_models(None)?
        .into_iter()
        .filter(|r| r.name == m)
        .map(|r| r.backend)
        .collect();
    let default = shared.env.config.default_backend.as_deref();
    Ok(
        if !on.is_empty() && !on.iter().any(|b| Some(b.as_str()) == default) {
            on.into_iter().next()
        } else {
            None
        },
    )
}

/// Run the bench now.
pub async fn run_now(State(shared): State<Arc<Shared>>, Json(b): Json<RunBody>) -> ApiResult {
    let model = b.model.filter(|m| !m.trim().is_empty());
    let store = shared.store()?;
    let backend = backend_for(
        &shared,
        &store,
        model.as_deref(),
        b.backend.filter(|s| !s.trim().is_empty()),
    )
    .map_err(|e| crate::api::ApiError(axum::http::StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    let r = bench::start_round(
        &store,
        &shared.paths.data_dir,
        if model.is_some() { "model" } else { "manual" },
        model.as_deref(),
        backend.as_deref(),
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
        "mode": settings.mode(),
        "skip_until": settings.skip_until.filter(|_| settings.skipping()),
    }))
}

pub async fn stop(State(shared): State<Arc<Shared>>, Json(b): Json<StopBody>) -> ApiResult {
    bench::stop_round(&shared.store()?, &b.batch)?;
    Ok(Json(json!({"stopped": true})))
}

#[derive(Deserialize)]
pub struct SettingsBody {
    #[serde(default)]
    pub nightly: Option<bool>,
    /// On, only when you press Run, or off.
    #[serde(default)]
    pub mode: Option<bench::Mode>,
    #[serde(default)]
    pub repeats: Option<u32>,
    #[serde(default)]
    pub nightly_repeats: Option<u32>,
}

/// Change the settings sent; the rest (Skip tonight, the lock) stay.
pub async fn save_settings(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<SettingsBody>,
) -> ApiResult {
    let store = shared.store()?;
    let mut s = bench::settings(&store)?;
    if let Some(n) = b.nightly {
        s.set_mode(if n {
            bench::Mode::On
        } else {
            bench::Mode::Manual
        });
    }
    if let Some(m) = b.mode {
        s.set_mode(m);
    }
    if let Some(r) = b.repeats {
        s.repeats = r.clamp(1, 5);
    }
    if let Some(r) = b.nightly_repeats {
        s.nightly_repeats = r.clamp(1, 5);
    }
    bench::save_settings(&store, &s)?;
    Ok(Json(json!({"settings": s})))
}

#[derive(Deserialize)]
pub struct LockBody {
    pub locked: bool,
}

/// Lock or unlock the bench.
pub async fn lock(State(shared): State<Arc<Shared>>, Json(b): Json<LockBody>) -> ApiResult {
    let s = bench::set_locked(&shared.store()?, b.locked)?;
    Ok(Json(json!({"settings": s})))
}

/// Start a new bench version: tasks waiting to join become active.
pub async fn new_version(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let n = bench::new_version(&store)?;
    let v = bench::version_of(&bench::tasks(&store)?);
    Ok(Json(json!({"joined": n, "version": v})))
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
    // A tuning trial holds the bench until its rounds are done.
    if crate::tuning_api::tick(shared).await? {
        return Ok(());
    }
    let store = shared.store()?;
    if !bench::settings(&store)?.runs_by_itself() || busy(shared) {
        return Ok(());
    }
    if bench::rounds(&store)?.iter().any(|r| !r.done()) {
        return Ok(());
    }
    let due = bench::nightly_due(&store)?;
    drop(store);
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
    let store = shared.store()?;
    if due {
        bench::start_round(&store, &shared.paths.data_dir, "nightly", None, None)?;
        shared.wake.notify_one();
        return Ok(());
    }
    // Tonight's round is done: a second look at a close call, or a
    // promoted model's check-up, one model at a time.
    let models = crate::lineup_api::installed(&store)?;
    if let Some((model, label)) = forge_core::verdict::next_round(&store, &models)? {
        let backend = backend_for(shared, &store, Some(&model), None)?;
        bench::start_round(
            &store,
            &shared.paths.data_dir,
            &label,
            Some(&model),
            backend.as_deref(),
        )?;
        shared.wake.notify_one();
    }
    Ok(())
}

/// Lean tools on or off (see `forge_core::lean`).
pub async fn save_lean(State(shared): State<Arc<Shared>>, Json(body): Json<Value>) -> ApiResult {
    // Only the switch: what you set per tool and the pins stay.
    let store = shared.store()?;
    let mut s = forge_core::lean::load(&store)?;
    if let Some(on) = body.get("on").and_then(Value::as_bool) {
        s.on = on;
    }
    forge_core::lean::save(&store, &s)?;
    Ok(Json(json!({"lean": s})))
}
