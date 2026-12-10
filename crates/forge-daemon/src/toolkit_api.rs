//! Library › Tools, This PC › History and This PC › Environments: the
//! tools library (built-in tools, My tools, every project's saved
//! commands), running one in the Terminal panel, the command history, and
//! your conda environments (see `forge_core::toolkit`, `commands`,
//! `conda`).
//!
//! Reading works from any paired device; running, saving and removing
//! work only on this PC.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::{Extension, Json};
use forge_core::commands::{self, Saved};
use forge_core::conda;
use forge_core::live::{self, Shell, ShellAsk};
use forge_core::store::{Device, HistoryQuery};
use forge_core::toolkit;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiResult};
use crate::Shared;

#[derive(Deserialize, Default)]
pub struct Search {
    #[serde(default)]
    q: String,
}

fn saved_json(s: &Saved, project: Option<&str>) -> Value {
    let mut v = serde_json::to_value(s).unwrap_or_default();
    v["slots"] = json!(commands::slots(&s.command));
    v["project"] = json!(project);
    if !s.every.is_empty() {
        v["every_words"] = json!(forge_core::schedule::describe(&s.every));
    }
    v
}

fn matches(q: &str, s: &Saved) -> bool {
    toolkit::score(q, &s.name, &s.note, &s.group, &s.command, &s.conda_env) > 0
}

/// The tools library: built-in tools (with whether this PC has their
/// program), My tools and each project's saved commands; `?q=` searches
/// them all by plain words.
pub async fn list(State(shared): State<Arc<Shared>>, Query(s): Query<Search>) -> ApiResult {
    let store = shared.store()?;
    let q = s.q.trim();
    let mut have: HashMap<&str, bool> = HashMap::new();
    let built: Vec<Value> = toolkit::search(q)
        .into_iter()
        .map(|t| {
            let ok = *have
                .entry(t.needs)
                .or_insert_with(|| toolkit::have(t.needs));
            let mut v = serde_json::to_value(t).unwrap_or_default();
            v["slots"] = json!(commands::slots(t.command));
            v["have"] = json!(ok);
            v
        })
        .collect();
    let data_dir = shared.paths.data_dir.clone();
    let mine: Vec<Value> = commands::mine_with_files(&store, &data_dir)?
        .iter()
        .filter(|c| matches(q, c))
        .map(|c| saved_json(c, None))
        .collect();
    let mut saved: Vec<Value> = Vec::new();
    let mut problems = commands::load_files(&commands::tools_dir(&data_dir)).1;
    for p in store.list_projects()? {
        if let Some(root) = p.root.as_deref() {
            problems.extend(
                commands::load_files(&commands::project_tools_dir(std::path::Path::new(root))).1,
            );
        }
        for c in commands::project_with_files(&store, &p.name, p.root.as_deref())?
            .iter()
            .filter(|c| matches(q, c))
        {
            saved.push(saved_json(c, Some(&p.name)));
        }
    }
    let picks: Vec<Value> = toolkit::PICK_KINDS
        .iter()
        .map(|(k, what)| json!({"kind": k, "what": what}))
        .collect();
    Ok(Json(json!({
        "tools": built,
        "mine": mine,
        "saved": saved,
        "picks": picks,
        "windows": cfg!(windows),
        "tools_dir": commands::tools_dir(&data_dir),
        "file_problems": problems,
        "pcs": other_pcs(&shared),
    })))
}

/// The values to pick from for a `{pick:…}`.
pub async fn pick(State(shared): State<Arc<Shared>>, Path(kind): Path<String>) -> ApiResult {
    let docker = {
        let store = shared.store()?;
        forge_core::sandbox::effective(&store, &shared.env.config.sandbox)?
            .0
            .docker
    };
    match toolkit::pick_list(&kind, &docker).await {
        Ok(values) => Ok(Json(json!({ "values": values }))),
        Err(e) => Ok(Json(json!({ "values": [], "error": format!("{e:#}") }))),
    }
}

#[derive(Deserialize)]
pub struct Fill {
    command: String,
    #[serde(default)]
    values: HashMap<String, String>,
    #[serde(default)]
    conda_env: String,
}

/// The exact command line a tool runs with these values.
fn line_of(f: &Fill) -> anyhow::Result<String> {
    let line = commands::fill(&f.command, &f.values)?;
    let env = f.conda_env.trim();
    if env.is_empty() {
        return Ok(line);
    }
    let c = conda::find().ok_or_else(|| {
        anyhow::anyhow!("it runs in the conda environment {env}, but conda isn't on this PC")
    })?;
    Ok(c.wrap(std::path::Path::new(env), &line))
}

/// The exact command a tool would run, for the box under its values.
pub async fn preview(Json(f): Json<Fill>) -> ApiResult {
    Ok(Json(match line_of(&f) {
        Ok(line) => json!({ "line": line }),
        Err(e) => json!({ "line": null, "missing": format!("{e:#}") }),
    }))
}

#[derive(Deserialize)]
pub struct RunTool {
    #[serde(flatten)]
    fill: Fill,
    /// The tool's name, for the history.
    #[serde(default)]
    name: String,
    /// Where it runs: a folder, a project's folder, or Forge's data folder.
    #[serde(default)]
    folder: Option<String>,
    #[serde(default)]
    project: Option<String>,
    /// Another PC to run it on (a backend with `forge agent`); empty for
    /// this one.
    #[serde(default)]
    pc: String,
    #[serde(default)]
    minutes: Option<u64>,
}

/// The other PCs commands can run on: backends with a `forge agent`.
pub fn other_pcs(shared: &Shared) -> Vec<String> {
    shared
        .env
        .config
        .backends
        .iter()
        .filter(|b| b.agent_url.is_some())
        .map(|b| b.name.clone())
        .collect()
}

/// The backend of another PC by name.
pub fn pc_named(shared: &Shared, pc: &str) -> anyhow::Result<forge_core::backend::BackendConfig> {
    shared
        .env
        .config
        .backends
        .iter()
        .find(|b| b.agent_url.is_some() && b.name.eq_ignore_ascii_case(pc.trim()))
        .cloned()
        .ok_or_else(|| {
            anyhow::anyhow!(
                "there is no other PC called {pc}: add agent_url and agent_token to its backend in forge.toml"
            )
        })
}

/// Start a command on another PC, shown in the Terminal panel here; its
/// session.
pub async fn run_on_pc(
    shared: &Shared,
    pc: &str,
    command: &str,
    folder: &str,
    minutes: u64,
    source: &str,
) -> anyhow::Result<(
    u64,
    tokio::task::JoinHandle<forge_core::agent::RemoteResult>,
)> {
    let cfg = pc_named(shared, pc)?;
    forge_core::agent::start_remote_shown(
        &cfg,
        shared.env.secrets.clone(),
        forge_core::agent::RemoteStart {
            command: command.to_string(),
            folder: folder.to_string(),
            minutes,
        },
        source,
    )
    .await
}

/// The folder a tool runs in.
fn folder_of(shared: &Shared, folder: Option<&str>, project: Option<&str>) -> PathBuf {
    if let Some(f) = folder.map(str::trim).filter(|f| !f.is_empty()) {
        let p = PathBuf::from(f);
        if p.is_dir() {
            return p;
        }
    }
    if let Some(name) = project {
        if let Ok(Some(root)) = shared
            .store()
            .and_then(|s| s.get_project(name))
            .map(|p| p.and_then(|p| p.root))
        {
            let p = PathBuf::from(root);
            if p.is_dir() {
                return p;
            }
        }
    }
    shared.paths.data_dir.clone()
}

/// The shell tools run in: Command Prompt on Windows (its `&&` works in
/// every version), sh elsewhere.
fn tool_shell() -> Shell {
    if cfg!(windows) {
        Shell::Cmd
    } else {
        Shell::Sh
    }
}

/// Run a tool in the Terminal panel, on this PC only: it opens a shell
/// that runs the command and stays open, so you can answer it, type more,
/// or run it again.
pub async fn run(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<RunTool>,
) -> ApiResult {
    require_local(&device)?;
    if !b.pc.trim().is_empty() {
        if !b.fill.conda_env.trim().is_empty() {
            return Err(anyhow::anyhow!(
                "conda environments are only known on this PC: put the activate step in the command to run it on {}",
                b.pc
            )
            .into());
        }
        let line = commands::fill(&b.fill.command, &b.fill.values)?;
        let (id, _) = run_on_pc(
            &shared,
            &b.pc,
            &line,
            b.folder.as_deref().unwrap_or(""),
            b.minutes.unwrap_or(30),
            b.name.trim(),
        )
        .await?;
        return Ok(Json(json!({ "id": id, "line": line, "pc": b.pc })));
    }
    let line = line_of(&b.fill)?;
    let folder = folder_of(&shared, b.folder.as_deref(), b.project.as_deref());
    let id = live::open_shell(
        ShellAsk {
            shell: tool_shell(),
            folder,
            first: Some(line.clone()),
            task_id: None,
            epic_id: None,
            source: b.name.trim().to_string(),
        },
        Some(shared.env.secrets.clone()),
    )?;
    Ok(Json(json!({ "id": id, "line": line })))
}

/// My tools.
pub async fn mine(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    Ok(Json(json!({ "tools": commands::load_mine(&store)? })))
}

#[derive(Deserialize)]
pub struct SaveMine {
    tools: Vec<Saved>,
}

/// Save My tools (the whole list), on this PC only.
pub async fn save_mine(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<SaveMine>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    Ok(Json(
        json!({ "tools": commands::save_mine(&store, &b.tools)? }),
    ))
}

#[derive(Deserialize)]
pub struct AddMine {
    #[serde(flatten)]
    tool: Saved,
    /// Save it to this project's saved commands instead of My tools.
    #[serde(default)]
    project: Option<String>,
}

/// Save one command as a tool (from the history or the library): to My
/// tools, or to a project's saved commands. On this PC only.
pub async fn add_mine(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<AddMine>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    match b.project.as_deref().filter(|p| !p.trim().is_empty()) {
        Some(p) => {
            if store.get_project(p)?.is_none() {
                return Err(anyhow::anyhow!("there is no project {p}").into());
            }
            let mut list = commands::load(&store, p)?;
            list.retain(|c| !c.name.eq_ignore_ascii_case(b.tool.name.trim()));
            list.push(b.tool);
            let kept = commands::save(&store, p, &list)?;
            Ok(Json(json!({ "project": p, "commands": kept })))
        }
        None => Ok(Json(
            json!({ "tools": commands::add_mine(&store, b.tool)? }),
        )),
    }
}

#[derive(Deserialize, Default)]
pub struct HistoryParams {
    #[serde(default)]
    q: String,
    #[serde(default)]
    who: String,
    #[serde(default)]
    task: Option<i64>,
    #[serde(default)]
    before: Option<i64>,
    #[serde(default)]
    limit: Option<usize>,
}

/// The command history, newest first, with each task's title.
pub async fn history(
    State(shared): State<Arc<Shared>>,
    Query(p): Query<HistoryParams>,
) -> ApiResult {
    let store = shared.store()?;
    let limit = p.limit.unwrap_or(100);
    let list = store.command_history(&HistoryQuery {
        text: p.q,
        who: p.who,
        task_id: p.task,
        before: p.before,
        limit,
    })?;
    let mut titles: HashMap<i64, String> = HashMap::new();
    let rows: Vec<Value> = list
        .iter()
        .map(|c| {
            let mut v = serde_json::to_value(c).unwrap_or_default();
            if let Some(t) = c.task_id {
                let title = titles
                    .entry(t)
                    .or_insert_with(|| {
                        store
                            .get_task(t)
                            .ok()
                            .flatten()
                            .map(|t| t.title)
                            .unwrap_or_default()
                    })
                    .clone();
                v["task_title"] = json!(title);
            }
            v
        })
        .collect();
    let more = list.len() == limit;
    Ok(Json(json!({ "commands": rows, "more": more })))
}

fn found() -> anyhow::Result<conda::Conda> {
    conda::find().ok_or_else(|| {
        anyhow::anyhow!(
            "conda isn't on this PC: install Miniconda or Miniforge, or add conda to PATH"
        )
    })
}

/// Who uses each environment: saved commands and My tools that run in it.
fn used_by(shared: &Shared) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    let Ok(store) = shared.store() else {
        return out;
    };
    for t in commands::mine_with_files(&store, &shared.paths.data_dir).unwrap_or_default() {
        if !t.conda_env.is_empty() {
            out.entry(t.conda_env.clone())
                .or_default()
                .push(format!("My tools › {}", t.name));
        }
    }
    for p in store.list_projects().unwrap_or_default() {
        for c in
            commands::project_with_files(&store, &p.name, p.root.as_deref()).unwrap_or_default()
        {
            if !c.conda_env.is_empty() {
                out.entry(c.conda_env.clone())
                    .or_default()
                    .push(format!("{} › {}", p.name, c.name));
            }
        }
    }
    out
}

/// Your conda environments: Python, packages, size (worked out in the
/// background: `sizes_pending` says to look again) and who uses each.
pub async fn conda_envs(State(shared): State<Arc<Shared>>) -> ApiResult {
    let Some(c) = conda::find() else {
        return Ok(Json(json!({ "found": false, "envs": [] })));
    };
    let envs = c.envs().await?;
    conda::sizes(envs.iter().map(|e| e.path.clone()).collect());
    let used = used_by(&shared);
    let pending = envs.iter().any(|e| e.size.is_none());
    let rows: Vec<Value> = envs
        .iter()
        .map(|e| {
            let mut v = serde_json::to_value(e).unwrap_or_default();
            v["used_by"] = json!(used.get(&e.name).cloned().unwrap_or_default());
            v
        })
        .collect();
    let total: u64 = envs.iter().filter_map(|e| e.size).sum();
    Ok(Json(json!({
        "found": true,
        "exe": c.exe,
        "root": c.root,
        "envs": rows,
        "sizes_pending": pending,
        "total_size": total,
        "exports": exports_dir(&shared),
    })))
}

fn exports_dir(shared: &Shared) -> PathBuf {
    shared.paths.data_dir.join("conda-exports")
}

/// An environment's packages.
pub async fn conda_packages(Path(name): Path<String>) -> ApiResult {
    let c = found()?;
    let env = c.env(&name).await?;
    let packages = c.packages(&env).await?;
    Ok(Json(json!({ "env": env, "packages": packages })))
}

/// Keep an environment's `.yml` in Forge's data folder.
pub async fn conda_export(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let c = found()?;
    let env = c.env(&name).await?;
    let file = c.export(&env, &exports_dir(&shared)).await?;
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    Ok(Json(json!({ "file": file, "text": text })))
}

/// Remove an environment, on this PC only: never base, and its `.yml` is
/// kept first so you can make it again.
pub async fn conda_remove(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let c = found()?;
    let env = c.env(&name).await?;
    let kept = c.remove(&env, &exports_dir(&shared)).await?;
    Ok(Json(json!({ "removed": env.name, "exported": kept })))
}

/// The line a shell runs first to be inside an environment.
pub(crate) fn conda_first(env: &str, then: Option<&str>) -> anyhow::Result<String> {
    let c = found()?;
    let on = c.activate_line(std::path::Path::new(env));
    Ok(match then.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => format!("{on} && {t}"),
        None => on,
    })
}

#[derive(Deserialize)]
pub struct RunByName {
    /// A built-in tool's id or name, one of My tools, or a project's saved
    /// command.
    name: String,
    #[serde(default)]
    values: HashMap<String, String>,
    /// Look in this project's saved commands too.
    #[serde(default)]
    project: Option<String>,
    /// A tool that changes things needs this, after you have seen its
    /// command.
    #[serde(default)]
    sure: bool,
    /// Wait up to this long for it to end (at most 600).
    #[serde(default)]
    wait_seconds: u64,
}

/// A tool found by name: its command, where it runs and how careful to be.
struct Found {
    name: String,
    command: String,
    conda_env: String,
    minutes: u64,
    pc: String,
    folder: PathBuf,
    changes: bool,
}

fn find_by_name(shared: &Shared, name: &str, project: Option<&str>) -> anyhow::Result<Found> {
    let store = shared.store()?;
    let want = name.trim();
    let same = |s: &str| s.eq_ignore_ascii_case(want);
    let from_saved = |s: Saved, folder: PathBuf| Found {
        name: s.name,
        command: s.command,
        conda_env: s.conda_env,
        minutes: s.minutes,
        pc: s.pc,
        folder,
        changes: false,
    };
    let mut projects = store.list_projects()?;
    // The named project first.
    if let Some(p) = project {
        projects.sort_by_key(|x| !x.name.eq_ignore_ascii_case(p));
    }
    for p in &projects {
        if let Some(s) = commands::project_with_files(&store, &p.name, p.root.as_deref())?
            .into_iter()
            .find(|s| same(&s.name))
        {
            let folder = folder_of(shared, None, Some(&p.name));
            return Ok(from_saved(s, folder));
        }
    }
    if let Some(s) = commands::mine_with_files(&store, &shared.paths.data_dir)?
        .into_iter()
        .find(|s| same(&s.name))
    {
        return Ok(from_saved(s, shared.paths.data_dir.clone()));
    }
    if let Some(t) = toolkit::BUILT_IN
        .iter()
        .find(|t| same(t.id) || same(t.name))
    {
        return Ok(Found {
            name: t.name.into(),
            command: t.command.into(),
            conda_env: String::new(),
            minutes: 30,
            pc: String::new(),
            folder: shared.paths.data_dir.clone(),
            changes: t.risk == toolkit::Risk::Changes,
        });
    }
    anyhow::bail!("there is no tool called {want}: search with forge_tools first")
}

/// Run a tool by name to its end, on this PC only (`forge mcp` uses it): it
/// shows in the Terminal panel and the history like any other.
pub async fn run_by_name(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<RunByName>,
) -> ApiResult {
    require_local(&device)?;
    let f = find_by_name(&shared, &b.name, b.project.as_deref())?;
    let line = commands::fill(&f.command, &b.values)?;
    if f.changes && !b.sure {
        return Ok(Json(json!({
            "ran": false,
            "line": line,
            "said": format!("{} changes things on this PC. It would run: {line}\nCheck with the person, then run it again with sure: true.", f.name),
        })));
    }
    let source = format!("{} (asked over MCP)", f.name);
    let (id, done) = if f.pc.is_empty() {
        let line = line_of(&Fill {
            command: f.command.clone(),
            values: b.values.clone(),
            conda_env: f.conda_env.clone(),
        })?;
        let (folder, minutes, src) = (f.folder.clone(), f.minutes, source.clone());
        let done = tokio::spawn(async move {
            commands::run_shown(&folder, &line, minutes, &src)
                .await
                .unwrap_or_else(|e| (None, format!("{e:#}"), false))
        });
        // Its session shows as soon as it starts.
        let mut id = None;
        for _ in 0..30 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            id = live::list()
                .into_iter()
                .filter(|i| i.source == source)
                .map(|i| i.id)
                .max();
            if id.is_some() || done.is_finished() {
                break;
            }
        }
        (id, done)
    } else {
        let (id, done) = run_on_pc(&shared, &f.pc, &line, "", f.minutes, &source).await?;
        (Some(id), done)
    };
    let wait = std::time::Duration::from_secs(b.wait_seconds.min(600));
    match tokio::time::timeout(wait, done).await {
        Ok(Ok((code, out, timed_out))) => Ok(Json(json!({
            "ran": true,
            "line": line,
            "session": id,
            "done": true,
            "exit_code": code,
            "timed_out": timed_out,
            "output": shared.env.secrets.redact(&out),
        }))),
        _ => Ok(Json(json!({
            "ran": true,
            "line": line,
            "session": id,
            "done": false,
        }))),
    }
}

/// Make one of My tools a file in Forge's tools folder, on this PC only.
pub async fn mine_to_file(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<SaveAsFile>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let path = commands::move_to_file(&store, &shared.paths.data_dir, &b.name)?;
    Ok(Json(json!({ "file": path })))
}

#[derive(Deserialize)]
pub struct SaveAsFile {
    name: String,
}
