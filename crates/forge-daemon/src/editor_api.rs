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

/// The folders a paired phone may read: projects', epics' and the
/// scratch folder (never any other folder on this PC).
fn phone_places(shared: &Shared) -> Vec<PathBuf> {
    let mut out = vec![editor::scratch_dir(&shared.paths.data_dir)];
    if let Ok(store) = shared.store() {
        out.extend(
            store
                .list_projects()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|p| p.root.map(PathBuf::from)),
        );
        out.extend(
            store
                .list_epics()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|e| {
                    forge_core::space::epic_space(&shared.paths.data_dir, e.id, &e.space)
                }),
        );
    }
    out.into_iter().filter(|p| p.is_dir()).collect()
}

/// The folder a read asks for: any folder on this PC from the PC itself,
/// only a project's, an epic's or the scratch folder from a paired phone.
pub(crate) fn readable(
    shared: &Shared,
    device: &Device,
    folder: &str,
) -> Result<PathBuf, ApiError> {
    let root = editor::folder(folder).map_err(bad)?;
    if device.role == "local" || phone_places(shared).iter().any(|p| under(&root, p)) {
        Ok(root)
    } else {
        Err(ApiError(
            StatusCode::FORBIDDEN,
            "a phone can read only projects', epics' and scratch files".into(),
        ))
    }
}

/// A link inside the folder that leads out of it isn't followed from a
/// phone.
fn no_links_out(device: &Device, root: &Path, rel: &str) -> Result<(), ApiError> {
    if device.role != "local" && !under(&editor::inside(root, rel).map_err(bad)?, root) {
        return Err(bad(anyhow::anyhow!("that file is outside the folder")));
    }
    Ok(())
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
    let phone = device.role != "local";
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
        .filter(|f| !phone && Path::new(f).is_dir())
        .collect();
    let scratch = editor::scratch_dir(&shared.paths.data_dir);
    std::fs::create_dir_all(&scratch).map_err(anyhow::Error::from)?;
    Ok(Json(json!({
        "projects": projects,
        "epics": epics,
        "recent": recent,
        "scratch": scratch.display().to_string(),
        "windows": cfg!(windows),
        "read_only": phone,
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
    let root = readable(&shared, &device, &q.folder)?;
    let (entries, more) = editor::list(&root, &q.path).map_err(bad)?;
    if q.path.trim().is_empty() && device.role == "local" {
        remember(&shared, &root);
    }
    Ok(Json(json!({"entries": entries, "more": more})))
}

/// A file to edit.
pub async fn read(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<At>,
) -> ApiResult {
    let root = readable(&shared, &device, &q.folder)?;
    no_links_out(&device, &root, &q.path)?;
    let f = editor::open(&root, &q.path).map_err(bad)?;
    let mut v = serde_json::to_value(f).map_err(anyhow::Error::from)?;
    if device.role != "local" {
        v["read_only"] = json!(true);
    }
    Ok(Json(v))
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
pub(crate) fn project_of(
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
    /// Where a cell starts in its file (1-based), so errors point there.
    #[serde(default)]
    line: u32,
    /// The file's run setup: arguments after it and environment
    /// variables (modes `file` and `debug`).
    #[serde(default)]
    args: String,
    #[serde(default)]
    env: Vec<(String, String)>,
    /// Breakpoint lines (mode `debug`).
    #[serde(default)]
    breaks: Vec<u32>,
    /// A package to add or remove (modes `pip-add`, `pip-remove`).
    #[serde(default)]
    package: String,
}

/// Python prompts started through Forge's helper, by Terminal session:
/// their folder and the next cell number.
static PROMPTS: std::sync::Mutex<Vec<(u64, editor::Prompt, u32)>> =
    std::sync::Mutex::new(Vec::new());

fn prompt_of(session: u64) -> Option<editor::Prompt> {
    PROMPTS
        .lock()
        .ok()?
        .iter()
        .find(|(id, _, _)| *id == session)
        .map(|(_, p, _)| p.clone())
}

/// The next cell number for a prompt.
fn next_cell(session: u64) -> u32 {
    let Ok(mut all) = PROMPTS.lock() else {
        return 1;
    };
    // Prompts that ended are forgotten.
    all.retain(|(id, _, _)| live::get(*id).is_some_and(|i| i.ended.is_none()));
    match all.iter_mut().find(|(id, _, _)| *id == session) {
        Some((_, _, n)) => {
            *n += 1;
            *n
        }
        None => 1,
    }
}

/// The default shell a run line goes in.
fn host_shell() -> Shell {
    if cfg!(windows) {
        Shell::Cmd
    } else {
        Shell::Sh
    }
}

/// The command a run starts, and the helper prompt it uses (if any).
fn run_command(
    shared: &Shared,
    store: &forge_core::store::Store,
    b: &RunBody,
    target: &Target,
    root: &Path,
    rel: &str,
) -> Result<(String, Option<editor::Prompt>), ApiError> {
    let args = editor::run_args(&b.args).map_err(bad)?;
    let with_args = |line: String, cargo: bool| -> String {
        match (args.is_empty(), cargo) {
            (true, _) => line,
            (false, true) => format!("{line} -- {args}"),
            (false, false) => format!("{line} {args}"),
        }
    };
    if let Some(what) = b.mode.strip_prefix("pip-") {
        if *target == Target::Cargo {
            return Err(bad(anyhow::anyhow!(
                "packages here are Python packages: pick a Python place"
            )));
        }
        let env = editor::env_dir(target, root);
        let uv = editor::find_program("uv", env.as_deref()).is_some();
        let line = editor::pip_line(target, root, &b.package, what == "remove", uv).map_err(bad)?;
        return Ok((line, None));
    }
    // Python on this PC goes through Forge's helper (variables, short
    // cell lines, errors at the file's own lines, the debugger).
    let helped = editor::language_of(rel) == "python"
        && !target.contained()
        && *target != Target::Cargo
        && matches!(b.mode.as_str(), "file" | "repl" | "cell" | "debug");
    if helped {
        let p = editor::new_prompt(&shared.paths.data_dir).map_err(bad)?;
        let line = match b.mode.as_str() {
            "cell" => {
                editor::write_cell(&p, 1, &b.code, b.line, &root.join(rel)).map_err(bad)?;
                editor::prompt_line(target, root, &p, None, Some(1))
            }
            "file" => {
                editor::prompt_line(target, root, &p, Some(rel), None).map(|l| with_args(l, false))
            }
            "debug" => {
                let file = editor::inside(root, rel).map_err(bad)?;
                editor::write_breaks(&p.dir, &file, &b.breaks).map_err(bad)?;
                editor::debug_line(target, root, &p, rel).map(|l| with_args(l, false))
            }
            _ => editor::prompt_line(target, root, &p, None, None),
        }
        .map_err(bad)?;
        return Ok((line, Some(p)));
    }
    if b.mode == "debug" {
        return Err(bad(anyhow::anyhow!(
            "the debugger runs Python files on this PC (this PC, a .venv or a conda env)"
        )));
    }
    if b.mode == "cell" {
        return Ok((
            editor::cell_start(target, root, &b.code, &b.cell_name).map_err(bad)?,
            None,
        ));
    }
    let mode = match b.mode.as_str() {
        "file" => Mode::File,
        "repl" => Mode::Repl,
        "test" => Mode::Test,
        "check" => Mode::Check,
        other => return Err(bad(anyhow::anyhow!("'{other}' isn't a way to run"))),
    };
    let check = project_of(shared, store, root).and_then(|p| p.1);
    let line = editor::command_line(target, root, rel, mode, check.as_deref()).map_err(bad)?;
    let cargo = line.starts_with("cargo ");
    Ok((
        if mode == Mode::File {
            with_args(line, cargo)
        } else {
            line
        },
        None,
    ))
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
                let line = match prompt_of(id) {
                    Some(prompt) => {
                        let n = next_cell(id);
                        let file = root.join(&rel);
                        editor::write_cell(&prompt, n, &b.code, b.line, &file).map_err(bad)?;
                        editor::cell_call(n, &b.cell_name)
                    }
                    None => editor::cell_line(&b.code, &b.cell_name),
                };
                live::input(id, format!("{line}\r").as_bytes()).map_err(bad)?;
                return Ok(Json(
                    json!({"session": id, "reused": true, "vars": prompt_of(id).is_some()}),
                ));
            }
        }
    }
    if let Some(old) = b.replace {
        if live::get(old).is_some_and(|i| i.ended.is_none()) {
            live::stop(old);
        }
    }
    let (command, prompt) = run_command(&shared, &store, &b, &target, &root, &rel)?;
    let env_for = |cmd_exe: bool| editor::env_prefix(&b.env, cmd_exe).map_err(bad);
    let host_env = env_for(host_shell() == Shell::Cmd)?;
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
            let env = env_for(false)?;
            (shell, format!("cd '{dir}' && {env}{command}"), root.clone())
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
            if !host_env.is_empty() || b.mode.starts_with("pip") {
                return Err(bad(anyhow::anyhow!(
                    "the shared container starts fresh each run: pick an epic's container or this PC for environment variables and packages"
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
            let line = crate::toolkit_api::conda_first(
                &env.display().to_string(),
                Some(&format!("{host_env}{command}")),
            )
            .map_err(bad)?;
            (host_shell(), line, root.clone())
        }
        _ => (host_shell(), format!("{host_env}{command}"), root.clone()),
    };
    let id = live::open_shell(
        ShellAsk {
            shell,
            folder,
            first: Some(first),
            task_id: None,
            epic_id: None,
            source: if b.mode.starts_with("pip") {
                "Code page packages".into()
            } else {
                "Code page".into()
            },
            tag: json!({
                "editor": {
                    "folder": b.folder,
                    "path": rel,
                    "mode": b.mode,
                    "target": b.target,
                    "prompt": prompt.as_ref().map(|p| p.dir.display().to_string()),
                    "helper": prompt.as_ref().map(|p| p.helper.display().to_string()),
                }
            })
            .to_string(),
        },
        Some(shared.env.secrets.clone()),
    )
    .map_err(bad)?;
    let vars = prompt.is_some();
    if !b.mode.starts_with("pip") {
        let (vram, _) = gpu_now(&shared);
        let peak = forge_core::editor::usage::Peak {
            vram_start_mb: vram,
            ..Default::default()
        };
        if let Ok(mut all) = RUN_USE.lock() {
            all.retain(|(id, _)| live::get(*id).is_some());
            all.push((id, peak));
        }
    }
    if let (Some(p), Ok(mut all)) = (prompt, PROMPTS.lock()) {
        all.push((id, p, 1));
    }
    Ok(Json(
        json!({"session": id, "command": command, "vars": vars}),
    ))
}

/// What the Code page noted on a run it started (see `run`).
fn editor_tag(info: &live::Info) -> Option<serde_json::Value> {
    if info.tag.is_empty() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&info.tag).ok()?;
    v.get("editor")
        .cloned()
        .filter(serde_json::Value::is_object)
}

/// After a restart: the Python prompts that kept running get their
/// folders back, so cells and Variables carry on where they were.
pub fn restore_prompts() {
    let Ok(mut all) = PROMPTS.lock() else {
        return;
    };
    for info in live::list() {
        if info.ended.is_some() || all.iter().any(|(id, _, _)| *id == info.id) {
            continue;
        }
        let Some(tag) = editor_tag(&info) else {
            continue;
        };
        let (Some(dir), Some(helper)) = (tag["prompt"].as_str(), tag["helper"].as_str()) else {
            continue;
        };
        let p = editor::Prompt {
            dir: PathBuf::from(dir),
            helper: PathBuf::from(helper),
        };
        let n = editor::last_cell(&p.dir);
        all.push((info.id, p, n));
    }
}

#[derive(Deserialize)]
pub struct RunningQuery {
    folder: String,
}

/// The Code page's runs in a folder that are still going (or ended while
/// Forge was restarting), so the page can pick them up again.
pub async fn running(
    Extension(device): Extension<Device>,
    Query(q): Query<RunningQuery>,
) -> ApiResult {
    require_local(&device)?;
    let list: Vec<serde_json::Value> = live::list()
        .into_iter()
        .filter_map(|i| {
            let tag = editor_tag(&i)?;
            (tag["folder"].as_str() == Some(q.folder.as_str())).then(|| {
                json!({
                    "session": i.id,
                    "path": tag["path"],
                    "mode": tag["mode"],
                    "target": tag["target"],
                    "vars": prompt_of(i.id).is_some(),
                    "ended": i.ended.is_some(),
                    "exit_code": i.exit_code,
                    "reconnected": i.reconnected,
                })
            })
        })
        .collect();
    Ok(Json(json!({ "runs": list })))
}

#[derive(Deserialize)]
pub struct VarsQuery {
    session: u64,
}

/// The variables in a Python prompt the Code page started.
pub async fn vars(Extension(device): Extension<Device>, Query(q): Query<VarsQuery>) -> ApiResult {
    require_local(&device)?;
    let Some(p) = prompt_of(q.session) else {
        return Ok(Json(json!({"none": true})));
    };
    let ended = live::get(q.session).is_none_or(|i| i.ended.is_some());
    let mut v = editor::prompt_vars(&p.dir);
    v["ended"] = json!(ended);
    v["plots"] = json!(editor::prompt_plots(&p.dir));
    Ok(Json(v))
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
            tag: String::new(),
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

#[derive(Deserialize)]
pub struct FindQuery {
    folder: String,
    #[serde(default)]
    q: String,
}

/// Every file in the folder, for Ctrl+P.
pub async fn files(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<FindQuery>,
) -> ApiResult {
    let root = readable(&shared, &device, &q.folder)?;
    let (files, more) = tokio::task::spawn_blocking(move || editor::all_files(&root, 20_000))
        .await
        .map_err(anyhow::Error::from)?;
    Ok(Json(json!({"files": files, "more": more})))
}

/// Lines in the folder that hold some text, for Ctrl+Shift+F.
pub async fn search(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<FindQuery>,
) -> ApiResult {
    let root = readable(&shared, &device, &q.folder)?;
    let (hits, more) = tokio::task::spawn_blocking(move || editor::search(&root, &q.q, 500))
        .await
        .map_err(anyhow::Error::from)?
        .map_err(bad)?;
    Ok(Json(json!({"hits": hits, "more": more})))
}

#[derive(Deserialize)]
pub struct AskBody {
    /// The folder open on the Code page, for its notes and the ask's
    /// history; empty from an older window.
    #[serde(default)]
    folder: String,
    path: String,
    /// The whole file as it is in the editor.
    text: String,
    selection: String,
    first_line: usize,
    last_line: usize,
    /// explain, fix, test, tidy or change.
    kind: String,
    #[serde(default)]
    note: String,
    /// A model to ask; empty for Forge's pick.
    #[serde(default)]
    model: String,
}

/// Ask a model about selected code: an explanation, or new code for the
/// selection (or tests) that the page shows as a change to keep or undo.
pub async fn ask(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<AskBody>,
) -> ApiResult {
    require_local(&device)?;
    use forge_core::backend::Backend;
    use forge_core::chat::{ChatMessage, ChatOptions};
    let kind = editor::AskKind::parse(&b.kind).map_err(bad)?;
    if b.selection.trim().is_empty() {
        return Err(bad(anyhow::anyhow!("select some code first")));
    }
    if kind == editor::AskKind::Change && b.note.trim().is_empty() {
        return Err(bad(anyhow::anyhow!("say what to change")));
    }
    let cfg = shared.env.config.pick(None).map_err(bad)?;
    let backend = Backend::connect_with(cfg, Some(&shared.env.secrets)).map_err(bad)?;
    let wanted = Some(b.model.trim()).filter(|m| !m.is_empty());
    let model = crate::quick_api::choose(&shared, &backend, wanted)
        .await
        .ok_or_else(|| {
            bad(anyhow::anyhow!(
                "no model to ask: install one on the Models page"
            ))
        })?;
    let language = editor::language_of(&b.path);
    let folder = editor::folder(&b.folder)
        .ok()
        .map(|f| f.display().to_string());
    let notes = match &folder {
        Some(f) => {
            let all = shared.store()?.code_notes(f, &b.path)?;
            forge_core::code_notes::ask_text(&forge_core::code_notes::near(
                &all,
                b.first_line as i64,
                b.last_line as i64,
            ))
        }
        None => String::new(),
    };
    let (system, user) = editor::ask_messages(&editor::Ask {
        kind,
        path: &b.path,
        language,
        file: &b.text,
        first_line: b.first_line,
        last_line: b.last_line,
        selection: &b.selection,
        note: &b.note,
        notes: &notes,
    });
    let messages = vec![ChatMessage::system(&system), ChatMessage::user(&user)];
    let options = ChatOptions {
        num_ctx: Some(16_384),
        ..Default::default()
    };
    let started = std::time::Instant::now();
    let reply = tokio::time::timeout(
        Duration::from_secs(300),
        backend.chat(&model, &messages, &[], &options, |_| {}),
    )
    .await
    .map_err(|_| bad(anyhow::anyhow!("{model} took more than 5 minutes")))?
    .map_err(|e| bad(anyhow::anyhow!("{model}: {e:#}")))?;
    let answer = forge_core::variety::strip_thinking(&reply.content)
        .trim()
        .to_string();
    let (code, words) = editor::split_answer(&answer);
    let code = code.map(|c| {
        if kind.edits() {
            editor::keep_indent(&b.selection, &c)
        } else {
            c
        }
    });
    // Kept for the file's ask history (Deep view › Asks about this file).
    let shown = if kind.edits() && code.is_some() || kind == editor::AskKind::Test {
        words.clone()
    } else {
        answer.clone()
    };
    let ask_id = match &folder {
        Some(f) => Some(
            shared
                .store()?
                .add_code_ask(&forge_core::store::NewCodeAsk {
                    folder: f,
                    path: &b.path,
                    kind: &b.kind,
                    note: &b.note,
                    model: &model,
                    first_line: b.first_line as i64,
                    last_line: b.last_line as i64,
                    selection: &forge_core::tools::truncate_middle(&b.selection, 4_000),
                    answer: &forge_core::tools::truncate_middle(&shown, 8_000),
                    code: code.as_deref(),
                })?,
        ),
        None => None,
    };
    if kind.edits() && code.is_none() {
        return Ok(Json(json!({
            "model": model,
            "answer": answer,
            "note": "The model answered in words only, with no new code.",
            "ms": started.elapsed().as_millis() as u64,
            "ask_id": ask_id,
        })));
    }
    let models: Vec<String> = backend
        .list_models()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|m| m.name)
        .filter(|n| !n.contains("embed"))
        .collect();
    Ok(Json(json!({
        "model": model,
        "answer": if kind.edits() || kind == editor::AskKind::Test { words } else { answer },
        "code": code,
        "edits": kind.edits(),
        "models": models,
        "ms": started.elapsed().as_millis() as u64,
        "ask_id": ask_id,
    })))
}

#[derive(Deserialize)]
pub struct PlotQuery {
    session: u64,
    name: String,
}

/// A chart a Python prompt saved.
pub async fn plot(
    Extension(device): Extension<Device>,
    Query(q): Query<PlotQuery>,
) -> Result<axum::response::Response, ApiError> {
    require_local(&device)?;
    use axum::response::IntoResponse;
    let p = prompt_of(q.session)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "that prompt has gone".into()))?;
    if !editor::is_plot_name(&q.name) {
        return Err(ApiError(StatusCode::NOT_FOUND, "no such chart".into()));
    }
    // Picked from the folder's own list, never a path built from the request.
    let name = editor::prompt_plots(&p.dir)
        .into_iter()
        .find(|n| *n == q.name)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no such chart".into()))?;
    let bytes = std::fs::read(p.dir.join("plots").join(name)).map_err(anyhow::Error::from)?;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "image/png"),
            (axum::http::header::CACHE_CONTROL, "max-age=3600"),
        ],
        bytes,
    )
        .into_response())
}

/// A file's fingerprint on disk now, to notice a task changing it.
pub async fn stat(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<At>,
) -> ApiResult {
    let root = readable(&shared, &device, &q.folder)?;
    no_links_out(&device, &root, &q.path)?;
    match editor::open(&root, &q.path) {
        Ok(f) => Ok(Json(json!({"hash": f.hash}))),
        Err(_) => Ok(Json(json!({"gone": true}))),
    }
}

#[derive(Deserialize)]
pub struct FolderQuery {
    folder: String,
    #[serde(default)]
    path: String,
}

/// The folder's git state: branch and changed files.
pub async fn git_status(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<FolderQuery>,
) -> ApiResult {
    let root = readable(&shared, &device, &q.folder)?;
    let s = editor::git::status(&root).await.map_err(bad)?;
    Ok(Json(serde_json::to_value(s).map_err(anyhow::Error::from)?))
}

/// One file's diff since the last commit, and its history.
pub async fn git_file(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<FolderQuery>,
) -> ApiResult {
    let root = readable(&shared, &device, &q.folder)?;
    let diff = editor::git::diff(&root, &q.path).await.map_err(bad)?;
    let history = editor::git::history(&root, &q.path).await.map_err(bad)?;
    Ok(Json(
        json!({"diff": forge_core::tools::truncate_middle(&diff, 200_000), "history": history}),
    ))
}

#[derive(Deserialize)]
pub struct CommitBody {
    folder: String,
    paths: Vec<String>,
    message: String,
}

/// Commit the picked files, with your own git name.
pub async fn git_commit(
    Extension(device): Extension<Device>,
    Json(b): Json<CommitBody>,
) -> ApiResult {
    require_local(&device)?;
    let root = editor::folder(&b.folder).map_err(bad)?;
    let hash = editor::git::commit(&root, &b.paths, &b.message)
        .await
        .map_err(bad)?;
    Ok(Json(json!({"commit": hash})))
}

#[derive(Deserialize)]
pub struct CompleteBody {
    path: String,
    before: String,
    #[serde(default)]
    after: String,
    model: String,
}

/// A few words of code to show greyed at the cursor (Tab takes them),
/// from the small model you picked.
pub async fn complete(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<CompleteBody>,
) -> ApiResult {
    require_local(&device)?;
    use forge_core::backend::Backend;
    use forge_core::chat::{ChatMessage, ChatOptions};
    let model = b.model.trim();
    if model.is_empty() {
        return Err(bad(anyhow::anyhow!("pick a model for completions first")));
    }
    let cfg = shared.env.config.pick(None).map_err(bad)?;
    let backend = Backend::connect_with(cfg, Some(&shared.env.secrets)).map_err(bad)?;
    let (system, user) =
        editor::complete_messages(editor::language_of(&b.path), &b.before, &b.after);
    let messages = vec![ChatMessage::system(&system), ChatMessage::user(&user)];
    let options = ChatOptions {
        num_ctx: Some(4096),
        temperature: Some(0.2),
        think: Some(false),
        keep_alive: Some("30m".into()),
        ..Default::default()
    };
    let reply = tokio::time::timeout(
        Duration::from_secs(20),
        backend.chat(model, &messages, &[], &options, |_| {}),
    )
    .await
    .map_err(|_| bad(anyhow::anyhow!("{model} was too slow for a completion")))?
    .map_err(|e| bad(anyhow::anyhow!("{model}: {e:#}")))?;
    let text = forge_core::variety::strip_thinking(&reply.content);
    Ok(Json(
        json!({"text": editor::clean_completion(text, &b.before)}),
    ))
}

/// The models installed, for the completion and ask pickers.
pub async fn models(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let cfg = shared.env.config.pick(None).map_err(bad)?;
    let backend =
        forge_core::backend::Backend::connect_with(cfg, Some(&shared.env.secrets)).map_err(bad)?;
    let mut names: Vec<String> = backend
        .list_models()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|m| m.name)
        .filter(|n| !n.contains("embed"))
        .collect();
    names.sort();
    Ok(Json(json!({"models": names})))
}

// ---------- debugging ----------

#[derive(Deserialize)]
pub struct DebugQuery {
    session: u64,
}

/// Where a debug run is: stopped (file, line, stack, locals), running or
/// done.
pub async fn debug_state(
    Extension(device): Extension<Device>,
    Query(q): Query<DebugQuery>,
) -> ApiResult {
    require_local(&device)?;
    let Some(p) = prompt_of(q.session) else {
        return Ok(Json(json!({"none": true})));
    };
    let mut v = editor::debug_state(&p.dir);
    v["ended"] = json!(live::get(q.session).is_none_or(|i| i.ended.is_some()));
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct DebugBody {
    session: u64,
    seq: u64,
    cmd: String,
}

/// Continue, step over, step into, step out or stop.
pub async fn debug_step(
    Extension(device): Extension<Device>,
    Json(b): Json<DebugBody>,
) -> ApiResult {
    require_local(&device)?;
    let p = prompt_of(b.session).ok_or_else(|| bad(anyhow::anyhow!("that debug run has ended")))?;
    editor::debug_command(&p.dir, b.seq, &b.cmd).map_err(bad)?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct BreaksBody {
    session: u64,
    folder: String,
    path: String,
    lines: Vec<u32>,
}

/// Breakpoints changed while a debug run is going: it picks them up the
/// next time it stops.
pub async fn debug_breaks(
    Extension(device): Extension<Device>,
    Json(b): Json<BreaksBody>,
) -> ApiResult {
    require_local(&device)?;
    let Some(p) = prompt_of(b.session) else {
        return Ok(Json(json!({"none": true})));
    };
    let root = editor::folder(&b.folder).map_err(bad)?;
    let file = editor::inside(&root, &b.path).map_err(bad)?;
    editor::write_breaks(&p.dir, &file, &b.lines).map_err(bad)?;
    Ok(Json(json!({"ok": true})))
}

// ---------- packages ----------

#[derive(Deserialize)]
pub struct PackagesQuery {
    folder: String,
    #[serde(default)]
    target: String,
}

/// The Python packages installed in the place picked to run in.
pub async fn packages(
    Extension(device): Extension<Device>,
    Query(q): Query<PackagesQuery>,
) -> ApiResult {
    require_local(&device)?;
    let root = editor::folder(&q.folder).map_err(bad)?;
    let target = Target::parse(&q.target).map_err(bad)?;
    let Some(py) = editor::python_exe(&target, &root) else {
        return Ok(Json(json!({
            "unsupported": "Forge lists packages for Python on this PC, a .venv or a conda env. Open a terminal in a container to see its packages."
        })));
    };
    let list = |program: PathBuf, args: Vec<String>| {
        let root = root.clone();
        async move {
            let mut cmd = tokio::process::Command::new(program);
            cmd.no_window()
                .args(&args)
                .current_dir(&root)
                .env("PIP_DISABLE_PIP_VERSION_CHECK", "1")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);
            let out = tokio::time::timeout(Duration::from_secs(30), cmd.output())
                .await
                .ok()?
                .ok()?;
            if !out.status.success() {
                return None;
            }
            serde_json::from_slice::<Vec<Value>>(&out.stdout).ok()
        }
    };
    let pip = vec![
        "-m".into(),
        "pip".into(),
        "list".into(),
        "--format=json".into(),
    ];
    let mut via = "pip";
    let mut found = list(py.clone(), pip).await;
    if found.is_none() {
        let env = editor::env_dir(&target, &root);
        if let Some(uv) = editor::find_program("uv", env.as_deref()) {
            let args = vec![
                "pip".into(),
                "list".into(),
                "--format=json".into(),
                "--python".into(),
                py.display().to_string(),
            ];
            found = list(uv, args).await;
            via = "uv";
        }
    }
    let Some(found) = found else {
        return Ok(Json(json!({
            "error": format!("Forge couldn't list packages with {} (is Python there, with pip?)", py.display())
        })));
    };
    let mut rows: Vec<Value> = found
        .into_iter()
        .map(|p| json!({"name": p["name"], "version": p["version"]}))
        .collect();
    rows.sort_by_key(|r| r["name"].as_str().unwrap_or("").to_lowercase());
    Ok(Json(
        json!({"packages": rows, "via": via, "python": py.display().to_string()}),
    ))
}

// ---------- what a run uses ----------

/// The most each Code page run used so far, by Terminal session.
static RUN_USE: std::sync::Mutex<Vec<(u64, forge_core::editor::usage::Peak)>> =
    std::sync::Mutex::new(Vec::new());

/// GPU memory in use (all GPUs, all programs) and the busiest GPU's load,
/// from the service's latest reading.
fn gpu_now(shared: &Shared) -> (Option<u64>, Option<u32>) {
    let Some(r) = shared.reading().filter(|r| !r.gpus.is_empty()) else {
        return (None, None);
    };
    let vram = r.gpus.iter().map(|g| g.vram_used_mb).sum();
    let util = r.gpus.iter().filter_map(|g| g.util_percent).max();
    (Some(vram), util)
}

#[derive(Deserialize)]
pub struct UsageQuery {
    session: u64,
}

/// What a run uses now and the most it used: RAM and CPU of its programs
/// on this PC, and GPU memory and load while it runs.
pub async fn usage(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<UsageQuery>,
) -> ApiResult {
    require_local(&device)?;
    let Some(info) = live::get(q.session) else {
        return Ok(Json(json!({"none": true})));
    };
    // A Python file run through the helper is done when its file is,
    // though its prompt stays open.
    let finished = prompt_of(q.session).and_then(|p| editor::prompt_ran(&p.dir));
    let ended = info.ended.is_some();
    let now = match (ended || finished.is_some(), info.pid) {
        (false, Some(pid)) => {
            tokio::task::spawn_blocking(move || forge_core::editor::usage::tree_now(pid))
                .await
                .ok()
        }
        _ => None,
    };
    let (vram, util) = gpu_now(&shared);
    let peak = {
        let mut all = RUN_USE
            .lock()
            .map_err(|_| bad(anyhow::anyhow!("busy, try again")))?;
        let Some((_, peak)) = all.iter_mut().find(|(id, _)| *id == q.session) else {
            return Ok(Json(json!({"none": true})));
        };
        if let Some(n) = &now {
            peak.add(n, vram, util);
        }

        peak.clone()
    };
    let seconds = (info.ended.unwrap_or_else(chrono::Utc::now) - info.started).num_seconds();
    Ok(Json(json!({
        "now": now,
        "peak": peak,
        "gpu_util_now": if ended { None } else { util },
        "seconds": seconds,
        "ended": ended || finished.is_some(),
        "finished_seconds": finished,
        "contained": info.contained || info.title.contains(" run --rm "),
    })))
}
