//! Code › Preview: a page served on this PC (your dev server) shown in
//! Forge's own browser. Use it to click through the page, or turn on Pick
//! and click a part of it to say what should change; that starts a task
//! with the part's details and a picture of it outlined
//! (`forge_core::preview`).

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::{Extension, Json};
use forge_core::browser::{find_browser, Visual};
use forge_core::preview::{self, Picked};
use forge_core::store::{Device, NewTask, TaskStatus};
use serde_json::json;
use tokio::sync::Mutex;

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

/// The one preview open, and when it was last used.
struct Session {
    page: Visual,
    used: Instant,
}

fn session() -> &'static Mutex<Option<Session>> {
    static S: OnceLock<Mutex<Option<Session>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(None))
}

/// A preview nobody has looked at for this long is closed.
const IDLE: Duration = Duration::from_secs(10 * 60);

fn bad(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}

fn png(bytes: Vec<u8>) -> Response {
    Response::builder()
        .header(header::CONTENT_TYPE, "image/png")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(bytes))
        .expect("valid response")
}

/// Dev servers listening on this PC: the usual ports, and the port each
/// recent task got (`FORGE_PORT`).
pub async fn ports(State(shared): State<Arc<Shared>>) -> ApiResult {
    let mut named: Vec<(u16, String)> = preview::COMMON_PORTS
        .iter()
        .map(|p| (*p, String::new()))
        .collect();
    for t in shared.store()?.list_tasks(None)?.into_iter().take(40) {
        if t.workspace.is_some() {
            let p = forge_core::workspace::task_port(t.id);
            named.push((p, format!("task #{}: {}", t.id, t.title)));
        }
    }
    let ports: Vec<u16> = named.iter().map(|(p, _)| *p).collect();
    let up = preview::listening(&ports).await;
    let list: Vec<_> = named
        .into_iter()
        .filter(|(p, _)| up.contains(p))
        .map(|(p, who)| json!({"port": p, "url": format!("http://localhost:{p}/"), "task": who}))
        .collect();
    let open = session().lock().await.is_some();
    Ok(Json(json!({"ports": list, "open": open})))
}

#[derive(serde::Deserialize, Default)]
pub struct Act {
    /// Open this page (a port number, `localhost:5173/menu`, or a full
    /// address on this PC).
    #[serde(default)]
    open: Option<String>,
    /// Click here, in page pixels (1280 x 800).
    #[serde(default)]
    click: Option<(f64, f64)>,
    /// Scroll by this many pixels: positive goes up.
    #[serde(default)]
    scroll: Option<f64>,
    #[serde(default)]
    back: bool,
    #[serde(default)]
    reload: bool,
    /// Type this where the focus is.
    #[serde(default)]
    text: Option<String>,
}

/// Do something on the page, then send back a picture of it.
pub async fn act(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<Act>,
) -> Result<Response, ApiError> {
    require_local(&device)?;
    let mut guard = session().lock().await;
    if let Some(url) = &b.open {
        let url = preview::check_url(url).map_err(|e| bad(format!("{e:#}")))?;
        if let Some(old) = guard.take() {
            old.page.close().await;
        }
        let browser = find_browser(shared.env.config.browser.path.as_deref()).ok_or_else(|| {
            bad("Forge found no Chrome or Edge on this PC to show the page; install one, or set [browser] path in forge.toml")
        })?;
        // A profile of its own each time the service starts: a browser
        // left over from before (after a crash) would hold the old one.
        let profile = shared
            .paths
            .data_dir
            .join(format!("preview-profile-{}", std::process::id()));
        if let Ok(dir) = std::fs::read_dir(&shared.paths.data_dir) {
            for e in dir.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with("preview-profile") && e.path() != profile {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
        let page = Visual::open(&browser, &profile, &url).await.map_err(|e| {
            bad(format!(
                "couldn't open {url}: {e:#}. Is the dev server running?"
            ))
        })?;
        *guard = Some(Session {
            page,
            used: Instant::now(),
        });
        spawn_idle_close();
    }
    let s = guard
        .as_mut()
        .ok_or_else(|| bad("open a page first: pick a port or type its address"))?;
    s.used = Instant::now();
    let fail = |e: anyhow::Error| bad(format!("{e:#}"));
    if let Some((x, y)) = b.click {
        s.page.click(x, y, "left", 1).await.map_err(fail)?;
    }
    if let Some(px) = b.scroll {
        s.page.scroll(px).await.map_err(fail)?;
    }
    if b.back {
        s.page.back().await.map_err(fail)?;
    }
    if b.reload {
        let (url, _) = s.page.place().await;
        s.page.goto(&url).await.map_err(fail)?;
    }
    if let Some(t) = &b.text {
        s.page.type_text(t).await.map_err(fail)?;
    }
    let shot = s.page.screenshot().await.map_err(fail)?;
    Ok(png(shot))
}

/// Where the preview is now.
pub async fn place() -> ApiResult {
    let mut guard = session().lock().await;
    let Some(s) = guard.as_mut() else {
        return Ok(Json(json!({"open": false})));
    };
    let (url, title) = s.page.place().await;
    Ok(Json(json!({"open": true, "url": url, "title": title})))
}

/// Close the preview when it sits unused.
fn spawn_idle_close() {
    tokio::spawn(async {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let mut guard = session().lock().await;
            match guard.as_ref() {
                None => return,
                Some(s) if s.used.elapsed() > IDLE => {
                    if let Some(s) = guard.take() {
                        s.page.close().await;
                    }
                    return;
                }
                Some(_) => {}
            }
        }
    });
}

#[derive(serde::Deserialize)]
pub struct At {
    x: f64,
    y: f64,
}

/// What is at a spot on the page.
pub async fn pick(Extension(device): Extension<Device>, Json(at): Json<At>) -> ApiResult {
    require_local(&device)?;
    let mut guard = session().lock().await;
    let s = guard.as_mut().ok_or_else(|| bad("open a page first"))?;
    s.used = Instant::now();
    let p = preview::pick(&mut s.page, at.x, at.y)
        .await
        .map_err(|e| bad(format!("{e:#}")))?;
    Ok(Json(json!(p)))
}

/// The page with the picked part outlined, as a PNG.
pub async fn outline(
    Extension(device): Extension<Device>,
    Json(p): Json<Picked>,
) -> Result<Response, ApiError> {
    require_local(&device)?;
    let mut guard = session().lock().await;
    let s = guard.as_mut().ok_or_else(|| bad("open a page first"))?;
    let shot = preview::outlined(&mut s.page, &p.selector)
        .await
        .map_err(|e| bad(format!("{e:#}")))?;
    Ok(png(shot))
}

#[derive(serde::Deserialize)]
pub struct Change {
    picked: Picked,
    /// What should change.
    change: String,
    project: String,
}

/// Start a task to change the part you picked: its details in the ask,
/// and a picture of the page with it outlined attached.
pub async fn change(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<Change>,
) -> ApiResult {
    require_local(&device)?;
    if b.change.trim().is_empty() {
        return Err(bad("say what should change about it"));
    }
    let shot = {
        let mut guard = session().lock().await;
        match guard.as_mut() {
            Some(s) => preview::outlined(&mut s.page, &b.picked.selector)
                .await
                .ok(),
            None => None,
        }
    };
    let store = shared.store()?;
    let project = if b.project.trim().is_empty() {
        "inbox".to_string()
    } else {
        b.project.trim().to_string()
    };
    let folder = store.get_project(&project)?.and_then(|p| p.root);
    let spec = preview::change_ask(&b.picked, &b.change, folder.as_deref());
    let title: String = b
        .change
        .trim()
        .lines()
        .next()
        .unwrap_or("Change the page")
        .chars()
        .take(80)
        .collect();
    let task = store.add_task(&NewTask {
        project,
        title,
        spec,
        kind: Some("code".into()),
        profile: folder.as_ref().map(|_| "coder".into()),
        ..Default::default()
    })?;
    if let Some(bytes) = shot {
        let dir = shared.paths.data_dir.join("snips");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!(
            "snip-{}-{}.png",
            chrono::Local::now().format("%Y%m%d-%H%M%S"),
            task.id
        ));
        if std::fs::write(&path, bytes).is_ok() {
            store.add_note(task.id, &device.name, "attachment", &path.to_string_lossy())?;
        }
    }
    store.add_note(
        task.id,
        "forge",
        "message",
        &format!(
            "Started from Preview: you clicked a <{}> on {}.",
            b.picked.tag, b.picked.url
        ),
    )?;
    store.set_task_status(task.id, TaskStatus::Queued)?;
    drop(store);
    shared.wake.notify_one();
    Ok(Json(json!({"task": task.id})))
}
