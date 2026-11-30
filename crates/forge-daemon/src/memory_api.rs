//! Memory for your other PCs and their tools: the memory server over HTTP
//! (`/mcp/memory`), sync between your PCs (`/memory/sync`), and the window's
//! pages for memory keys, the read log and syncing now.
//!
//! These routes take a memory key, not a device token: a memory key opens
//! memory and nothing else, and a device token does not open these.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use forge_core::memory::{Reach, SyncFact};
use forge_core::memory_server::Access;
use forge_core::store::{Device, MemoryKey};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiError, ApiResult};
use crate::auth::{hash_token, new_token};
use crate::Shared;

/// The memory key a request carries, if it is in use.
pub(crate) fn key_for(shared: &Shared, headers: &HeaderMap) -> Result<MemoryKey, ApiError> {
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(|| {
            ApiError(
                StatusCode::UNAUTHORIZED,
                "a memory key is needed; make one in Forge under Memory, Other tools and PCs"
                    .into(),
            )
        })?;
    let allowed = &shared.env.config.daemon.tailscale_users;
    if !allowed.is_empty() {
        if let Some(login) = headers
            .get("tailscale-user-login")
            .and_then(|v| v.to_str().ok())
        {
            if !allowed.iter().any(|a| a.eq_ignore_ascii_case(login)) {
                return Err(ApiError(
                    StatusCode::FORBIDDEN,
                    "this Tailscale user is not allowed".into(),
                ));
            }
        }
    }
    shared
        .store()?
        .memory_key_for(&hash_token(token))?
        .ok_or_else(|| {
            ApiError(
                StatusCode::UNAUTHORIZED,
                "unknown or removed memory key".into(),
            )
        })
}

/// The memory server over HTTP (MCP's streamable HTTP, answered with plain
/// JSON). Tools see shared facts only, whatever their key.
pub async fn mcp(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
    Json(req): Json<Value>,
) -> Result<Response, ApiError> {
    let key = key_for(&shared, &headers)?;
    if !matches!(key.access.as_str(), "read" | "read-write") {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "this key is not for the memory server".into(),
        ));
    }
    let store = shared.store()?;
    let mem = shared.env.memory(&store)?.shared_only();
    let access = Access {
        reader: key.name.clone(),
        write: key.access == "read-write",
        approve_writes: shared.env.config.memory.approve_tool_writes,
    };
    let reqs: Vec<Value> = match req {
        Value::Array(a) => a,
        one => vec![one],
    };
    let mut replies = Vec::new();
    for r in &reqs {
        let reply = forge_core::memory_server::handle(
            &mem,
            &access,
            &shared.env.secrets,
            r,
            &mut |(action, detail, ids)| {
                let _ = store.log_memory_read(&key.name, &action, &detail, &ids);
            },
        );
        replies.extend(reply);
    }
    Ok(match replies.len() {
        0 => StatusCode::ACCEPTED.into_response(),
        1 if reqs.len() == 1 => Json(replies.remove(0)).into_response(),
        _ => Json(Value::Array(replies)).into_response(),
    })
}

fn pc_key(shared: &Shared, headers: &HeaderMap) -> Result<MemoryKey, ApiError> {
    let key = key_for(shared, headers)?;
    if key.access != "pc" {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "this memory key is for a tool; syncing needs a key with pc access".into(),
        ));
    }
    Ok(key)
}

/// Your other PC asks for the facts it may have: shared and private, never
/// this PC's local ones.
pub async fn sync_list(State(shared): State<Arc<Shared>>, headers: HeaderMap) -> ApiResult {
    let key = pc_key(&shared, &headers)?;
    let store = shared.store()?;
    let facts = shared
        .env
        .memory(&store)?
        .reached_by(Reach::OwnPcs)
        .sync_list()?;
    store.log_memory_read(
        &key.name,
        "sync",
        &format!("{} fact(s) offered", facts.len()),
        &[],
    )?;
    Ok(Json(json!({ "facts": facts })))
}

#[derive(Deserialize)]
pub struct Incoming {
    facts: Vec<SyncFact>,
}

/// Your other PC sends facts it has newer copies of.
pub async fn sync_take(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
    Json(b): Json<Incoming>,
) -> ApiResult {
    let key = pc_key(&shared, &headers)?;
    let store = shared.store()?;
    let (taken, skipped) =
        shared
            .env
            .memory(&store)?
            .take_synced(&b.facts, &key.name, &shared.env.secrets)?;
    store.log_memory_read(
        &key.name,
        "sync",
        &format!("sent {} fact(s)", taken.len()),
        &taken,
    )?;
    Ok(Json(json!({"taken": taken, "skipped": skipped})))
}

// ---- The window ----

pub async fn keys(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let sync = &shared.env.config.memory;
    let last = store.get_setting("memory_sync_last")?;
    Ok(Json(json!({
        "keys": store.memory_keys()?,
        "sync_from": sync.sync_from.as_deref().filter(|s| !s.trim().is_empty()),
        "sync_minutes": sync.sync_minutes,
        "last_sync": last,
    })))
}

#[derive(Deserialize)]
pub struct NewKey {
    name: String,
    access: String,
}

pub async fn add_key(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<NewKey>,
) -> ApiResult {
    require_local(&device)?;
    let token = new_token()?;
    shared
        .store()?
        .add_memory_key(&b.name, &hash_token(&token), &b.access)?;
    Ok(Json(
        json!({"name": b.name.trim(), "access": b.access, "key": token}),
    ))
}

pub async fn remove_key(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    shared.store()?.revoke_memory_key(&name)?;
    Ok(Json(json!({"removed": name})))
}

#[derive(Deserialize)]
pub struct ReadsQuery {
    by: Option<String>,
    limit: Option<usize>,
}

pub async fn reads(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<ReadsQuery>,
) -> ApiResult {
    require_local(&device)?;
    let reads = shared
        .store()?
        .memory_reads(q.by.as_deref(), q.limit.unwrap_or(50).min(500))?;
    Ok(Json(json!(reads)))
}

/// Sync with the PC in `[memory] sync_from` now.
pub async fn sync_now(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let r = run_sync(&shared).await?;
    Ok(Json(r))
}

/// Sync once and remember how it went, for the window.
pub(crate) async fn run_sync(shared: &Shared) -> Result<Value, ApiError> {
    let mem = {
        let store = shared.store()?;
        shared.env.memory(&store)?
    };
    let result =
        forge_core::memory_sync::sync(&mem, &shared.env.config.memory, &shared.env.secrets).await;
    let at = chrono::Utc::now();
    let record = match &result {
        Ok(r) => {
            json!({"at": at, "ok": true, "received": r.received.len(), "sent": r.sent.len(), "skipped": r.skipped})
        }
        Err(e) => json!({"at": at, "ok": false, "error": format!("{e:#}")}),
    };
    shared.store()?.set_setting("memory_sync_last", &record)?;
    result.map_err(ApiError::from)?;
    Ok(record)
}

/// Sync memory with your other PC every `[memory] sync_minutes`, when
/// `sync_from` is set. A failed sync is noted for the window and tried
/// again next time.
pub(crate) async fn keep_in_sync(shared: Arc<Shared>) {
    let cfg = &shared.env.config.memory;
    if !forge_core::memory_sync::configured(cfg) {
        return;
    }
    let every = std::time::Duration::from_secs(cfg.sync_minutes.clamp(1, 24 * 60) * 60);
    // A little after start, so the service is up first.
    tokio::time::sleep(std::time::Duration::from_secs(20)).await;
    loop {
        let _ = run_sync(&shared).await;
        tokio::time::sleep(every).await;
    }
}
