//! Model tuning (see `forge_core::tuning`): how each model is asked, its
//! trials on the bench, and the part of the bench loop that runs them.

use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use chrono::Timelike;
use forge_core::tuning::{self, Sampling};
use serde::Deserialize;
use serde_json::json;

use crate::api::ApiResult;
use crate::variety_api::{busy, IDLE_FOR};
use crate::Shared;

/// Every installed model with how it is asked, plus the trials.
pub async fn page(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let set = tuning::all(&store)?;
    let small = tuning::small_windows(&store)?;
    let mut models: Vec<serde_json::Value> = store
        .list_models(None)?
        .into_iter()
        .filter(|m| !m.capabilities.iter().any(|c| c == "embedding"))
        .map(|m| {
            let t = set.get(&m.name).cloned().unwrap_or_default();
            let cloud = shared.env.config.find(&m.backend).is_some_and(|b| b.cloud);
            json!({
                "strong": forge_core::freehand::strong(forge_core::reputation::billions(&m), cloud),
                "model": m.name,
                "backend": m.backend,
                "family": tuning::family(&m.name),
                "family_profile": tuning::family_profile(&m.name),
                "thinks": m.capabilities.iter().any(|c| c == "thinking"),
                "tuning": t,
                "describe": t.describe(),
                "small_window": small.get(&m.name),
                "context_length": m.context_length,
            })
        })
        .collect();
    models.sort_by(|a, b| a["model"].as_str().cmp(&b["model"].as_str()));
    Ok(Json(json!({
        "models": models,
        "trials": tuning::trials(&store)?,
        "freehand": forge_core::freehand::load(&store)?,
        "repeats": forge_core::bench::settings(&store)?.repeats,
        "small_windows": tuning::SMALL_WINDOWS,
        "active": forge_core::bench::tasks(&store)?.iter().filter(|t| t.active).count(),
    })))
}

/// Whether cloud models run freehand.
pub async fn freehand(
    State(shared): State<Arc<Shared>>,
    Json(s): Json<forge_core::freehand::Settings>,
) -> ApiResult {
    forge_core::freehand::save(&shared.store()?, &s)?;
    Ok(Json(json!({"freehand": s})))
}

#[derive(Deserialize)]
pub struct WindowBody {
    pub model: String,
    /// Empty: Forge sizes the window again.
    #[serde(default)]
    pub window: Option<u32>,
}

/// Small-window mode for one model.
pub async fn window(State(shared): State<Arc<Shared>>, Json(b): Json<WindowBody>) -> ApiResult {
    tuning::set_small_window(&shared.store()?, &b.model, b.window)
        .map_err(|e| crate::api::ApiError(axum::http::StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct TrialBody {
    pub model: String,
    /// Run its rounds as soon as the PC is free, not only at night.
    #[serde(default)]
    pub now: bool,
}

/// Queue a tuning trial for a model.
pub async fn trial(State(shared): State<Arc<Shared>>, Json(b): Json<TrialBody>) -> ApiResult {
    let store = shared.store()?;
    let rec = store
        .list_models(None)?
        .into_iter()
        .find(|m| m.name == b.model);
    let thinks = rec
        .as_ref()
        .is_some_and(|m| m.capabilities.iter().any(|c| c == "thinking"));
    // Strong models (cloud, or big local ones) also try freehand.
    let cloud = rec
        .as_ref()
        .is_some_and(|m| shared.env.config.find(&m.backend).is_some_and(|b| b.cloud));
    let strong = forge_core::freehand::strong(
        rec.as_ref().and_then(forge_core::reputation::billions),
        cloud,
    );
    let t = tuning::queue(
        &store,
        &b.model,
        rec.as_ref().map(|m| m.backend.as_str()),
        thinks,
        strong,
        b.now,
    )?;
    shared.wake.notify_one();
    Ok(Json(json!({"trial": t})))
}

/// Stop the running trial.
pub async fn stop(State(shared): State<Arc<Shared>>) -> ApiResult {
    tuning::stop(&shared.store()?)?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct SetBody {
    pub model: String,
    /// Empty: back to the usual, open to trials again.
    #[serde(default)]
    pub sampling: Option<Sampling>,
    #[serde(default)]
    pub keep_thinking: bool,
    #[serde(default)]
    pub freehand: bool,
    #[serde(default)]
    pub own_context: bool,
}

/// Set a model's tuning by hand, or reset it.
pub async fn set(State(shared): State<Arc<Shared>>, Json(b): Json<SetBody>) -> ApiResult {
    let store = shared.store()?;
    match b.sampling {
        Some(s) => {
            let t = tuning::set_by_hand(
                &store,
                &b.model,
                s,
                b.keep_thinking,
                b.freehand,
                b.own_context,
            )?;
            Ok(Json(json!({"tuning": t})))
        }
        None => {
            tuning::reset(&store, &b.model)?;
            Ok(Json(json!({"tuning": tuning::Tuning::default()})))
        }
    }
}

/// The bench loop's tuning part: say how a finished trial went, and start
/// a trial's next round. True when a trial holds the bench, so the nightly
/// round waits.
pub(crate) async fn tick(shared: &Arc<Shared>) -> anyhow::Result<bool> {
    let store = shared.store()?;
    if let Some(said) = tuning::finish(&store)? {
        shared
            .notify(
                "Tuning trial finished",
                &format!("{said} See Models › Bench."),
                "control_knobs",
            )
            .await;
    }
    let Some(now) = tuning::wants_round(&store)? else {
        // A trial whose last round still runs holds the bench too.
        return Ok(tuning::open_trial(&store)?.is_some());
    };
    // The bench's switch: Off holds every trial; Only when I press Run
    // holds the ones waiting for the night.
    let bench = forge_core::bench::settings(&store)?;
    if !bench.may_run() || (!now && !bench.runs_by_itself()) {
        return Ok(false);
    }
    if busy(shared) {
        return Ok(true);
    }
    if !now {
        let night = shared
            .env
            .config
            .models
            .in_trial_hours(chrono::Local::now().hour());
        let away = forge_core::resources::idle_seconds().is_none_or(|s| s >= IDLE_FOR);
        if !(night && away) {
            return Ok(true);
        }
    }
    if tuning::next_round(&store, &shared.paths.data_dir)?.is_some() {
        shared.wake.notify_one();
    }
    Ok(true)
}
