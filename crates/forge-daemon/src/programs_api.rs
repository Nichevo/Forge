//! Code › Programs: programs Forge starts again after a crash or a
//! reboot (see `forge_core::bringback`), and the loop that looks after
//! them. Reading works from any paired device; changing the list or
//! starting a program works only on this PC.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::{Extension, Json};
use chrono::Utc;
use forge_core::bringback::{self, Kind, Program, Watch};
use forge_core::store::Device;
use forge_core::Locked;
use serde::Deserialize;
use serde_json::json;

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

/// What Forge has seen of each program, by name.
static WATCHES: LazyLock<Mutex<HashMap<String, Watch>>> = LazyLock::new(Mutex::default);
/// Whether each program ran at the last look, by name (None: unknown,
/// such as Docker not answering).
static RUNNING: LazyLock<Mutex<HashMap<String, Option<bool>>>> = LazyLock::new(Mutex::default);

/// How often Forge looks.
const EVERY: Duration = Duration::from_secs(20);

fn bad(e: impl std::fmt::Display) -> ApiError {
    ApiError(axum::http::StatusCode::BAD_REQUEST, e.to_string())
}

fn docker_bin(shared: &Shared) -> anyhow::Result<String> {
    let store = shared.store()?;
    Ok(
        forge_core::sandbox::effective(&store, &shared.env.config.sandbox)?
            .0
            .docker,
    )
}

/// Which of `list` run now. A program whose installer is at work counts
/// as unknown, so nothing is started under it: after a restart, Ollama
/// updates itself, and an Ollama started by Forge half-way through can
/// come up without the graphics card.
async fn look(shared: &Shared, list: &[Program]) -> HashMap<String, Option<bool>> {
    let names = if list.iter().any(|p| p.kind == Kind::Program) {
        tokio::task::spawn_blocking(bringback::process_names)
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let containers = if list.iter().any(|p| p.kind == Kind::Container) {
        match docker_bin(shared) {
            Ok(bin) => forge_core::containers::list(&bin).await.ok(),
            Err(_) => None,
        }
    } else {
        None
    };
    list.iter()
        .map(|p| {
            let running = match p.kind {
                Kind::Program => {
                    let on = bringback::process_running(&names, &p.watch);
                    let installing = !on
                        && forge_core::ollama_card::installer_running(&names, &p.watch).is_some();
                    (!installing).then_some(on)
                }
                Kind::Container => containers.as_ref().map(|cs| {
                    cs.iter()
                        .any(|c| c.name == p.watch.trim() && c.state == "running")
                }),
            };
            (p.name.clone(), running)
        })
        .collect()
}

async fn start(shared: &Shared, p: &Program) -> anyhow::Result<()> {
    match p.kind {
        Kind::Program => {
            let log = bringback::log_path(&shared.paths.data_dir, &p.name);
            bringback::start_program(p, &log)
        }
        Kind::Container => {
            let bin = docker_bin(shared)?;
            forge_core::containers::act(&bin, p.watch.trim(), "start").await
        }
    }
}

/// One look at every program: start the ones that should run again.
async fn tick(shared: &Shared, first: bool) {
    let Ok(store) = shared.store() else {
        return;
    };
    let list = bringback::load(&store).unwrap_or_default();
    let seen = look(shared, &list).await;
    *RUNNING.locked() = seen.clone();
    // Never while Forge steps aside for a game or a render: it would
    // start work on the PC you want left alone.
    let aside = shared.stepping_aside.locked().is_some();
    let now = Utc::now();
    let mut to_start = Vec::new();
    {
        let mut watches = WATCHES.locked();
        watches.retain(|name, _| list.iter().any(|p| &p.name == name));
        for p in &list {
            // Unknown (Docker not answering): nothing to decide.
            let Some(Some(running)) = seen.get(&p.name).copied() else {
                continue;
            };
            let w = watches.entry(p.name.clone()).or_default();
            if !running && aside {
                continue;
            }
            let was_gave_up = w.gave_up;
            if bringback::decide(p, running, first, now, w) {
                to_start.push(p.clone());
            } else if w.gave_up && !was_gave_up && p.kind == Kind::Program {
                let log = bringback::log_path(&shared.paths.data_dir, &p.name);
                w.last_output = bringback::last_lines(&log, 12);
            }
        }
    }
    for p in to_start {
        if let Err(e) = start(shared, &p).await {
            let msg = format!("{e:#}");
            if let Some(w) = WATCHES.locked().get_mut(&p.name) {
                w.note = format!("Couldn't start it: {msg}");
            }
            forge_core::log_err!("Couldn't start {} again: {msg}", p.name);
        } else {
            forge_core::log_out!("Started {} again", p.name);
        }
    }
}

/// The loop: a first look when Forge starts (after a reboot), then every
/// 20 seconds.
pub async fn watch_programs(shared: Arc<Shared>) {
    // Give Docker and the rest a moment after a reboot.
    tokio::time::sleep(Duration::from_secs(15)).await;
    let mut first = true;
    loop {
        // Just after Windows starts, programs get a few minutes to start
        // by themselves; only then does Forge start the ones still missing.
        let booting = bringback::just_booted();
        tick(&shared, first && !booting).await;
        if !booting {
            first = false;
        }
        tokio::time::sleep(EVERY).await;
    }
}

/// The list, what each is doing, and ready-made entries to add.
pub async fn list(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let list = bringback::load(&store)?;
    let running = RUNNING.locked().clone();
    let watches = WATCHES.locked().clone();
    let rows: Vec<serde_json::Value> = list
        .iter()
        .map(|p| {
            json!({
                "program": p,
                "running": running.get(&p.name).copied().flatten(),
                "watch": watches.get(&p.name),
            })
        })
        .collect();
    let suggestions: Vec<Program> = bringback::suggestions()
        .into_iter()
        .filter(|s| !list.iter().any(|p| p.watch.eq_ignore_ascii_case(&s.watch)))
        .collect();
    Ok(Json(json!({
        "programs": rows,
        "suggestions": suggestions,
        "max_tries": bringback::MAX_TRIES,
        "try_window_min": bringback::TRY_WINDOW_MIN,
    })))
}

#[derive(Deserialize)]
pub struct SaveBody {
    programs: Vec<Program>,
}

/// Save the whole list.
pub async fn save(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<SaveBody>,
) -> ApiResult {
    require_local(&device)?;
    let mut names = std::collections::HashSet::new();
    for p in &b.programs {
        if !names.insert(p.name.trim().to_lowercase()) {
            return Err(bad(format!(
                "two programs are called {}: rename one",
                p.name
            )));
        }
    }
    let programs: Vec<Program> = b
        .programs
        .into_iter()
        .map(|mut p| {
            p.name = p.name.trim().to_string();
            p.watch = p.watch.trim().to_string();
            p.start = p.start.trim().to_string();
            p.folder = p.folder.trim().to_string();
            p
        })
        .collect();
    bringback::save(&shared.store()?, &programs).map_err(bad)?;
    Ok(Json(json!({ "saved": programs.len() })))
}

/// Try again: forget the tries and start it now.
pub async fn start_now(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let list = bringback::load(&shared.store()?)?;
    let p = list
        .into_iter()
        .find(|p| p.name == name)
        .ok_or_else(|| bad(format!("no program called {name} on the list")))?;
    {
        let mut watches = WATCHES.locked();
        let w = watches.entry(p.name.clone()).or_default();
        *w = Watch {
            pending: true,
            starts: vec![Utc::now()],
            note: "Started by you".into(),
            at: Some(Utc::now()),
            ..Watch::default()
        };
    }
    start(&shared, &p).await.map_err(bad)?;
    Ok(Json(json!({ "started": p.name })))
}
