//! This PC > AI use > Pause apps while the GPU is busy: the apps Forge
//! pauses while a game or a render keeps the GPU busy, how each is doing,
//! and the pauses so far. See `crate::worker::pause_apps`.

use chrono::{Duration, Utc};
use forge_core::ai_use::pause::{self, First, PausableApp};

use super::*;

/// The section of `/api/ai-use` about pausing apps.
pub(crate) fn pause_section(shared: &Shared) -> Value {
    let p = shared.pausing.locked();
    let rules = &shared.env.config.ai_use.pause;
    let now = Utc::now();
    let apps: Vec<Value> = p
        .apps
        .iter()
        .map(|a| {
            let state = a.state.as_ref();
            let mine = a
                .pause
                .as_ref()
                .is_some_and(|f| f.is_forges() && !f.expired(now));
            let other = a
                .pause
                .as_ref()
                .filter(|f| !f.is_forges() && !f.expired(now))
                .map(|f| f.by.clone().unwrap_or_else(|| "another program".into()));
            json!({
                "name": a.app.name, "folder": a.app.folder, "path": a.path, "on": a.app.on,
                "from_window": a.from_window, "found": a.found,
                "running": a.running,
                "knows_pausing": state.is_some(),
                "version": state.and_then(|s| s.version()),
                "engine": state.and_then(|s| s.engine.clone().or_else(|| s.provider.clone())),
                "busy": a.running && state.is_some_and(|s| s.busy),
                "model": state.and_then(|s| s.model.clone()),
                "models": state.map(|s| s.models_now()).unwrap_or_default(),
                "calls": state.and_then(|s| s.calls),
                "pause_ignored": state.is_some_and(|s| s.pause_ignored),
                "paused": state.is_some_and(|s| s.paused) || mine || other.is_some(),
                "paused_by_forge": mine,
                "paused_by": other,
                "until": a.pause.as_ref().and_then(|f| f.until),
                "last_seen": state.and_then(|s| s.written()),
            })
        })
        .collect();
    let heavy = p.heavy.clone();
    let heavy_since = p.heavy.as_ref().and(p.pauser.seen_since);
    let paused = p
        .pauser
        .paused
        .as_ref()
        .map(|(why, since)| json!({"why": why, "since": since, "apps": p.paused_apps}));
    drop(p);
    let log = shared
        .store()
        .map(|s| pause::load_log(&s))
        .unwrap_or_default();
    let week = now - Duration::days(7);
    let recent: Vec<_> = log.iter().filter(|s| s.to >= week).collect();
    json!({
        "apps": apps,
        "heavy": heavy,
        "heavy_since": heavy_since,
        "paused": paused,
        "week": {
            "pauses": recent.len(),
            "seconds": recent.iter().map(|s| (s.to - s.from).num_seconds().max(0)).sum::<i64>(),
        },
        "history": log.iter().rev().take(10).collect::<Vec<_>>(),
        "rules": rules,
    })
}

#[derive(Deserialize)]
pub struct PauseAppBody {
    name: String,
    #[serde(default)]
    folder: String,
    #[serde(default = "on")]
    on: bool,
    /// Who goes first; unchanged when not given.
    #[serde(default)]
    first: Option<First>,
}

fn on() -> bool {
    true
}

/// Add an app Forge may pause, or change one added here (its folder, or
/// turn it on or off). Turning one off lets it carry on at once.
pub async fn pause_app_add(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<PauseAppBody>,
) -> ApiResult {
    let name = b.name.trim().to_string();
    let key = name.to_ascii_lowercase();
    if name.is_empty() {
        return Err(anyhow::anyhow!("Give the app a name").into());
    }
    if shared
        .env
        .config
        .ai_use
        .pause_apps
        .iter()
        .any(|a| a.key() == key)
    {
        return Err(anyhow::anyhow!(
            "{name} is set in forge.toml under [[ai_use.pause_apps]]: change it there"
        )
        .into());
    }
    let mut list = crate::worker::window_pause_apps(&shared);
    let old = list.iter().find(|a| a.key() == key).cloned();
    let folder = match b.folder.trim().trim_matches('"') {
        "" => old.as_ref().map(|a| a.folder.clone()).unwrap_or_default(),
        f => f.to_string(),
    };
    if folder.is_empty() {
        return Err(anyhow::anyhow!(
            "Give the folder where {name} keeps gpu-state.json (where it looks for gpu-pause.json)"
        )
        .into());
    }
    list.retain(|a| a.key() != key);
    let first = b
        .first
        .or_else(|| old.as_ref().map(|a| a.first))
        .unwrap_or_default();
    let app = PausableApp {
        name,
        folder,
        on: b.on,
        first,
    };
    let path = app.path();
    if !app.on {
        if let Err(e) = pause::clear_pause(&path) {
            return Err(anyhow::anyhow!(
                "Couldn't remove {}: {e}",
                path.join(pause::PAUSE_FILE).display()
            )
            .into());
        }
    }
    let knows = path.join(pause::STATE_FILE).exists();
    let note = if !path.is_dir() {
        format!("{} isn't there yet. Forge keeps looking.", path.display())
    } else if !knows {
        format!(
            "Added. {} has no {} yet: the app may be older than the version that can be paused, or not started yet.",
            path.display(),
            pause::STATE_FILE
        )
    } else if app.on {
        format!(
            "{} will be paused while a game or other heavy work keeps the GPU busy.",
            app.name
        )
    } else {
        format!("Forge won't pause {}.", app.name)
    };
    let mut removed = crate::worker::removed_apps(&shared);
    if removed.contains(&app.folder.trim().to_ascii_lowercase()) {
        removed.retain(|r| *r != app.folder.trim().to_ascii_lowercase());
        shared
            .store()?
            .set_setting(crate::worker::PAUSE_APPS_REMOVED_KEY, &json!(removed))?;
    }
    let key = app.key();
    list.push(app);
    shared
        .store()?
        .set_setting(crate::worker::PAUSE_APPS_KEY, &json!(list))?;
    // Your order follows "who goes first": just above or below Forge.
    if let Some(first) = b.first {
        let all: Vec<PausableApp> = crate::worker::pause_apps(&shared)
            .into_iter()
            .map(|(a, _)| a)
            .collect();
        let stored = pause::load_order(&shared.store()?);
        let mut order = pause::effective_order(&all, &stored);
        if pause::first_in(&order, &key) != first {
            pause::place(&mut order, &key, first);
        }
        super::gpu_sharing::save_order(&shared, order)?;
    }
    shared.pausing.locked().reload = true;
    Ok(Json(json!({"ok": true, "note": note})))
}

/// Stop pausing an app added here. Lets it carry on if Forge paused it.
pub async fn pause_app_remove(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<PauseAppBody>,
) -> ApiResult {
    let key = b.name.trim().to_ascii_lowercase();
    let mut list = crate::worker::window_pause_apps(&shared);
    let Some(app) = list.iter().find(|a| a.key() == key).cloned() else {
        return Err(
            anyhow::anyhow!("No app named {} was added in the window", b.name.trim()).into(),
        );
    };
    let _ = pause::clear_pause(&app.path());
    list.retain(|a| a.key() != key);
    // Found on this PC: don't add it again by itself.
    let mut removed = crate::worker::removed_apps(&shared);
    let folder = app.folder.trim().to_ascii_lowercase();
    if !removed.contains(&folder) {
        removed.push(folder);
        shared
            .store()?
            .set_setting(crate::worker::PAUSE_APPS_REMOVED_KEY, &json!(removed))?;
    }
    shared
        .store()?
        .set_setting(crate::worker::PAUSE_APPS_KEY, &json!(list))?;
    shared.pausing.locked().reload = true;
    Ok(Json(json!({"ok": true})))
}
