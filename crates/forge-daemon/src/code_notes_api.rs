//! Notes beside your code (Code page): notes on lines, "Fix my notes", and
//! the Ctrl+K asks about each file with what became of them. The notes
//! themselves are in `forge-core/src/code_notes.rs`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use forge_core::code_notes as cn;
use forge_core::store::{CodeNote, Device};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiError, ApiResult};
use crate::editor_api::{project_of, readable};
use crate::Shared;

fn bad(e: anyhow::Error) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
}

/// The longest note kept.
const MAX_NOTE: usize = 4_000;

#[derive(Deserialize)]
pub struct At {
    folder: String,
    #[serde(default)]
    path: String,
}

/// Each note found again in its file as it is on disk now; moved notes are
/// saved where they are now. `false` beside a note whose line is gone.
fn placed(
    store: &forge_core::store::Store,
    root: &Path,
    notes: Vec<CodeNote>,
) -> Vec<(CodeNote, bool)> {
    let mut texts: HashMap<String, Option<String>> = HashMap::new();
    notes
        .into_iter()
        .map(|mut n| {
            let text = texts
                .entry(n.path.clone())
                .or_insert_with(|| forge_core::editor::open(root, &n.path).ok().map(|f| f.text));
            let Some(text) = text else {
                return (n, false);
            };
            let (line, found) = cn::relocate(text, n.line, &n.anchor);
            if line != n.line && found {
                if let Ok(m) = store.update_code_note(n.id, None, Some(line), None) {
                    n = m;
                }
            }
            (n, found)
        })
        .collect()
}

fn note_json(store: &forge_core::store::Store, n: &CodeNote, found: bool) -> Value {
    let task = n.task_id.and_then(|id| store.get_task(id).ok().flatten());
    json!({
        "id": n.id, "path": n.path, "line": n.line, "anchor": n.anchor, "body": n.body,
        "found": found, "task_id": n.task_id,
        "task_status": task.map(|t| t.status.as_str().to_string()),
        "updated_at": n.updated_at,
    })
}

/// The notes in a file (or the whole folder with no path), where their
/// lines are now, and the project the folder belongs to.
pub async fn list(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<At>,
) -> ApiResult {
    let root = readable(&shared, &device, &q.folder)?;
    let store = shared.store()?;
    let folder = root.display().to_string();
    let notes = placed(&store, &root, store.code_notes(&folder, q.path.trim())?);
    let project = project_of(&shared, &store, &root).map(|p| p.0);
    Ok(Json(json!({
        "notes": notes.iter().map(|(n, f)| note_json(&store, n, *f)).collect::<Vec<_>>(),
        "project": project,
    })))
}

#[derive(Deserialize)]
pub struct AddBody {
    folder: String,
    path: String,
    line: i64,
    body: String,
}

/// Leave a note on a line.
pub async fn add(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<AddBody>,
) -> ApiResult {
    require_local(&device)?;
    let root = forge_core::editor::folder(&b.folder).map_err(bad)?;
    let body = b.body.trim();
    if body.is_empty() {
        return Err(bad(anyhow::anyhow!("write the note first")));
    }
    if body.len() > MAX_NOTE {
        return Err(bad(anyhow::anyhow!(
            "that note is too long: keep it under 4,000 characters"
        )));
    }
    let text = forge_core::editor::open(&root, &b.path).map_err(bad)?.text;
    let anchor = cn::anchor_of(&text, b.line);
    let store = shared.store()?;
    let n = store.add_code_note(&root.display().to_string(), &b.path, b.line, &anchor, body)?;
    Ok(Json(note_json(&store, &n, true)))
}

#[derive(Deserialize)]
pub struct EditBody {
    #[serde(default)]
    body: Option<String>,
    /// Where it sits now, after edits in the editor.
    #[serde(default)]
    line: Option<i64>,
    #[serde(default)]
    anchor: Option<String>,
}

/// Change a note's words, or move it.
pub async fn edit(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    UrlPath(id): UrlPath<i64>,
    Json(b): Json<EditBody>,
) -> ApiResult {
    require_local(&device)?;
    let body = b.body.as_deref().map(str::trim);
    if body.is_some_and(|t| t.is_empty() || t.len() > MAX_NOTE) {
        return Err(bad(anyhow::anyhow!(
            "a note needs some words, under 4,000 characters"
        )));
    }
    let store = shared.store()?;
    let anchor = b
        .anchor
        .map(|a| a.trim().chars().take(200).collect::<String>());
    let n = store
        .update_code_note(id, body, b.line, anchor.as_deref())
        .map_err(|e| ApiError(StatusCode::NOT_FOUND, format!("{e:#}")))?;
    Ok(Json(note_json(&store, &n, true)))
}

/// Done with a note.
pub async fn remove(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    UrlPath(id): UrlPath<i64>,
) -> ApiResult {
    require_local(&device)?;
    let gone = shared.store()?.delete_code_note(id)?;
    Ok(Json(json!({"removed": gone})))
}

/// "Fix my notes": the task for a file's notes (or the folder's), for the
/// window to start in the folder's project. Notes another task is already
/// on are left out.
pub async fn fix(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<At>,
) -> ApiResult {
    require_local(&device)?;
    let root = forge_core::editor::folder(&q.folder).map_err(bad)?;
    let store = shared.store()?;
    let Some((project, _, _)) = project_of(&shared, &store, &root) else {
        return Err(bad(anyhow::anyhow!(
            "this folder isn't a project's: make a project with this folder (Projects › New project) so a task can work in it"
        )));
    };
    let folder = root.display().to_string();
    let open: Vec<(String, CodeNote)> =
        placed(&store, &root, store.code_notes(&folder, q.path.trim())?)
            .into_iter()
            .filter(|(n, _)| {
                n.task_id
                    .and_then(|id| store.get_task(id).ok().flatten())
                    .is_none_or(|t| t.status.is_finished())
            })
            .map(|(n, _)| (n.path.clone(), n))
            .collect();
    if open.is_empty() {
        return Err(bad(anyhow::anyhow!(
            "no notes to hand over here: leave one first (Ctrl+K, then Note)"
        )));
    }
    let label = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| folder.clone());
    let (title, spec) = cn::fix_task(&label, &open);
    Ok(Json(json!({
        "project": project, "title": title, "spec": spec,
        "ids": open.iter().map(|(_, n)| n.id).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct HandBody {
    ids: Vec<i64>,
    task: i64,
}

/// The task "Fix my notes" started: the notes show it.
pub async fn hand(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<HandBody>,
) -> ApiResult {
    require_local(&device)?;
    shared.store()?.hand_code_notes(&b.ids, b.task)?;
    Ok(Json(json!({"handed": b.ids.len(), "task": b.task})))
}

/// The Ctrl+K asks about a file (or every file in the folder), newest first.
pub async fn asks(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<At>,
) -> ApiResult {
    let root = readable(&shared, &device, &q.folder)?;
    let store = shared.store()?;
    let list = store.code_asks(&root.display().to_string(), q.path.trim(), 40)?;
    Ok(Json(json!({"asks": list})))
}

#[derive(Deserialize)]
pub struct OutcomeBody {
    /// kept, undone or task.
    outcome: String,
    #[serde(default)]
    task: Option<i64>,
}

/// What became of an ask.
pub async fn outcome(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    UrlPath(id): UrlPath<i64>,
    Json(b): Json<OutcomeBody>,
) -> ApiResult {
    require_local(&device)?;
    if !matches!(b.outcome.as_str(), "kept" | "undone" | "task" | "added") {
        return Err(bad(anyhow::anyhow!(
            "outcome is kept, undone, added or task"
        )));
    }
    let done = shared
        .store()?
        .set_code_ask_outcome(id, &b.outcome, b.task)?;
    Ok(Json(json!({"ok": done})))
}
