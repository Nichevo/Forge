//! Race a task: the same ask on one to three more workers, each in its own
//! folder and branch, then keep the best (`forge_core::race`).

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use forge_core::carry_on::taker_words;
use forge_core::race;
use forge_core::store::{Device, Task, TaskStatus};
use serde_json::{json, Value};

use crate::api::{ApiError, ApiResult};
use crate::carry_on_api::{clean, profile_for, taker_from};
use crate::Shared;

#[derive(serde::Deserialize)]
pub struct Racer {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    agent: Option<String>,
}

#[derive(serde::Deserialize)]
pub struct Start {
    racers: Vec<Racer>,
}

fn bad(msg: &str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}

/// Start racers on this task's ask. Each is a new task in its own folder.
pub async fn start(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    Json(b): Json<Start>,
) -> ApiResult {
    let store = shared.store()?;
    let first = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if first.epic_id.is_some() {
        return Err(bad("an epic's step can't be raced; race a task of its own"));
    }
    if race::root_of(&first).is_some() {
        return Err(bad(
            "this task is already a racer: add more from the task the race started from",
        ));
    }
    if first.branch.is_none() {
        return Err(bad(
            "racing needs a project folder that is a git repository, so each racer gets its own branch; this task has none",
        ));
    }
    let already = store.latest_in_batch(&race::batch(id), 10)?.len();
    if b.racers.is_empty() {
        return Err(bad(
            "pick at least one model or coding agent to race against",
        ));
    }
    if already + b.racers.len() > race::MAX_RACERS {
        return Err(bad(&format!(
            "a race has at most {} racers besides the first task",
            race::MAX_RACERS
        )));
    }
    let mut made = Vec::new();
    for r in &b.racers {
        let model = clean(&r.model);
        let taker = taker_from(&shared, model.clone(), clean(&r.agent))?;
        let t = store.add_task(&forge_core::store::NewTask {
            project: first.project.clone(),
            title: format!("{} (racer: {})", first.title, taker_words(&taker)),
            spec: race::race_ask(&first, &taker),
            kind: Some(first.kind.clone()),
            model: model.or(first.model.clone()),
            backend: first.backend.clone().filter(|b| b != "you"),
            profile: profile_for(&shared, &first, &taker),
            reviewer: first.reviewer.clone(),
            queued: false,
            role: first.role.clone(),
            batch: Some(race::batch(id)),
            sandbox: first.sandbox.clone(),
            ..Default::default()
        })?;
        for n in store
            .list_notes(id)?
            .into_iter()
            .filter(|n| n.kind == "attachment")
        {
            store.add_note(t.id, &n.author, "attachment", &n.body)?;
        }
        store.set_task_status(t.id, TaskStatus::Queued)?;
        made.push(json!({"task": t.id, "who": taker_words(&taker)}));
    }
    store.add_note(
        id,
        &device.name,
        "message",
        &format!(
            "Racing this ask against {}.",
            made.iter()
                .map(|m| format!("{} (#{})", m["who"].as_str().unwrap_or(""), m["task"]))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    )?;
    drop(store);
    shared.wake.notify_one();
    Ok(Json(json!({"racers": made})))
}

/// One racer as the Race card shows it: who, how far, what it changed.
async fn racer_view(shared: &Shared, t: &Task, first: bool) -> Value {
    let store = shared.store().ok();
    let model = store
        .as_ref()
        .and_then(|s| s.list_runs(Some(t.id)).ok())
        .and_then(|r| r.first().map(|r| r.model.clone()))
        .or(t.model.clone());
    let mut v = json!({
        "id": t.id, "title": t.title, "status": t.status, "model": model,
        "first": first, "branch": t.branch,
    });
    let root = store.as_ref().and_then(|s| {
        forge_core::space::root_for(s, &shared.paths.data_dir, t)
            .ok()
            .flatten()
    });
    drop(store);
    if let (Some(root), Some(branch)) = (root, t.branch.as_deref()) {
        let wt = t.workspace.as_deref().map(std::path::PathBuf::from);
        if let Ok(c) = forge_core::workspace::changes(&root, branch, wt.as_deref()).await {
            v["files"] = json!(c.files.len());
            v["added"] = json!(c.files.iter().map(|f| f.added).sum::<u64>());
            v["removed"] = json!(c.files.iter().map(|f| f.removed).sum::<u64>());
        }
    }
    v
}

/// The race this task is in: the first task and every racer.
pub async fn view(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let (first, racers) = {
        let store = shared.store()?;
        let task = store
            .get_task(id)?
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
        let root = race::root_of(&task).unwrap_or(id);
        let first = if root == id {
            Some(task)
        } else {
            store.get_task(root)?
        };
        let mut racers = store.latest_in_batch(&race::batch(root), 10)?;
        racers.reverse();
        (first, racers)
    };
    let Some(first) = first else {
        return Ok(Json(json!({"racers": []})));
    };
    if racers.is_empty() {
        return Ok(Json(json!({"root": first.id, "racers": []})));
    }
    let mut out = vec![racer_view(&shared, &first, true).await];
    for r in &racers {
        out.push(racer_view(&shared, r, false).await);
    }
    Ok(Json(json!({"root": first.id, "racers": out})))
}

#[cfg(test)]
mod tests {
    #[test]
    fn taker_words_name_agents_plainly() {
        use super::*;
        use forge_core::carry_on::Taker;
        assert_eq!(taker_words(&Taker::Agent("codex".into())), "Codex");
    }
}
