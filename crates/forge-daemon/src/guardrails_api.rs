//! The guardrails kit on a project's or an epic's folder (see
//! `forge_core::guardrails`): what it would check, and setting it up.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use forge_core::guardrails;
use forge_core::store::{Device, Store};
use serde::Deserialize;
use serde_json::json;

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

#[derive(Deserialize, Default)]
pub struct Which {
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    epic: Option<i64>,
    /// Also make the kit the project's check command.
    #[serde(default)]
    use_as_check: bool,
}

/// The folder an epic works in: its own or chosen one, else its project's.
pub fn epic_folder(
    store: &Store,
    data_dir: &std::path::Path,
    id: i64,
) -> Result<Option<PathBuf>, ApiError> {
    let e = store
        .get_epic(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no epic {id}")))?;
    Ok(
        match forge_core::space::epic_space(data_dir, e.id, &e.space) {
            Some(d) => Some(d),
            None => store
                .get_project(&e.project)?
                .and_then(|p| p.root)
                .map(PathBuf::from),
        },
    )
}

fn folder(shared: &Shared, w: &Which) -> Result<(PathBuf, Option<String>), ApiError> {
    let (dir, check) = configured_folder(shared, w)?;
    let dir = guardrails::usable(&dir)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok((dir, check))
}

fn configured_folder(shared: &Shared, w: &Which) -> Result<(PathBuf, Option<String>), ApiError> {
    let store = shared.store()?;
    if let Some(id) = w.epic {
        let dir = epic_folder(&store, &shared.paths.data_dir, id)?.ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                "this epic has no folder yet; pick one under Setup".into(),
            )
        })?;
        return Ok((dir, None));
    }
    let name = w
        .project
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, "say which project or epic".into()))?;
    let p = store
        .get_project(name)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no project {name}")))?;
    let dir = p.root.map(PathBuf::from).ok_or_else(|| {
        ApiError(
            StatusCode::BAD_REQUEST,
            "this project has no folder: set one in its settings first".into(),
        )
    })?;
    Ok((dir, p.check_cmd.filter(|c| !c.trim().is_empty())))
}

/// `GET /api/guardrails?project=` or `?epic=`: what the kit checks there.
pub async fn status(State(shared): State<Arc<Shared>>, Query(w): Query<Which>) -> ApiResult {
    let (dir, check) = folder(&shared, &w)?;
    let s = tokio::task::spawn_blocking(move || guardrails::status(&dir))
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    // The project's own check runs instead of the kit until you switch.
    let used = s.installed && check.as_deref().is_none_or(|c| c == guardrails::COMMAND);
    Ok(Json(
        json!({"status": s, "project_check": check, "used": used}),
    ))
}

/// `POST /api/guardrails`: set the kit up (or bring it up to date).
pub async fn apply(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(w): Json<Which>,
) -> ApiResult {
    require_local(&device)?;
    let (dir, check) = folder(&shared, &w)?;
    let done = guardrails::apply(&dir)
        .await
        .map_err(|e| ApiError(StatusCode::CONFLICT, format!("{e:#}")))?;
    if w.use_as_check {
        if let Some(p) = w.project.as_deref() {
            shared
                .store()?
                .set_project(p, None, Some(guardrails::COMMAND))?;
        }
    }
    let note = match (&check, w.use_as_check) {
        (Some(c), false) if c != guardrails::COMMAND => Some(format!(
            "The project's own check ({c}) still runs instead; use the kit as its check to switch."
        )),
        _ => None,
    };
    Ok(Json(json!({"applied": done, "note": note})))
}

/// Set the kit up in a new epic's folder when you ticked it. A git
/// repository is left alone here (the kit would be committed to it): its
/// epic page offers the kit instead.
pub async fn on_new_epic(shared: &Shared, epic_id: i64) -> Option<String> {
    let dir = {
        let store = shared.store().ok()?;
        epic_folder(&store, &shared.paths.data_dir, epic_id).ok()??
    };
    let dir = guardrails::usable(&dir).ok()?;
    if forge_core::workspace::is_git_repo(&dir).await {
        return Some("Guardrails: its folder is a git repository, so set them up from the epic's page (they are committed there).".into());
    }
    match guardrails::apply(&dir).await {
        Ok(_) => Some(format!(
            "Guardrails set up in {}: each step is checked with lint, a type check and tests ({}).",
            dir.display(),
            guardrails::COMMAND
        )),
        Err(e) => Some(format!("Guardrails could not be set up: {e:#}")),
    }
}
