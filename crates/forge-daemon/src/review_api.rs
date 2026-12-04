//! Reviewing a task's changes before they reach your copy of the project:
//! the files it changed with their diff, then merge or throw them away.

use forge_core::Locked;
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
    // Its epic's space, else its project's folder.
    let root = forge_core::space::root_for(&store, &shared.paths.data_dir, &task)?;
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
    if shared.running.locked().contains_key(&id) {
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
        Ok(c) => Ok(Json(json!({
            "available": true,
            "changes": c,
            "github": workspace::origin_on_github(&repo).await,
        }))),
        Err(e) => Ok(Json(json!({
            "available": false,
            "folder": task.workspace,
            "why": format!("{e:#}"),
        }))),
    }
}

#[derive(serde::Deserialize, Default)]
pub struct MergeHow {
    /// One commit on your branch instead of the task's own commits.
    #[serde(default)]
    squash: bool,
}

/// Merge the task's work into your branch.
pub async fn accept(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    body: Option<Json<MergeHow>>,
) -> ApiResult {
    let squash = body.map(|Json(b)| b.squash).unwrap_or_default();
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
    let said = workspace::accept(&repo, &branch, worktree(&task).as_deref(), &message, squash)
        .await
        .map_err(|e| ApiError(StatusCode::CONFLICT, format!("{e:#}")))?;
    shared.store()?.add_note(
        id,
        &device.name,
        "message",
        &format!("Reviewed and merged. {said}"),
    )?;
    Ok(Json(
        json!({"merged": true, "squashed": squash, "message": said}),
    ))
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

/// Push the task's branch to GitHub and open a pull request for it. The
/// GitHub CLI is used if it is signed in, else the `github` secret, else
/// GitHub's page to finish it is given back.
pub async fn pull_request(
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
            "this task has no branch to open a pull request for".into(),
        )
    })?;
    let store = shared.store()?;
    let summary = store
        .list_runs(Some(id))?
        .into_iter()
        .find(|r| !r.output.trim().is_empty())
        .map(|r| forge_core::tools::truncate_middle(r.output.trim(), 3000))
        .unwrap_or_default();
    let mut body = format!("Made by Forge, task {}.\n", task.id);
    if !task.spec.trim().is_empty() && task.spec.trim() != task.title.trim() {
        body.push_str(&format!("\n## Task\n\n{}\n", task.spec.trim()));
    }
    if !summary.is_empty() {
        body.push_str(&format!("\n## What it did\n\n{summary}\n"));
    }
    let body = shared.env.secrets.redact(&body);
    let token = shared.env.secrets.get("github").ok().map(|(v, _)| v);
    let pr = workspace::open_pull_request(
        &repo,
        &branch,
        worktree(&task).as_deref(),
        &task.title,
        &body,
        token.as_deref(),
    )
    .await
    .map_err(|e| ApiError(StatusCode::CONFLICT, format!("{e:#}")))?;
    store.add_note(
        id,
        &device.name,
        "message",
        &if pr.how == "link" {
            format!("Pushed {branch}; open the pull request at {}", pr.url)
        } else {
            format!("Opened a pull request into {}: {}", pr.base, pr.url)
        },
    )?;
    Ok(Json(json!(pr)))
}

/// What a task changed in a folder without git, from its snapshot.
pub async fn snapshot(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let data = &shared.paths.data_dir;
    if !forge_core::snapshot::exists(data, id) {
        return Ok(Json(json!({"exists": false})));
    }
    let s = forge_core::snapshot::Snapshot::open(data, id, std::path::Path::new(""))
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    let (changes, partial, root) = tokio::task::spawn_blocking(move || {
        (
            s.changes(),
            s.partial(),
            s.root().to_string_lossy().to_string(),
        )
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(
        json!({"exists": true, "folder": root, "changes": changes, "partial": partial}),
    ))
}

/// Put a folder without git back as it was before the task.
pub async fn undo_snapshot(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
) -> ApiResult {
    require_local(&device)?;
    not_while_running(&shared, id)?;
    let data = shared.paths.data_dir.clone();
    if !forge_core::snapshot::exists(&data, id) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "this task has no changes kept to undo".into(),
        ));
    }
    let done = tokio::task::spawn_blocking(move || {
        forge_core::snapshot::Snapshot::open(&data, id, std::path::Path::new(""))?.undo()
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| ApiError(StatusCode::CONFLICT, format!("{e:#}")))?;
    shared.store()?.add_note(
        id,
        &device.name,
        "message",
        &format!(
            "Changes undone: {} file(s) put back, {} added file(s) removed.",
            done.restored, done.removed
        ),
    )?;
    Ok(Json(json!({"undone": done})))
}
