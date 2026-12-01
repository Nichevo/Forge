//! Schedules in the window: list them with their next run in plain words,
//! add one from words such as "every weekday at 7am", pause, resume or
//! delete one. Also "run later" for one task, and quiet hours.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::{Extension, Json};
use chrono::Local;
use forge_core::schedule;
use forge_core::store::{Device, TaskStatus, TaskTemplate};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiResult};
use crate::Shared;

/// Every schedule, with its time in words and when it next runs.
pub async fn list(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let now = chrono::Utc::now();
    let out: Vec<Value> = store
        .list_schedules()?
        .into_iter()
        .map(|s| {
            let next = s
                .enabled
                .then(|| schedule::parse_cron(&s.cron).ok())
                .flatten()
                .and_then(|c| schedule::next_after(&c, now));
            let mut v = json!(s);
            v["when"] = json!(schedule::describe(&s.cron));
            v["next"] = json!(next);
            v["next_local"] =
                json!(next.map(|n| n.with_timezone(&Local).format("%a %d %b %H:%M").to_string()));
            v
        })
        .collect();
    Ok(Json(json!(out)))
}

#[derive(Deserialize)]
pub struct NewSchedule {
    /// A short name; made from the ask when left out.
    #[serde(default)]
    name: String,
    /// "every weekday at 7am", or a five-field cron time.
    when: String,
    /// What Forge is asked each time.
    ask: String,
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    profile: Option<String>,
}

/// What a schedule's words turn into, without saving it: the window shows
/// this so you can confirm.
pub async fn preview(Json(b): Json<Value>) -> ApiResult {
    let when = b["when"].as_str().unwrap_or_default();
    let cron = schedule::from_words(when)?;
    let next = schedule::next_after(&schedule::parse_cron(&cron)?, chrono::Utc::now());
    Ok(Json(json!({
        "cron": cron,
        "when": schedule::describe(&cron),
        "next_local": next.map(|n| n.with_timezone(&Local).format("%a %d %b %H:%M").to_string()),
    })))
}

pub async fn add(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<NewSchedule>,
) -> ApiResult {
    require_local(&device)?;
    let cron = schedule::from_words(&b.when)?;
    if let Some(p) = &b.profile {
        forge_core::permissions::find_profile(&shared.env.config.profiles, p)?;
    }
    let ask = b.ask.trim();
    if ask.is_empty() {
        return Err(anyhow::anyhow!("say what Forge should do each time").into());
    }
    let name = if b.name.trim().is_empty() {
        schedule::name_for(ask)
    } else {
        b.name.trim().to_string()
    };
    let title: String = ask.lines().next().unwrap_or(ask).chars().take(80).collect();
    let store = shared.store()?;
    let id = store.add_schedule(
        &name,
        &cron,
        &TaskTemplate {
            project: b.project.unwrap_or_else(|| "inbox".into()),
            title,
            spec: ask.to_string(),
            profile: b.profile,
            ..Default::default()
        },
    )?;
    Ok(Json(json!({
        "id": id,
        "name": name,
        "cron": cron,
        "when": schedule::describe(&cron),
    })))
}

#[derive(Deserialize)]
pub struct On {
    on: bool,
}

pub async fn set_enabled(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<On>,
) -> ApiResult {
    require_local(&device)?;
    shared.store()?.set_schedule_enabled(&name, b.on)?;
    Ok(Json(json!({"name": name, "enabled": b.on})))
}

pub async fn delete(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    shared.store()?.delete_schedule(&name)?;
    Ok(Json(json!({"deleted": name})))
}

/// Run a schedule now, once, without waiting for its time. Its next
/// regular run stays as it was.
pub async fn run_now(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let s = store
        .list_schedules()?
        .into_iter()
        .find(|s| s.name == name)
        .ok_or_else(|| anyhow::anyhow!("there is no schedule called '{name}'"))?;
    let batch = format!("schedule:{}", s.name);
    if let Some(t) = store.tasks_in_batch(&batch)?.into_iter().find(|t| {
        matches!(
            t.status,
            TaskStatus::Queued | TaskStatus::Running | TaskStatus::Checking
        )
    }) {
        return Err(crate::api::conflict(&format!(
            "its last run (task #{}) has not finished yet; open that task instead",
            t.id
        )));
    }
    let t = &s.template;
    let task = store.add_task(&forge_core::store::NewTask {
        project: t.project.clone(),
        title: t.title.clone(),
        spec: t.spec.clone(),
        kind: t.kind.clone(),
        model: t.model.clone(),
        backend: t.backend.clone(),
        profile: t.profile.clone(),
        queued: true,
        batch: Some(batch),
        ..Default::default()
    })?;
    store.add_note(
        task.id,
        "forge",
        "message",
        &format!("You ran schedule '{}' now, outside its time.", s.name),
    )?;
    shared.wake.notify_one();
    Ok(Json(json!({"schedule": s.name, "task": task.id})))
}

#[derive(Deserialize)]
pub struct Later {
    /// Words such as "tonight" or "in 2 hours"; empty or missing = now.
    #[serde(default)]
    at: Option<String>,
}

/// Start a task later, or (with no time) as soon as there is room.
pub async fn run_later(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<Later>,
) -> ApiResult {
    let at = parse_at(b.at.as_deref())?;
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| anyhow::anyhow!("no task {id}"))?;
    if matches!(task.status, TaskStatus::Running | TaskStatus::Checking) {
        return Err(crate::api::conflict("the task is already running"));
    }
    store.set_not_before(id, at)?;
    if matches!(task.status, TaskStatus::Waiting | TaskStatus::Draft) {
        store.set_task_status(id, TaskStatus::Queued)?;
    }
    shared.set_waiting_reason(id, None);
    shared.wake.notify_one();
    Ok(Json(json!({"task": id, "not_before": at})))
}

/// A start time from words, or None for "now".
pub(crate) fn parse_at(
    text: Option<&str>,
) -> anyhow::Result<Option<chrono::DateTime<chrono::Utc>>> {
    match text.map(str::trim) {
        None | Some("") | Some("now") => Ok(None),
        Some(t) => Ok(Some(schedule::start_time(t, Local::now())?)),
    }
}

/// Quiet hours: nothing new starts in them. "18-23", or empty to clear.
pub async fn set_quiet_hours(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<Value>,
) -> ApiResult {
    require_local(&device)?;
    let spec = b["hours"].as_str().unwrap_or_default().trim().to_string();
    if !spec.is_empty() && schedule::parse_hours(&spec).is_none() {
        return Err(anyhow::anyhow!(
            "give quiet hours as two hours, such as 18-23, or 22-6 over midnight"
        )
        .into());
    }
    shared
        .store()?
        .set_setting("quiet_hours", &Value::String(spec.clone()))?;
    shared.wake.notify_one();
    Ok(Json(json!({"quiet_hours": spec})))
}
