//! Projects in the window: an overview of each with what needs you, what
//! runs and what it cost this month; new projects; colour, priority and
//! defaults; moving a task and "do this next".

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
                .filter_map(|s| {
                    let c = forge_core::schedule::parse_cron(&s.cron).ok()?;
                    Some((forge_core::schedule::next_after(&c, now)?, s))
                })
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
