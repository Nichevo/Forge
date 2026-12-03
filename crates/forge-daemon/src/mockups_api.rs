//! The mockup studio in the window: versions of each mockup, comments
//! pinned on it, "Ask for changes" (back to the task that made it) and
//! "Approve" (which lets a playbook go on to building it).

use forge_core::Locked;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::Json;
use forge_core::store::{Mockup, TaskStatus};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{ApiError, ApiResult};
use crate::Shared;

#[derive(Deserialize)]
pub struct ListQuery {
    task: Option<i64>,
}

/// The newest version of each mockup (one task's, or all), with the task
/// it belongs to.
pub async fn list(State(shared): State<Arc<Shared>>, Query(q): Query<ListQuery>) -> ApiResult {
    let store = shared.store()?;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for m in store.list_mockups(q.task)? {
        if !seen.insert((m.task_id, m.name.clone())) {
            continue;
        }
        let task = store.get_task(m.task_id)?;
        let mut v = json!(m);
        v["versions"] = json!(m.version);
        v["task_title"] = json!(task.as_ref().map(|t| t.title.clone()));
        v["project"] = json!(task.as_ref().map(|t| t.project.clone()));
        out.push(v);
    }
    Ok(Json(json!(out)))
}

fn get(shared: &Shared, id: i64) -> Result<Mockup, ApiError> {
    shared
        .store()?
        .get_mockup(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no mockup {id}")))
}

/// One version, its comments, and every version of the same mockup.
pub async fn one(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let m = get(&shared, id)?;
    let store = shared.store()?;
    let versions: Vec<Value> = store
        .list_mockups(Some(m.task_id))?
        .into_iter()
        .filter(|v| v.name == m.name)
        .map(|v| json!({"id": v.id, "version": v.version, "status": v.status, "created_at": v.created_at}))
        .collect();
    Ok(Json(json!({
        "mockup": m,
        "comments": store.list_mockup_comments(id)?,
        "versions": versions,
        "task": store.get_task(m.task_id)?,
    })))
}

/// How long a frame link works.
const TICKET_SECS: u64 = 600;

/// A short-lived link that shows this mockup in a sandboxed frame. The
/// frame cannot send the window's token, so it gets a ticket instead.
pub async fn ticket(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    get(&shared, id)?;
    let ticket = crate::auth::new_token()?;
    let mut map = shared.frame_tickets.locked();
    map.retain(|_, (_, at)| at.elapsed().as_secs() < TICKET_SECS);
    map.insert(ticket.clone(), (id, std::time::Instant::now()));
    Ok(Json(json!({"url": format!("/frame/{ticket}")})))
}

/// The policy a mockup runs under: its own sandbox (no access to Forge),
/// inline styles and scripts, pictures and fonts only from inside it, and
/// no network at all.
const FRAME_CSP: &str = "sandbox allow-scripts; default-src 'none'; img-src data: blob:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; font-src data:; frame-ancestors 'self'";

/// Reports the page height and, in comment mode, where you clicked.
const FRAME_SCRIPT: &str = r#"<script>(function(){var on=false;function size(){parent.postMessage({forge:"size",h:document.documentElement.scrollHeight},"*");}
addEventListener("load",size);setTimeout(size,400);parent.postMessage({forge:"ready"},"*");
addEventListener("message",function(e){if(e.data&&e.data.forge==="mode"){on=e.data.on;document.documentElement.style.cursor=on?"crosshair":"";}});
document.addEventListener("click",function(e){if(!on)return;e.preventDefault();e.stopPropagation();var el=e.target,t=el.tagName.toLowerCase();
var txt=(el.getAttribute("aria-label")||el.innerText||el.getAttribute("placeholder")||el.getAttribute("alt")||"").trim().replace(/\s+/g," ").slice(0,40);
var d=document.documentElement;parent.postMessage({forge:"pin",x:e.pageX/Math.max(d.scrollWidth,1),y:e.pageY/Math.max(d.scrollHeight,1),target:t+(txt?' "'+txt+'"':"")},"*");},true);})();</script>"#;

/// Put the helper script at the end of the body.
pub(crate) fn with_helper(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    match lower.rfind("</body>") {
        Some(i) => format!("{}{FRAME_SCRIPT}{}", &html[..i], &html[i..]),
        None => format!("{html}{FRAME_SCRIPT}"),
    }
}

/// The mockup page itself, for a ticket from [`ticket`].
pub async fn frame(State(shared): State<Arc<Shared>>, Path(t): Path<String>) -> Response {
    let not_found = || {
        Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::from("This link has run out; open the mockup again."))
            .expect("valid response")
    };
    let id = {
        let map = shared.frame_tickets.locked();
        match map.get(&t) {
            Some((id, at)) if at.elapsed().as_secs() < TICKET_SECS => *id,
            _ => return not_found(),
        }
    };
    let Some(file) = shared
        .store()
        .ok()
        .and_then(|s| s.get_mockup(id).ok().flatten())
        .map(|m| m.file)
    else {
        return not_found();
    };
    let Ok(html) = std::fs::read_to_string(file) else {
        return not_found();
    };
    Response::builder()
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CONTENT_SECURITY_POLICY, FRAME_CSP)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::REFERRER_POLICY, "no-referrer")
        .header("X-Content-Type-Options", "nosniff")
        .body(Body::from(with_helper(&html)))
        .expect("valid response")
}

/// The saved HTML, as text, for reading.
pub async fn html(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let m = get(&shared, id)?;
    let text = std::fs::read_to_string(&m.file).map_err(|e| {
        ApiError(
            StatusCode::NOT_FOUND,
            format!("the saved copy is gone: {e}"),
        )
    })?;
    Ok(Json(json!({"html": text})))
}

/// Its screenshot.
pub async fn shot(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
) -> Result<Response, ApiError> {
    let m = get(&shared, id)?;
    let bytes = m
        .shot
        .as_deref()
        .and_then(|s| std::fs::read(s).ok())
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no screenshot".into()))?;
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, "image/png")
        .body(Body::from(bytes))
        .expect("valid response"))
}

#[derive(Deserialize)]
pub struct NewComment {
    x: f64,
    y: f64,
    #[serde(default)]
    target: Option<String>,
    body: String,
}

pub async fn comment(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<NewComment>,
) -> ApiResult {
    get(&shared, id)?;
    let target: Option<String> = b.target.map(|t| t.chars().take(120).collect());
    let cid = shared
        .store()?
        .add_mockup_comment(id, b.x, b.y, target.as_deref(), &b.body)?;
    Ok(Json(json!({"id": cid})))
}

pub async fn delete_comment(State(shared): State<Arc<Shared>>, Path(cid): Path<i64>) -> ApiResult {
    shared.store()?.delete_mockup_comment(cid)?;
    Ok(Json(json!({"deleted": cid})))
}

#[derive(Deserialize, Default)]
pub struct Words {
    #[serde(default)]
    note: String,
}

/// Send the pinned comments (and an overall note) back to the task that
/// made the mockup, and run it again to make a new version.
pub async fn changes(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<Words>,
) -> ApiResult {
    let m = get(&shared, id)?;
    let store = shared.store()?;
    let comments: Vec<_> = store
        .list_mockup_comments(id)?
        .into_iter()
        .filter(|c| !c.sent)
        .collect();
    if comments.is_empty() && b.note.trim().is_empty() {
        return Err(
            anyhow::anyhow!("pin a comment on the mockup or write what to change first").into(),
        );
    }
    let task = store
        .get_task(m.task_id)?
        .ok_or_else(|| anyhow::anyhow!("no task {}", m.task_id))?;
    if matches!(task.status, TaskStatus::Running | TaskStatus::Checking) {
        return Err(crate::api::conflict(
            "the task is running; send changes when it stops",
        ));
    }
    let note = forge_core::mockups::change_request(&m, &comments, &b.note);
    store.add_note(task.id, "you", "message", &note)?;
    store.mark_mockup_comments_sent(id)?;
    store.set_mockup_status(id, "changes")?;
    store.set_task_resume(task.id, None)?;
    store.set_task_status(task.id, TaskStatus::Queued)?;
    shared.wake.notify_one();
    Ok(Json(json!({"task": task.id, "queued": true})))
}

/// Approve this version. In a playbook, your "look at / approve the
/// mockup" step is done for you, and the steps after it are told which
/// mockup to build from.
pub async fn approve(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    body: Option<Json<Words>>,
) -> ApiResult {
    let m = get(&shared, id)?;
    let note = body.map(|b| b.0.note).unwrap_or_default();
    let mut store = shared.store()?;
    store.set_mockup_status(id, "approved")?;
    let task = store
        .get_task(m.task_id)?
        .ok_or_else(|| anyhow::anyhow!("no task {}", m.task_id))?;
    let mut finished = Vec::new();
    let mut told = Vec::new();
    if let Some(batch) = task.batch.as_deref() {
        let steps = store.tasks_in_batch(batch)?;
        let gates: Vec<_> = steps
            .iter()
            .filter(|t| t.after_task == Some(task.id) && t.backend.as_deref() == Some("you"))
            .filter(|t| !matches!(t.status, TaskStatus::Done | TaskStatus::Cancelled))
            .cloned()
            .collect();
        for g in &gates {
            let result = format!(
                "Approved mockup {} (version {}).{}",
                m.name,
                m.version,
                if note.trim().is_empty() {
                    String::new()
                } else {
                    format!(" {}", note.trim())
                }
            );
            forge_core::runner::complete_by_human(&mut store, g.id, "you", &result)?;
            finished.push(g.id);
        }
        let gate_ids: Vec<i64> = gates.iter().map(|g| g.id).collect();
        for t in steps
            .iter()
            .filter(|t| t.after_task.is_some_and(|a| gate_ids.contains(&a)))
        {
            store.add_note(t.id, "forge", "attachment", &m.file)?;
            store.add_note(
                t.id,
                "forge",
                "message",
                &format!(
                    "Build to match the approved mockup {} (version {}). A copy is attached: {}",
                    m.name, m.version, m.file
                ),
            )?;
            told.push(t.id);
        }
    }
    shared.wake.notify_one();
    Ok(Json(
        json!({"approved": id, "steps_done": finished, "told": told}),
    ))
}
