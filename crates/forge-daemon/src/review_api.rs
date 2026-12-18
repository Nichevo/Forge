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
pub(crate) fn locate(
    shared: &Shared,
    id: i64,
) -> Result<(Task, Option<(PathBuf, String)>), ApiError> {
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

pub(crate) fn worktree(task: &Task) -> Option<PathBuf> {
    task.workspace.as_deref().map(PathBuf::from)
}

pub(crate) fn not_while_running(shared: &Shared, id: i64) -> Result<(), ApiError> {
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

/// The task's pull request on GitHub: its checks and whether it can merge.
/// `{"pr": null}` when the task has none.
pub async fn pr_status(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let notes = shared.store()?.list_notes(id)?;
    let Some(url) = forge_core::pr_checks::pr_url_in(&notes) else {
        return Ok(Json(json!({"pr": null})));
    };
    let token = shared.env.secrets.get("github").ok().map(|(v, _)| v);
    match forge_core::pr_checks::status(&url, token.as_deref()).await {
        Ok(s) => Ok(Json(json!({"pr": s}))),
        Err(e) => Ok(Json(json!({"pr": {"url": url}, "error": format!("{e:#}")}))),
    }
}

/// Squash-merge the task's pull request on GitHub once its checks pass.
pub async fn pr_merge(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
) -> ApiResult {
    require_local(&device)?;
    let notes = shared.store()?.list_notes(id)?;
    let url = forge_core::pr_checks::pr_url_in(&notes).ok_or_else(|| {
        ApiError(
            StatusCode::BAD_REQUEST,
            "this task has no pull request yet: use Open a pull request first".into(),
        )
    })?;
    let token = shared.env.secrets.get("github").ok().map(|(v, _)| v);
    let said = forge_core::pr_checks::merge(&url, token.as_deref())
        .await
        .map_err(|e| ApiError(StatusCode::CONFLICT, format!("{e:#}")))?;
    shared.store()?.add_note(
        id,
        &device.name,
        "message",
        &format!("Merged the pull request on GitHub: {url} ({said})."),
    )?;
    Ok(Json(json!({"merged": true, "message": said})))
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

#[derive(serde::Deserialize, Default)]
pub struct StartOver {
    /// What you didn't like about this attempt; the fresh one is told.
    #[serde(default)]
    disliked: String,
    /// A different model for the fresh attempt; unset keeps this one's.
    #[serde(default)]
    model: Option<String>,
}

/// The ask a fresh attempt gets: your first ask, what you didn't like, and
/// a line not to build on the binned attempt.
pub fn fresh_ask(task: &Task, disliked: &str) -> String {
    let first = if task.spec.trim().is_empty() {
        task.title.trim()
    } else {
        task.spec.trim()
    };
    let mut out = first.to_string();
    out.push_str(&format!(
        "\n\n(Starting over: an earlier attempt, task #{}, was thrown away",
        task.id
    ));
    if disliked.trim().is_empty() {
        out.push_str(". Begin from scratch; don't look for or reuse that attempt's work.)");
    } else {
        out.push_str(&format!(
            ". What I didn't like about it: {}. Begin from scratch and avoid that; don't look for or reuse that attempt's work.)",
            disliked.trim()
        ));
    }
    out
}

/// Start over clean: throw this attempt's changes away (its branch, or the
/// files it changed in a folder without git), put it in the bin, and run
/// your first ask again as a fresh task with what you didn't like. The
/// binned attempt can be brought back from the bin for 30 days.
pub async fn start_over(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    body: Option<Json<StartOver>>,
) -> ApiResult {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    not_while_running(&shared, id)?;
    let (task, found) = locate(&shared, id)?;
    if task.epic_id.is_some() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "this is a step of an epic: use Go back on the epic's page to redo it".into(),
        ));
    }
    if matches!(
        task.status,
        forge_core::store::TaskStatus::Running | forge_core::store::TaskStatus::Checking
    ) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "it is still working: stop it first".into(),
        ));
    }
    let data = shared.paths.data_dir.clone();
    // The id from the task's own record, not the request, names its snapshot.
    let tid = task.id;
    let has_snapshot = forge_core::snapshot::exists(&data, tid);
    if (found.is_some() || has_snapshot) && device.role != "local" {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "throwing changes away works on the main PC only".into(),
        ));
    }
    let merged = shared
        .store()?
        .list_notes(id)?
        .iter()
        .any(|n| n.body.starts_with("Reviewed and merged."));
    if merged {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "its changes are already merged into the project, so they can't be thrown away from here: undo them in Code view first, or use Edit and branch to try again beside them".into(),
        ));
    }
    let mut thrown = Vec::new();
    if let Some((repo, branch)) = found {
        match workspace::discard(&repo, &branch, worktree(&task).as_deref()).await {
            Ok(()) => thrown.push(format!("branch {branch} deleted")),
            // Already gone (thrown away before): nothing left to throw.
            Err(e) if format!("{e:#}").contains("not found") => {}
            Err(e) => {
                return Err(ApiError(
                    StatusCode::CONFLICT,
                    format!("could not throw its changes away: {e:#}"),
                ))
            }
        }
    }
    if has_snapshot {
        let d = data.clone();
        let done = tokio::task::spawn_blocking(move || {
            forge_core::snapshot::Snapshot::open(&d, tid, std::path::Path::new(""))?.undo()
        })
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| {
            ApiError(
                StatusCode::CONFLICT,
                format!("could not put its files back: {e:#}"),
            )
        })?;
        thrown.push(format!(
            "{} file(s) put back and {} added file(s) removed",
            done.restored, done.removed
        ));
    }
    let store = shared.store()?;
    let model = b
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(String::from)
        .or(task.model.clone());
    let new = store.add_task(&forge_core::store::NewTask {
        project: task.project.clone(),
        title: task.title.clone(),
        spec: fresh_ask(&task, &b.disliked),
        kind: Some(task.kind.clone()),
        model,
        backend: task.backend.clone().filter(|b| b != "you"),
        profile: task.profile.clone(),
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
    // Its pictures, clips and files go with the fresh attempt.
    for n in store
        .list_notes(id)?
        .into_iter()
        .filter(|n| n.kind == "attachment")
    {
        store.add_note(new.id, &n.author, "attachment", &n.body)?;
    }
    store.add_note(
        new.id,
        "forge",
        "message",
        &format!("A fresh start of task #{id}, which was thrown away and put in the bin."),
    )?;
    for run in store.list_runs(Some(id))? {
        store.expire_approvals(Some(run.id))?;
    }
    if !task.status.is_finished() {
        store.set_task_status(id, forge_core::store::TaskStatus::Cancelled)?;
    }
    store.add_note(
        id,
        &device.name,
        "message",
        &format!(
            "Started over as task #{}{}. This attempt is in the bin for 30 days.",
            new.id,
            if thrown.is_empty() {
                String::new()
            } else {
                format!("; {}", thrown.join(", "))
            }
        ),
    )?;
    store.bin_task(id)?;
    store.set_task_status(new.id, forge_core::store::TaskStatus::Queued)?;
    drop(store);
    shared.set_waiting_reason(id, None);
    shared.wake.notify_one();
    Ok(Json(json!({"task": new.id, "thrown": thrown})))
}
