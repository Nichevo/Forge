//! The Code page's API: open a folder, list, read and save its files, their
//! earlier versions, run a file, a cell, the tests or the check in the
//! place you picked, ruff's tidy and lint, language servers (ty,
//! rust-analyzer) passed through to the editor, installing a missing
//! helper in the Terminal panel, and what you have open, for tasks in the
//! same project. See `forge_core::editor`.
//!
//! All of it works on this PC only: a paired phone never reads or writes
//! your files through it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use forge_core::editor::{self, lsp, Mode, Target};
use forge_core::live::{self, Shell, ShellAsk};
use forge_core::quiet::NoWindow;
use forge_core::store::Device;
use forge_core::Locked;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

fn bad(e: anyhow::Error) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
}

/// Folders you opened lately, newest first.
const RECENT: &str = "editor_recent";
const KEEP_RECENT: usize = 12;

fn same_folder(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        std::fs::canonicalize(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_lowercase()
    };
    norm(a) == norm(b)
}

fn under(inner: &Path, outer: &Path) -> bool {
    let norm = |p: &Path| {
        std::fs::canonicalize(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_lowercase()
    };
    let (i, o) = (norm(inner), norm(outer));
    i == o || i.starts_with(&format!("{o}/"))
}

fn remember(shared: &Shared, folder: &Path) {
    let Ok(store) = shared.store() else { return };
    let mut list: Vec<String> = store
        .get_setting(RECENT)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let f = folder.display().to_string();
    list.retain(|x| !same_folder(Path::new(x), folder));
    list.insert(0, f);
    list.truncate(KEEP_RECENT);
    let _ = store.set_setting(RECENT, &json!(list));
}

/// The places to open: projects with folders, epics with folders of their
/// own, folders opened lately, and the scratch folder.
pub async fn places(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let projects: Vec<Value> = store
        .list_projects()?
        .into_iter()
        .filter_map(|p| {
            let root = p.root.clone().filter(|r| Path::new(r).is_dir())?;
            Some(json!({"name": p.name, "folder": root, "color": p.color, "check": p.check_cmd}))
        })
        .collect();
    let epics: Vec<Value> = store
        .list_epics()?
        .into_iter()
        .filter(|e| e.stage != "archived")
        .filter_map(|e| {
            let dir = forge_core::space::epic_space(&shared.paths.data_dir, e.id, &e.space)?;
            dir.is_dir().then(|| {
                json!({"id": e.id, "goal": e.goal, "project": e.project, "folder": dir.display().to_string()})
            })
        })
        .collect();
    let recent: Vec<String> = store
        .get_setting(RECENT)?
        .and_then(|v| serde_json::from_value::<Vec<String>>(v).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|f| Path::new(f).is_dir())
        .collect();
    let scratch = editor::scratch_dir(&shared.paths.data_dir);
    std::fs::create_dir_all(&scratch).map_err(anyhow::Error::from)?;
    Ok(Json(json!({
        "projects": projects,
        "epics": epics,
        "recent": recent,
        "scratch": scratch.display().to_string(),
        "windows": cfg!(windows),
    })))
}

#[derive(Deserialize)]
pub struct At {
    folder: String,
    #[serde(default)]
    path: String,
}

/// What a folder holds.
pub async fn list(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<At>,
) -> ApiResult {
    require_local(&device)?;
    let root = editor::folder(&q.folder).map_err(bad)?;
    let (entries, more) = editor::list(&root, &q.path).map_err(bad)?;
    if q.path.trim().is_empty() {
        remember(&shared, &root);
    }
    Ok(Json(json!({"entries": entries, "more": more})))
}

/// A file to edit.
pub async fn read(Extension(device): Extension<Device>, Query(q): Query<At>) -> ApiResult {
    require_local(&device)?;
    let root = editor::folder(&q.folder).map_err(bad)?;
    let f = editor::open(&root, &q.path).map_err(bad)?;
    Ok(Json(serde_json::to_value(f).map_err(anyhow::Error::from)?))
}

#[derive(Deserialize)]
pub struct SaveBody {
    folder: String,
    path: String,
    text: String,
    /// The fingerprint it had when opened; empty to write over whatever
    /// is there (after you chose to keep yours).
    #[serde(default)]
    base: Option<String>,
    #[serde(default)]
    crlf: bool,
}

/// Save a file, unless it changed on disk since it was opened.
pub async fn save(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<SaveBody>,
) -> ApiResult {
    require_local(&device)?;
    if b.text.len() as u64 > editor::MAX_FILE_BYTES {
        return Err(bad(anyhow::anyhow!(
            "that is more than the editor saves at once"
        )));
    }
    let root = editor::folder(&b.folder).map_err(bad)?;
    let base = b.base.as_deref().filter(|s| !s.is_empty());
    let r = editor::save(
        &shared.paths.data_dir,
        &root,
        &b.path,
        &b.text,
        base,
        b.crlf,
    )
    .map_err(bad)?;
    Ok(Json(serde_json::to_value(r).map_err(anyhow::Error::from)?))
}

#[derive(Deserialize)]
pub struct NewBody {
    folder: String,
    path: String,
    #[serde(default)]
    dir: bool,
}

/// A new file or folder.
pub async fn create(Extension(device): Extension<Device>, Json(b): Json<NewBody>) -> ApiResult {
    require_local(&device)?;
    let root = editor::folder(&b.folder).map_err(bad)?;
    editor::create(&root, &b.path, b.dir).map_err(bad)?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct RenameBody {
    folder: String,
    from: String,
    to: String,
}

/// Rename or move a file or folder.
pub async fn rename(Extension(device): Extension<Device>, Json(b): Json<RenameBody>) -> ApiResult {
    require_local(&device)?;
    let root = editor::folder(&b.folder).map_err(bad)?;
    editor::rename(&root, &b.from, &b.to).map_err(bad)?;
    Ok(Json(json!({"ok": true})))
}

/// A file's earlier versions.
pub async fn versions(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<At>,
) -> ApiResult {
    require_local(&device)?;
    let root = editor::folder(&q.folder).map_err(bad)?;
    let v = editor::versions(&shared.paths.data_dir, &root, &q.path).map_err(bad)?;
    Ok(Json(json!({"versions": v})))
}

#[derive(Deserialize)]
pub struct VersionQuery {
    folder: String,
    path: String,
    id: i64,
}

/// One earlier version's text.
pub async fn version(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<VersionQuery>,
) -> ApiResult {
    require_local(&device)?;
    let root = editor::folder(&q.folder).map_err(bad)?;
    let text = editor::version(&shared.paths.data_dir, &root, &q.path, q.id).map_err(bad)?;
    Ok(Json(json!({"text": text})))
}

/// The project a folder belongs to: the one whose folder holds it, or the
/// epic's project when it is an epic's folder.
fn project_of(
    shared: &Shared,
    store: &forge_core::store::Store,
    folder: &Path,
) -> Option<(String, Option<String>, Option<i64>)> {
    for e in store.list_epics().ok()? {
        if let Some(dir) = forge_core::space::epic_space(&shared.paths.data_dir, e.id, &e.space) {
            if e.space.trim() == forge_core::space::OWN && under(folder, &dir) {
                let check = store
                    .get_project(&e.project)
                    .ok()
                    .flatten()
                    .and_then(|p| p.check_cmd);
                return Some((e.project, check, Some(e.id)));
            }
        }
    }
    store
        .list_projects()
        .ok()?
        .into_iter()
        .filter(|p| {
            p.root
                .as_deref()
                .is_some_and(|r| under(folder, Path::new(r)))
        })
        .max_by_key(|p| p.root.as_ref().map(String::len).unwrap_or(0))
        .map(|p| (p.name, p.check_cmd, None))
}

/// The epic whose own container works in this folder, if any.
fn epic_with_container(
    shared: &Shared,
    store: &forge_core::store::Store,
    folder: &Path,
) -> Option<(i64, String)> {
    store.list_epics().ok()?.into_iter().find_map(|e| {
        let dir = forge_core::space::epic_space(&shared.paths.data_dir, e.id, &e.space)?;
        under(folder, &dir).then(|| {
            let rel = folder
                .strip_prefix(&dir)
                .map(|p| p.display().to_string().replace('\\', "/"))
                .unwrap_or_default();
            (e.id, rel)
        })
    })
}

/// Tasks working now in this folder's project, and whether each changes
/// the very files you see (no git: they work in the folder itself) or a
/// copy (a git worktree, merged later).
fn busy(
    shared: &Shared,
    store: &forge_core::store::Store,
    folder: &Path,
    project: Option<&str>,
) -> Vec<Value> {
    let running: Vec<i64> = shared.running.locked().keys().copied().collect();
    running
        .into_iter()
        .filter_map(|id| store.get_task(id).ok().flatten())
        .filter_map(|t| {
            let here = t
                .workspace
                .as_deref()
                .is_some_and(|w| under(Path::new(w), folder) || under(folder, Path::new(w)));
            let same_project = project.is_some_and(|p| p.eq_ignore_ascii_case(&t.project));
            (here || same_project)
                .then(|| json!({"task_id": t.id, "title": t.title, "same_files": here}))
        })
        .collect()
}

#[derive(Deserialize)]
pub struct InfoQuery {
    folder: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    target: String,
}

/// About an open folder and file: its project and check, tasks working
/// there now, places it can run, and the helper programs found.
pub async fn info(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<InfoQuery>,
) -> ApiResult {
    require_local(&device)?;
    let root = editor::folder(&q.folder).map_err(bad)?;
    let store = shared.store()?;
    let project = project_of(&shared, &store, &root);
    let busy = busy(
        &shared,
        &store,
        &root,
        project.as_ref().map(|p| p.0.as_str()),
    );
    let language = editor::language_of(&q.path);
    // Python files can run in an environment; Rust and the rest run with
    // the PC's own tools (cargo for Rust), or in an epic's container.
    let python = language == "python" || language.is_empty();
    let pc = if python {
        "Python on this PC"
    } else {
        "This PC"
    };
    let mut targets = vec![json!({"id": "pc", "label": pc})];
    if python {
        if let Some(p) = editor::venv_python(&root) {
            let dir = p.parent().and_then(Path::parent).and_then(Path::file_name);
            targets.push(json!({"id": "venv", "label": format!("This folder's {}", dir.map(|d| d.to_string_lossy().into_owned()).unwrap_or_else(|| ".venv".into()))}));
        }
        if let Some(c) = forge_core::conda::find() {
            if let Ok(Ok(envs)) = tokio::time::timeout(Duration::from_secs(20), c.envs()).await {
                for e in envs.into_iter().filter(|e| e.python.is_some()) {
                    targets.push(json!({
                        "id": Target::Conda(e.path.clone()).word(),
                        "label": format!("conda: {} (Python {})", e.name, e.python.unwrap_or_default()),
                    }));
                }
            }
        }
    }
    if let Some((id, _)) = epic_with_container(&shared, &store, &root) {
        targets.push(
            json!({"id": Target::Epic(id).word(), "label": format!("Epic #{id}'s container")}),
        );
    }
    if python {
        targets
            .push(json!({"id": "container", "label": "A fresh container (Forge's Python image)"}));
    }
    let cargo = editor::cargo_manifest(&root, &q.path).is_some();
    let target = Target::parse(&q.target).unwrap_or(Target::Pc);
    let env = editor::env_dir(&target, &root);
    let uv = editor::find_program("uv", env.as_deref()).is_some();
    let helpers: Vec<Value> = editor::helpers(language)
        .iter()
        .map(|name| {
            let found = editor::find_program(name, env.as_deref());
            json!({
                "name": name,
                "found": found.map(|p| p.display().to_string()),
                "install": editor::install_line(name, uv),
            })
        })
        .collect();
    Ok(Json(json!({
        "folder": root.display().to_string(),
        "project": project.as_ref().map(|p| p.0.clone()),
        "check": project.as_ref().and_then(|p| p.1.clone()),
        "epic": project.as_ref().and_then(|p| p.2),
        "busy": busy,
        "language": language,
        "targets": targets,
        "cargo": cargo,
        "helpers": helpers,
        "focus": editor::focus(),
    })))
}

#[derive(Deserialize)]
pub struct RunBody {
    folder: String,
    path: String,
    #[serde(default)]
    target: String,
    /// file, repl, test, check or cell.
    mode: String,
    /// A cell's code (mode `cell`).
    #[serde(default)]
    code: String,
    #[serde(default)]
    cell_name: String,
    /// The Python prompt from an earlier run, to send a cell to.
    #[serde(default)]
    session: Option<u64>,
    /// The page's earlier run, stopped before this one starts.
    #[serde(default)]
    replace: Option<u64>,
}

/// The default shell a run line goes in.
fn host_shell() -> Shell {
    if cfg!(windows) {
        Shell::Cmd
    } else {
        Shell::Sh
    }
}

/// Run a file, the tests, the check, a Python prompt, or a cell, in a
/// Terminal panel session; its number.
pub async fn run(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<RunBody>,
) -> ApiResult {
    require_local(&device)?;
    let root = editor::folder(&b.folder).map_err(bad)?;
    let target = Target::parse(&b.target).map_err(bad)?;
    let rel = b.path.replace('\\', "/");
    let store = shared.store()?;
    // A cell goes to the Python prompt already open, if it still is.
    if b.mode == "cell" {
        if b.code.trim().is_empty() {
            return Err(bad(anyhow::anyhow!("this cell is empty")));
        }
        if let Some(id) = b.session {
            let open = live::get(id).is_some_and(|i| i.ended.is_none() && i.accepts_input);
            if open {
                let line = editor::cell_line(&b.code, &b.cell_name);
                live::input(id, format!("{line}\r").as_bytes()).map_err(bad)?;
                return Ok(Json(json!({"session": id, "reused": true})));
            }
        }
    }
    if let Some(old) = b.replace {
        if live::get(old).is_some_and(|i| i.ended.is_none()) {
            live::stop(old);
        }
    }
    let command = if b.mode == "cell" {
        editor::cell_start(&target, &root, &b.code, &b.cell_name).map_err(bad)?
    } else {
        let mode = match b.mode.as_str() {
            "file" => Mode::File,
            "repl" => Mode::Repl,
            "test" => Mode::Test,
            "check" => Mode::Check,
            other => return Err(bad(anyhow::anyhow!("'{other}' isn't a way to run"))),
        };
        let check = project_of(&shared, &store, &root).and_then(|p| p.1);
        editor::command_line(&target, &root, &rel, mode, check.as_deref()).map_err(bad)?
    };
    let (shell, first, folder) = match &target {
        Target::Epic(id) => {
            let (epic, sub) = epic_with_container(&shared, &store, &root)
                .filter(|(e, _)| e == id)
                .ok_or_else(|| bad(anyhow::anyhow!("this folder isn't epic #{id}'s")))?;
            let shell = crate::terminal_api::container_shell(&shared, epic)
                .await
                .map_err(bad)?;
            let dir = if sub.is_empty() {
                "/work".to_string()
            } else {
                format!("/work/{sub}")
            };
            if dir.contains('\'') {
                return Err(bad(anyhow::anyhow!(
                    "Forge can't run in a folder with ' in its name"
                )));
            }
            (shell, format!("cd '{dir}' && {command}"), root.clone())
        }
        Target::Container => {
            let (cfg, extra) =
                forge_core::sandbox::effective(&store, &shared.env.config.sandbox).map_err(bad)?;
            let profile = forge_core::sandbox::profiles(&cfg, &extra)
                .into_iter()
                .find(|p| p.name == cfg.default_profile)
                .ok_or_else(|| bad(anyhow::anyhow!("there is no default container profile")))?;
            let image = forge_core::sandbox::image_name(&profile);
            if !forge_core::sandbox::image_exists(&cfg.docker, &image).await {
                return Err(bad(anyhow::anyhow!(
                    "Forge's Python image isn't built yet (or Docker isn't running): it's built the first time a task runs Python in a container, or from This PC › Containers"
                )));
            }
            let mount = root.display().to_string();
            if mount.contains('"') {
                return Err(bad(anyhow::anyhow!(
                    "Forge can't mount a folder with \" in its name"
                )));
            }
            let line = format!(
                "{} run --rm -it -v \"{mount}:/work\" -w /work {image} {command}",
                cfg.docker
            );
            (host_shell(), line, root.clone())
        }
        Target::Conda(env) => {
            let line = crate::toolkit_api::conda_first(&env.display().to_string(), Some(&command))
                .map_err(bad)?;
            (host_shell(), line, root.clone())
        }
        _ => (host_shell(), command.clone(), root.clone()),
    };
    let id = live::open_shell(
        ShellAsk {
            shell,
            folder,
            first: Some(first),
            task_id: None,
            epic_id: None,
            source: "Code page".into(),
        },
        Some(shared.env.secrets.clone()),
    )
    .map_err(bad)?;
    Ok(Json(json!({"session": id, "command": command})))
}

#[derive(Deserialize)]
pub struct FocusBody {
    #[serde(flatten)]
    focus: editor::Focus,
}

/// What you have open (an empty file: nothing), for tasks in its project.
pub async fn focus(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<FocusBody>,
) -> ApiResult {
    require_local(&device)?;
    let mut f = b.focus;
    if !f.folder.trim().is_empty() && f.project.trim().is_empty() {
        if let Ok(store) = shared.store() {
            if let Some((p, _, _)) = project_of(&shared, &store, Path::new(&f.folder)) {
                f.project = p;
            }
        }
    }
    editor::set_focus(f);
    Ok(Json(json!({"ok": true})))
}

// ---------- ruff ----------

#[derive(Deserialize)]
pub struct RuffBody {
    folder: String,
    path: String,
    text: String,
    #[serde(default)]
    target: String,
    /// format or check.
    action: String,
}

/// Tidy (`format`) or lint (`check`) a Python file's text with ruff, run
/// in the open folder so its settings apply.
pub async fn ruff(Extension(device): Extension<Device>, Json(b): Json<RuffBody>) -> ApiResult {
    require_local(&device)?;
    let root = editor::folder(&b.folder).map_err(bad)?;
    let target = Target::parse(&b.target).unwrap_or(Target::Pc);
    let env = editor::env_dir(&target, &root);
    let Some(ruff) = editor::find_program("ruff", env.as_deref()) else {
        return Ok(Json(json!({"missing": "ruff"})));
    };
    let name = editor::inside(&root, &b.path)
        .map_err(bad)?
        .display()
        .to_string();
    let args: Vec<&str> = match b.action.as_str() {
        "format" => vec!["format", "--stdin-filename", &name, "-"],
        "check" => vec![
            "check",
            "--output-format",
            "json",
            "--exit-zero",
            "--stdin-filename",
            &name,
            "-",
        ],
        other => return Err(bad(anyhow::anyhow!("'{other}' isn't something ruff does"))),
    };
    let mut cmd = tokio::process::Command::new(&ruff);
    cmd.no_window()
        .args(&args)
        .current_dir(&root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| bad(anyhow::anyhow!("starting ruff: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        use tokio::io::AsyncWriteExt;
        stdin
            .write_all(b.text.as_bytes())
            .await
            .map_err(|e| bad(anyhow::anyhow!("sending the file to ruff: {e}")))?;
    }
    let out = tokio::time::timeout(Duration::from_secs(30), child.wait_with_output())
        .await
        .map_err(|_| bad(anyhow::anyhow!("ruff took over 30 seconds")))?
        .map_err(|e| bad(anyhow::anyhow!("ruff: {e}")))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if b.action == "format" {
        if !out.status.success() {
            // Usually a syntax error: nothing to tidy until it's fixed.
            return Ok(Json(json!({"error": first_line(&stderr)})));
        }
        return Ok(Json(json!({"text": stdout})));
    }
    let list: Vec<Value> = serde_json::from_str::<Vec<Value>>(&stdout)
        .unwrap_or_default()
        .into_iter()
        .map(|d| {
            json!({
                "code": d["code"],
                "message": d["message"],
                "line": d["location"]["row"],
                "col": d["location"]["column"],
                "end_line": d["end_location"]["row"],
                "end_col": d["end_location"]["column"],
                "fixable": d["fix"].is_object(),
            })
        })
        .collect();
    Ok(Json(json!({"diagnostics": list})))
}

fn first_line(s: &str) -> String {
    s.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("ruff couldn't read the file")
        .trim()
        .chars()
        .take(300)
        .collect()
}

// ---------- language servers ----------

#[derive(Deserialize)]
pub struct LspBody {
    folder: String,
    language: String,
    #[serde(default)]
    target: String,
}

/// Start (or find) the language server for a folder and language.
pub async fn lsp_start(Extension(device): Extension<Device>, Json(b): Json<LspBody>) -> ApiResult {
    require_local(&device)?;
    let root = editor::folder(&b.folder).map_err(bad)?;
    let target = Target::parse(&b.target).unwrap_or(Target::Pc);
    let env = editor::env_dir(&target, &root);
    let Some((program, args)) = lsp::server_for(&b.language, env.as_deref()) else {
        let missing = match b.language.as_str() {
            "python" => "ty",
            "rust" => "rust-analyzer",
            _ => return Ok(Json(json!({"none": true}))),
        };
        let uv = editor::find_program("uv", env.as_deref()).is_some();
        return Ok(Json(json!({
            "missing": missing,
            "install": editor::install_line(missing, uv),
        })));
    };
    // Tell ty where the packages are: the environment you run in.
    let mut vars: Vec<(String, String)> = Vec::new();
    match (&target, env.as_ref()) {
        (Target::Conda(_), Some(e)) => vars.push(("CONDA_PREFIX".into(), e.display().to_string())),
        (Target::Venv, Some(e)) => vars.push(("VIRTUAL_ENV".into(), e.display().to_string())),
        _ => {}
    }
    let (id, running) = lsp::start(lsp::Start {
        program: program.clone(),
        args,
        folder: root,
        env: vars,
    })
    .map_err(bad)?;
    Ok(Json(json!({
        "id": id,
        "running": running,
        "program": program.file_stem().map(|s| s.to_string_lossy().into_owned()),
    })))
}

#[derive(Deserialize)]
pub struct LspSend {
    messages: Vec<String>,
}

/// Send messages to a language server.
pub async fn lsp_send(
    Extension(device): Extension<Device>,
    UrlPath(id): UrlPath<u64>,
    Json(b): Json<LspSend>,
) -> ApiResult {
    require_local(&device)?;
    for m in &b.messages {
        lsp::send(id, m).map_err(bad)?;
    }
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct LspRead {
    #[serde(default)]
    after: u64,
    #[serde(default)]
    wait: u64,
}

/// What a language server sent since `after`, waiting up to `wait`
/// seconds (at most 25) for something new.
pub async fn lsp_read(
    Extension(device): Extension<Device>,
    UrlPath(id): UrlPath<u64>,
    Query(q): Query<LspRead>,
) -> ApiResult {
    require_local(&device)?;
    let (messages, ended) = lsp::read(id, q.after, Duration::from_secs(q.wait.min(25)))
        .await
        .map_err(|e| ApiError(StatusCode::NOT_FOUND, format!("{e:#}")))?;
    Ok(Json(json!({"messages": messages, "ended": ended})))
}

/// Stop a language server.
pub async fn lsp_stop(
    Extension(device): Extension<Device>,
    UrlPath(id): UrlPath<u64>,
) -> ApiResult {
    require_local(&device)?;
    Ok(Json(json!({"stopped": lsp::stop(id)})))
}

#[derive(Deserialize)]
pub struct InstallBody {
    program: String,
    folder: String,
    #[serde(default)]
    target: String,
}

/// Install a missing helper program in a Terminal panel shell, so you see
/// it happen.
pub async fn install(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<InstallBody>,
) -> ApiResult {
    require_local(&device)?;
    let root = editor::folder(&b.folder).map_err(bad)?;
    let target = Target::parse(&b.target).unwrap_or(Target::Pc);
    let env = editor::env_dir(&target, &root);
    let uv = editor::find_program("uv", env.as_deref()).is_some();
    let line = editor::install_line(&b.program, uv).ok_or_else(|| {
        bad(anyhow::anyhow!(
            "Forge doesn't know how to install {}",
            b.program
        ))
    })?;
    let (shell, first) = match &target {
        Target::Conda(env) if !uv => (
            host_shell(),
            crate::toolkit_api::conda_first(&env.display().to_string(), Some(&line))
                .map_err(bad)?,
        ),
        _ => (host_shell(), line.clone()),
    };
    let id = live::open_shell(
        ShellAsk {
            shell,
            folder: root,
            first: Some(first),
            task_id: None,
            epic_id: None,
            source: format!("Install {}", b.program),
        },
        Some(shared.env.secrets.clone()),
    )
    .map_err(bad)?;
    Ok(Json(json!({"session": id, "command": line})))
}

/// Where a folder chosen by typing its path is, checked (for the "Open a
/// folder" box).
#[derive(Deserialize)]
pub struct CheckFolder {
    folder: String,
}

pub async fn check_folder(
    Extension(device): Extension<Device>,
    Json(b): Json<CheckFolder>,
) -> ApiResult {
    require_local(&device)?;
    let typed = b.folder.trim().trim_matches('"');
    let p = PathBuf::from(typed);
    let root = editor::folder(&p.display().to_string()).map_err(bad)?;
    Ok(Json(json!({"folder": root.display().to_string()})))
}
