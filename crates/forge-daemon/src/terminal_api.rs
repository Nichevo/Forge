//! The Terminal panel: every command's output as it runs, typing into a
//! command or one of your shells, opening a shell, and opening a command
//! in a terminal window of its own (see `forge_core::live`).
//!
//! Reading output works from any paired device. Typing, opening shells and
//! terminal windows work only on this PC: a phone never gets a shell.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use forge_core::live::{self, Shell, ShellAsk};
use forge_core::store::Device;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

fn bad(e: anyhow::Error) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
}

#[derive(Deserialize, Default)]
pub struct ListQuery {
    #[serde(default)]
    task: Option<i64>,
    #[serde(default)]
    epic: Option<i64>,
}

/// The sessions: running first, then those that ended in the last hour,
/// each with its task's title. `?task=` or `?epic=` keeps one's own.
pub async fn list(State(shared): State<Arc<Shared>>, Query(q): Query<ListQuery>) -> ApiResult {
    let store = shared.store()?;
    let sessions: Vec<Value> = live::list()
        .into_iter()
        .filter(|i| q.task.is_none_or(|t| i.task_id == Some(t)))
        .filter(|i| q.epic.is_none_or(|e| i.epic_id == Some(e)))
        .map(|i| {
            let title = i
                .task_id
                .and_then(|id| store.get_task(id).ok().flatten())
                .map(|t| t.title)
                .unwrap_or_default();
            let mut v = serde_json::to_value(&i).unwrap_or_default();
            v["task_title"] = json!(title);
            v
        })
        .collect();
    Ok(Json(json!({
        "sessions": sessions,
        "waiting": live::waiting_count(),
        "shells": live::open_shells(),
        "answer_wait_seconds": live::ANSWER_WAIT.as_secs(),
        "windows": cfg!(windows),
    })))
}

#[derive(Deserialize)]
pub struct ReadQuery {
    #[serde(default)]
    from: u64,
}

/// A session's output from `?from=` on, and how it is now.
pub async fn read(Path(id): Path<u64>, Query(q): Query<ReadQuery>) -> ApiResult {
    let c = live::read(id, q.from).ok_or_else(|| {
        ApiError(
            StatusCode::NOT_FOUND,
            "That command is gone: Forge keeps ended ones for an hour.".into(),
        )
    })?;
    Ok(Json(serde_json::to_value(c).map_err(anyhow::Error::from)?))
}

#[derive(Deserialize)]
pub struct InputBody {
    text: String,
}

/// Type into a command or a shell, on this PC only.
pub async fn input(
    Extension(device): Extension<Device>,
    Path(id): Path<u64>,
    Json(b): Json<InputBody>,
) -> ApiResult {
    require_local(&device)?;
    if b.text.len() > 64 * 1024 {
        return Err(bad(anyhow::anyhow!("that is too much to type at once")));
    }
    live::input(id, b.text.as_bytes()).map_err(bad)?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct SizeBody {
    cols: u16,
    rows: u16,
}

pub async fn resize(Path(id): Path<u64>, Json(b): Json<SizeBody>) -> ApiResult {
    live::resize(id, b.cols, b.rows);
    Ok(Json(json!({"ok": true})))
}

/// Stop a command (and what it started) or close a shell. A task's
/// background command stops the way This PC › Running commands stops it.
pub async fn stop(Extension(device): Extension<Device>, Path(id): Path<u64>) -> ApiResult {
    require_local(&device)?;
    let info = live::get(id).ok_or_else(|| bad(anyhow::anyhow!("no such command")))?;
    let stopped = match info.background {
        Some(job) => forge_core::background::stop(job, "you stopped it in the Terminal panel"),
        None => live::stop(id),
    };
    if !stopped && info.ended.is_none() {
        return Err(bad(anyhow::anyhow!(
            "it can't be stopped from here: it ends with its task's step"
        )));
    }
    Ok(Json(json!({"ok": true})))
}

/// Close a command's input: it gets no more answers (its default).
pub async fn close_input(Extension(device): Extension<Device>, Path(id): Path<u64>) -> ApiResult {
    require_local(&device)?;
    live::close_input(id);
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize, Default)]
pub struct ShellBody {
    /// powershell, cmd, wsl or sh; empty for this PC's usual one.
    #[serde(default)]
    shell: String,
    #[serde(default)]
    task: Option<i64>,
    #[serde(default)]
    epic: Option<i64>,
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    folder: Option<String>,
    /// A command it runs first (a hand-off), then stays open.
    #[serde(default)]
    command: Option<String>,
    /// Open it inside this conda environment (Command Prompt on Windows).
    #[serde(default)]
    conda_env: Option<String>,
    /// With shell `container`: any running container, by name.
    #[serde(default)]
    container: Option<String>,
    /// Where it came from, for the history (a tool's name).
    #[serde(default)]
    source: String,
}

/// Where a shell or terminal window starts: the folder named, the task's
/// own folder, the project's folder, or Forge's data folder.
fn folder_for(shared: &Shared, b: &ShellBody) -> anyhow::Result<PathBuf> {
    if let Some(f) = b.folder.as_deref().filter(|f| !f.trim().is_empty()) {
        return Ok(PathBuf::from(f.trim()));
    }
    let store = shared.store()?;
    if let Some(t) = b.task.and_then(|id| store.get_task(id).ok().flatten()) {
        if let Some(w) = t.workspace.as_deref().map(PathBuf::from) {
            if w.is_dir() {
                return Ok(w);
            }
        }
        if let Some(root) = store.get_project(&t.project)?.and_then(|p| p.root) {
            return Ok(PathBuf::from(root));
        }
    }
    if let Some(name) = &b.project {
        if let Some(root) = store.get_project(name)?.and_then(|p| p.root) {
            return Ok(PathBuf::from(root));
        }
    }
    Ok(shared.paths.data_dir.clone())
}

/// Open one of your shells in the Terminal panel, on this PC only: in a
/// folder, or inside an epic's container with `epic` and shell `container`.
pub async fn open_shell(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<ShellBody>,
) -> ApiResult {
    require_local(&device)?;
    let folder = folder_for(&shared, &b).map_err(bad)?;
    let conda_env = b
        .conda_env
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty());
    let mut first = b.command.clone().filter(|c| !c.trim().is_empty());
    let shell = if let Some(env) = conda_env {
        first = Some(crate::toolkit_api::conda_first(env, first.as_deref()).map_err(bad)?);
        if cfg!(windows) {
            Shell::Cmd
        } else {
            Shell::Sh
        }
    } else if b.shell == "container" {
        match (b.container.as_deref().map(str::trim), b.epic) {
            (Some(name), _) if !name.is_empty() => {
                named_container_shell(&shared, name).await.map_err(bad)?
            }
            (_, Some(epic)) => container_shell(&shared, epic).await.map_err(bad)?,
            _ => {
                return Err(bad(anyhow::anyhow!(
                    "a container shell needs its epic or the container's name"
                )))
            }
        }
    } else {
        Shell::parse(&b.shell).map_err(bad)?
    };
    let folder = if matches!(shell, Shell::Container(..)) && !folder.is_dir() {
        shared.paths.data_dir.clone()
    } else {
        folder
    };
    let id = live::open_shell(
        ShellAsk {
            shell,
            folder,
            first,
            task_id: b.task,
            epic_id: b.epic,
            source: b.source.trim().to_string(),
            tag: String::new(),
        },
        Some(shared.env.secrets.clone()),
    )
    .map_err(bad)?;
    Ok(Json(json!({ "id": id })))
}

/// A shell inside an epic's container, started if it was stopped.
pub(crate) async fn container_shell(shared: &Shared, epic: i64) -> anyhow::Result<Shell> {
    let store = shared.store()?;
    let (cfg, _) = forge_core::sandbox::effective(&store, &shared.env.config.sandbox)?;
    let name = forge_core::sandbox::epic_name(epic);
    let list = forge_core::sandbox::containers(&cfg.docker, &shared.paths.data_dir)
        .await
        .map_err(|e| anyhow::anyhow!("Docker isn't answering ({e:#}); start Docker Desktop"))?;
    let Some(c) = list.iter().find(|c| c.name == name) else {
        anyhow::bail!(
            "epic #{epic} has no container yet: it is made when the epic's first step runs"
        );
    };
    if !c.running {
        // Not a blocking wait: a Docker that hangs must not hold up the
        // service's other requests.
        let mut cmd = tokio::process::Command::new(&cfg.docker);
        forge_core::quiet::NoWindow::no_window(&mut cmd);
        cmd.args(["start", &name])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let ok = tokio::time::timeout(std::time::Duration::from_secs(60), cmd.status())
            .await
            .is_ok_and(|s| s.is_ok_and(|s| s.success()));
        if !ok {
            anyhow::bail!("its container {name} would not start; see This PC › Containers");
        }
    }
    Ok(Shell::Container(cfg.docker.clone(), name))
}

/// A shell inside any running container, by name.
async fn named_container_shell(shared: &Shared, name: &str) -> anyhow::Result<Shell> {
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
    {
        anyhow::bail!("{name} isn't a container name");
    }
    let store = shared.store()?;
    let (cfg, _) = forge_core::sandbox::effective(&store, &shared.env.config.sandbox)?;
    Ok(Shell::Container(cfg.docker.clone(), name.to_string()))
}

/// Open a command in a terminal window of its own (Windows Terminal, or a
/// console window), on this PC only, in the task's or project's folder.
pub async fn open_outside(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<ShellBody>,
) -> ApiResult {
    require_local(&device)?;
    let folder = folder_for(&shared, &b).map_err(bad)?;
    live::open_outside(
        &folder,
        b.command.as_deref().filter(|c| !c.trim().is_empty()),
    )
    .map_err(bad)?;
    Ok(Json(
        json!({"ok": true, "folder": folder.display().to_string()}),
    ))
}
