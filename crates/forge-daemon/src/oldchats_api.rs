//! Library › Old chats: bring in chats from Open WebUI (read straight from
//! its container on this PC, or a file), ChatGPT and Claude export zips;
//! each sorted into a project by the project guess, kept for tasks there,
//! and able to suggest memory facts. The reading is `forge-core/src/oldchats.rs`.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use forge_core::oldchats::{self, Chat};
use forge_core::project_notes::{self, UNSORTED};
use forge_core::store::Device;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

/// The biggest file taken: export zips of years of chats are large.
pub const MAX_BYTES: usize = 300 * 1024 * 1024;
/// Where Open WebUI keeps its database inside its container.
const OPENWEBUI_DB: &str = "/app/backend/data/webui.db";

fn bad(e: anyhow::Error) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
}

/// Keep the chats, each in the project Forge is sure of, else Not sorted yet.
fn keep(shared: &Shared, chats: &[Chat]) -> anyhow::Result<Value> {
    let store = shared.store()?;
    let (mut added, mut sorted, mut had) = (0, 0, 0);
    for c in chats {
        let guess = project_notes::guess(&store, &c.gist(), 1)?;
        let project = guess
            .first()
            .filter(|g| g.sure)
            .map(|g| g.project.clone())
            .unwrap_or_else(|| UNSORTED.to_string());
        if store.add_old_chat(c, &project)? {
            added += 1;
            if project != UNSORTED {
                sorted += 1;
            }
        } else {
            had += 1;
        }
    }
    Ok(json!({"found": chats.len(), "added": added, "sorted": sorted, "already": had}))
}

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    project: Option<String>,
}

/// The chats brought in, newest first, and where Open WebUI runs here.
pub async fn list(State(shared): State<Arc<Shared>>, Query(q): Query<ListQuery>) -> ApiResult {
    let store = shared.store()?;
    let project = q
        .project
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let chats = store.old_chats(project)?;
    Ok(Json(json!({"chats": chats})))
}

/// Open WebUI containers on this PC.
pub async fn find(State(shared): State<Arc<Shared>>) -> ApiResult {
    let bin = {
        let store = shared.store()?;
        forge_core::sandbox::effective(&store, &shared.env.config.sandbox)?
            .0
            .docker
    };
    let found: Vec<Value> = match forge_core::containers::list(&bin).await {
        Ok(list) => list
            .into_iter()
            .filter(|c| c.image.contains("open-webui") || c.name.contains("open-webui"))
            .map(|c| json!({"name": c.name, "image": c.image, "state": c.state}))
            .collect(),
        Err(_) => Vec::new(),
    };
    Ok(Json(json!({"openwebui": found})))
}

#[derive(Deserialize)]
pub struct FromContainer {
    name: String,
}

/// Bring in every chat from Open WebUI running in a container here: a
/// copy of its database is read, then deleted.
pub async fn from_openwebui(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<FromContainer>,
) -> ApiResult {
    require_local(&device)?;
    let bin = {
        let store = shared.store()?;
        forge_core::sandbox::effective(&store, &shared.env.config.sandbox)?
            .0
            .docker
    };
    let dir = shared.paths.data_dir.join("tmp");
    std::fs::create_dir_all(&dir).map_err(anyhow::Error::from)?;
    let copy = dir.join("openwebui-chats.db");
    let _ = std::fs::remove_file(&copy);
    forge_core::containers::copy_out(&bin, &b.name, OPENWEBUI_DB, &copy)
        .await
        .map_err(|e| bad(e.context("couldn't copy Open WebUI's database out of its container")))?;
    let chats = tokio::task::spawn_blocking({
        let copy = copy.clone();
        move || oldchats::openwebui_db(&copy)
    })
    .await
    .map_err(anyhow::Error::from)?;
    let _ = std::fs::remove_file(&copy);
    let chats = chats.map_err(bad)?;
    Ok(Json(keep(&shared, &chats)?))
}

/// Bring in a file: ChatGPT's or Claude's export zip, Open WebUI's export
/// or its webui.db.
pub async fn upload(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    body: Bytes,
) -> ApiResult {
    require_local(&device)?;
    if body.is_empty() {
        return Err(bad(anyhow::anyhow!("that file is empty")));
    }
    let scratch = shared.paths.data_dir.join("tmp");
    let chats = tokio::task::spawn_blocking(move || oldchats::read_file(&body, &scratch))
        .await
        .map_err(anyhow::Error::from)?
        .map_err(bad)?;
    Ok(Json(keep(&shared, &chats)?))
}

/// One chat, with its text.
pub async fn get(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let c = shared
        .store()?
        .old_chat(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no old chat {id}")))?;
    Ok(Json(json!(c)))
}

#[derive(Deserialize)]
pub struct MoveBody {
    project: String,
}

/// Put a chat in another project.
pub async fn set_project(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    Json(b): Json<MoveBody>,
) -> ApiResult {
    require_local(&device)?;
    let project = b.project.trim();
    let project = if project.is_empty() {
        UNSORTED
    } else {
        project
    };
    let ok = shared.store()?.set_old_chat_project(id, project)?;
    Ok(Json(json!({"moved": ok, "project": project})))
}

pub async fn remove(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
) -> ApiResult {
    require_local(&device)?;
    Ok(Json(
        json!({"removed": shared.store()?.delete_old_chat(id)?}),
    ))
}

/// A local model reads the chat and suggests up to five facts; they wait
/// in Memory for your OK.
pub async fn facts(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
) -> ApiResult {
    use forge_core::backend::Backend;
    use forge_core::chat::{ChatMessage, ChatOptions};
    require_local(&device)?;
    let c = shared
        .store()?
        .old_chat(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no old chat {id}")))?;
    let cfg = shared.env.config.pick(None).map_err(bad)?;
    let backend = Backend::connect_with(cfg, Some(&shared.env.secrets)).map_err(bad)?;
    let model = crate::quick_api::choose(&shared, &backend, None)
        .await
        .ok_or_else(|| {
            bad(anyhow::anyhow!(
                "no model to read it: install one on the Models page"
            ))
        })?;
    let (system, user) = oldchats::facts_prompt(&c.title, &c.body);
    let messages = vec![ChatMessage::system(&system), ChatMessage::user(&user)];
    let options = ChatOptions {
        num_ctx: Some(16_384),
        ..Default::default()
    };
    let reply = tokio::time::timeout(
        Duration::from_secs(300),
        backend.chat(&model, &messages, &[], &options, |_| {}),
    )
    .await
    .map_err(|_| bad(anyhow::anyhow!("{model} took more than 5 minutes")))?
    .map_err(|e| bad(anyhow::anyhow!("{model}: {e:#}")))?;
    let found = oldchats::parse_facts(&reply.content);
    let store = shared.store()?;
    let memory = shared.env.memory(&store)?;
    let project = if c.project == UNSORTED {
        String::new()
    } else {
        c.project.clone()
    };
    let mut added = Vec::new();
    for f in &found {
        let fact = memory.add(
            &forge_core::memory::NewFact {
                body: f.clone(),
                kind: "fact".into(),
                source: format!("old chat: {}", c.title),
                confidence: "medium".into(),
                tags: vec!["old-chat".into()],
                pending: true,
                privacy: None,
                project: project.clone(),
                ..Default::default()
            },
            &shared.env.secrets,
        );
        if let Ok(f) = fact {
            added.push(f.id);
        }
    }
    store.old_chat_facts_done(id)?;
    Ok(Json(
        json!({"model": model, "facts": found, "waiting": added.len()}),
    ))
}
