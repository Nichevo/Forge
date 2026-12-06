//! The Containers page: Docker's state, the containers Forge runs, the
//! container profiles, and how each task runs Python.

use forge_core::Locked;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use forge_core::containercheck;
use forge_core::sandbox::{self, SandboxProfile};
use forge_core::store::Device;
use serde::Deserialize;
use serde_json::json;

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

fn bad(e: anyhow::Error) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
}

/// Docker, the containers and the profiles with whether each image is built.
pub async fn overview(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let (cfg, extra) = sandbox::effective(&store, &shared.env.config.sandbox)?;
    let docker = sandbox::status(&cfg.docker).await;
    let mut profiles = Vec::new();
    for p in sandbox::profiles(&cfg, &extra) {
        let image = sandbox::image_name(&p);
        let built = docker.running && sandbox::image_exists(&cfg.docker, &image).await;
        let building = shared.building.locked().contains(&p.name);
        profiles.push(json!({
            "name": p.name,
            "description": p.description,
            "base": p.base,
            "packages": p.packages,
            "image": image,
            "custom_image": p.image.is_some(),
            "built": built,
            "building": building,
            "from_window": extra.iter().any(|e| e.name == p.name),
            "cpus": p.cpus.unwrap_or(cfg.cpus),
            "memory_mb": p.memory_mb.unwrap_or(cfg.memory_mb),
        }));
    }
    let containers: Vec<serde_json::Value> = if docker.running {
        sandbox::containers(&cfg.docker, &shared.paths.data_dir)
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    }
    .into_iter()
    .map(|c| with_check(&shared.paths.data_dir, &c))
    .collect();
    Ok(Json(json!({
        "docker": docker,
        "enabled": cfg.enabled,
        "idle_minutes": cfg.idle_minutes,
        "default_profile": cfg.default_profile,
        "timeout_seconds": cfg.timeout_seconds,
        "profiles": profiles,
        "containers": containers,
    })))
}

/// A container with its last checks and whether its commands may go
/// ahead by your rules.
fn with_check(data_dir: &std::path::Path, c: &sandbox::ContainerInfo) -> serde_json::Value {
    let mut v = json!(c);
    let r = containercheck::record(data_dir, &c.name);
    v["check"] = json!({
        "full": r.full,
        "quick": r.quick,
        "trusted": containercheck::trusted(data_dir, &c.name),
        "why_not": containercheck::why_not_trusted(data_dir, &c.name),
    });
    v
}

/// Run a full container check now: its settings and the escape probes.
pub async fn check_now(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let (cfg, _) = sandbox::effective(&store, &shared.env.config.sandbox)?;
    drop(store);
    let list = sandbox::containers(&cfg.docker, &shared.paths.data_dir)
        .await
        .map_err(bad)?;
    let c = list
        .iter()
        .find(|c| c.name == name && c.running)
        .ok_or_else(|| {
            ApiError(
                StatusCode::NOT_FOUND,
                format!("no running Forge container {name}"),
            )
        })?;
    // The name Docker gave, not the one in the address.
    let found = c.name.clone();
    let check = containercheck::run(
        &cfg.docker,
        &shared.paths.data_dir,
        &found,
        containercheck::Expect::default(),
        true,
    )
    .await
    .map_err(bad)?;
    if !check.passed {
        let store = shared.store()?;
        let _ = forge_core::problems::record(
            &store,
            &shared.env.secrets,
            forge_core::problems::NewProblem::new(
                forge_core::problems::Level::Warning,
                "container",
                format!("The container check for {found} failed, so its commands ask first"),
            )
            .detail(check.failures()),
        );
    }
    Ok(Json(with_check(&shared.paths.data_dir, c)))
}

#[derive(Deserialize)]
pub struct Switch {
    enabled: bool,
    idle_minutes: Option<u64>,
}

/// Turn Python on or off for every task, and set the idle time.
pub async fn set_enabled(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<Switch>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    store.set_setting("sandbox_enabled", &json!(b.enabled))?;
    if let Some(m) = b.idle_minutes {
        store.set_setting("sandbox_idle_minutes", &json!(m.clamp(1, 24 * 60)))?;
    }
    Ok(Json(json!({"enabled": b.enabled})))
}

#[derive(Deserialize)]
pub struct Start {
    profile: Option<String>,
}

/// Start a profile's shared container now, building its image if needed.
pub async fn start_shared(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<Start>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let (cfg, extra) = sandbox::effective(&store, &shared.env.config.sandbox)?;
    let choice = format!(
        "shared:{}",
        b.profile.unwrap_or(cfg.default_profile.clone())
    );
    // A pretend task 0 only decides the folder; the container is shared.
    let cfg_on = forge_core::sandbox::SandboxConfig {
        enabled: true,
        ..cfg
    };
    let plan = sandbox::plan(
        &cfg_on,
        &extra,
        &shared.paths.data_dir,
        0,
        Some(&choice),
        None,
        None,
        true,
    )
    .map_err(bad)?
    .ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, "Python is off".into()))?;
    sandbox::ensure_container(&plan).await.map_err(bad)?;
    sandbox::touch(&shared.paths.data_dir, &plan.container);
    Ok(Json(json!({"container": plan.container})))
}

/// Stop a container. A task's own container is removed; a shared one is
/// kept to start again quickly.
pub async fn stop(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let (cfg, _) = sandbox::effective(&store, &shared.env.config.sandbox)?;
    let list = sandbox::containers(&cfg.docker, &shared.paths.data_dir)
        .await
        .map_err(bad)?;
    let c = list
        .iter()
        .find(|c| c.name == name)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no Forge container {name}")))?;
    if c.kind == "shared" {
        sandbox::stop(&cfg.docker, &name).await.map_err(bad)?;
    } else {
        sandbox::remove(&cfg.docker, &name).await.map_err(bad)?;
    }
    Ok(Json(json!({"stopped": name})))
}

/// Build (or pull) a profile's image in the background.
pub async fn build(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let (cfg, extra) = sandbox::effective(&store, &shared.env.config.sandbox)?;
    let p = sandbox::profiles(&cfg, &extra)
        .into_iter()
        .find(|p| p.name == name)
        .ok_or_else(|| {
            ApiError(
                StatusCode::NOT_FOUND,
                format!("no container profile {name}"),
            )
        })?;
    if !shared.building.locked().insert(name.clone()) {
        return Ok(Json(json!({"building": name})));
    }
    let sh = shared.clone();
    tokio::spawn(async move {
        let r = async {
            sandbox::ensure_docker(&cfg.docker).await?;
            sandbox::build(&cfg.docker, &p).await
        }
        .await;
        if let Err(e) = r {
            sh.error("container image", &e);
        }
        sh.building.locked().remove(&p.name);
    });
    Ok(Json(json!({"building": name})))
}

#[derive(Deserialize)]
pub struct NewProfile {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    base: Option<String>,
    #[serde(default)]
    packages: Vec<String>,
    #[serde(default)]
    image: Option<String>,
}

/// Add or change a container profile from the window.
pub async fn save_profile(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<NewProfile>,
) -> ApiResult {
    require_local(&device)?;
    let name = b.name.trim().to_ascii_lowercase();
    // A built-in profile's apt packages stay when you change its pip ones.
    let system_packages = forge_core::sandbox::builtin_profiles()
        .into_iter()
        .find(|p| p.name == name)
        .map(|p| p.system_packages)
        .unwrap_or_default();
    let p = SandboxProfile {
        system_packages,
        name,
        description: b.description.trim().chars().take(200).collect(),
        base: b
            .base
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "python:3.12-slim".into()),
        packages: b
            .packages
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        image: b
            .image
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        cpus: None,
        memory_mb: None,
    };
    sandbox::check_profile(&p).map_err(bad)?;
    let store = shared.store()?;
    let (_, mut extra) = sandbox::effective(&store, &shared.env.config.sandbox)?;
    extra.retain(|e| e.name != p.name);
    extra.push(p.clone());
    extra.truncate(30);
    store.set_setting("sandbox_profiles", &json!(extra))?;
    Ok(Json(
        json!({"profile": p, "image": sandbox::image_name(&p)}),
    ))
}

pub async fn delete_profile(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let (_, mut extra) = sandbox::effective(&store, &shared.env.config.sandbox)?;
    let before = extra.len();
    extra.retain(|e| e.name != name);
    if extra.len() == before {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            format!("{name} was not added in the window"),
        ));
    }
    store.set_setting("sandbox_profiles", &json!(extra))?;
    Ok(Json(json!({"removed": name})))
}

#[derive(Deserialize)]
pub struct TaskChoice {
    /// "shared", "own" or "off"; empty for the default.
    #[serde(default)]
    mode: String,
    profile: Option<String>,
}

/// Check a task's choice and write it as stored: `own:data`, `off`, or
/// None for the default.
pub fn choice(
    shared: &Shared,
    mode: &str,
    profile: Option<&str>,
) -> Result<Option<String>, ApiError> {
    let mode = mode.trim();
    let profile = profile.map(str::trim).filter(|p| !p.is_empty());
    if !["", "shared", "own", "epic", "off"].contains(&mode) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Python is shared, own, epic or off".into(),
        ));
    }
    if let Some(p) = profile {
        let store = shared.store()?;
        let (cfg, extra) = sandbox::effective(&store, &shared.env.config.sandbox)?;
        if !sandbox::profiles(&cfg, &extra).iter().any(|x| x.name == p) {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!("there is no container profile '{p}'"),
            ));
        }
    }
    Ok(match (mode, profile) {
        ("", None) => None,
        ("off", _) => Some("off".into()),
        ("", Some(p)) => Some(format!("shared:{p}")),
        (m, Some(p)) => Some(format!("{m}:{p}")),
        (m, None) => Some(m.to_string()),
    })
}

/// How one task runs Python, from its next run.
pub async fn set_task(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<TaskChoice>,
) -> ApiResult {
    let c = choice(&shared, &b.mode, b.profile.as_deref())?;
    let store = shared.store()?;
    if store.get_task(id)?.is_none() {
        return Err(ApiError(StatusCode::NOT_FOUND, format!("no task {id}")));
    }
    store.set_task_sandbox(id, c.as_deref())?;
    Ok(Json(json!({"task": id, "sandbox": c})))
}
