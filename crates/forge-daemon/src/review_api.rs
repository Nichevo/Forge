//! Reviewing a task's changes before they reach your copy of the project:
//! the files it changed with their diff, then merge or throw them away.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use forge_core::store::{Device, Task};
use forge_core::workspace;
use serde_json::json;

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

/// The task, its project's repository and its branch, or why it has none.
fn locate(shared: &Shared, id: i64) -> Result<(Task, Option<(PathBuf, String)>), ApiError> {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    let root = store
        .get_project(&task.project)?
        .and_then(|p| p.root)
        .map(PathBuf::from);
    let found = match (root, task.branch.clone()) {
        (Some(root), Some(branch)) => Some((root, branch)),
        _ => None,
    };
    Ok((task, found))
}

fn worktree(task: &Task) -> Option<PathBuf> {
    task.workspace.as_deref().map(PathBuf::from)
}

fn not_while_running(shared: &Shared, id: i64) -> Result<(), ApiError> {
    if shared.running.lock().unwrap().contains_key(&id) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the task is running; wait for it to finish or stop it first".into(),
        ));
    }
    Ok(())
}

/// What the task changed.
pub async fn changes(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let (task, found) = locate(&shared, id)?;
    let Some((repo, branch)) = found else {
        return Ok(Json(json!({
            "available": false,
            "folder": task.workspace,
            "why": "This task's project is not a git repository, so its work is in its folder rather than on a branch.",
        })));
    };
    let wt = worktree(&task);
    match workspace::changes(&repo, &branch, wt.as_deref()).await {
        Ok(c) => Ok(Json(json!({"available": true, "changes": c}))),
        Err(e) => Ok(Json(json!({
            "available": false,
            "folder": task.workspace,
            "why": format!("{e:#}"),
        }))),
    }
}

/// Merge the task's work into your branch.
pub async fn accept(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
) -> ApiResult {
    require_local(&device)?;
    not_while_running(&shared, id)?;
    let (task, found) = locate(&shared, id)?;
    let (repo, branch) = found.ok_or_else(|| {
        ApiError(
            StatusCode::BAD_REQUEST,
            "this task has no branch to merge".into(),
        )
    })?;
    let message = format!("Forge task {}: {}", task.id, task.title);
    let said = workspace::accept(&repo, &branch, worktree(&task).as_deref(), &message)
        .await
        .map_err(|e| ApiError(StatusCode::CONFLICT, format!("{e:#}")))?;
    shared.store()?.add_note(
        id,
        &device.name,
        "message",
        &format!("Reviewed and merged. {said}"),
    )?;
    Ok(Json(json!({"merged": true, "message": said})))
}

/// Throw the task's work away: its folder and its branch.
pub async fn discard(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
) -> ApiResult {
    require_local(&device)?;
    not_while_running(&shared, id)?;
    let (task, found) = locate(&shared, id)?;
    let (repo, branch) = found.ok_or_else(|| {
        ApiError(
            StatusCode::BAD_REQUEST,
            "this task has no branch to throw away".into(),
        )
    })?;
    workspace::discard(&repo, &branch, worktree(&task).as_deref())
        .await
        .map_err(|e| ApiError(StatusCode::CONFLICT, format!("{e:#}")))?;
    shared.store()?.add_note(
        id,
        &device.name,
        "message",
        &format!("Changes thrown away: branch {branch} deleted."),
    )?;
    Ok(Json(json!({"discarded": true})))
}
