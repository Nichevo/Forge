//! The parts of the API the Forge window needs beyond the CLI's: scores,
//! models, roles and playbooks, walkthroughs, ratings, memory and updates.
//! Memory and updates are for this PC only; memory stays private.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::{Extension, Json};
use forge_core::memory::{NewFact, Status};
use forge_core::roles::{all_playbooks, all_roles, find_playbook, start_playbook, PlaybookStart};
use forge_core::store::Device;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

pub async fn scores(State(shared): State<Arc<Shared>>) -> ApiResult {
    let scores: Vec<Value> = shared
        .store()?
        .scorecards(None)?
        .into_iter()
        .map(|s| {
            let value = s.value();
            let mut v = json!(s);
            v["score"] = json!(value);
            v
        })
        .collect();
    Ok(Json(json!(scores)))
}

pub async fn models(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!(shared.store()?.list_models(None)?)))
}

pub async fn projects(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!(shared.store()?.list_projects()?)))
}

pub async fn roles(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!(all_roles(&shared.env.config.roles))))
}

pub async fn playbooks(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!(all_playbooks(&shared.env.config.playbooks))))
}

#[derive(Deserialize)]
pub struct StartPlaybook {
    goal: String,
    #[serde(default = "inbox")]
    project: String,
    #[serde(default)]
    spec: String,
    on: Option<String>,
}

fn inbox() -> String {
    "inbox".into()
}

pub async fn run_playbook(
    State(shared): State<Arc<Shared>>,
    Path(name): Path<String>,
    Json(b): Json<StartPlaybook>,
) -> ApiResult {
    let cfg = &shared.env.config;
    if let Some(on) = &b.on {
        cfg.pick(Some(on))?;
    }
    let pb = find_playbook(&cfg.playbooks, &name)?;
    let store = shared.store()?;
    let (batch, tasks) = start_playbook(
        &store,
        &cfg.roles,
        &pb,
        &PlaybookStart {
            project: b.project,
            goal: b.goal,
            spec: b.spec,
            backend: b.on,
            queued: true,
        },
    )?;
    shared.wake.notify_one();
    Ok(Json(json!({"batch": batch, "tasks": tasks})))
}

/// The walkthrough page of a run, and the pictures next to it.
pub async fn walkthrough(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    let run = store
        .get_run(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no run {id}")))?;
    let path = forge_core::walkthrough::path_for(&shared.paths.data_dir, run.task_id, id);
    let markdown = std::fs::read_to_string(&path).map_err(|_| {
        ApiError(
            StatusCode::NOT_FOUND,
            format!("run {id} has no walkthrough yet; one is written when the run finishes"),
        )
    })?;
    Ok(Json(json!({"run": run, "markdown": markdown})))
}

/// A picture from a run's walkthrough folder.
pub async fn run_file(
    State(shared): State<Arc<Shared>>,
    Path((id, name)): Path<(i64, String)>,
) -> Result<Response, ApiError> {
    // Only pictures this run made, by plain file name.
    let prefix = format!("{id}-");
    let plain = !name.is_empty()
        && !name.contains(['/', '\\'])
        && !name.contains("..")
        && name.starts_with(&prefix);
    let mime = match name
        .rsplit('.')
        .next()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        _ => "",
    };
    if !plain || mime.is_empty() {
        return Err(ApiError(StatusCode::NOT_FOUND, "no such picture".into()));
    }
    let run = shared
        .store()?
        .get_run(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no run {id}")))?;
    let dir = forge_core::walkthrough::path_for(&shared.paths.data_dir, run.task_id, id);
    let file = dir.parent().map(|d| d.join(&name));
    let bytes = file
        .and_then(|f| std::fs::read(f).ok())
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no such picture".into()))?;
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .body(Body::from(bytes))
        .expect("valid response"))
}

#[derive(Deserialize)]
pub struct Rate {
    up: bool,
    note: Option<String>,
}

pub async fn rate(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<Rate>,
) -> ApiResult {
    shared.store()?.rate_run(id, b.up, b.note.as_deref())?;
    Ok(Json(json!({"rated": id, "up": b.up})))
}

#[derive(Deserialize)]
pub struct MemoryQuery {
    q: Option<String>,
}

fn fact_json(f: &forge_core::memory::Fact) -> Value {
    let mut v = json!(f);
    v["body"] = json!(f.body);
    v
}

pub async fn memory_list(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<MemoryQuery>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let memory = shared.env.memory(&store)?;
    let facts = match q.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(query) => memory.search(query, 50)?,
        None => memory
            .all()?
            .into_iter()
            .filter(|f| f.status != Status::Archived)
            .collect(),
    };
    Ok(Json(json!({
        "folder": memory.dir,
        "facts": facts.iter().map(fact_json).collect::<Vec<_>>(),
    })))
}

#[derive(Deserialize)]
pub struct AddFact {
    body: String,
    #[serde(default = "fact")]
    kind: String,
    #[serde(default)]
    tags: Vec<String>,
}

fn fact() -> String {
    "fact".into()
}

pub async fn memory_add(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<AddFact>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let memory = shared.env.memory(&store)?;
    let f = memory.add(
        &NewFact {
            body: b.body,
            kind: b.kind,
            source: "you".into(),
            confidence: "high".into(),
            tags: b.tags,
            pending: false,
        },
        &shared.env.secrets,
    )?;
    Ok(Json(fact_json(&f)))
}

pub async fn memory_approve(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let replaced = shared.env.memory(&store)?.approve(&id)?;
    Ok(Json(json!({"approved": id, "archived": replaced})))
}

pub async fn memory_archive(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let f = shared
        .env
        .memory(&store)?
        .set_status(&id, Status::Archived)?;
    Ok(Json(fact_json(&f)))
}

#[derive(Deserialize, Default)]
pub struct InstallUpdate {
    #[serde(default)]
    now: bool,
}

/// Install the update the daily check found: starts `forge update`, which
/// stops this service, swaps the programs and starts it again.
pub async fn install_update(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    body: Option<Json<InstallUpdate>>,
) -> ApiResult {
    require_local(&device)?;
    let now = body.map(|b| b.0.now).unwrap_or_default();
    let running = shared.running.lock().unwrap().len();
    if running > 0 && !now {
        return Err(crate::api::conflict(&format!(
            "{running} task(s) are running; wait for them or update now (they run again afterwards)"
        )));
    }
    let dir = forge_core::update::install_dir()?;
    let [forge, _, _] = forge_core::update::program_names();
    let mut args = vec!["update"];
    if now {
        args.push("--now");
    }
    forge_core::service::spawn_hidden(
        &dir.join(forge),
        &args,
        &shared.paths.data_dir.join("update.log"),
    )?;
    Ok(Json(json!({"updating": true})))
}
