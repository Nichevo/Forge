//! Block-out times under This PC › GPU sharing: windows of the week when
//! the apps you pick, Forge's own tasks, or both keep off the graphics
//! card. The rules are `forge_core::ai_use::blockout`; here are the list
//! (kept in the store, read again after a change), what the rest of the
//! service asks of it, and the window's API.
//!
//! While a block-out with Forge's tasks is on, the sampler steps them
//! aside (firmly: they pause at the end of their step and Forge's models
//! are unloaded) and no new task starts on this PC; work for the other PC
//! or the cloud goes on. Its apps are paused by `worker/pause_apps.rs`.

use std::sync::Arc;

use axum::extract::State;
use axum::Json;
use chrono::{DateTime, Local, NaiveDateTime, Utc};
use forge_core::ai_use::blockout::{self, Blockout};
use forge_core::Locked;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{ApiError, ApiResult};
use crate::Shared;

/// Most block-outs kept.
const MAX: usize = 20;

/// The PC's local time at `now`.
pub(crate) fn local(now: DateTime<Utc>) -> NaiveDateTime {
    now.with_timezone(&Local).naive_local()
}

/// The list, from the store the first time and after a change.
pub(crate) fn list(shared: &Shared) -> Vec<Blockout> {
    if let Some(l) = shared.blockouts.locked().clone() {
        return l;
    }
    let l = shared
        .store()
        .map(|s| blockout::load(&s))
        .unwrap_or_default();
    *shared.blockouts.locked() = Some(l.clone());
    l
}

/// Why Forge's tasks keep off the GPU at `now`, if a block-out says so.
pub(crate) fn forge_why_at(shared: &Shared, now: DateTime<Utc>) -> Option<String> {
    blockout::forge_why(&list(shared), local(now))
}

/// Why Forge steps aside now for a block-out: firm, like pausing
/// everything.
pub(crate) fn aside_why(shared: &Shared) -> Option<forge_core::resources::AsideWhy> {
    forge_why_at(shared, Utc::now()).map(|why| forge_core::resources::AsideWhy {
        why,
        firm: true,
        gpu_busy: false,
    })
}

/// Why a task waits instead of starting on this PC now, if it does.
pub(crate) fn start_held(shared: &Shared) -> Option<String> {
    forge_why_at(shared, Utc::now()).map(|why| {
        format!("waiting for your {why}; it starts when that ends, or change the times under This PC › GPU sharing")
    })
}

fn row(b: &Blockout, now: NaiveDateTime) -> Value {
    let ends = b.ends_at(now);
    json!({
        "id": b.id, "name": b.name, "on": b.on, "days": b.days,
        "from": b.from, "to": b.to, "forge": b.forge, "apps": b.apps,
        "words": b.words(), "label": b.label(),
        "active": ends.is_some(),
        "ends": ends.map(|e| e.format("%Y-%m-%dT%H:%M").to_string()),
        "next": if ends.is_some() { None } else { b.next_start(now).map(|e| e.format("%Y-%m-%dT%H:%M").to_string()) },
    })
}

/// The list for the window, each with whether it is on now and when it
/// ends or next starts (local times, "YYYY-MM-DDTHH:MM").
pub(crate) fn section(shared: &Shared) -> Value {
    let now = local(Utc::now());
    Value::Array(list(shared).iter().map(|b| row(b, now)).collect())
}

/// Keep the list and make everything read it again at once.
fn store_list(shared: &Shared, l: Vec<Blockout>) -> anyhow::Result<()> {
    blockout::save(&shared.store()?, &l)?;
    *shared.blockouts.locked() = Some(l);
    shared.pausing.locked().reload = true;
    shared.wake.notify_one();
    Ok(())
}

/// Add a block-out (id 0) or change one.
pub(crate) fn upsert(shared: &Shared, mut b: Blockout) -> anyhow::Result<Blockout> {
    if let Some(p) = b.problem() {
        anyhow::bail!(p);
    }
    b.name = b.name.trim().to_string();
    b.days.sort_unstable();
    b.days.dedup();
    b.apps = b
        .apps
        .iter()
        .map(|a| a.trim().to_ascii_lowercase())
        .filter(|a| !a.is_empty())
        .collect();
    if b.apps.iter().any(|a| a == blockout::ALL_APPS) {
        b.apps = vec![blockout::ALL_APPS.into()];
    }
    let mut l = list(shared);
    match l.iter_mut().find(|o| b.id != 0 && o.id == b.id) {
        Some(o) => *o = b.clone(),
        None => {
            if l.len() >= MAX {
                anyhow::bail!("There are {MAX} block-outs already: remove one first");
            }
            b.id = l.iter().map(|o| o.id).max().unwrap_or(0) + 1;
            l.push(b.clone());
        }
    }
    store_list(shared, l)?;
    forge_core::log_err!("block-out saved: {}", b.label());
    Ok(b)
}

pub(crate) fn remove(shared: &Shared, id: u32) -> anyhow::Result<bool> {
    let mut l = list(shared);
    let before = l.len();
    l.retain(|b| b.id != id);
    let gone = l.len() != before;
    if gone {
        store_list(shared, l)?;
    }
    Ok(gone)
}

pub async fn get(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!({ "blockouts": section(&shared) })))
}

#[derive(Deserialize)]
pub struct SaveBody {
    blockout: Blockout,
}

/// Add or change a block-out.
pub async fn post_save(State(shared): State<Arc<Shared>>, Json(b): Json<SaveBody>) -> ApiResult {
    let b = upsert(&shared, b.blockout)
        .map_err(|e| ApiError(axum::http::StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    let now = local(Utc::now());
    let note = match b.ends_at(now) {
        Some(_) => format!("Saved: \"{}\" is on now", b.label()),
        None => format!("Saved: \"{}\" ({})", b.label(), b.words()),
    };
    Ok(Json(json!({ "blockout": row(&b, now), "note": note })))
}

#[derive(Deserialize)]
pub struct RemoveBody {
    id: u32,
}

pub async fn post_remove(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<RemoveBody>,
) -> ApiResult {
    let gone = remove(&shared, b.id).map_err(ApiError::from)?;
    Ok(Json(json!({
        "removed": gone,
        "note": if gone { "Removed: anything it paused carries on" } else { "It was already gone" },
    })))
}
