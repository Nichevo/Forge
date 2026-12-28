//! Phase 3 calls: epics the planner splits, versioned prompts, sending a
//! task to the cloud, cloud spend, the morning report, stepping aside and
//! the failure log.

use forge_core::Locked;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use chrono::{Duration, Utc};
use forge_core::store::{Device, Store, Task, TaskStatus};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

#[derive(Deserialize)]
pub struct NewEpic {
    goal: String,
    #[serde(default = "inbox")]
    project: String,
    #[serde(default)]
    spec: String,
    /// Backend for the planning step.
    on: Option<String>,
    /// Model for the planning step; the router picks if unset.
    model: Option<String>,
    /// Wait for you to approve the plan before any step runs.
    #[serde(default = "yes")]
    review: bool,
    /// Where it works: `own`, `project`, or a folder on this PC. Left out,
    /// a project with no folder gives it a folder of its own.
    space: Option<String>,
    /// Container profile its steps share; `off` for none.
    python: Option<String>,
    /// Set the guardrails kit (lint, type check, tests) up in its folder
    /// before the first step.
    #[serde(default)]
    guardrails: bool,
}

fn inbox() -> String {
    "inbox".into()
}

fn yes() -> bool {
    true
}

pub async fn add_epic(State(shared): State<Arc<Shared>>, Json(b): Json<NewEpic>) -> ApiResult {
    let cfg = &shared.env.config;
    if let Some(on) = &b.on {
        cfg.pick(Some(on))?;
    }
    let store = shared.store()?;
    // A folder that is not there is refused before anything is made.
    if let Some(s) = &b.space {
        forge_core::space::parse_choice(s)
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    }
    let (mut epic, task) = forge_core::planner::start(
        &store, &cfg.roles, &b.project, &b.goal, &b.spec, b.on, b.model, true, b.review,
    )?;
    apply_space(&store, epic.id, b.space.as_deref(), b.python.as_deref())?;
    if let Some(e) = store.get_epic(epic.id)? {
        epic = e;
    }
    drop(store);
    if b.guardrails {
        if let Some(said) = crate::guardrails_api::on_new_epic(&shared, epic.id).await {
            let store = shared.store()?;
            store.add_note(task.id, "forge", "message", &said)?;
        }
    }
    shared.wake.notify_one();
    Ok(Json(json!({"epic": epic, "task": task})))
}

#[derive(Deserialize)]
pub struct ImportEpic {
    #[serde(default = "inbox")]
    project: String,
    goal: Option<String>,
    markdown: String,
    space: Option<String>,
    python: Option<String>,
}

/// Make an epic from a TASKS.md; its plan waits for approval.
pub async fn import_epic(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<ImportEpic>,
) -> ApiResult {
    let store = shared.store()?;
    if let Some(s) = &b.space {
        forge_core::space::parse_choice(s)
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    }
    let epic = forge_core::tasks_md::import(
        &store,
        &shared.env.config.roles,
        &b.project,
        b.goal.as_deref(),
        &b.markdown,
    )
    .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e.to_string()))?;
    apply_space(&store, epic.id, b.space.as_deref(), b.python.as_deref())?;
    let epic = store.get_epic(epic.id)?.unwrap_or(epic);
    Ok(Json(json!({"epic": epic})))
}

/// An epic as a TASKS.md.
pub async fn epic_markdown(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    if store.get_epic(id)?.is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, format!("no epic {id}")));
    }
    Ok(Json(
        json!({"markdown": forge_core::tasks_md::export(&store, id)?}),
    ))
}

#[derive(Deserialize, Default)]
pub struct EpicList {
    /// Archived epics instead of the others.
    #[serde(default)]
    archived: bool,
}

pub async fn list_epics(State(shared): State<Arc<Shared>>, Query(q): Query<EpicList>) -> ApiResult {
    let store = shared.store()?;
    let mut out = Vec::new();
    for e in store
        .list_epics()?
        .into_iter()
        .filter(|e| e.archived == q.archived)
    {
        let c = forge_core::planner::coverage(&store, e.id)?;
        out.push(json!({
            "id": e.id,
            "goal": e.goal,
            "project": e.project,
            "created_at": e.created_at,
            "status": c.status,
            "stage": e.stage,
            "milestones": e.milestones.len(),
            "done": c.done,
            "total": c.total,
            "requirements": c.requirements.len(),
            "requirements_met": c.requirements.iter().filter(|r| r.met).count(),
            "archived": e.archived,
        }));
    }
    Ok(Json(json!(out)))
}

pub async fn get_epic(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    if store.get_epic(id)?.is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, format!("no epic {id}")));
    }
    let coverage = forge_core::planner::coverage(&store, id)?;
    let project = store.get_project(&coverage.epic.project)?;
    let env = &shared.env;
    let mut tasks = Vec::new();
    for t in &coverage.tasks {
        let role = env.role_for(t).ok().flatten();
        let profile = env.profile_for(t).ok();
        // Its freedom may change only before it starts.
        let started = t.workspace.is_some() || t.status != TaskStatus::Queued;
        tasks.push((
            t.id,
            t.branch.clone(),
            role.map(|r| r.name),
            profile,
            started,
        ));
    }
    drop(store);
    let data_dir = &shared.paths.data_dir;
    let e = &coverage.epic;
    let project_root = project.as_ref().and_then(|p| p.root.clone());
    // Where the steps work: the epic's space, else the project's folder.
    let root = forge_core::space::epic_space(data_dir, e.id, &e.space)
        .map(|p| p.to_string_lossy().to_string())
        .or(project_root.clone());
    let git = match &root {
        Some(r) => forge_core::workspace::is_git_repo(std::path::Path::new(r)).await,
        None => false,
    };
    let setup: Vec<Value> = tasks
        .into_iter()
        .map(|(id, branch, role, profile, started)| {
            // Tasks get their branch when they start; show the one they will get.
            let (branch, planned) = match branch {
                Some(b) => (Some(b), false),
                None if git && profile.as_ref().is_some_and(|p| p.any_tools()) => {
                    (Some(format!("forge/task-{id}")), true)
                }
                None => (None, false),
            };
            json!({
                "task": id,
                "role": role,
                "branch": branch,
                "branch_planned": planned,
                "tools": profile.as_ref().map(tools),
                "can_change": !started,
            })
        })
        .collect();
    // The plan waiting for approval: what each planned step would get.
    let planned: Vec<Value> = e
        .proposal
        .as_ref()
        .map(|p| {
            p.plan
                .tasks
                .iter()
                .map(|t| {
                    let role = t.role.as_deref().map(str::trim).filter(|r| !r.is_empty());
                    let found =
                        role.and_then(|r| forge_core::roles::find_role(&env.config.roles, r).ok());
                    let name = t
                        .profile
                        .clone()
                        .filter(|x| !x.trim().is_empty())
                        .or(found.as_ref().map(|r| r.profile.clone()))
                        .or(env.config.default_profile.clone())
                        .unwrap_or_else(|| "chat".into());
                    let profile =
                        forge_core::permissions::find_profile(&env.config.profiles, &name).ok();
                    json!({
                        "title": t.title,
                        "role": role,
                        "you": role == Some("you"),
                        "tools": profile.as_ref().map(tools),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let kind = match e.space.trim() {
        "" if project_root.is_some() => "project",
        "" => "scratch",
        forge_core::space::OWN => "own",
        _ => "folder",
    };
    let python = e.python.trim();
    // The epic's own container, when its steps share a folder.
    let container = (!git && python != "off" && kind != "scratch")
        .then(|| forge_core::sandbox::epic_name(e.id));
    let mut profiles: Vec<String> = forge_core::permissions::builtin_profiles()
        .into_iter()
        .map(|p| p.name)
        .collect();
    for p in &env.config.profiles {
        if !profiles.contains(&p.name) {
            profiles.push(p.name.clone());
        }
    }
    let store = shared.store()?;
    let log = store.epic_log(id)?;
    // Where its steps run, worked out for a step that does the work.
    let containment = match coverage.tasks.iter().find(|t| {
        t.role.as_deref() != Some("you") && !matches!(t.kind.as_str(), "plan" | "replan" | "verify")
    }) {
        Some(t) => Some(forge_core::containment::for_task(&store, &shared.env, t)?),
        None => None,
    };
    let diff = forge_core::epics::diff(&store, id)?;
    let rules = forge_core::allow::CommandRules::load(&store);
    let budget = forge_core::epic_budget::standing(&store, &shared.env.config, id)?;
    let left = epic_time_left(&shared, &store, &coverage.tasks)?;
    drop(store);
    let mut out = json!(coverage);
    out["left"] = left;
    out["log"] = json!(log);
    out["diff"] = json!(diff);
    out["budget"] = json!(budget);
    out["max_rounds"] = json!(forge_core::epics::MAX_ROUNDS);
    out["outline"] = json!(forge_core::steps::outline(
        &coverage.tasks,
        coverage.epic.milestones.len()
    ));
    out["setup"] = json!({
        "project": project.as_ref().map(|p| p.name.clone()),
        "project_folder": project_root,
        "folder": root,
        "kind": kind,
        "git": git,
        "python": python,
        "container": container,
        "reads": forge_core::epics::read_paths(&shared.store()?, id)?,
        // Read folders Docker could not see when the container was made.
        "reads_skipped": container
            .as_deref()
            .map(|c| forge_core::sandbox::skipped_reads(&shared.env.data_dir, c))
            .unwrap_or_default(),
        "containment": containment,
        // Whether its container commands go ahead without asking, for
        // this epic and for all of them (Settings).
        "commands_free": rules.epic_free(id),
        "commands_free_all": rules.epic_container,
        "profiles": profiles,
        "tasks": setup,
        "planned": planned,
    });
    Ok(Json(out))
}

/// How long an epic's steps that aren't done may take: the steps still to
/// start at the middle time its finished steps took, plus what its running
/// steps have left. Null when there's nothing to go on.
fn epic_time_left(shared: &Shared, store: &Store, tasks: &[Task]) -> Result<Value, ApiError> {
    let mut finished = Vec::new();
    let mut waiting = 0;
    for t in tasks.iter().filter(|t| t.role.as_deref() != Some("you")) {
        match t.status {
            TaskStatus::Done => {
                // The run that finished it.
                if let Some(r) = store
                    .list_runs(Some(t.id))?
                    .into_iter()
                    .find(|r| r.outcome.as_deref() == Some("done"))
                {
                    if let Some(end) = r.finished_at {
                        finished.push((end - r.started_at).num_milliseconds() as f64 / 1000.0);
                    }
                }
            }
            TaskStatus::Queued | TaskStatus::HandedBack => waiting += 1,
            _ => {}
        }
    }
    let ids: std::collections::HashSet<i64> = tasks.iter().map(|t| t.id).collect();
    let running: Vec<f64> = shared
        .running
        .locked()
        .values()
        .filter(|(t, _)| ids.contains(&t.task_id))
        .filter_map(|(t, _)| t.eta())
        .map(|e| e.left_secs.max(0) as f64)
        .collect();
    Ok(
        match forge_core::eta::epic_left(&finished, waiting, &running) {
            Some(secs) => json!({
                "secs": secs.round() as i64,
                "text": forge_core::eta::left_text(secs),
                "steps": waiting,
                "from": if finished.is_empty() {
                    "its running steps".to_string()
                } else {
                    format!("the middle time of its {} finished steps", finished.len())
                },
            }),
            None => Value::Null,
        },
    )
}

#[derive(Deserialize)]
pub struct EpicSpace {
    /// `own`, `project`, or a folder on this PC.
    space: Option<String>,
    /// Container profile its steps share; `off` for none, empty for the default.
    python: Option<String>,
    /// Folders on this PC its container may read, never change.
    reads: Option<Vec<String>>,
}

/// Change where an epic works. Steps that already started keep their folder.
pub async fn set_epic_space(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    Json(b): Json<EpicSpace>,
) -> ApiResult {
    // A folder on this PC is picked on this PC.
    require_local(&device)?;
    let store = shared.store()?;
    if store.get_epic(id)?.is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, format!("no epic {id}")));
    }
    if let Some(r) = &b.reads {
        let reads = forge_core::epics::set_read_paths(&store, id, r)
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
        store.add_epic_log(
            id,
            "space",
            &if reads.is_empty() {
                "Its container reads only its own folder.".to_string()
            } else {
                format!("Its container may read (not change): {}.", reads.join(", "))
            },
        )?;
    }
    if b.space.is_some() || b.python.is_some() {
        apply_space(&store, id, b.space.as_deref(), b.python.as_deref())?;
        store.add_epic_log(id, "space", "You changed where it works.")?;
    }
    Ok(Json(json!({
        "epic": store.get_epic(id)?,
        "reads": forge_core::epics::read_paths(&store, id)?,
    })))
}

/// Lock an epic to chosen models (or unlock it): its steps, retries and
/// reviewers keep to them, and "local only" keeps it off the cloud.
pub async fn set_epic_models(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<forge_core::variety::ModelLock>,
) -> ApiResult {
    let store = shared.store()?;
    if store.get_epic(id)?.is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, format!("no epic {id}")));
    }
    let lock = b.tidy();
    for role in lock.roles.keys() {
        forge_core::roles::find_role(&shared.env.config.roles, role)
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    }
    store.set_epic_models(id, &lock)?;
    store.add_epic_log(
        id,
        "models",
        &format!("You set the models it uses: {}.", lock.describe()),
    )?;
    shared.wake.notify_one();
    Ok(Json(json!({"epic": store.get_epic(id)?})))
}

fn apply_space(
    store: &forge_core::store::Store,
    id: i64,
    space: Option<&str>,
    python: Option<&str>,
) -> Result<(), ApiError> {
    if let Some(s) = space {
        let s = forge_core::space::parse_choice(s)
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
        store.set_epic_space(id, &s)?;
    }
    if let Some(p) = python {
        store.set_epic_python(id, p)?;
    }
    Ok(())
}

/// Open the folder an epic works in, in Explorer, on this PC.
pub async fn open_epic_folder(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let e = store
        .get_epic(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no epic {id}")))?;
    let dir = match forge_core::space::epic_space(&shared.paths.data_dir, id, &e.space) {
        Some(d) => d,
        None => store
            .get_project(&e.project)?
            .and_then(|p| p.root)
            .map(std::path::PathBuf::from)
            .ok_or_else(|| {
                ApiError(
                    StatusCode::BAD_REQUEST,
                    "this epic has no folder yet; pick one under Setup".into(),
                )
            })?,
    };
    std::fs::create_dir_all(&dir).map_err(anyhow::Error::from)?;
    open_in_explorer(&dir)?;
    Ok(Json(json!({"folder": dir})))
}

/// Make an epic's folder a git repository, so each later step works on a
/// branch of its own. Not while a step is running in it.
pub async fn make_epic_repo(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
) -> ApiResult {
    require_local(&device)?;
    let (dir, busy) = {
        let store = shared.store()?;
        let e = store
            .get_epic(id)?
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no epic {id}")))?;
        let dir = forge_core::space::epic_space(&shared.paths.data_dir, id, &e.space)
            .or_else(|| {
                store
                    .get_project(&e.project)
                    .ok()
                    .flatten()
                    .and_then(|p| p.root)
                    .map(std::path::PathBuf::from)
            })
            .ok_or_else(|| {
                ApiError(
                    StatusCode::BAD_REQUEST,
                    "this epic has no folder yet; pick one under Setup".into(),
                )
            })?;
        let busy = store
            .tasks_for_epic(id)?
            .iter()
            .any(|t| t.status == forge_core::store::TaskStatus::Running);
        (dir, busy)
    };
    if busy {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "a step is working in this folder now; try again when it stops, or pause the epic"
                .into(),
        ));
    }
    let commit = forge_core::workspace::make_repo(&dir)
        .await
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    shared.store()?.add_epic_log(
        id,
        "space",
        &format!(
            "Made {} a git repository (first commit {commit}). Steps that start from now on each get a branch of their own.",
            dir.display()
        ),
    )?;
    Ok(Json(json!({"folder": dir, "commit": commit})))
}

fn open_in_explorer(dir: &std::path::Path) -> anyhow::Result<()> {
    #[cfg(windows)]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let program = "xdg-open";
    std::process::Command::new(program)
        .arg(dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| anyhow::anyhow!("could not open {}: {e}", dir.display()))
}

#[derive(Deserialize)]
pub struct TaskProfile {
    /// A permission profile; empty or null for the role's.
    profile: Option<String>,
}

/// Set how free a task is (its permission profile), before it starts.
pub async fn set_task_profile(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<TaskProfile>,
) -> ApiResult {
    let store = shared.store()?;
    let t = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if t.workspace.is_some() || t.status != TaskStatus::Queued {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "it has already started; change what it may do on the task's own page or run it again"
                .into(),
        ));
    }
    let name = b
        .profile
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    if let Some(n) = name {
        forge_core::permissions::find_profile(&shared.env.config.profiles, n)
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    }
    store.set_task_profile(id, name)?;
    Ok(Json(json!({"task": id, "profile": name})))
}

#[derive(Deserialize, Default)]
pub struct Approve {
    #[serde(default)]
    answers: Vec<String>,
    requirements: Option<Vec<forge_core::planner::Requirement>>,
    /// A permission profile for each planned step, in order; empty or null
    /// keeps its role's.
    #[serde(default)]
    profiles: Vec<Option<String>>,
}

/// Approve the plan waiting on an epic, with your answers and wording.
pub async fn approve_epic(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    body: Option<Json<Approve>>,
) -> ApiResult {
    let b = body.map(|b| b.0).unwrap_or_default();
    let store = shared.store()?;
    // The freedom you picked for each step goes into the plan first.
    if b.profiles.iter().any(Option::is_some) {
        if let Some(mut p) = store.get_epic(id)?.and_then(|e| e.proposal) {
            for (t, pick) in p.plan.tasks.iter_mut().zip(&b.profiles) {
                let pick = pick.as_deref().map(str::trim).filter(|x| !x.is_empty());
                if let Some(n) = pick {
                    forge_core::permissions::find_profile(&shared.env.config.profiles, n)
                        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
                }
                t.profile = pick.map(str::to_string);
            }
            store.set_epic_proposal(id, Some(&p))?;
        }
    }
    // Steps still running that the new plan replaces are stopped first.
    if let Some(p) = store
        .get_epic(id)?
        .and_then(|e| e.proposal)
        .filter(|p| p.kind == "replan")
    {
        for t in &p.replaces {
            if store
                .get_task(*t)?
                .is_some_and(|t| matches!(t.status, TaskStatus::Running | TaskStatus::Checking))
            {
                let _ =
                    crate::worker::stop_task(&shared, *t, "replaced by the new plan you approved");
            }
        }
    }
    let tasks = forge_core::epics::approve(
        &store,
        &shared.env.config.roles,
        id,
        &b.answers,
        b.requirements,
    )
    .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    shared.wake.notify_one();
    Ok(Json(
        json!({"epic": id, "tasks": tasks.iter().map(|t| t.id).collect::<Vec<_>>()}),
    ))
}

#[derive(Deserialize, Default)]
pub struct EpicNote {
    #[serde(default)]
    note: String,
}

/// Turn down the waiting plan and have it written again; or, with no plan
/// waiting, re-plan the rest of the work now.
pub async fn replan_epic(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    body: Option<Json<EpicNote>>,
) -> ApiResult {
    let note = body.map(|b| b.0.note).unwrap_or_default();
    let store = shared.store()?;
    let epic = store
        .get_epic(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no epic {id}")))?;
    let bad = |e: anyhow::Error| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"));
    let task = if epic.proposal.is_some()
        && epic.proposal.as_ref().map(|p| p.kind.as_str()) == Some("plan")
    {
        forge_core::epics::ask_again(&store, id, &note).map_err(bad)?
    } else {
        forge_core::epics::replan_now(&store, &shared.env.config.roles, id, &note)
            .map_err(bad)?
            .id
    };
    shared.wake.notify_one();
    Ok(Json(json!({"epic": id, "task": task})))
}

#[derive(Deserialize)]
pub struct EpicGoal {
    goal: String,
    #[serde(default)]
    spec: String,
}

/// Change an epic's goal and notes: its steps are told, and the rest is
/// re-planned for you to approve.
pub async fn change_goal(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<EpicGoal>,
) -> ApiResult {
    let store = shared.store()?;
    let c = forge_core::epics::change_goal(&store, &shared.env.config.roles, id, &b.goal, &b.spec)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    shared.wake.notify_one();
    Ok(Json(json!({"epic": id, "change": c})))
}

#[derive(Deserialize)]
pub struct EpicAdd {
    text: String,
}

/// Add to an epic in a sentence: the plan is built on, not replaced. Steps
/// still to finish are told, and new steps wait for your OK.
pub async fn add_to_epic(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<EpicAdd>,
) -> ApiResult {
    let store = shared.store()?;
    let c = forge_core::epics::add_to(&store, &shared.env.config.roles, id, &b.text)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    shared.wake.notify_one();
    Ok(Json(json!({"epic": id, "change": c})))
}

#[derive(Deserialize, Default)]
pub struct Archive {
    #[serde(default = "yes")]
    on: bool,
}

/// Archive an epic: it is stopped if still going (running steps too), and
/// hidden from the list.
pub async fn archive_epic(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    body: Option<Json<Archive>>,
) -> ApiResult {
    let on = body.map(|b| b.0.on).unwrap_or(true);
    let store = shared.store()?;
    let e = store
        .get_epic(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no epic {id}")))?;
    let mut stopped = 0;
    if on && !matches!(e.stage.as_str(), "done" | "stopped") {
        stopped = forge_core::epics::stop(&store, id)?;
    }
    // An archived epic runs nothing: steps still running are stopped too.
    if on {
        let running: Vec<i64> = store
            .tasks_for_epic(id)?
            .into_iter()
            .filter(|t| matches!(t.status, TaskStatus::Running | TaskStatus::Checking))
            .map(|t| t.id)
            .collect();
        drop(store);
        for t in running {
            if crate::worker::stop_task(&shared, t, "its epic was archived").is_ok() {
                stopped += 1;
            }
        }
    } else {
        drop(store);
    }
    let store = shared.store()?;
    store.set_epic_archived(id, on)?;
    store.add_epic_log(
        id,
        "archived",
        if on {
            "You archived the epic."
        } else {
            "You brought the epic back from the archive."
        },
    )?;
    Ok(Json(
        json!({"epic": id, "archived": on, "cancelled": stopped}),
    ))
}

#[derive(Deserialize, Default)]
pub struct DeleteEpic {
    /// Also delete the folder Forge made for it and its steps' scratch
    /// folders. A folder of yours or the project's is never deleted.
    #[serde(default)]
    remove_files: bool,
}

/// Delete an epic and its tasks for good. Running steps are stopped and
/// its container removed; with `remove_files`, Forge's folders for it too.
pub async fn delete_epic(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    body: Option<Json<DeleteEpic>>,
) -> ApiResult {
    require_local(&device)?;
    let remove_files = body.map(|b| b.0.remove_files).unwrap_or(false);
    let store = shared.store()?;
    let e = store
        .get_epic(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no epic {id}")))?;
    let tasks = store.tasks_for_epic(id)?;
    let (sandbox_cfg, _) = forge_core::sandbox::effective(&store, &shared.env.config.sandbox)?;
    drop(store);
    for t in &tasks {
        if matches!(t.status, TaskStatus::Running | TaskStatus::Checking) {
            let _ = crate::worker::stop_task(&shared, t.id, "its epic was deleted");
        }
    }
    // Its containers go: they hold nothing that is not in its folder.
    let docker = &sandbox_cfg.docker;
    if forge_core::sandbox::status(docker).await.running {
        let mut names = vec![forge_core::sandbox::epic_name(id)];
        names.extend(tasks.iter().map(|t| forge_core::sandbox::own_name(t.id)));
        for n in names {
            let _ = forge_core::sandbox::remove(docker, &n).await;
        }
    }
    let data_dir = &shared.paths.data_dir;
    let mut removed = Vec::new();
    let mut kept = Vec::new();
    let own = (e.space.trim() == forge_core::space::OWN)
        .then(|| forge_core::space::epic_folder(data_dir, id));
    if remove_files {
        let scratch = forge_core::space::scratch_root(data_dir);
        let mut dirs: Vec<std::path::PathBuf> = own.into_iter().collect();
        dirs.extend(
            tasks
                .iter()
                .filter_map(|t| t.workspace.as_deref().map(std::path::PathBuf::from))
                .filter(|w| w.starts_with(&scratch)),
        );
        for d in dirs {
            if d.exists() {
                match std::fs::remove_dir_all(&d) {
                    Ok(()) => removed.push(d.to_string_lossy().to_string()),
                    Err(err) => kept.push(format!("{} ({err})", d.display())),
                }
            }
        }
    } else if let Some(d) = own.filter(|d| d.exists()) {
        kept.push(d.to_string_lossy().to_string());
    }
    let deleted = shared.store()?.delete_epic(id)?;
    for t in &deleted {
        shared.set_waiting_reason(*t, None);
    }
    Ok(Json(json!({
        "epic": id,
        "tasks": deleted.len(),
        "removed": removed,
        "kept": kept,
    })))
}

/// Stop an epic: nothing more of it starts.
pub async fn stop_epic(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let n = forge_core::epics::stop(&shared.store()?, id)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({"epic": id, "cancelled": n})))
}

/// What a permission profile lets a task do, in a few plain words each.
fn tools(p: &forge_core::permissions::Profile) -> Value {
    use forge_core::permissions::{GitFreedom, Mode};
    // "asks first" when it needs your OK each time.
    let how = |what: &str, m: Mode| match m {
        Mode::Off => "off".to_string(),
        Mode::Ask => format!("{what}, asks first"),
        Mode::Allow => what.to_string(),
    };
    let files = if p.write_files != Mode::Off {
        how("read and write", p.write_files)
    } else {
        how("read only", p.read_files)
    };
    let web: Vec<String> = [
        ("search", p.web_search),
        ("open pages", p.web_fetch),
        ("act", p.act),
    ]
    .iter()
    .filter(|(_, m)| *m != Mode::Off)
    .map(|(n, m)| how(n, *m))
    .collect();
    let git = match p.git_freedom {
        GitFreedom::Advise => "read and advise",
        GitFreedom::Branch => "commit on its branch",
        GitFreedom::MergeOnGreen => "merge when checks pass",
        GitFreedom::Full => "commit, merge and push",
    };
    json!({
        "profile": p.name,
        "files": files,
        "commands": how("yes", p.shell),
        "git": how(git, p.git),
        "web": if web.is_empty() { "off".to_string() } else { web.join("; ") },
        "python": how("yes", p.python),
    })
}

pub async fn prompts(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let mut out = Vec::new();
    for (name, builtin, about) in forge_core::prompts::BUILT_IN {
        let now = forge_core::prompts::current(&store, name)?;
        out.push(json!({
            "name": name,
            "about": about,
            "version": now.version,
            "text": now.text,
            "versions": store.prompt_versions(name)?,
            "results": store.prompt_results(name)?,
            "builtin": builtin,
            "trial": trial_json(&store, name, now.version)?,
        }));
    }
    Ok(Json(json!(out)))
}

/// The test running on a prompt, with how it is going.
fn trial_json(store: &forge_core::Store, name: &str, in_use: i64) -> anyhow::Result<Value> {
    let Some(t) = forge_core::prompts::trial(store, name)? else {
        return Ok(Value::Null);
    };
    let results = store.prompt_results(name)?;
    let of = |v: i64| {
        results.iter().find(|r| r.version == v).cloned().unwrap_or(
            forge_core::store::PromptResult {
                version: v,
                ..Default::default()
            },
        )
    };
    Ok(json!({
        "version": t.version,
        "share": t.share,
        "started": t.started,
        "verdict": forge_core::prompts::verdict(&of(in_use), &of(t.version)),
    }))
}

#[derive(Deserialize)]
pub struct StartTrial {
    version: i64,
    #[serde(default = "half")]
    share: u32,
}

fn half() -> u32 {
    50
}

/// Test another version of a prompt on a share of runs.
pub async fn start_prompt_trial(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<StartTrial>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let t = forge_core::prompts::start_trial(&store, &name, b.version, b.share)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!(t)))
}

pub async fn stop_prompt_trial(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    forge_core::prompts::stop_trial(&store, &name)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({"stopped": name})))
}

#[derive(Deserialize)]
pub struct SavePrompt {
    body: String,
    #[serde(default)]
    note: String,
}

/// Prompts steer every model, so only this PC changes them.
pub async fn save_prompt(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<SavePrompt>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let v = forge_core::prompts::save(&store, &name, &b.body, &b.note)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({"name": name, "version": v})))
}

#[derive(Deserialize)]
pub struct Restore {
    version: i64,
}

pub async fn restore_prompt(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<Restore>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let v = forge_core::prompts::restore(&store, &name, b.version)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({"name": name, "version": v})))
}

/// Send a task to the cloud model now, within the spend caps.
#[derive(Deserialize, Default)]
pub struct EscalateTo {
    /// A cloud backend other than `[cloud] backend`, e.g. Gemini.
    to: Option<String>,
}

pub async fn escalate(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    body: Option<Json<EscalateTo>>,
) -> ApiResult {
    let to = body.and_then(|Json(b)| b.to);
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if matches!(task.status, TaskStatus::Running | TaskStatus::Checking) {
        return Err(crate::api::conflict("the task is running; stop it first"));
    }
    let (to, model) =
        forge_core::cloud::escalation_to(&shared.env.config, &store, &task, to.as_deref())
            .map_err(|why| ApiError(StatusCode::BAD_REQUEST, why))?;
    store.route_task(id, &to, &model)?;
    store.add_note(id, "you", "message", &format!("Sent to {model} on {to}."))?;
    store.set_task_status(id, TaskStatus::Queued)?;
    shared.wake.notify_one();
    Ok(Json(json!({"task": id, "backend": to, "model": model})))
}

pub async fn spend(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let cfg = &shared.env.config.cloud;
    let now = Utc::now();
    let month = forge_core::cloud::month_start(now);
    let next = forge_core::cloud::month_start(month + Duration::days(32));
    Ok(Json(json!({
        "summary": forge_core::cloud::summary(&store, cfg)?,
        // For the pace chart: spend each day this month, and the month's span.
        "days": store.spend_by_day(month)?,
        "month_start": month,
        "month_end": next,
        "backend": cfg.backend,
        "model": cfg.model,
        "escalate_after_handbacks": cfg.escalate_after_handbacks,
    })))
}

#[derive(Deserialize)]
pub struct ReportQuery {
    hours: Option<i64>,
}

/// The morning report for the last `hours` (default: since the last one,
/// or a day).
pub async fn report(State(shared): State<Arc<Shared>>, Query(q): Query<ReportQuery>) -> ApiResult {
    let since = match q.hours {
        Some(h) => Utc::now() - Duration::hours(h.clamp(1, 24 * 31)),
        None => crate::worker::last_report(&shared.paths.data_dir)
            .unwrap_or_else(|| Utc::now() - Duration::hours(24)),
    };
    let store = shared.store()?;
    let r = forge_core::report::gather(&store, &shared.env.config, since)?;
    let markdown = r.markdown();
    let mut v: Value = json!(r);
    v["markdown"] = json!(markdown);
    Ok(Json(v))
}

/// What Forge is stepping aside for, the programs it always steps aside
/// for, and the busiest other programs now.
pub async fn step_aside(State(shared): State<Arc<Shared>>) -> ApiResult {
    let limits = &shared.env.config.limits;
    Ok(Json(json!({
        "now": *shared.stepping_aside.locked(),
        "enabled": limits.step_aside,
        "list": *shared.step_aside_list.locked(),
        "from_config": limits.step_aside_for,
        "never": *shared.never_aside_list.locked(),
        "never_from_config": limits.never_step_aside_for,
        "others": shared.reading().map(|r| r.others),
        "time": aside_time(&shared)?,
    })))
}

/// Time stepped aside today and over the last week, by reason.
pub(crate) fn aside_time(shared: &Shared) -> Result<serde_json::Value, ApiError> {
    let now = chrono::Utc::now();
    let mut log = forge_core::aside::load(&shared.store()?);
    if let Some(open) = shared.aside.locked().so_far(now) {
        log.push(open);
    }
    let (today, week) = forge_core::aside::today_and_week(&log, now);
    Ok(json!({"today": today, "week": week}))
}

/// Programs Forge never steps aside for, set in the window.
pub async fn set_never_aside(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<StepAsideList>,
) -> ApiResult {
    require_local(&device)?;
    let list = tidy_names(&b.list);
    shared
        .store()?
        .set_setting(forge_core::aside::NEVER_KEY, &json!(list))?;
    *shared.never_aside_list.locked() = list.clone();
    Ok(Json(json!({"list": list})))
}

fn tidy_names(names: &[String]) -> Vec<String> {
    let mut list: Vec<String> = names
        .iter()
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty() && n.len() <= 100)
        .collect();
    list.sort_by_key(|n| n.to_ascii_lowercase());
    list.dedup_by_key(|n| n.to_ascii_lowercase());
    list.truncate(50);
    list
}

#[derive(Deserialize)]
pub struct StepAsideList {
    list: Vec<String>,
}

pub async fn set_step_aside(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<StepAsideList>,
) -> ApiResult {
    require_local(&device)?;
    let list = tidy_names(&b.list);
    shared
        .store()?
        .set_setting("step_aside_for", &json!(list))?;
    *shared.step_aside_list.locked() = list.clone();
    Ok(Json(json!({"list": list})))
}

#[derive(Deserialize)]
pub struct ProblemsQuery {
    #[serde(default)]
    all: bool,
}

/// The failure log, newest first. `?all=true` includes problems already seen.
pub async fn problems(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<ProblemsQuery>,
) -> ApiResult {
    let store = shared.store()?;
    Ok(Json(json!({
        "problems": store.list_problems(200, q.all)?,
        "unseen": store.unseen_problems()?,
    })))
}

pub async fn problems_seen(State(shared): State<Arc<Shared>>) -> ApiResult {
    shared.store()?.mark_problems_seen()?;
    Ok(Json(json!({"unseen": 0})))
}

/// Everything useful for working out a problem, with secrets, your user
/// name, home folder and email addresses taken out. Only this PC may ask,
/// since it includes the service's log.
pub async fn diagnostics(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let running: Vec<_> = shared
        .running
        .locked()
        .values()
        .map(|(t, _)| t.snapshot())
        .collect();
    let live = json!({
        "running": running,
        "waiting_reasons": *shared.waiting_reasons.locked(),
        "pc": shared.pc_now(),
        "others": shared.reading().map(|r| r.others),
    });
    let text = forge_core::problems::diagnostics(&store, &shared.env, live)?;
    Ok(Json(json!({"text": text})))
}

#[derive(Deserialize)]
pub struct CostsQuery {
    days: Option<i64>,
}

/// Tokens, time and cost per model, and what the cloud would have charged.
pub async fn costs(State(shared): State<Arc<Shared>>, Query(q): Query<CostsQuery>) -> ApiResult {
    let since = Utc::now() - Duration::days(q.days.unwrap_or(30).clamp(1, 3650));
    let store = shared.store()?;
    Ok(Json(json!(forge_core::costs::report(
        &store,
        &shared.env.config,
        since
    )?)))
}

#[derive(Deserialize)]
pub struct CostSettings {
    electricity_per_kwh: f64,
    currency: String,
    per_usd: f64,
    #[serde(default)]
    compare: Vec<String>,
}

/// Your electricity rate and currency. Only this PC changes them.
pub async fn save_cost_settings(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<CostSettings>,
) -> ApiResult {
    require_local(&device)?;
    let currency = b.currency.trim().to_ascii_uppercase();
    if !(0.0..=100.0).contains(&b.electricity_per_kwh) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "the electricity rate should be per kWh, between 0 and 100".into(),
        ));
    }
    if !(b.per_usd > 0.0 && b.per_usd < 100_000.0) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "how much one US dollar buys must be more than 0".into(),
        ));
    }
    if currency.is_empty()
        || currency.len() > 5
        || !currency.chars().all(|c| c.is_ascii_alphabetic())
    {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "the currency should be a code such as NZD".into(),
        ));
    }
    let compare: Vec<String> = b
        .compare
        .iter()
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty() && m.len() <= 100)
        .take(8)
        .collect();
    let mut saved = json!({
        "electricity_per_kwh": b.electricity_per_kwh,
        "currency": currency,
        "per_usd": b.per_usd,
    });
    if !compare.is_empty() {
        saved["compare"] = json!(compare);
    }
    let store = shared.store()?;
    store.set_setting("costs", &saved)?;
    Ok(Json(json!(forge_core::costs::effective(
        &store,
        &shared.env.config.costs
    )?)))
}

#[derive(Deserialize)]
pub struct SplitIn {
    /// Each step's title, or {title, spec, after, role, model}.
    steps: Vec<Value>,
}

/// Split a step into child steps yourself. They run in its folder, in order
/// unless a part says which parts it waits for, and it runs again once they
/// are done.
pub async fn split_task(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    Json(b): Json<SplitIn>,
) -> ApiResult {
    if shared.running.locked().contains_key(&id) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the task is running; stop it first, or let it finish".into(),
        ));
    }
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if task.status == forge_core::store::TaskStatus::Done {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "this task is done; add a new one instead".into(),
        ));
    }
    let steps: Vec<forge_core::steps::Part> = b
        .steps
        .iter()
        .map(forge_core::steps::Part::from_value)
        .collect();
    let made = forge_core::steps::split(&store, &task, &steps, &device.name)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    if !matches!(
        task.status,
        forge_core::store::TaskStatus::Running | forge_core::store::TaskStatus::Checking
    ) {
        store.set_task_status(id, forge_core::store::TaskStatus::Queued)?;
    }
    shared.set_waiting_reason(id, None);
    shared.wake.notify_one();
    Ok(Json(json!({"children": made})))
}

#[derive(Deserialize)]
pub struct SplitDecision {
    /// "split", "epic" or "one".
    choice: forge_core::steps::Choice,
    /// For "split": the parts, if you edited the proposed ones.
    #[serde(default)]
    parts: Vec<Value>,
}

/// Decide on a task's split: split it (into the proposed parts or yours),
/// make it an epic, or keep going as one step.
pub async fn split_decision(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<SplitDecision>,
) -> ApiResult {
    if shared.running.locked().contains_key(&id) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "the task is running; stop it first, or let it finish".into(),
        ));
    }
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if task.status.is_finished() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "this task has ended; add a new one instead".into(),
        ));
    }
    let parts: Vec<forge_core::steps::Part> = b
        .parts
        .iter()
        .map(forge_core::steps::Part::from_value)
        .collect();
    let out = forge_core::steps::decide(
        &store,
        &shared.env.config.roles,
        &task,
        b.choice,
        Some(parts),
        "you",
    )
    .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    shared.set_waiting_reason(id, None);
    shared.wake.notify_one();
    Ok(Json(match out {
        forge_core::steps::Decided::Split(kids) => json!({"children": kids}),
        forge_core::steps::Decided::Epic(epic) => json!({"epic": epic}),
        forge_core::steps::Decided::One => json!({"queued": id}),
    }))
}

#[derive(Deserialize)]
pub struct SplitSetting {
    mode: String,
}

/// What happens when a model wants to split a step: ask, auto or never.
pub async fn get_split_mode(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    Ok(Json(json!({"mode": forge_core::steps::mode(&store)})))
}

pub async fn set_split_mode(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<SplitSetting>,
) -> ApiResult {
    let mode = forge_core::steps::SplitMode::parse(&b.mode).ok_or_else(|| {
        ApiError(
            StatusCode::BAD_REQUEST,
            "the split setting is ask, auto or never".into(),
        )
    })?;
    forge_core::steps::set_mode(&shared.store()?, mode)?;
    Ok(Json(json!({"mode": mode})))
}

/// Pause an epic: nothing new starts, and running steps pause where they
/// are (what they did is kept).
pub async fn pause_epic(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let running = forge_core::epics::pause(&shared.store()?, id)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    let mut paused = 0;
    for t in running {
        if crate::worker::pause_running(&shared, t).is_ok() {
            shared.set_waiting_reason(t, None);
            paused += 1;
        }
    }
    Ok(Json(json!({"epic": id, "paused_running": paused})))
}

#[derive(Deserialize)]
pub struct EpicCommands {
    /// Commands in this epic's container ask first again.
    ask: bool,
}

/// Turn asking on or off for the commands an epic's steps run in its
/// container. Counts from the next command.
pub async fn set_epic_commands(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<EpicCommands>,
) -> ApiResult {
    let store = shared.store()?;
    if store.get_epic(id)?.is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, format!("no epic {id}")));
    }
    let mut r = forge_core::allow::CommandRules::load(&store);
    if !b.ask && !r.epic_container {
        // Off for every epic: turning one on turns the rule back on, with
        // the others still asking as they did.
        r.epic_container = true;
        for e in store.list_epics()? {
            if e.id != id && !r.epic_asks.contains(&e.id) {
                r.epic_asks.push(e.id);
            }
        }
    }
    r.set_epic_asks(id, b.ask);
    r.save(&store)?;
    Ok(Json(json!({"epic": id, "commands_free": r.epic_free(id)})))
}

#[derive(Deserialize)]
pub struct EpicBudget {
    #[serde(default)]
    gpu_hours: Option<f64>,
    #[serde(default)]
    tokens: Option<u64>,
    #[serde(default)]
    cost: Option<f64>,
}

/// Set an epic's budget (empty for none). A paused-for-budget epic whose
/// new budget has room again resumes.
pub async fn set_epic_budget(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<EpicBudget>,
) -> ApiResult {
    let store = shared.store()?;
    let Some(epic) = store.get_epic(id)? else {
        return Err(ApiError(StatusCode::NOT_FOUND, format!("no epic {id}")));
    };
    let was = forge_core::epic_budget::load(&store, id)?;
    forge_core::epic_budget::set(&store, id, b.gpu_hours, b.tokens, b.cost)?;
    let st = forge_core::epic_budget::standing(&store, &shared.env.config, id)?;
    let mut resumed = false;
    if was.paused && epic.stage == "paused" && st.share.is_none_or(|x| x < 1.0) {
        forge_core::epics::resume(&store, id)
            .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
        resumed = true;
        shared.wake.notify_one();
    }
    Ok(Json(json!({"epic": id, "budget": st, "resumed": resumed})))
}

/// Carry on past the budget: no pause for it, and a paused epic resumes.
pub async fn carry_on_budget(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    forge_core::epic_budget::carry_on(&store, id)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    shared.wake.notify_one();
    let st = forge_core::epic_budget::standing(&store, &shared.env.config, id)?;
    Ok(Json(json!({"epic": id, "budget": st})))
}

/// Carry a paused epic on.
pub async fn resume_epic(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let n = forge_core::epic_budget::resume(&shared.store()?, id)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    shared.wake.notify_one();
    Ok(Json(json!({"epic": id, "resumed": n})))
}

#[derive(Deserialize)]
pub struct Back {
    /// The step to go back to; it and every later step run again.
    step: i64,
    /// Why, told to the steps.
    #[serde(default)]
    why: String,
    /// Also put the folder back as it was before that step.
    #[serde(default)]
    undo_files: bool,
}

/// Go back to an earlier step of an epic.
pub async fn back_epic(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    Json(b): Json<Back>,
) -> ApiResult {
    let store = shared.store()?;
    let first = store
        .get_task(b.step)?
        .filter(|t| t.epic_id == Some(id))
        .ok_or_else(|| {
            ApiError(
                StatusCode::NOT_FOUND,
                format!("step {} is not in epic {id}", b.step),
            )
        })?;
    // Check first, so files are not touched for a refused go-back.
    let running: Vec<String> = store
        .tasks_for_epic(id)?
        .iter()
        .filter(|t| {
            t.id >= b.step && matches!(t.status, TaskStatus::Running | TaskStatus::Checking)
        })
        .map(|t| format!("#{} {}", t.id, t.title))
        .collect();
    if !running.is_empty() {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "{} still running: pause the epic first, then go back",
                running.join(", ")
            ),
        ));
    }
    drop(store);
    let mut files = None;
    if b.undo_files {
        require_local(&device)?;
        let later: Vec<i64> = shared
            .store()?
            .tasks_for_epic(id)?
            .iter()
            .filter(|t| t.id >= b.step)
            .map(|t| t.id)
            .collect();
        let label = format!("step #{} {}", first.id, first.title);
        files = crate::code_api::put_back_before(&shared, &later, &first, &label).await?;
    }
    let again = forge_core::epics::redo_from(&shared.store()?, id, b.step, &b.why)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    shared.wake.notify_one();
    Ok(Json(json!({"epic": id, "again": again, "files": files})))
}

/// An epic's steps as branches off its base: when each started and ended,
/// whether its branch is merged, and the runs that went wrong. Drawn as
/// the branch graph on the epic page.
pub async fn epic_graph(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let (tasks, runs, root) = {
        let store = shared.store()?;
        if store.get_epic(id)?.is_none() {
            return Err(ApiError(StatusCode::NOT_FOUND, format!("no epic {id}")));
        }
        let tasks: Vec<_> = store
            .tasks_for_epic(id)?
            .into_iter()
            .filter(|t| !matches!(t.kind.as_str(), "plan" | "replan" | "replaced"))
            .filter(|t| t.status != TaskStatus::Cancelled)
            .collect();
        let mut runs = std::collections::BTreeMap::new();
        for t in &tasks {
            runs.insert(t.id, store.list_runs(Some(t.id))?);
        }
        let root = match tasks.first() {
            Some(t) => forge_core::space::root_for(&store, &shared.paths.data_dir, t)?,
            None => None,
        };
        (tasks, runs, root)
    };
    let (base, branches) = match &root {
        Some(r) if forge_core::workspace::is_git_repo(r).await => (
            forge_core::workspace::current_branch(r).await.ok(),
            forge_core::workspace::task_branches(r)
                .await
                .unwrap_or_default(),
        ),
        _ => (None, Vec::new()),
    };
    let steps: Vec<Value> = tasks
        .iter()
        .map(|t| {
            let rs = runs.get(&t.id).map(Vec::as_slice).unwrap_or(&[]);
            let start = rs.first().map(|r| r.started_at);
            let end = if matches!(t.status, TaskStatus::Done | TaskStatus::Failed) {
                rs.iter().filter_map(|r| r.finished_at).max()
            } else {
                None
            };
            let troubles = rs
                .iter()
                .filter(|r| matches!(r.status, forge_core::store::RunStatus::Failed)
                    || r.outcome.as_deref().is_some_and(|o| o.contains("hand")))
                .count();
            let branch = t.branch.as_deref().and_then(|b| branches.iter().find(|x| x.name == b));
            json!({
                "id": t.id, "title": t.title, "status": t.status, "kind": t.kind,
                "parent_id": t.parent_id, "after": t.after_task,
                "branch": t.branch, "merged": branch.map(|b| b.merged), "ahead": branch.map(|b| b.ahead),
                "start": start, "end": end, "runs": rs.len(), "troubles": troubles,
            })
        })
        .collect();
    Ok(Json(
        json!({"base": base, "git": !branches.is_empty() || base.is_some(), "steps": steps}),
    ))
}
