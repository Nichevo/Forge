//! The code view: a task folder's step history, file by file, for people
//! who want to read the code. Steps and their changes, which step wrote
//! each line, undoing a hunk, a file or a step, comparing two attempts,
//! copying a patch and opening the work in VS Code. See
//! `forge_core::history` for how the history is kept.

use forge_core::Locked;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use forge_core::history::{self, History, Kind, Meta};
use forge_core::store::{Device, Task};
use serde::Deserialize;
use serde_json::json;

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

fn bad(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}

fn task_of(shared: &Shared, id: i64) -> Result<Task, ApiError> {
    shared
        .store()?
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))
}

/// The task's folder and its history, or why there is none.
fn history_of(shared: &Shared, task: &Task) -> Result<History, ApiError> {
    let folder = task
        .workspace
        .as_deref()
        .filter(|w| !w.is_empty())
        .ok_or_else(|| bad("this task has not worked in a folder, so it has no code to show"))?;
    History::open(&shared.paths.data_dir, std::path::Path::new(folder)).ok_or_else(|| {
        bad("Forge has no step history for this task's folder: it ran before version 0.42, or the folder is too big to record")
    })
}

/// True if a running task works in this folder.
fn folder_busy(shared: &Shared, folder: &std::path::Path) -> Result<bool, ApiError> {
    let ids: Vec<i64> = shared.running.locked().keys().copied().collect();
    let store = shared.store()?;
    for id in ids {
        if let Some(t) = store.get_task(id)? {
            if t.workspace.as_deref().map(std::path::Path::new) == Some(folder) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn not_busy(shared: &Shared, h: &History) -> Result<(), ApiError> {
    if folder_busy(shared, h.folder())? {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "a task is working in this folder; wait for it to finish or stop it first".into(),
        ));
    }
    Ok(())
}

/// "start", "now" or a checkpoint id.
async fn point(h: &History, p: &str) -> Result<String, ApiError> {
    match p {
        "" | "start" => h
            .start()
            .await
            .ok_or_else(|| bad("no steps are recorded yet")),
        "now" => Ok(h.now().await?),
        sha if (4..=40).contains(&sha.len()) && sha.chars().all(|c| c.is_ascii_hexdigit()) => {
            Ok(sha.to_string())
        }
        other => Err(bad(format!("'{other}' is not a step"))),
    }
}

fn titles(
    shared: &Shared,
    ids: impl Iterator<Item = i64>,
) -> Result<BTreeMap<i64, String>, ApiError> {
    let store = shared.store()?;
    let mut out = BTreeMap::new();
    for id in ids.collect::<BTreeSet<_>>() {
        if let Some(t) = store.get_task(id)? {
            out.insert(id, t.title);
        }
    }
    Ok(out)
}

/// The task's steps: every checkpoint of its folder, oldest first, with
/// which of them are this task's own (or its child steps').
pub async fn overview(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let task = task_of(&shared, id)?;
    let h = match history_of(&shared, &task) {
        Ok(h) => h,
        Err(e) => return Ok(Json(json!({"available": false, "why": e.1}))),
    };
    let steps = h.steps().await?;
    let mut mine: BTreeSet<i64> = BTreeSet::from([id]);
    {
        let store = shared.store()?;
        let mut queue = vec![id];
        while let Some(p) = queue.pop() {
            for c in store.children_of(p)? {
                if mine.insert(c.id) {
                    queue.push(c.id);
                }
            }
        }
    }
    let names = titles(&shared, steps.iter().filter_map(|s| s.meta.task_id))?;
    let tip = steps.last().map(|s| s.sha.clone());
    // Work not recorded yet: the folder differs from the newest step.
    let mut pending = false;
    if h.folder_exists() {
        if let (Some(tip), Ok(now)) = (&tip, h.now().await) {
            let t = h.files(tip, &now).await.unwrap_or_default();
            pending = !t.is_empty();
        }
    }
    let running = shared.running.locked().contains_key(&id);
    let steps: Vec<_> = steps
        .into_iter()
        .map(|s| {
            let own = s.meta.task_id.is_some_and(|t| mine.contains(&t));
            let task_title = s.meta.task_id.and_then(|t| names.get(&t).cloned());
            json!({"step": s, "mine": own, "task_title": task_title})
        })
        .collect();
    let reviewed = review_state(&shared, &h, id).await?;
    Ok(Json(json!({
        "available": true,
        "reviewed": reviewed,
        "task": {"id": task.id, "title": task.title, "project": task.project, "branch": task.branch, "epic_id": task.epic_id},
        "folder": h.folder(),
        "folder_exists": h.folder_exists(),
        "running": running,
        "busy": folder_busy(&shared, h.folder())?,
        "pending": pending,
        "steps": steps,
    })))
}

#[derive(Deserialize)]
pub struct Range {
    #[serde(default)]
    from: String,
    #[serde(default)]
    to: String,
    #[serde(default)]
    file: Option<String>,
}

fn to_or_now(r: &Range) -> &str {
    if r.to.is_empty() {
        "now"
    } else {
        &r.to
    }
}

/// Files changed between two points (default: the start and now).
pub async fn files(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Query(r): Query<Range>,
) -> ApiResult {
    let task = task_of(&shared, id)?;
    let h = history_of(&shared, &task)?;
    let from = point(&h, &r.from).await?;
    let to = point(&h, to_or_now(&r)).await?;
    let files = h.files(&from, &to).await?;
    // Viewed ticks hold while the file is as it was when ticked.
    let marks = load_marks(&shared, id)?;
    let mut changed_since: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for sha in marks.viewed.values().collect::<BTreeSet<_>>() {
        let since = h.files(sha, &to).await.unwrap_or_default();
        changed_since.insert(sha.clone(), since.into_iter().map(|f| f.path).collect());
    }
    let files: Vec<_> = files
        .into_iter()
        .map(|f| {
            let viewed = marks
                .viewed
                .get(&f.path)
                .is_some_and(|sha| changed_since.get(sha).is_some_and(|c| !c.contains(&f.path)));
            let mut v = json!(f);
            v["viewed"] = json!(viewed);
            v
        })
        .collect();
    Ok(Json(json!({"files": files})))
}

/// Your review of a task's folder: the folder as it was when you marked it
/// reviewed, and the files you ticked as viewed (each with the folder as
/// it was then). Kept in the settings as `reviewed:<task>`.
#[derive(Debug, Default, serde::Serialize, Deserialize)]
struct Marks {
    #[serde(default)]
    sha: Option<String>,
    #[serde(default)]
    at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    viewed: BTreeMap<String, String>,
}

fn marks_key(id: i64) -> String {
    format!("reviewed:{id}")
}

fn load_marks(shared: &Shared, id: i64) -> Result<Marks, ApiError> {
    Ok(shared
        .store()?
        .get_setting(&marks_key(id))?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

fn save_marks(shared: &Shared, id: i64, m: &Marks) -> Result<(), ApiError> {
    shared.store()?.set_setting(&marks_key(id), &json!(m))?;
    Ok(())
}

/// When you last marked the task reviewed, and what changed since.
async fn review_state(
    shared: &Shared,
    h: &History,
    id: i64,
) -> Result<serde_json::Value, ApiError> {
    let m = load_marks(shared, id)?;
    let Some(sha) = m.sha else {
        return Ok(serde_json::Value::Null);
    };
    let now = h.now().await?;
    // The folder's history may have lost that point (cleaned up long after).
    let Ok(files) = h.files(&sha, &now).await else {
        return Ok(serde_json::Value::Null);
    };
    let added: u64 = files.iter().map(|f| f.added).sum();
    let removed: u64 = files.iter().map(|f| f.removed).sum();
    Ok(json!({"sha": sha, "at": m.at, "files": files.len(), "added": added, "removed": removed}))
}

#[derive(Deserialize)]
pub struct Reviewed {
    /// false takes the mark away.
    #[serde(default = "yes")]
    on: bool,
}

fn yes() -> bool {
    true
}

/// Mark the task's folder reviewed as it is now: later, "Since your last
/// review" shows only what changed after this. Clears the Viewed ticks.
pub async fn reviewed(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<Reviewed>,
) -> ApiResult {
    let task = task_of(&shared, id)?;
    let h = history_of(&shared, &task)?;
    let m = if b.on {
        Marks {
            sha: Some(h.now().await?),
            at: Some(chrono::Utc::now()),
            viewed: BTreeMap::new(),
        }
    } else {
        Marks::default()
    };
    save_marks(&shared, id, &m)?;
    Ok(Json(
        json!({"reviewed": review_state(&shared, &h, id).await?}),
    ))
}

#[derive(Deserialize)]
pub struct Viewed {
    file: String,
    #[serde(default = "yes")]
    on: bool,
}

/// Tick (or untick) a file as viewed. The tick goes away by itself when
/// the file changes again.
pub async fn viewed(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<Viewed>,
) -> ApiResult {
    let task = task_of(&shared, id)?;
    let h = history_of(&shared, &task)?;
    history::safe_rel(&b.file).map_err(|e| bad(format!("{e:#}")))?;
    let mut m = load_marks(&shared, id)?;
    if b.on {
        m.viewed.insert(b.file.clone(), h.now().await?);
    } else {
        m.viewed.remove(&b.file);
    }
    save_marks(&shared, id, &m)?;
    Ok(Json(json!({"file": b.file, "viewed": b.on})))
}

/// One file's diff between two points, and which step last changed each
/// line when the range ends now.
pub async fn diff(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Query(r): Query<Range>,
) -> ApiResult {
    let task = task_of(&shared, id)?;
    let h = history_of(&shared, &task)?;
    let file = r.file.as_deref().ok_or_else(|| bad("which file?"))?;
    let from = point(&h, &r.from).await?;
    let to = point(&h, to_or_now(&r)).await?;
    let mut text = h.diff(&from, &to, Some(file), false).await?;
    let truncated = history::cap(&mut text, history::DIFF_LIMIT);
    let blame = if to_or_now(&r) == "now" {
        h.blame(file).await.unwrap_or_default()
    } else {
        Vec::new()
    };
    Ok(Json(
        json!({"diff": text, "truncated": truncated, "blame": blame}),
    ))
}

/// The whole change between two points as a patch to copy.
pub async fn patch(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Query(r): Query<Range>,
) -> ApiResult {
    let task = task_of(&shared, id)?;
    let h = history_of(&shared, &task)?;
    let from = point(&h, &r.from).await?;
    let to = point(&h, to_or_now(&r)).await?;
    let mut text = h.diff(&from, &to, r.file.as_deref(), true).await?;
    let truncated = history::cap(&mut text, 8_000_000);
    Ok(Json(json!({"patch": text, "truncated": truncated})))
}

#[derive(Deserialize)]
pub struct Revert {
    #[serde(default)]
    from: String,
    #[serde(default)]
    to: String,
    #[serde(default)]
    file: Option<String>,
    /// Counted from 0 within the file's diff.
    #[serde(default)]
    hunk: Option<usize>,
    /// Shown in the step history, e.g. "step 1.2".
    #[serde(default)]
    label: String,
}

/// Undo a hunk, a file or a whole step (or everything since the start) in
/// the task's folder. Recorded as a step of its own, so it can be undone.
pub async fn revert(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    Json(r): Json<Revert>,
) -> ApiResult {
    require_local(&device)?;
    let task = task_of(&shared, id)?;
    let h = history_of(&shared, &task)?;
    not_busy(&shared, &h)?;
    let from = point(&h, &r.from).await?;
    let to_name = if r.to.is_empty() {
        "now"
    } else {
        r.to.as_str()
    };
    let to = point(&h, to_name).await?;
    let file = r.file.as_deref();
    let patch = match (file, r.hunk) {
        (Some(f), Some(n)) => {
            let d = h.diff(&from, &to, Some(f), false).await?;
            history::one_hunk(&d, n).ok_or_else(|| bad("that hunk is not in the diff any more"))?
        }
        _ => h.diff(&from, &to, file, true).await?,
    };
    h.unapply(&patch)
        .await
        .map_err(|e| ApiError(StatusCode::CONFLICT, format!("{e:#}")))?;
    let what = match (file, r.hunk) {
        (Some(f), Some(n)) => format!("hunk {} of {f}", n + 1),
        (Some(f), None) => f.to_string(),
        _ => "all its changes".into(),
    };
    let label = if r.label.trim().is_empty() {
        String::new()
    } else {
        format!(" from {}", r.label.trim())
    };
    let title = format!("You undid {what}{label}");
    let sha = h
        .record(
            Kind::Revert,
            &Meta {
                task_id: Some(id),
                title: title.clone(),
                role: Some("you".into()),
                ..Meta::default()
            },
        )
        .await?;
    shared.store()?.add_note(
        id,
        &device.name,
        "message",
        &format!("{title} in the code view."),
    )?;
    Ok(Json(json!({"message": title, "sha": sha})))
}

#[derive(Deserialize)]
pub struct Open {
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    line: Option<u32>,
    /// Open this file side by side with the same file in another task.
    #[serde(default)]
    other: Option<i64>,
}

/// Characters cmd.exe treats specially; paths with them are not passed on.
fn shell_safe(p: &std::path::Path) -> Result<String, ApiError> {
    let s = p.to_string_lossy().to_string();
    if s.chars().any(|c| "&|<>^%\"!\r\n".contains(c)) {
        return Err(bad(format!(
            "{s} has characters Forge will not pass to VS Code; open it yourself"
        )));
    }
    Ok(s)
}

fn run_editor(args: &[String]) -> Result<(), ApiError> {
    #[cfg(windows)]
    let mut cmd = {
        // `code` is a .cmd file on Windows, so it runs through cmd.
        // No console window of its own: VS Code opens its own window.
        use forge_core::quiet::NoWindow;
        let mut c = std::process::Command::new("cmd");
        c.no_window().args(["/C", "code"]);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = std::process::Command::new("code");
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd.spawn().map(|_| ()).map_err(|e| {
        bad(format!(
            "could not start VS Code ({e}). Install it and tick \"Add to PATH\", then try again"
        ))
    })
}

/// Open the task's folder, a file at a line, or a file side by side with
/// another attempt's copy, in VS Code. Only from this PC.
pub async fn open(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    Json(o): Json<Open>,
) -> ApiResult {
    require_local(&device)?;
    let task = task_of(&shared, id)?;
    let h = history_of(&shared, &task)?;
    if !h.folder_exists() {
        return Err(bad(
            "the task's folder is gone (merged or cleaned up), so there is nothing to open",
        ));
    }
    let folder = h.folder().to_path_buf();
    let mut args = vec![shell_safe(&folder)?];
    if let Some(f) = o.file.as_deref() {
        let path = folder.join(history::safe_rel(f).map_err(|e| bad(format!("{e:#}")))?);
        match o.other {
            Some(other) => {
                let ot = task_of(&shared, other)?;
                let oh = history_of(&shared, &ot)?;
                let opath = oh
                    .folder()
                    .join(history::safe_rel(f).map_err(|e| bad(format!("{e:#}")))?);
                args = vec!["--diff".into(), shell_safe(&path)?, shell_safe(&opath)?];
            }
            None => {
                let at = match o.line {
                    Some(l) => format!("{}:{l}", shell_safe(&path)?),
                    None => shell_safe(&path)?,
                };
                args.push("-g".into());
                args.push(at);
            }
        }
    }
    run_editor(&args)?;
    Ok(Json(json!({"opened": true})))
}

/// Two attempts at the same work (a trial, a bake-off, two runs): which
/// files each changed and where they differ.
pub async fn compare(
    State(shared): State<Arc<Shared>>,
    Path((id, other)): Path<(i64, i64)>,
) -> ApiResult {
    let a_task = task_of(&shared, id)?;
    let b_task = task_of(&shared, other)?;
    let a = history_of(&shared, &a_task)?;
    let b = history_of(&shared, &b_task)?;
    let a_files = a.changed_now().await?;
    let b_files = b.changed_now().await?;
    let mut paths: BTreeSet<String> = a_files.iter().map(|f| f.path.clone()).collect();
    paths.extend(b_files.iter().map(|f| f.path.clone()));
    let mut rows = Vec::new();
    for p in paths.iter().take(500) {
        let in_a = a_files.iter().find(|f| &f.path == p);
        let in_b = b_files.iter().find(|f| &f.path == p);
        let ca = a.content_now(p).await.ok().flatten();
        let cb = b.content_now(p).await.ok().flatten();
        let same = ca == cb;
        let changed = if same {
            0
        } else {
            let d = history::diff_texts(ca.as_deref(), cb.as_deref(), p)
                .await
                .unwrap_or_default();
            d.lines()
                .filter(|l| {
                    (l.starts_with('+') && !l.starts_with("+++"))
                        || (l.starts_with('-') && !l.starts_with("---"))
                })
                .count()
        };
        rows.push(json!({
            "path": p,
            "a": in_a, "b": in_b,
            "same": same,
            "lines_different": changed,
        }));
    }
    let side = |t: &Task, files: &[history::FileChange]| {
        json!({
            "id": t.id, "title": t.title, "model": t.model, "status": t.status,
            "files": files.len(),
            "added": files.iter().map(|f| f.added).sum::<u64>(),
            "removed": files.iter().map(|f| f.removed).sum::<u64>(),
        })
    };
    Ok(Json(json!({
        "a": side(&a_task, &a_files),
        "b": side(&b_task, &b_files),
        "files": rows,
    })))
}

#[derive(Deserialize)]
pub struct FileQ {
    file: String,
}

/// One file, this task's copy against the other's.
pub async fn compare_diff(
    State(shared): State<Arc<Shared>>,
    Path((id, other)): Path<(i64, i64)>,
    Query(q): Query<FileQ>,
) -> ApiResult {
    let a = history_of(&shared, &task_of(&shared, id)?)?;
    let b = history_of(&shared, &task_of(&shared, other)?)?;
    let ca = a.content_now(&q.file).await?;
    let cb = b.content_now(&q.file).await?;
    let mut text = history::diff_texts(ca.as_deref(), cb.as_deref(), &q.file).await?;
    let truncated = history::cap(&mut text, history::DIFF_LIMIT);
    Ok(Json(json!({"diff": text, "truncated": truncated})))
}

#[derive(Deserialize)]
pub struct Take {
    other: i64,
    file: String,
}

/// Copy one file from another attempt into this task's folder (or remove
/// it, if the other attempt has none). Recorded as a step.
pub async fn take(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    Json(t): Json<Take>,
) -> ApiResult {
    require_local(&device)?;
    let a = history_of(&shared, &task_of(&shared, id)?)?;
    let b = history_of(&shared, &task_of(&shared, t.other)?)?;
    not_busy(&shared, &a)?;
    if !a.folder_exists() {
        return Err(bad(
            "this task's folder is gone, so nothing can be copied into it",
        ));
    }
    let rel = history::safe_rel(&t.file).map_err(|e| bad(format!("{e:#}")))?;
    let dest: PathBuf = a.folder().join(&rel);
    match b.content_now(&t.file).await? {
        Some(bytes) => {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(anyhow::Error::from)?;
            }
            std::fs::write(&dest, bytes).map_err(anyhow::Error::from)?;
        }
        None => {
            if dest.is_file() {
                std::fs::remove_file(&dest).map_err(anyhow::Error::from)?;
            }
        }
    }
    let title = format!("You took {} from task {}", t.file, t.other);
    let sha = a
        .record(
            Kind::Take,
            &Meta {
                task_id: Some(id),
                title: title.clone(),
                role: Some("you".into()),
                ..Meta::default()
            },
        )
        .await?;
    shared.store()?.add_note(
        id,
        &device.name,
        "message",
        &format!("{title} in the code view."),
    )?;
    Ok(Json(json!({"message": title, "sha": sha})))
}

/// Every step of an epic's tasks, newest first, across the folders they
/// worked in.
pub async fn epic_log(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let tasks = shared.store()?.tasks_for_epic(id)?;
    let mut folders: BTreeMap<String, i64> = BTreeMap::new();
    for t in &tasks {
        if let Some(w) = t.workspace.as_deref().filter(|w| !w.is_empty()) {
            folders.entry(w.to_string()).or_insert(t.id);
        }
    }
    let names: BTreeMap<i64, String> = tasks.iter().map(|t| (t.id, t.title.clone())).collect();
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    for (folder, first_task) in &folders {
        let Some(h) = History::open(&shared.paths.data_dir, std::path::Path::new(folder)) else {
            continue;
        };
        for s in h.steps().await? {
            if !seen.insert(s.sha.clone()) {
                continue;
            }
            // Only this epic's steps, plus starts and your own changes.
            let ours = s.meta.task_id.is_none_or(|t| names.contains_key(&t));
            if !ours {
                continue;
            }
            let title = s.meta.task_id.and_then(|t| names.get(&t).cloned());
            rows.push(json!({"step": s, "folder": folder, "view_task": s.meta.task_id.filter(|t| names.contains_key(t)).unwrap_or(*first_task), "task_title": title}));
        }
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r["step"]["at"].as_i64().unwrap_or(0)));
    Ok(Json(json!({"steps": rows, "folders": folders.len()})))
}

/// Put a step's folder back as it was before `tasks`' first recorded
/// checkpoint, undoing that step and everything after it there. Recorded
/// as your own change, so it can be undone in turn. `None` when the steps
/// recorded nothing.
pub(crate) async fn put_back_before(
    shared: &Shared,
    tasks: &[i64],
    first: &Task,
    label: &str,
) -> Result<Option<String>, ApiError> {
    let h = history_of(shared, first)?;
    not_busy(shared, &h)?;
    let steps = h.steps().await?;
    let Some(step) = steps
        .iter()
        .find(|s| s.meta.task_id.is_some_and(|t| tasks.contains(&t)))
    else {
        return Ok(None);
    };
    let from = match &step.parent {
        Some(p) => p.clone(),
        None => return Ok(None),
    };
    let now = h.now().await?;
    let patch = h.diff(&from, &now, None, true).await?;
    if patch.trim().is_empty() {
        return Ok(None);
    }
    h.unapply(&patch)
        .await
        .map_err(|e| ApiError(StatusCode::CONFLICT, format!("{e:#}")))?;
    let title = format!("You put the folder back as it was before {label}");
    h.record(
        Kind::Revert,
        &Meta {
            task_id: Some(first.id),
            title: title.clone(),
            role: Some("you".into()),
            ..Meta::default()
        },
    )
    .await?;
    Ok(Some(title))
}

/// The task's bug hunt so far, if any.
pub async fn bughunt(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    task_of(&shared, id)?;
    let store = shared.store()?;
    Ok(Json(json!({"hunt": forge_core::bughunt::load(&store, id)})))
}

/// Start a bug hunt over everything the task changed: the review model
/// (never the one that wrote it) reads the diff looking only for bugs.
pub async fn start_bughunt(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let task = task_of(&shared, id)?;
    let h = history_of(&shared, &task)?;
    let (judge, existing) = {
        let store = shared.store()?;
        let author = store
            .list_runs(Some(id))?
            .last()
            .map(|r| r.model.clone())
            .unwrap_or_default();
        let settings = forge_core::grading::load(&store)?;
        let judge =
            forge_core::grading::pick_judge(&shared.env.config, &settings, &store, &author, None)
                .map_err(|why| bad(format!("No model to hunt with: {why}")))?;
        (judge, forge_core::bughunt::load(&store, id))
    };
    if existing.is_some_and(|e| e.state == "running") {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "a bug hunt is already running for this task".into(),
        ));
    }
    let start = point(&h, "start").await?;
    let now = h.now().await?;
    let diff = h.diff(&start, &now, None, false).await?;
    let running = forge_core::bughunt::Hunt {
        state: "running".into(),
        at: Some(chrono::Utc::now()),
        model: Some(judge.model.clone()),
        backend: Some(judge.backend.clone()),
        ..Default::default()
    };
    forge_core::bughunt::save(&shared.store()?, id, &running)?;
    let sh = shared.clone();
    tokio::spawn(async move {
        let done = forge_core::bughunt::hunt(
            &sh.paths.db,
            &sh.env.config,
            &sh.env.secrets,
            &judge,
            &task,
            &diff,
        )
        .await;
        match sh.store() {
            Ok(store) => {
                if let Err(e) = forge_core::bughunt::save(&store, id, &done) {
                    sh.error("bug hunt", &e);
                }
            }
            Err(e) => sh.error("bug hunt", &e),
        }
    });
    Ok(Json(json!({"hunt": running})))
}

/// Lines each model wrote in a folder's steps, and how many of them are
/// still there now (by which step last changed each line).
#[derive(Default)]
struct Kept {
    written: u64,
    kept: u64,
    steps: u64,
}

async fn survival_in(
    h: &History,
    only: Option<&BTreeSet<i64>>,
    out: &mut BTreeMap<String, Kept>,
) -> Result<(), ApiError> {
    let steps = h.steps().await?;
    let mut model_of: BTreeMap<String, String> = BTreeMap::new();
    for s in &steps {
        if s.kind != Kind::Step
            || only.is_some_and(|o| !s.meta.task_id.is_some_and(|t| o.contains(&t)))
        {
            continue;
        }
        let Some(model) = s.meta.model.clone().filter(|m| !m.is_empty()) else {
            continue;
        };
        let k = out.entry(model.clone()).or_default();
        k.written += s.added;
        k.steps += 1;
        model_of.insert(s.sha.clone(), model);
    }
    if model_of.is_empty() {
        return Ok(());
    }
    let (Some(start), Ok(now)) = (h.start().await, h.now().await) else {
        return Ok(());
    };
    // Files that still exist and were changed: only they can hold lines a
    // step wrote. A very big folder is capped.
    let files = h.files(&start, &now).await.unwrap_or_default();
    for f in files.iter().filter(|f| f.status != "removed").take(400) {
        for b in h.blame(&f.path).await.unwrap_or_default() {
            if let Some(m) = b.sha.as_ref().and_then(|s| model_of.get(s)) {
                out.entry(m.clone()).or_default().kept += 1;
            }
        }
    }
    Ok(())
}

fn survival_json(out: BTreeMap<String, Kept>) -> serde_json::Value {
    let mut rows: Vec<_> = out
        .into_iter()
        .filter(|(_, k)| k.written > 0)
        .map(|(model, k)| {
            // A step's later edits to its own lines count once, so kept
            // can pass written; it never shows over 100%.
            let kept = k.kept.min(k.written);
            json!({"model": model, "written": k.written, "kept": kept, "steps": k.steps,
                   "share": (kept as f64 / k.written as f64 * 100.0).round()})
        })
        .collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r["written"].as_u64().unwrap_or(0)));
    json!({"models": rows})
}

/// Whose code survived in this task's folder: per model, the lines its
/// steps wrote and how many are still there.
pub async fn survival(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let task = task_of(&shared, id)?;
    let h = history_of(&shared, &task)?;
    let mut out = BTreeMap::new();
    survival_in(&h, None, &mut out).await?;
    Ok(Json(survival_json(out)))
}

/// The same across every folder an epic's steps worked in, counting only
/// the epic's own steps.
pub async fn epic_survival(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let tasks = shared.store()?.tasks_for_epic(id)?;
    let ids: BTreeSet<i64> = tasks.iter().map(|t| t.id).collect();
    let folders: BTreeSet<String> = tasks
        .iter()
        .filter_map(|t| t.workspace.clone().filter(|w| !w.is_empty()))
        .collect();
    let mut out = BTreeMap::new();
    for folder in folders {
        if let Some(h) = History::open(&shared.paths.data_dir, std::path::Path::new(&folder)) {
            survival_in(&h, Some(&ids), &mut out).await?;
        }
    }
    Ok(Json(survival_json(out)))
}
