//! Phase 3 calls: epics the planner splits, versioned prompts, sending a
//! task to the cloud, cloud spend, the morning report, stepping aside and
//! the failure log.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use chrono::{Duration, Utc};
use forge_core::store::{Device, TaskStatus};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

#[derive(Deserialize)]
pub struct NewEpic {
    goal: String,
    #[serde(default = "inbox")]
    project: String,
    #[serde(default)]
    spec: String,
    /// Backend for the planning step.
    on: Option<String>,
    /// Model for the planning step; the router picks if unset.
    model: Option<String>,
}

fn inbox() -> String {
    "inbox".into()
}

pub async fn add_epic(State(shared): State<Arc<Shared>>, Json(b): Json<NewEpic>) -> ApiResult {
    let cfg = &shared.env.config;
    if let Some(on) = &b.on {
        cfg.pick(Some(on))?;
    }
    let store = shared.store()?;
    let (epic, task) = forge_core::planner::start(
        &store, &cfg.roles, &b.project, &b.goal, &b.spec, b.on, b.model, true,
    )?;
    shared.wake.notify_one();
    Ok(Json(json!({"epic": epic, "task": task})))
}

pub async fn list_epics(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let mut out = Vec::new();
    for e in store.list_epics()? {
        let c = forge_core::planner::coverage(&store, e.id)?;
        out.push(json!({
            "id": e.id,
            "goal": e.goal,
            "project": e.project,
            "created_at": e.created_at,
            "status": c.status,
            "done": c.done,
            "total": c.total,
            "requirements": c.requirements.len(),
            "requirements_met": c.requirements.iter().filter(|r| r.met).count(),
        }));
    }
    Ok(Json(json!(out)))
}

pub async fn get_epic(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    if store.get_epic(id)?.is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, format!("no epic {id}")));
    }
    Ok(Json(json!(forge_core::planner::coverage(&store, id)?)))
}

pub async fn prompts(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let mut out = Vec::new();
    for (name, _, about) in forge_core::prompts::BUILT_IN {
        let now = forge_core::prompts::current(&store, name)?;
        out.push(json!({
            "name": name,
            "about": about,
            "version": now.version,
            "text": now.text,
            "versions": store.prompt_versions(name)?,
        }));
    }
    Ok(Json(json!(out)))
}

#[derive(Deserialize)]
pub struct SavePrompt {
    body: String,
    #[serde(default)]
    note: String,
}

/// Prompts steer every model, so only this PC changes them.
pub async fn save_prompt(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<SavePrompt>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let v = forge_core::prompts::save(&store, &name, &b.body, &b.note)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({"name": name, "version": v})))
}

#[derive(Deserialize)]
pub struct Restore {
    version: i64,
}

pub async fn restore_prompt(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<Restore>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let v = forge_core::prompts::restore(&store, &name, b.version)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({"name": name, "version": v})))
}

/// Send a task to the cloud model now, within the spend caps.
pub async fn escalate(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if matches!(task.status, TaskStatus::Running | TaskStatus::Checking) {
        return Err(crate::api::conflict("the task is running; stop it first"));
    }
    let (to, model) = forge_core::cloud::escalation(&shared.env.config, &store, &task)
        .map_err(|why| ApiError(StatusCode::BAD_REQUEST, why))?;
    store.route_task(id, &to, &model)?;
    store.add_note(id, "you", "message", &format!("Sent to {model} on {to}."))?;
    store.set_task_status(id, TaskStatus::Queued)?;
    shared.wake.notify_one();
    Ok(Json(json!({"task": id, "backend": to, "model": model})))
}

pub async fn spend(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let cfg = &shared.env.config.cloud;
    Ok(Json(json!({
        "summary": forge_core::cloud::summary(&store, cfg)?,
        "backend": cfg.backend,
        "model": cfg.model,
        "escalate_after_handbacks": cfg.escalate_after_handbacks,
    })))
}

#[derive(Deserialize)]
pub struct ReportQuery {
    hours: Option<i64>,
}

/// The morning report for the last `hours` (default: since the last one,
/// or a day).
pub async fn report(State(shared): State<Arc<Shared>>, Query(q): Query<ReportQuery>) -> ApiResult {
    let since = match q.hours {
        Some(h) => Utc::now() - Duration::hours(h.clamp(1, 24 * 31)),
        None => crate::worker::last_report(&shared.paths.data_dir)
            .unwrap_or_else(|| Utc::now() - Duration::hours(24)),
    };
    let store = shared.store()?;
    let r = forge_core::report::gather(&store, &shared.env.config, since)?;
    let markdown = r.markdown();
    let mut v: Value = json!(r);
    v["markdown"] = json!(markdown);
    Ok(Json(v))
}

/// What Forge is stepping aside for, the programs it always steps aside
/// for, and the busiest other programs now.
pub async fn step_aside(State(shared): State<Arc<Shared>>) -> ApiResult {
    let limits = &shared.env.config.limits;
    Ok(Json(json!({
        "now": *shared.stepping_aside.lock().unwrap(),
        "enabled": limits.step_aside,
        "list": *shared.step_aside_list.lock().unwrap(),
        "from_config": limits.step_aside_for,
        "others": shared.reading().map(|r| r.others),
    })))
}

#[derive(Deserialize)]
pub struct StepAsideList {
    list: Vec<String>,
}

pub async fn set_step_aside(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<StepAsideList>,
) -> ApiResult {
    require_local(&device)?;
    let mut list: Vec<String> = b
        .list
        .iter()
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty() && n.len() <= 100)
        .collect();
    list.sort_by_key(|n| n.to_ascii_lowercase());
    list.dedup_by_key(|n| n.to_ascii_lowercase());
    list.truncate(50);
    shared
        .store()?
        .set_setting("step_aside_for", &json!(list))?;
    *shared.step_aside_list.lock().unwrap() = list.clone();
    Ok(Json(json!({"list": list})))
}

#[derive(Deserialize)]
pub struct ProblemsQuery {
    #[serde(default)]
    all: bool,
}

/// The failure log, newest first. `?all=true` includes problems already seen.
pub async fn problems(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<ProblemsQuery>,
) -> ApiResult {
    let store = shared.store()?;
    Ok(Json(json!({
        "problems": store.list_problems(200, q.all)?,
        "unseen": store.unseen_problems()?,
    })))
}

pub async fn problems_seen(State(shared): State<Arc<Shared>>) -> ApiResult {
    shared.store()?.mark_problems_seen()?;
    Ok(Json(json!({"unseen": 0})))
}

/// Everything useful for working out a problem, with secrets, your user
/// name, home folder and email addresses taken out. Only this PC may ask,
/// since it includes the service's log.
pub async fn diagnostics(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let running: Vec<_> = shared
        .running
        .lock()
        .unwrap()
        .values()
        .map(|(t, _)| t.snapshot())
        .collect();
    let live = json!({
        "running": running,
        "waiting_reasons": *shared.waiting_reasons.lock().unwrap(),
        "pc": shared.pc_now(),
        "others": shared.reading().map(|r| r.others),
    });
    let text = forge_core::problems::diagnostics(&store, &shared.env, live)?;
    Ok(Json(json!({"text": text})))
}

#[derive(Deserialize)]
pub struct CostsQuery {
    days: Option<i64>,
}

/// Tokens, time and cost per model, and what the cloud would have charged.
pub async fn costs(State(shared): State<Arc<Shared>>, Query(q): Query<CostsQuery>) -> ApiResult {
    let since = Utc::now() - Duration::days(q.days.unwrap_or(30).clamp(1, 3650));
    let store = shared.store()?;
    Ok(Json(json!(forge_core::costs::report(
        &store,
        &shared.env.config,
        since
    )?)))
}

#[derive(Deserialize)]
pub struct CostSettings {
    electricity_per_kwh: f64,
    currency: String,
    per_usd: f64,
    #[serde(default)]
    compare: Vec<String>,
}

/// Your electricity rate and currency. Only this PC changes them.
pub async fn save_cost_settings(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<CostSettings>,
) -> ApiResult {
    require_local(&device)?;
    let currency = b.currency.trim().to_ascii_uppercase();
    if !(0.0..=100.0).contains(&b.electricity_per_kwh) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "the electricity rate should be per kWh, between 0 and 100".into(),
        ));
    }
    if !(b.per_usd > 0.0 && b.per_usd < 100_000.0) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "how much one US dollar buys must be more than 0".into(),
        ));
    }
    if currency.is_empty()
        || currency.len() > 5
        || !currency.chars().all(|c| c.is_ascii_alphabetic())
    {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "the currency should be a code such as NZD".into(),
        ));
    }
    let compare: Vec<String> = b
        .compare
        .iter()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty() && m.len() <= 100)
        .take(8)
        .collect();
    let mut saved = json!({
        "electricity_per_kwh": b.electricity_per_kwh,
        "currency": currency,
        "per_usd": b.per_usd,
    });
    if !compare.is_empty() {
        saved["compare"] = json!(compare);
    }
    let store = shared.store()?;
    store.set_setting("costs", &saved)?;
    Ok(Json(json!(forge_core::costs::effective(
        &store,
        &shared.env.config.costs
    )?)))
}
