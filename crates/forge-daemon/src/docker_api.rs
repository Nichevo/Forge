//! Code › Containers for every container on this PC, not only Forge's:
//! the list with use, why one stopped, start / stop / restart, updating
//! an image, freeing disk space, Docker Desktop's share of the PC, and
//! watching containers (see `forge_core::containers`).
//!
//! Reading works from any paired device; changing anything works only on
//! this PC.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::{Extension, Json};
use forge_core::containers::{self, Container};
use forge_core::store::Device;
use forge_core::Locked;
use serde::Deserialize;
use serde_json::json;

use crate::api::{require_local, ApiResult};
use crate::Shared;

pub(crate) fn docker_bin(shared: &Shared) -> anyhow::Result<String> {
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
        "vram_needs": containers::vram_needs(&shared.store()?)?,
        "free_vram_mb": free_vram_mb(&shared),
        "start_at_launch": starts_docker(&shared.store()?),
    })))
}

/// The setting: start Docker Desktop when Forge starts, if it isn't
/// running (on unless you turn it off).
const START_AT_LAUNCH: &str = "docker_at_start";

fn starts_docker(store: &forge_core::store::Store) -> bool {
    store
        .get_setting(START_AT_LAUNCH)
        .ok()
        .flatten()
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// Turn starting Docker Desktop with Forge on or off.
pub async fn set_start_at_launch(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<WatchBody>,
) -> ApiResult {
    require_local(&device)?;
    shared.store()?.set_setting(START_AT_LAUNCH, &json!(b.on))?;
    Ok(Json(json!({"start_at_launch": b.on})))
}

/// Once, soon after Forge starts (after Windows restarts, say): start
/// Docker Desktop if it is installed but not running, so scheduled tasks
/// and programs kept running in containers find it ready.
pub(crate) async fn start_docker_at_launch(shared: Arc<Shared>) {
    // Let the rest of Windows' start-up settle first.
    tokio::time::sleep(Duration::from_secs(20)).await;
    let Ok(store) = shared.store() else {
        return;
    };
    if !starts_docker(&store) {
        return;
    }
    let Ok(bin) = docker_bin(&shared) else {
        return;
    };
    drop(store);
    if let Some(said) = forge_core::sandbox::start_at_launch(&bin).await {
        forge_core::log_out!("{said}");
    }
}

/// Why a container stopped, with its last lines.
pub async fn why(State(shared): State<Arc<Shared>>, Path(name): Path<String>) -> ApiResult {
    let bin = docker_bin(&shared)?;
    Ok(Json(json!(containers::why(&bin, &name).await?)))
}

/// Free GPU memory now on this PC's biggest GPU, from the last reading.
fn free_vram_mb(shared: &Shared) -> Option<u64> {
    let r = shared.readings.locked();
    let g = r
        .back()?
        .gpus
        .iter()
        .max_by_key(|g| g.vram_total_mb)?
        .clone();
    Some(g.vram_total_mb.saturating_sub(g.vram_used_mb))
}

fn used_vram_mb(shared: &Shared) -> Option<u64> {
    let r = shared.readings.locked();
    r.back()?
        .gpus
        .iter()
        .max_by_key(|g| g.vram_total_mb)
        .map(|g| g.vram_used_mb)
}

/// Forge's own models loaded on this PC's Ollama, with the GPU memory each
/// holds.
async fn forge_models(shared: &Shared) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    for b in shared
        .env
        .config
        .backends
        .iter()
        .filter(|b| b.is_local() && b.kind == forge_core::backend::BackendKind::Ollama)
    {
        if let Ok(backend) = forge_core::backend::Backend::connect(b) {
            if let Ok(Some(list)) = backend.loaded_models().await {
                out.extend(list.into_iter().map(|m| (m.name, m.size_vram / 1_048_576)));
            }
        }
    }
    out
}

#[derive(Deserialize, Default)]
pub struct ActQuery {
    /// Start it even if it doesn't seem to fit.
    #[serde(default)]
    force: bool,
    /// Unload the models on this PC's Ollama first.
    #[serde(default)]
    free: bool,
}

/// Start, stop or restart a container, on this PC only. Before a container
/// that uses the GPU starts, Forge checks the GPU memory it needed last
/// time against what is free, and says so instead of starting it into an
/// out-of-memory crash.
pub async fn act(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path((name, what)): Path<(String, String)>,
    Query(q): Query<ActQuery>,
) -> ApiResult {
    require_local(&device)?;
    let bin = docker_bin(&shared)?;
    let gpu = what == "start" && containers::wants_gpu(&bin, &name).await.unwrap_or(false);
    if gpu {
        let need = containers::vram_needs(&shared.store()?)?
            .get(&name)
            .map(|n| n.mb);
        if q.free {
            let mut gone = 0;
            for b in shared
                .env
                .config
                .backends
                .iter()
                .filter(|b| b.is_local() && b.kind == forge_core::backend::BackendKind::Ollama)
            {
                if let Ok(backend) = forge_core::backend::Backend::connect(b) {
                    gone += backend.unload_all().await.unwrap_or(0);
                }
            }
            if gone > 0 {
                // Give the next reading time to see the room.
                tokio::time::sleep(Duration::from_secs(4)).await;
            }
        }
        if let (Some(need), Some(free), false) = (need, free_vram_mb(&shared), q.force) {
            if free < need {
                return Ok(Json(json!({
                    "ok": false,
                    "fits": false,
                    "need_mb": need,
                    "free_mb": free,
                    "models": forge_models(&shared).await,
                })));
            }
        }
    }
    let before = used_vram_mb(&shared);
    containers::act(&bin, &name, &what).await?;
    if gpu {
        measure_later(shared.clone(), name.clone(), before);
    }
    Ok(Json(json!({"ok": true})))
}

/// Two minutes after a GPU container starts, note how much more GPU memory
/// is in use, as what it needs next time.
fn measure_later(shared: Arc<Shared>, name: String, before: Option<u64>) {
    let Some(before) = before else { return };
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(120)).await;
        let Some(after) = used_vram_mb(&shared) else {
            return;
        };
        let grew = after.saturating_sub(before);
        if grew >= 512 {
            if let Ok(store) = shared.store() {
                let _ = containers::set_vram_need(&store, &name, grew, false);
            }
        }
    });
}

#[derive(Deserialize)]
pub struct VramBody {
    /// GB it needs; 0 forgets it.
    gb: f64,
}

/// Say how much GPU memory a container needs, on this PC only.
pub async fn set_vram(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<VramBody>,
) -> ApiResult {
    require_local(&device)?;
    let mb = (b.gb.clamp(0.0, 256.0) * 1024.0).round() as u64;
    containers::set_vram_need(&shared.store()?, &name, mb, mb > 0)?;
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
