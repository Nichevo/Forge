//! Projects in the window: an overview of each with what needs you, what
//! runs and what it cost this month; new projects; colour, priority and
//! defaults; moving a task and "do this next".

use forge_core::Locked;
use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::{Extension, Json};
use chrono::{Datelike, TimeZone, Utc};
use forge_core::store::{ApprovalStatus, Device, ProjectDefaults, TaskStatus};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiResult};
use crate::Shared;

/// Colours given to projects that have none, in turn.
const PALETTE: [&str; 8] = [
    "#2f6fb0", "#2f8a4c", "#b7791f", "#8e44ad", "#c0392b", "#16a085", "#d35400", "#5d6d7e",
];

/// Every project with its counts, for the switcher and the overview.
pub async fn overview(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let mut projects = store.list_projects()?;
    if !projects.iter().any(|p| p.name == "inbox") {
        projects.push(store.set_project("inbox", None, None)?);
    }
    let tasks = store.list_tasks(None)?;
    let project_of: HashMap<i64, String> =
        tasks.iter().map(|t| (t.id, t.project.clone())).collect();
    let approvals = store.list_approvals(Some(ApprovalStatus::Pending))?;
    let epics = store.list_epics()?;
    let schedules = store.list_schedules()?;
    let now = Utc::now();
    let month_start = chrono::Local
        .with_ymd_and_hms(
            chrono::Local::now().year(),
            chrono::Local::now().month(),
            1,
            0,
            0,
            0,
        )
        .single()
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or(now);
    let mut cost: HashMap<String, f64> = HashMap::new();
    for r in forge_core::costs::runs(&store, &shared.env.config, month_start, None)? {
        if let (Some(c), Some(p)) = (r.cost, project_of.get(&r.task_id)) {
            *cost.entry(p.clone()).or_default() += c;
        }
    }
    let currency = forge_core::costs::effective(&store, &shared.env.config.costs)?.currency;
    // Runs a day over the last 30 days, for each project's sparkline.
    let today = now.date_naive();
    let first = today - chrono::Duration::days(29);
    let mut days: HashMap<String, Vec<i64>> = HashMap::new();
    let since = first
        .and_hms_opt(0, 0, 0)
        .map(|d| d.and_utc())
        .unwrap_or(now);
    for (p, day, n) in store.runs_per_project_day(since)? {
        if let Ok(d) = chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d") {
            let i = (d - first).num_days();
            if (0..30).contains(&i) {
                days.entry(p).or_insert_with(|| vec![0; 30])[i as usize] += n;
            }
        }
    }
    let out: Vec<Value> = projects
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mine: Vec<_> = tasks.iter().filter(|t| t.project == p.name).collect();
            let count =
                |f: &dyn Fn(TaskStatus) -> bool| mine.iter().filter(|t| f(t.status)).count();
            let waiting = count(&|s| s == TaskStatus::Waiting)
                + approvals
                    .iter()
                    .filter(|a| project_of.get(&a.task_id) == Some(&p.name))
                    .count();
            let next = schedules
                .iter()
                .filter(|s| s.enabled && s.template.project == p.name)
                .filter_map(|s| Some((s.next_run(now)?, s)))
                .min_by_key(|(at, _)| *at);
            json!({
                "name": p.name,
                "root": p.root,
                "check": p.check_cmd,
                "color": p.color.clone().unwrap_or_else(|| PALETTE[i % PALETTE.len()].to_string()),
                "priority": forge_core::queue::priority_name(p.priority),
                "defaults": p.defaults,
                "running": count(&|s| matches!(s, TaskStatus::Running | TaskStatus::Checking)),
                "queued": count(&|s| matches!(s, TaskStatus::Queued | TaskStatus::HandedBack)),
                "waiting": waiting,
                "done": count(&|s| s == TaskStatus::Done),
                "tasks": mine.len(),
                "epics": epics.iter().filter(|e| e.project == p.name).count(),
                "schedules": schedules.iter().filter(|s| s.template.project == p.name).count(),
                "next_schedule": next.map(|(at, s)| json!({
                    "title": s.template.title,
                    "at": at,
                    "local": at.with_timezone(&chrono::Local).format("%a %d %b %H:%M").to_string(),
                })),
                "last_active": mine.iter().map(|t| t.updated_at).max(),
                "cost_month": cost.get(&p.name).copied().unwrap_or(0.0),
                "runs_30d": days.get(&p.name).cloned().unwrap_or_else(|| vec![0; 30]),
            })
        })
        .collect();
    Ok(Json(json!({"projects": out, "currency": currency})))
}

#[derive(Deserialize)]
pub struct SaveProject {
    name: String,
    /// Folder its tasks work in; empty clears it.
    root: Option<String>,
    check: Option<String>,
    color: Option<String>,
    /// "high", "normal" or "low".
    priority: Option<String>,
    defaults: Option<ProjectDefaults>,
}

/// Add a project, or change one.
pub async fn save(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<SaveProject>,
) -> ApiResult {
    require_local(&device)?;
    let name = b.name.trim();
    if name.is_empty() || name.len() > 60 {
        return Err(anyhow::anyhow!("give the project a name of 1 to 60 characters").into());
    }
    if let Some(r) = b.root.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        if !std::path::Path::new(r).is_dir() {
            return Err(anyhow::anyhow!("there is no folder {r} on this PC").into());
        }
    }
    if let Some(c) = b.color.as_deref().filter(|c| !c.is_empty()) {
        let ok =
            c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|ch| ch.is_ascii_hexdigit());
        if !ok {
            return Err(anyhow::anyhow!("give the colour as #rrggbb").into());
        }
    }
    let priority = match b.priority.as_deref() {
        None => None,
        Some(p) => Some(
            forge_core::queue::parse_priority(p)
                .ok_or_else(|| anyhow::anyhow!("priority is high, normal or low"))?,
        ),
    };
    if let Some(d) = &b.defaults {
        if let Some(p) = &d.profile {
            forge_core::permissions::find_profile(&shared.env.config.profiles, p)?;
        }
        if let Some(be) = &d.backend {
            shared.env.config.pick(Some(be))?;
        }
        if let Some(r) = &d.role {
            forge_core::roles::find_role(&shared.env.config.roles, r)?;
        }
    }
    let store = shared.store()?;
    let root = b.root.as_deref().map(str::trim);
    if root == Some("") {
        store.clear_project_root(name)?;
    }
    store.set_project(name, root.filter(|r| !r.is_empty()), b.check.as_deref())?;
    let p = store.set_project_style(name, b.color.as_deref(), priority, b.defaults.as_ref())?;
    shared.wake.notify_one();
    Ok(Json(json!(p)))
}

#[derive(Deserialize)]
pub struct Move {
    project: String,
}

/// Move a task to another project.
pub async fn move_task(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<Move>,
) -> ApiResult {
    let store = shared.store()?;
    let t = store
        .get_task(id)?
        .ok_or_else(|| anyhow::anyhow!("no task {id}"))?;
    if matches!(t.status, TaskStatus::Running | TaskStatus::Checking) {
        return Err(crate::api::conflict("move it when it is not running"));
    }
    store.move_task(id, &b.project)?;
    Ok(Json(json!({"task": id, "project": b.project.trim()})))
}

#[derive(Deserialize)]
pub struct Bump {
    #[serde(default = "yes")]
    on: bool,
}

fn yes() -> bool {
    true
}

/// "Do this next": start this task ahead of the queue.
pub async fn bump(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<Bump>,
) -> ApiResult {
    let store = shared.store()?;
    store
        .get_task(id)?
        .ok_or_else(|| anyhow::anyhow!("no task {id}"))?;
    store.set_task_bump(id, b.on)?;
    shared.wake.notify_one();
    Ok(Json(json!({"task": id, "bump": b.on})))
}

#[derive(Deserialize)]
pub struct RuleIn {
    text: String,
    /// The project it is for; left out, every project.
    #[serde(default)]
    project: Option<String>,
    /// Remove the rule instead of adding it.
    #[serde(default)]
    remove: bool,
}

/// Every rule, for all projects and for each.
pub async fn rules(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!(forge_core::rules::Rules::load(
        &shared.store()?
    )?)))
}

/// Add or remove a rule: something every task (in a project, or all of
/// them) is told to follow.
pub async fn save_rule(State(shared): State<Arc<Shared>>, Json(b): Json<RuleIn>) -> ApiResult {
    let store = shared.store()?;
    let project = b
        .project
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let mut rules = forge_core::rules::Rules::load(&store)?;
    let text = if b.remove {
        rules.remove(project, &b.text);
        b.text.clone()
    } else {
        rules.add(project, &b.text).map_err(|e| {
            crate::api::ApiError(axum::http::StatusCode::BAD_REQUEST, format!("{e:#}"))
        })?
    };
    rules.save(&store)?;
    Ok(Json(
        json!({"rule": text, "project": project, "rules": rules}),
    ))
}

/// The project's repository, or why it has none.
fn repo_of(shared: &Shared, name: &str) -> anyhow::Result<std::path::PathBuf> {
    let store = shared.store()?;
    let p = store
        .get_project(name)?
        .ok_or_else(|| anyhow::anyhow!("there is no project {name}"))?;
    let root = p
        .root
        .map(std::path::PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("{name} has no folder"))?;
    if !root.join(".git").exists() {
        anyhow::bail!("{name}'s folder is not a git repository");
    }
    Ok(root)
}

/// Whether a task still needs its branch: it is running, queued or waiting.
fn busy(status: TaskStatus) -> bool {
    matches!(
        status,
        TaskStatus::Running
            | TaskStatus::Checking
            | TaskStatus::Queued
            | TaskStatus::Waiting
            | TaskStatus::HandedBack
            | TaskStatus::Paused
    )
}

/// Forge's task branches in a project, with their tasks, for tidying up.
pub async fn branches(State(shared): State<Arc<Shared>>, Path(name): Path<String>) -> ApiResult {
    let repo = match repo_of(&shared, &name) {
        Ok(r) => r,
        Err(e) => return Ok(Json(json!({"available": false, "why": format!("{e:#}")}))),
    };
    let list = forge_core::workspace::task_branches(&repo).await?;
    let store = shared.store()?;
    let out: Vec<Value> = list
        .into_iter()
        .map(|b| {
            let task = b.task_id.and_then(|id| store.get_task(id).ok().flatten());
            let mut v = json!(b);
            v["task"] = json!(task.as_ref().map(|t| json!({
                "id": t.id,
                "title": t.title,
                "status": t.status,
            })));
            v["in_use"] = json!(task.as_ref().is_some_and(|t| busy(t.status)));
            v
        })
        .collect();
    Ok(Json(json!({"available": true, "branches": out})))
}

#[derive(Deserialize)]
pub struct CleanBranches {
    /// The branches to delete; with none, every merged one not in use.
    #[serde(default)]
    branches: Vec<String>,
}

/// Delete task branches (and their folders). Branches whose task is still
/// running, queued or waiting are kept.
pub async fn clean_branches(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<CleanBranches>,
) -> ApiResult {
    require_local(&device)?;
    let repo = repo_of(&shared, &name)?;
    let list = forge_core::workspace::task_branches(&repo).await?;
    let wanted: Vec<forge_core::workspace::TaskBranch> = if b.branches.is_empty() {
        list.into_iter().filter(|br| br.merged).collect()
    } else {
        list.into_iter()
            .filter(|br| b.branches.contains(&br.name))
            .collect()
    };
    // Which of them a task still needs (worked out before any await, as
    // the store cannot be held across one).
    let in_use: Vec<String> = {
        let store = shared.store()?;
        let running = shared.running.locked();
        wanted
            .iter()
            .filter(|br| {
                br.task_id.is_some_and(|id| {
                    running.contains_key(&id)
                        || store
                            .get_task(id)
                            .ok()
                            .flatten()
                            .is_some_and(|t| busy(t.status))
                })
            })
            .map(|br| br.name.clone())
            .collect()
    };
    let mut deleted = Vec::new();
    let mut kept = Vec::new();
    for br in &wanted {
        if in_use.contains(&br.name) {
            kept.push(
                json!({"name": br.name, "why": "its task is still running, queued or waiting"}),
            );
            continue;
        }
        match forge_core::workspace::delete_task_branch(&repo, &br.name).await {
            Ok(()) => deleted.push(br.name.clone()),
            Err(e) => kept.push(json!({"name": br.name, "why": format!("{e:#}")})),
        }
    }
    Ok(Json(json!({"deleted": deleted, "kept": kept})))
}

/// The project's `.forgeignore`: what its tasks leave alone.
pub async fn ignore(State(shared): State<Arc<Shared>>, Path(name): Path<String>) -> ApiResult {
    let store = shared.store()?;
    let p = store
        .get_project(&name)?
        .ok_or_else(|| anyhow::anyhow!("there is no project {name}"))?;
    let Some(root) = p.root.map(std::path::PathBuf::from) else {
        return Ok(Json(json!({"available": false})));
    };
    let file = root.join(forge_core::forgeignore::FILE);
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    Ok(Json(json!({
        "available": true,
        "path": file.to_string_lossy(),
        "text": text,
        "patterns": forge_core::forgeignore::Ignore::parse(&text).patterns(),
    })))
}

#[derive(Deserialize)]
pub struct IgnoreText {
    text: String,
}

/// Save the project's `.forgeignore` (an empty list removes the file).
pub async fn save_ignore(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<IgnoreText>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let p = store
        .get_project(&name)?
        .ok_or_else(|| anyhow::anyhow!("there is no project {name}"))?;
    let root = p
        .root
        .map(std::path::PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("{name} has no folder"))?;
    let file = root.join(forge_core::forgeignore::FILE);
    let text = b.text.replace("\r\n", "\n");
    let patterns = forge_core::forgeignore::Ignore::parse(&text).patterns();
    if text.trim().is_empty() {
        if file.exists() {
            std::fs::remove_file(&file).map_err(anyhow::Error::from)?;
        }
    } else {
        let mut t = text.trim_end().to_string();
        t.push('\n');
        std::fs::write(&file, t).map_err(anyhow::Error::from)?;
    }
    Ok(Json(json!({"saved": true, "patterns": patterns})))
}

/// The project's folder, or why it has none.
fn folder_of(shared: &Shared, name: &str) -> anyhow::Result<std::path::PathBuf> {
    let store = shared.store()?;
    let p = store
        .get_project(name)?
        .ok_or_else(|| anyhow::anyhow!("there is no project {name}"))?;
    let root = p
        .root
        .map(std::path::PathBuf::from)
        .ok_or_else(|| anyhow::anyhow!("{name} has no folder: set one in its settings first"))?;
    if !root.is_dir() {
        anyhow::bail!("{} is not a folder on this PC", root.display());
    }
    Ok(root)
}

/// A project's saved commands and their latest runs.
pub async fn commands(State(shared): State<Arc<Shared>>, Path(name): Path<String>) -> ApiResult {
    let store = shared.store()?;
    let root = store.get_project(&name)?.and_then(|p| p.root);
    let list = forge_core::commands::load(&store, &name)?;
    let (files, file_problems) = match root.as_deref() {
        Some(r) => forge_core::commands::load_files(&forge_core::commands::project_tools_dir(
            std::path::Path::new(r),
        )),
        None => (Vec::new(), Vec::new()),
    };
    let asks: Vec<Vec<String>> = list
        .iter()
        .map(|c| forge_core::commands::asks(&c.command))
        .collect();
    let folder = store.get_project(&name)?.and_then(|p| p.root);
    Ok(Json(json!({
        "commands": list,
        "files": files,
        "file_problems": file_problems,
        "asks": asks,
        "runs": forge_core::commands::runs(&store, &name)?,
        "folder": folder,
    })))
}

#[derive(Deserialize)]
pub struct SaveCommands {
    commands: Vec<forge_core::commands::Saved>,
}

pub async fn save_commands(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<SaveCommands>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let kept = forge_core::commands::save(&store, &name, &b.commands)?;
    Ok(Json(json!({"commands": kept})))
}

#[derive(Deserialize)]
pub struct RunCommand {
    name: String,
    #[serde(default)]
    values: HashMap<String, String>,
}

/// Run a saved command in the project's folder, in the background. Its
/// run shows on the project page; a failure also notifies you.
pub async fn run_command(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<RunCommand>,
) -> ApiResult {
    require_local(&device)?;
    let folder = folder_of(&shared, &name)?;
    let saved = {
        let store = shared.store()?;
        let root = store.get_project(&name)?.and_then(|p| p.root);
        forge_core::commands::project_with_files(&store, &name, root.as_deref())?
            .into_iter()
            .find(|c| c.name == b.name)
            .ok_or_else(|| anyhow::anyhow!("{name} has no saved command {}", b.name))?
    };
    let mut line = forge_core::commands::fill(&saved.command, &b.values)?;
    if !saved.conda_env.is_empty() && saved.pc.is_empty() {
        let c = forge_core::conda::find().ok_or_else(|| {
            anyhow::anyhow!(
                "{} runs in the conda environment {}, but conda isn't on this PC",
                saved.name,
                saved.conda_env
            )
        })?;
        line = c.wrap(std::path::Path::new(&saved.conda_env), &line);
    }
    let mut run = forge_core::commands::Run {
        id: format!("{}", Utc::now().timestamp_millis()),
        name: saved.name.clone(),
        command: line.clone(),
        started: Utc::now(),
        finished: None,
        state: "running".into(),
        exit_code: None,
        output: String::new(),
    };
    forge_core::commands::keep_run(&shared.store()?, &name, &run)?;
    let sh = shared.clone();
    let project = name.clone();
    let id = run.id.clone();
    tokio::spawn(async move {
        let r = if saved.pc.is_empty() {
            forge_core::commands::run_shown(&folder, &line, saved.minutes, &saved.name).await
        } else {
            match crate::toolkit_api::run_on_pc(
                &sh,
                &saved.pc,
                &line,
                "",
                saved.minutes,
                &saved.name,
            )
            .await
            {
                Ok((_, done)) => done.await.map_err(anyhow::Error::from),
                Err(e) => Err(e),
            }
        };
        match r {
            Ok((code, output, timed_out)) => {
                run.exit_code = code;
                run.output = sh.env.secrets.redact(&output);
                run.state = if timed_out {
                    "timed out".into()
                } else if code == Some(0) {
                    "passed".into()
                } else {
                    "failed".into()
                };
            }
            Err(e) => {
                run.state = "failed".into();
                run.output = format!("{e:#}");
            }
        }
        run.finished = Some(Utc::now());
        if let Ok(store) = sh.store() {
            let _ = forge_core::commands::keep_run(&store, &project, &run);
        }
    });
    Ok(Json(json!({"run": id})))
}
