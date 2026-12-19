//! The parts of the API the Forge window needs beyond the CLI's: scores,
//! models, roles and playbooks, walkthroughs, ratings, memory and updates.
//! Memory and updates are for this PC only; memory stays private.

use forge_core::Locked;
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

mod activity;
mod ai_use;
mod gpu_sharing;
mod inbox;
mod memory;
mod pause_apps;
mod resources;
mod rules;
mod upkeep;
pub use activity::*;
pub use ai_use::*;
pub use gpu_sharing::*;
pub use inbox::*;
pub use memory::*;
pub use pause_apps::*;
pub use resources::*;
pub use rules::*;
pub use upkeep::*;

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

pub async fn roles(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!(all_roles(&shared.env.config.roles))))
}

pub async fn playbooks(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!(all_playbooks(
        &forge_core::holdout::custom_playbooks(&shared.store()?, &shared.env.config)
    ))))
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
    let pb = find_playbook(
        &forge_core::holdout::custom_playbooks(&shared.store()?, cfg),
        &name,
    )?;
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

/// This version's part of CHANGELOG.md, for Settings › Updates.
const CHANGELOG: &str = include_str!("../../../CHANGELOG.md");

pub fn changelog_for(version: &str) -> String {
    let mut out = Vec::new();
    let mut on = false;
    for line in CHANGELOG.lines() {
        if let Some(head) = line.strip_prefix("## ") {
            on = head.split_whitespace().next() == Some(version);
            continue;
        }
        if on {
            out.push(line);
        }
    }
    out.join("\n").trim().to_string()
}

pub async fn changelog() -> ApiResult {
    let v = forge_core::update::CURRENT_VERSION;
    Ok(Json(json!({"version": v, "notes": changelog_for(v)})))
}
