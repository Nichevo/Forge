//! Continue with another: a task carries on as a new task on another model
//! or a coding agent (Claude Code, Codex, Gemini CLI…), in the same folder
//! and branch, with what was done so far (`forge_core::carry_on`).

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use forge_core::carry_on::{carry_on_ask, taker_words, Taker};
use forge_core::permissions::Mode;
use forge_core::store::{Device, TaskStatus};
use forge_core::tools::{delegate_label, DelegateConfig};
use serde_json::json;

use crate::api::{ApiError, ApiResult};
use crate::review_api::not_while_running;
use crate::Shared;

/// The coding agents on this PC that can take a task over.
pub async fn choices(State(shared): State<Arc<Shared>>) -> ApiResult {
    let agents: Vec<_> = DelegateConfig::available(&shared.env.config.delegates)
        .iter()
        .map(|d| json!({"name": d.name, "label": delegate_label(&d.name)}))
        .collect();
    Ok(Json(json!({ "agents": agents })))
}

#[derive(serde::Deserialize, Default)]
pub struct CarryOn {
    /// A model to take over; unset keeps the task's own.
    #[serde(default)]
    model: Option<String>,
    /// A coding agent to do the work, driven by the model.
    #[serde(default)]
    agent: Option<String>,
    /// Why you're handing it over; the new task is told.
    #[serde(default)]
    note: String,
}

fn bad(msg: &str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}

/// A trimmed, non-empty value.
pub(crate) fn clean(s: &Option<String>) -> Option<String> {
    s.as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(String::from)
}

/// Who takes the work: a coding agent installed here, else a model.
pub(crate) fn taker_from(
    shared: &Shared,
    model: Option<String>,
    agent: Option<String>,
) -> Result<Taker, ApiError> {
    match (agent, model) {
        (Some(a), _) => {
            let known = DelegateConfig::available(&shared.env.config.delegates)
                .iter()
                .any(|d| d.name == a);
            if !known {
                return Err(bad(&format!(
                    "{} isn't installed on this PC (or isn't in [[delegates]]); install it, then try again",
                    delegate_label(&a)
                )));
            }
            Ok(Taker::Agent(a))
        }
        (None, Some(m)) => Ok(Taker::Model(m)),
        (None, None) => Err(bad("pick a model or a coding agent")),
    }
}

/// The profile the new task runs with. A coding agent is a command: the
/// task needs a profile that may run them (asking you first), else it gets
/// the coder one.
pub(crate) fn profile_for(
    shared: &Shared,
    task: &forge_core::store::Task,
    taker: &Taker,
) -> Option<String> {
    if matches!(taker, Taker::Agent(_)) {
        let shell_off = shared
            .env
            .profile_for(task)
            .map(|p| p.shell == Mode::Off)
            .unwrap_or(true);
        if shell_off {
            return Some("coder".into());
        }
    }
    task.profile.clone()
}

/// Hand the task to another model or coding agent. The new task works in
/// this one's folder and branch, so nothing done so far is lost; this one
/// is stopped if it was still waiting, and says where the work went.
pub async fn carry_on(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    body: Option<Json<CarryOn>>,
) -> ApiResult {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    not_while_running(&shared, id)?;
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if task.epic_id.is_some() {
        return Err(bad(
            "this is a step of an epic: change its model on the epic's page instead",
        ));
    }
    if matches!(task.status, TaskStatus::Running | TaskStatus::Checking) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "it is still working: stop it first".into(),
        ));
    }
    let model = clean(&b.model);
    let taker = taker_from(&shared, model.clone(), clean(&b.agent))?;
    let profile = profile_for(&shared, &task, &taker);
    let runs = store.list_runs(Some(id))?;
    let notes = store.list_notes(id)?;
    let spec = carry_on_ask(&task, &runs, &notes, &taker, &b.note);
    let new = store.add_task(&forge_core::store::NewTask {
        project: task.project.clone(),
        title: task.title.clone(),
        spec,
        kind: Some(task.kind.clone()),
        model: model.or(task.model.clone()),
        backend: task.backend.clone().filter(|b| b != "you"),
        profile,
        reviewer: task.reviewer.clone(),
        queued: false,
        role: task.role.clone(),
        after_task: None,
        batch: None,
        epic_id: None,
        covers: Vec::new(),
        sandbox: task.sandbox.clone(),
        wait_for: Vec::new(),
        milestone: None,
    })?;
    // Same folder and branch: the work so far carries on.
    let folder = task
        .workspace
        .as_deref()
        .filter(|w| std::path::Path::new(w).is_dir());
    if let Some(w) = folder {
        store.set_task_workspace(new.id, w, task.branch.as_deref())?;
    }
    for n in notes.iter().filter(|n| n.kind == "attachment") {
        store.add_note(new.id, &n.author, "attachment", &n.body)?;
    }
    let who = taker_words(&taker);
    store.add_note(
        new.id,
        "forge",
        "message",
        &format!(
            "Carries on from task #{id} with {who}{}.",
            if folder.is_some() {
                ", in the same folder"
            } else {
                ""
            }
        ),
    )?;
    if !task.status.is_finished() {
        store.set_task_status(id, TaskStatus::Cancelled)?;
    }
    store.add_note(
        id,
        &device.name,
        "message",
        &format!("Handed over to {who} as task #{}.", new.id),
    )?;
    store.set_task_status(new.id, TaskStatus::Queued)?;
    drop(store);
    shared.set_waiting_reason(id, None);
    shared.wake.notify_one();
    Ok(Json(json!({"task": new.id, "who": who})))
}
