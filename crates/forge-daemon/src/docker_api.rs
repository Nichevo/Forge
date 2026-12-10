//! This PC › Containers for every container on this PC, not only Forge's:
//! the list with use, why one stopped, start / stop / restart, updating
//! an image, freeing disk space, Docker Desktop's share of the PC, and
//! watching containers (see `forge_core::containers`).
//!
//! Reading works from any paired device; changing anything works only on
//! this PC.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::{Extension, Json};
use forge_core::containers::{self, Container};
use forge_core::store::Device;
use forge_core::Locked;
use serde::Deserialize;
use serde_json::json;

use crate::api::{require_local, ApiResult};
use crate::Shared;

fn docker_bin(shared: &Shared) -> anyhow::Result<String> {
    let store = shared.store()?;
    Ok(
        forge_core::sandbox::effective(&store, &shared.env.config.sandbox)?
            .0
            .docker,
    )
}

/// Images being updated now, by container.
static UPDATING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// Every container, Docker's engine, and which you watch.
pub async fn list(State(shared): State<Arc<Shared>>) -> ApiResult {
    let bin = docker_bin(&shared)?;
    let watched = containers::watched(&shared.store()?)?;
    let (list, error) = match containers::list(&bin).await {
        Ok(l) => (l, None),
        Err(e) => (Vec::new(), Some(format!("{e:#}"))),
    };
    let engine = if error.is_none() {
        containers::engine(&bin).await.ok()
    } else {
        None
    };
    let updating: Vec<String> = UPDATING.locked().iter().cloned().collect();
    Ok(Json(json!({
        "containers": list,
        "error": error,
        "engine": engine,
        "watched": watched.names,
        "updating": updating,
    })))
}

/// Why a container stopped, with its last lines.
pub async fn why(State(shared): State<Arc<Shared>>, Path(name): Path<String>) -> ApiResult {
    let bin = docker_bin(&shared)?;
    Ok(Json(json!(containers::why(&bin, &name).await?)))
}

/// Start, stop or restart a container, on this PC only.
pub async fn act(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path((name, what)): Path<(String, String)>,
) -> ApiResult {
    require_local(&device)?;
    let bin = docker_bin(&shared)?;
    containers::act(&bin, &name, &what).await?;
    Ok(Json(json!({"ok": true})))
}

/// Update a container's image in the background, on this PC only; a
/// notification says how it went.
pub async fn update(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    containers::check_name(&name)?;
    let bin = docker_bin(&shared)?;
    let c: Container = containers::list(&bin)
        .await?
        .into_iter()
        .find(|c| c.name == name)
        .ok_or_else(|| anyhow::anyhow!("there is no container {name}"))?;
    if !UPDATING.locked().insert(name.clone()) {
        return Err(anyhow::anyhow!("{name} is being updated already").into());
    }
    let sh = shared.clone();
    tokio::spawn(async move {
        let r = containers::update(&bin, &c).await;
        UPDATING.locked().remove(&c.name);
        match r {
            Ok(said) => sh.add_notice(&format!("{} updated", c.name), &said, "white_check_mark"),
            Err(e) => sh.add_notice(
                &format!("Couldn't update {}", c.name),
                &format!("{e:#}"),
                "warning",
            ),
        }
    });
    Ok(Json(json!({"started": true})))
}

#[derive(Deserialize)]
pub struct WatchBody {
    on: bool,
}

/// Watch a container (or stop watching it): a notification when it stops
/// without you, restarts or comes back.
pub async fn watch(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<WatchBody>,
) -> ApiResult {
    require_local(&device)?;
    let w = containers::set_watched(&shared.store()?, &name, b.on)?;
    Ok(Json(json!({"watched": w.names})))
}

/// What Docker keeps on disk and what could go.
pub async fn space(State(shared): State<Arc<Shared>>) -> ApiResult {
    let bin = docker_bin(&shared)?;
    Ok(Json(json!({"space": containers::space(&bin).await?})))
}

#[derive(Deserialize)]
pub struct FreeBody {
    what: String,
}

/// Free some of Docker's disk space, on this PC only.
pub async fn free(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<FreeBody>,
) -> ApiResult {
    require_local(&device)?;
    let bin = docker_bin(&shared)?;
    Ok(Json(
        json!({"said": containers::free(&bin, &b.what).await?}),
    ))
}

/// Look at the containers you watch every 30 seconds, and say when one
/// stops, restarts or comes back.
pub(crate) async fn watch_containers(shared: Arc<Shared>) {
    let mut last: HashMap<String, Container> = HashMap::new();
    loop {
        tokio::time::sleep(Duration::from_secs(30)).await;
        if Arc::strong_count(&shared) == 1 {
            return;
        }
        let Ok(names) = shared
            .store()
            .and_then(|s| containers::watched(&s))
            .map(|w| w.names)
        else {
            continue;
        };
        if names.is_empty() {
            last.clear();
            continue;
        }
        let Ok(bin) = docker_bin(&shared) else {
            continue;
        };
        let Ok(list) = containers::list(&bin).await else {
            continue;
        };
        for c in list.into_iter().filter(|c| names.contains(&c.name)) {
            if let Some(before) = last.get(&c.name) {
                if let Some((title, body)) = containers::change(before, &c) {
                    let tag = if c.state == "running" {
                        "white_check_mark"
                    } else {
                        "warning"
                    };
                    shared.add_notice(&title, &body, tag);
                }
            }
            last.insert(c.name.clone(), c);
        }
    }
}
