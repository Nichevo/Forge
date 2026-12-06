//! Answer scores in the window: the review model's settings, the quality
//! view on the Models page, a task's scores, and the loop that scores
//! answers in the background (see `forge_core::grading`).

use forge_core::Locked;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::Utc;
use forge_core::backend::BackendKind;
use forge_core::grading::{self, GradingSettings};
use serde::Deserialize;
use serde_json::json;

use crate::api::{ApiError, ApiResult};
use crate::Shared;

/// The settings, and the backends and models a review model can be.
pub async fn settings(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let cfg = &shared.env.config;
    let s = grading::load(&store)?;
    let backends: Vec<_> = cfg
        .backends
        .iter()
        .filter(|b| b.kind != BackendKind::Human)
        .map(|b| {
            json!({
                "name": b.name,
                "cloud": b.cloud,
                "default_model": forge_core::cloud::default_model_for(b),
            })
        })
        .collect();
    let models: Vec<_> = store
        .list_models(None)?
        .into_iter()
        .map(|m| json!({"backend": m.backend, "name": m.name}))
        .collect();
    let spend = forge_core::cloud::summary(&store, &cfg.cloud)?;
    // How each review model did on plainly bad answers, and why one may not judge.
    let tests: Vec<_> = forge_core::judge::load(&store)?
        .into_values()
        .map(|c| {
            json!({"model": c.model, "bad_avg": c.bad_avg, "at": c.at, "too_kind": c.too_kind(),
            "fresh": c.fresh(Utc::now())})
        })
        .collect();
    Ok(Json(json!({
        "judge_tests": tests,
        "too_kind_above": forge_core::judge::TOO_KIND,
        "settings": s,
        "defaults": grading::default_criteria(),
        "backends": backends,
        "models": models,
        "spend": spend,
    })))
}

pub async fn save_settings(
    State(shared): State<Arc<Shared>>,
    Json(s): Json<GradingSettings>,
) -> ApiResult {
    let store = shared.store()?;
    let saved = grading::save(&store, &shared.env.config, &s)?;
    Ok(Json(json!({"settings": saved})))
}

#[derive(Deserialize)]
pub struct QualityQuery {
    #[serde(default = "thirty")]
    days: i64,
    skill: Option<String>,
}

fn thirty() -> i64 {
    30
}

/// Scores, cost and speed per model, and each trial and bake-off.
pub async fn quality(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<QualityQuery>,
) -> ApiResult {
    let store = shared.store()?;
    let since = Utc::now() - chrono::Duration::days(q.days.clamp(1, 3650));
    let skill = q.skill.as_deref().filter(|s| !s.is_empty() && *s != "all");
    let quality = grading::quality(&store, &shared.env.config, since, skill)?;
    Ok(Json(json!(quality)))
}

#[derive(Deserialize)]
pub struct Past {
    #[serde(default = "thirty")]
    days: i64,
    #[serde(default = "fifty")]
    limit: usize,
}

fn fifty() -> usize {
    50
}

/// Score past answers: queue unscored ones for the background loop.
pub async fn score_past(State(shared): State<Arc<Shared>>, Json(b): Json<Past>) -> ApiResult {
    let store = shared.store()?;
    let s = grading::load(&store)?;
    if !s.on() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Pick a review model under Settings > Scoring answers first.".into(),
        ));
    }
    let queued = grading::queue_past(&store, b.days, b.limit.clamp(1, 500))?;
    Ok(Json(json!({"queued": queued})))
}

/// A task's scores, and the same task done by other models.
pub async fn task_scores(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    let grades = store.grades_for_task(id)?;
    let siblings = grading::same_task(&store, id)?;
    let s = grading::load(&store)?;
    let currency = forge_core::costs::effective(&store, &shared.env.config.costs)?;
    Ok(Json(json!({
        "grades": grades,
        "siblings": siblings,
        "on": s.on(),
        "criteria": s.criteria,
        "per_usd": currency.per_usd,
        "currency": currency.currency,
        "scoring": shared.scoring.locked().iter().copied().collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct ScoreNow {
    backend: Option<String>,
    model: Option<String>,
}

/// Score one run's answer now, with the settings' review model or one you
/// pick.
pub async fn score_now(
    State(shared): State<Arc<Shared>>,
    Path(run_id): Path<i64>,
    Json(b): Json<ScoreNow>,
) -> ApiResult {
    if !shared.scoring.locked().insert(run_id) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "This answer is being scored now; wait a moment.".into(),
        ));
    }
    let wanted = b
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| {
            let backend = b
                .backend
                .clone()
                .filter(|b| !b.trim().is_empty())
                .or_else(|| shared.env.config.pick(None).ok().map(|b| b.name.clone()))
                .unwrap_or_default();
            (backend, m.to_string())
        });
    let result = grading::score_run(
        &shared.paths.db,
        &shared.env.config,
        &shared.env.secrets,
        run_id,
        wanted.as_ref().map(|(b, m)| (b.as_str(), m.as_str())),
    )
    .await;
    shared.scoring.locked().remove(&run_id);
    let g = result?;
    Ok(Json(json!({"grade": g})))
}

#[derive(Deserialize)]
pub struct YourScore {
    score: f64,
    #[serde(default)]
    reason: String,
}

/// Your own score for an answer; it counts over the review model's.
pub async fn your_score(
    State(shared): State<Arc<Shared>>,
    Path(run_id): Path<i64>,
    Json(b): Json<YourScore>,
) -> ApiResult {
    let g = grading::your_score(&shared.store()?, run_id, b.score, &b.reason)?;
    Ok(Json(json!({"grade": g})))
}

/// Score answers in the background: those you asked for, then trials,
/// bake-offs, A/B tests and Try Forge asks (as Settings say). A local
/// review model waits until no task is running and Forge is not stepping
/// aside, so scoring never competes with real work for the GPU.
pub(crate) async fn run_scoring(shared: Arc<Shared>) {
    tokio::time::sleep(Duration::from_secs(20)).await;
    let mut said_trials: HashSet<String> = HashSet::new();
    loop {
        if let Err(e) = score_some(&shared, &mut said_trials).await {
            shared.error("scoring answers", &e);
        }
        tokio::time::sleep(Duration::from_secs(45)).await;
        if Arc::strong_count(&shared) == 1 {
            return;
        }
    }
}

/// Score up to three due answers.
async fn score_some(shared: &Shared, said: &mut HashSet<String>) -> anyhow::Result<()> {
    if *shared.on_hold.locked() {
        return Ok(());
    }
    let cfg = &shared.env.config;
    let (due, settings) = {
        let store = shared.store()?;
        let s = grading::load(&store)?;
        if !s.on() {
            return Ok(());
        }
        (grading::due(&store, cfg, &s)?, s)
    };
    let mut done = 0;
    for run in due {
        if done >= 3 {
            break;
        }
        let judge = {
            let store = shared.store()?;
            match grading::pick_judge(cfg, &settings, &store, &run.model, None) {
                Ok(j) => j,
                // No review model can take this one now (the cap, or it
                // would score itself); try again later.
                Err(_) => continue,
            }
        };
        if !judge.cloud {
            let busy =
                !shared.running.locked().is_empty() || shared.stepping_aside.locked().is_some();
            if busy {
                continue;
            }
        }
        if !shared.scoring.locked().insert(run.id) {
            continue;
        }
        let result =
            grading::score_run(&shared.paths.db, cfg, &shared.env.secrets, run.id, None).await;
        shared.scoring.locked().remove(&run.id);
        done += 1;
        if let Err(e) = result {
            let p = forge_core::problems::NewProblem::new(
                forge_core::problems::Level::Warning,
                "scoring",
                format!("Could not score the answer of task {}", run.task_id),
            )
            .task(run.task_id, Some(run.id))
            .detail(format!(
                "{e:#}\n\nScore it again from the task's page once the review model is reachable."
            ));
            shared.problem(p);
            continue;
        }
        // A trial or bake-off whose answers are now all scored: one notice.
        let batch = {
            let store = shared.store()?;
            store.get_task(run.task_id)?.and_then(|t| t.batch)
        };
        if let Some(batch) = batch.filter(|b| b.starts_with("trial-") || b.starts_with("bakeoff-"))
        {
            if said.contains(&batch) {
                continue;
            }
            let line = grading::test_summary(&shared.store()?, cfg, &batch)?;
            if let Some(line) = line {
                said.insert(batch.clone());
                let what = if batch.starts_with("trial-") {
                    "Trial scored"
                } else {
                    "Bake-off scored"
                };
                shared
                    .notify(
                        what,
                        &format!("{line} See Models > Compare quality."),
                        "bar_chart",
                    )
                    .await;
            }
        }
    }
    Ok(())
}

/// Test the review model (or the second choice) on plainly bad answers now.
pub async fn test_judge(State(shared): State<Arc<Shared>>) -> ApiResult {
    let picked = {
        let store = shared.store()?;
        let s = grading::load(&store)?;
        let picked: Vec<grading::Judge> = [
            (s.backend.clone(), s.model.clone()),
            (s.second_backend.clone(), s.second_model.clone()),
        ]
        .into_iter()
        .filter_map(|(b, m)| {
            let m = m.filter(|m| !m.trim().is_empty())?;
            let b = b.or_else(|| shared.env.config.pick(None).ok().map(|x| x.name.clone()))?;
            let cloud = shared.env.config.find(&b)?.cloud;
            Some(grading::Judge {
                backend: b,
                model: m,
                cloud,
            })
        })
        .collect();
        picked
    };
    if picked.is_empty() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "pick a review model first, under Review model".into(),
        ));
    }
    let mut out = Vec::new();
    for j in picked {
        let c = forge_core::judge::calibrate(
            &shared.paths.db,
            &shared.env.config,
            &shared.env.secrets,
            &j,
        )
        .await
        .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, format!("{}: {e:#}", j.model)))?;
        out.push(json!({"model": c.model, "bad_avg": c.bad_avg, "too_kind": c.too_kind()}));
    }
    Ok(Json(json!({"tests": out})))
}
