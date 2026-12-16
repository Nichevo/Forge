//! The bin: tasks you threw away from the Tasks page, kept 30 days so you
//! can take them back, then deleted for good (`store/bin.rs`).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::{Extension, Json};
use forge_core::store::{Device, TaskStatus, BIN_DAYS};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiResult};
use crate::Shared;

#[derive(Deserialize)]
pub struct Ids {
    ids: Vec<i64>,
}

/// Why a task can't go in the bin, if it can't.
fn cannot_bin(t: &forge_core::store::Task) -> Option<String> {
    if matches!(
        t.status,
        TaskStatus::Running | TaskStatus::Checking | TaskStatus::Queued
    ) {
        return Some("it is running or about to: cancel or pause it first".into());
    }
    if let Some(e) = t.epic_id {
        return Some(format!(
            "it is a step of epic #{e}: archive or delete the epic instead"
        ));
    }
    if let Some(p) = t.parent_id {
        return Some(format!("it is part of task #{p}: bin that one instead"));
    }
    None
}

/// Put tasks in the bin. Ones that can't go say why.
pub async fn bin(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<Ids>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let mut binned = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();
    for id in b.ids {
        let Some(t) = store.get_task(id)? else {
            skipped.push(json!({"id": id, "why": "there is no such task"}));
            continue;
        };
        if let Some(why) = cannot_bin(&t) {
            skipped.push(json!({"id": id, "title": t.title, "why": why}));
            continue;
        }
        if store.bin_task(id)? {
            binned.push(id);
        }
    }
    Ok(Json(
        json!({"binned": binned, "skipped": skipped, "days": BIN_DAYS}),
    ))
}

/// Take tasks back out of the bin.
pub async fn unbin(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<Ids>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let mut back = Vec::new();
    for id in b.ids {
        if store.unbin_task(id)? {
            back.push(id);
        }
    }
    Ok(Json(json!({"restored": back})))
}

/// What is in the bin, and when each goes for good.
pub async fn list(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let items: Vec<Value> = store
        .binned_tasks()?
        .into_iter()
        .map(|b| {
            let gone = b.binned_at + chrono::Duration::days(BIN_DAYS);
            json!({
                "id": b.task.id, "title": b.task.title, "project": b.task.project,
                "status": b.task.status.as_str(), "binned_at": b.binned_at, "gone_at": gone,
            })
        })
        .collect();
    Ok(Json(json!({"tasks": items, "days": BIN_DAYS})))
}

/// Every few hours, tasks binned more than 30 days ago go for good.
pub(crate) async fn run_bin(shared: Arc<Shared>) {
    tokio::time::sleep(Duration::from_secs(120)).await;
    loop {
        let r = shared
            .store()
            .and_then(|s| s.empty_bin_older_than(BIN_DAYS));
        match r {
            Ok(ids) if !ids.is_empty() => {
                forge_core::log_out!("bin: deleted tasks {ids:?} after {BIN_DAYS} days");
            }
            Ok(_) => {}
            Err(e) => shared.error("the bin", &e),
        }
        tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
        if Arc::strong_count(&shared) == 1 {
            return;
        }
    }
}
