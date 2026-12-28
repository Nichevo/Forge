//! The Newest pictures card: the newest pictures in a task's folder or a
//! project's folder, and each picture's bytes for the window.

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::Json;
use forge_core::newest_pictures as pics;
use serde::Deserialize;
use serde_json::json;

use crate::api::{ApiError, ApiResult};
use crate::Shared;

/// The folder a task works in.
fn task_folder(shared: &Shared, id: i64) -> Result<Option<PathBuf>, ApiError> {
    let task = shared
        .store()?
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    Ok(task
        .workspace
        .filter(|w| !w.trim().is_empty())
        .map(PathBuf::from))
}

/// A project's folder.
fn project_folder(shared: &Shared, name: &str) -> Result<Option<PathBuf>, ApiError> {
    let p = shared
        .store()?
        .get_project(name)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no project {name}")))?;
    Ok(p.root.filter(|r| !r.trim().is_empty()).map(PathBuf::from))
}

async fn list(folder: Option<PathBuf>) -> ApiResult {
    let Some(folder) = folder.filter(|f| f.is_dir()) else {
        return Ok(Json(json!({"pictures": [], "folder": null})));
    };
    let shown = folder.to_string_lossy().to_string();
    let found =
        tokio::task::spawn_blocking(move || pics::newest(&folder, pics::home_folder().as_deref()))
            .await
            .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(
        json!({"folder": shown, "found": found, "pictures": found.pictures}),
    ))
}

/// `GET /api/tasks/:id/pictures`
pub async fn for_task(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    list(task_folder(&shared, id)?).await
}

/// `GET /api/projects/:name/pictures`
pub async fn for_project(State(shared): State<Arc<Shared>>, Path(name): Path<String>) -> ApiResult {
    list(project_folder(&shared, &name)?).await
}

#[derive(Deserialize)]
pub struct Which {
    rel: String,
}

fn serve(folder: Option<PathBuf>, rel: &str) -> Result<Response, ApiError> {
    let none = || {
        ApiError(
            StatusCode::NOT_FOUND,
            "no such picture in this folder".into(),
        )
    };
    let folder = folder.ok_or_else(none)?;
    let file = pics::file_in(&folder, rel).ok_or_else(none)?;
    let mime = pics::mime_of(rel).ok_or_else(none)?;
    let meta = std::fs::metadata(&file).map_err(|_| none())?;
    if meta.len() > pics::MAX_BYTES {
        return Err(ApiError(
            StatusCode::PAYLOAD_TOO_LARGE,
            "this picture is too big to show".into(),
        ));
    }
    let bytes = std::fs::read(&file).map_err(|_| none())?;
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "private, max-age=60")
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::from(bytes))
        .expect("valid response"))
}

/// `GET /api/tasks/:id/pictures/file?rel=shots/a.png`
pub async fn task_file(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Query(w): Query<Which>,
) -> Result<Response, ApiError> {
    serve(task_folder(&shared, id)?, &w.rel)
}

/// `GET /api/projects/:name/pictures/file?rel=shots/a.png`
pub async fn project_file(
    State(shared): State<Arc<Shared>>,
    Path(name): Path<String>,
    Query(w): Query<Which>,
) -> Result<Response, ApiError> {
    serve(project_folder(&shared, &name)?, &w.rel)
}
