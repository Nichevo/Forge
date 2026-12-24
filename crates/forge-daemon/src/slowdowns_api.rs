//! This PC › Slowdowns: stutters and strain you felt, what was busy, what
//! Forge did; setting up PresentMon; what Forge does next time. See
//! `forge_core::slowdown` and `worker/slowdowns.rs`.

use std::sync::Arc;

use axum::extract::{Query, State};
use axum::{Extension, Json};
use chrono::Utc;
use forge_core::quiet::NoWindow;
use forge_core::slowdown::{self, presentmon, Mode};
use forge_core::store::Device;
use forge_core::Locked;
use serde::Deserialize;
use serde_json::json;

use crate::api::{require_local, ApiResult};
use crate::worker::{frames_on, mode, ALLOWED_KEY, FRAMES_KEY, MODE_KEY};
use crate::Shared;

#[derive(Deserialize)]
pub struct DaysQuery {
    #[serde(default = "seven")]
    days: i64,
}

fn seven() -> i64 {
    7
}

/// The programs Forge always steps aside for, from the window.
fn step_aside_list(shared: &Shared) -> Vec<String> {
    let mut list = shared.env.config.limits.step_aside_for.clone();
    list.extend(shared.step_aside_list.locked().iter().cloned());
    list
}

/// The page.
pub async fn page(State(shared): State<Arc<Shared>>, Query(q): Query<DaysQuery>) -> ApiResult {
    let days = q.days.clamp(1, 90);
    let store = shared.store()?;
    let now = Utc::now();
    let list = store.slowdowns_since(now - chrono::Duration::days(days))?;
    // Seen: they stop being alerts on a side dock.
    crate::dock::slowdowns_seen(&store);
    let tz = forge_core::everyday::local_zone(shared.env.config.timezone.as_deref());
    let aside = step_aside_list(&shared);
    let summary = slowdown::summarize(&list, days, now, tz, &aside);
    let (frames, live, going_on, aside_now, pause_now) = {
        let s = shared.slow.locked();
        (
            s.frames.clone(),
            s.live.clone(),
            s.watcher.now().cloned(),
            s.aside_until.clone().filter(|(u, _)| *u > now),
            s.pause_until.clone().filter(|(u, _)| *u > now),
        )
    };
    let windows = frames.state != "not_windows";
    let helped: Vec<serde_json::Value> = list
        .iter()
        .take(200)
        .map(|s| {
            let mut v = json!(s);
            v["helped"] = json!(s.helped());
            v
        })
        .collect();
    Ok(Json(json!({
        "days": days,
        "mode": mode(&shared),
        "frames_on": frames_on(&shared),
        "frames": frames,
        "live": live,
        "now": going_on,
        "aside_until": aside_now.map(|(u, w)| json!({"until": u, "why": w})),
        "pause_until": pause_now.map(|(u, w)| json!({"until": u, "why": w})),
        "list": helped,
        "summary": summary,
        "step_aside_for": aside,
        "react_minutes": slowdown::REACT_MINUTES,
        "presentmon_home": presentmon::HOME_PAGE,
        // Set on other systems by the frames loop.
        "windows": windows,
    })))
}

#[derive(Deserialize)]
pub struct SettingsBody {
    #[serde(default)]
    mode: Option<Mode>,
    #[serde(default)]
    frames: Option<bool>,
}

/// What Forge does about a slowdown, and whether it watches frames.
pub async fn settings(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<SettingsBody>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    if let Some(m) = b.mode {
        store.set_setting(MODE_KEY, &json!(m))?;
        if m != Mode::Act {
            // Let Forge and the apps carry on now, not in ten minutes.
            let mut s = shared.slow.locked();
            s.aside_until = None;
            s.pause_until = None;
        }
    }
    if let Some(f) = b.frames {
        store.set_setting(FRAMES_KEY, &json!(f))?;
    }
    Ok(Json(
        json!({ "mode": mode(&shared), "frames_on": frames_on(&shared) }),
    ))
}

/// Download PresentMon into Forge's data folder.
pub async fn get_presentmon(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    if !cfg!(windows) {
        return Ok(Json(
            json!({ "ok": false, "note": "PresentMon is for Windows only." }),
        ));
    }
    shared.slow.locked().frames =
        presentmon::Status::new("downloading", "Downloading PresentMon from GitHub…");
    let got = presentmon::download(&shared.paths.data_dir).await;
    let mut s = shared.slow.locked();
    match got {
        Ok(v) => {
            // The loop sets the real state on its next look.
            s.frames =
                presentmon::Status::new("starting", "Downloaded; starting in a few seconds.");
            s.frames.version = Some(v.clone());
            Ok(Json(json!({ "ok": true, "version": v })))
        }
        Err(e) => {
            let note = format!(
                "Couldn't download PresentMon: {e:#}. Try again, or download it from {} yourself.",
                presentmon::HOME_PAGE
            );
            s.frames = presentmon::Status::new("failed", note.clone());
            Ok(Json(json!({ "ok": false, "note": note })))
        }
    }
}

/// Add your Windows account to Performance Log Users, so PresentMon may
/// read frame times without administrator rights. Windows asks you to OK
/// it.
pub async fn allow(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    if !cfg!(windows) {
        return Ok(Json(
            json!({ "ok": false, "note": "This is for Windows only." }),
        ));
    }
    let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(d), Ok(u)) if !d.is_empty() => format!("{d}\\{u}"),
        (_, Ok(u)) => u,
        _ => {
            return Ok(Json(json!({
                "ok": false,
                "note": "Forge couldn't tell your Windows account name. Add yourself to Performance Log Users in Computer Management › Local Users and Groups instead."
            })))
        }
    };
    let inner = presentmon::add_to_group_command(&user);
    let outer = format!(
        "Start-Process powershell -Verb RunAs -Wait -WindowStyle Hidden -ArgumentList '-NoProfile','-NonInteractive','-EncodedCommand','{inner}'"
    );
    let out = tokio::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &outer])
        .no_window()
        .output()
        .await;
    match out {
        Ok(o) if o.status.success() => {
            shared
                .store()?
                .set_setting(ALLOWED_KEY, &json!(Utc::now()))?;
            Ok(Json(json!({
                "ok": true,
                "note": "Done. Sign out of Windows and back in once (or restart), and Forge starts watching frames."
            })))
        }
        Ok(_) => Ok(Json(json!({
            "ok": false,
            "note": "Windows didn't get your OK, so nothing changed. Press Allow again and choose Yes when Windows asks."
        }))),
        Err(e) => Ok(Json(json!({
            "ok": false,
            "note": format!("Couldn't start PowerShell: {e}. Add yourself to Performance Log Users in Computer Management › Local Users and Groups instead.")
        }))),
    }
}

#[derive(Deserialize)]
pub struct AppBody {
    app: String,
}

/// Always step aside for a program that keeps stuttering while Forge
/// works.
pub async fn always_step_aside(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<AppBody>,
) -> ApiResult {
    require_local(&device)?;
    let name = slowdown::short(b.app.trim()).to_string();
    if name.is_empty() || name.len() > 100 {
        return Err(anyhow::anyhow!("name the program to step aside for").into());
    }
    let mut list = shared.step_aside_list.locked().clone();
    if !forge_core::aside::matches(&name, &list) {
        list.push(name);
    }
    shared
        .store()?
        .set_setting("step_aside_for", &json!(list))?;
    *shared.step_aside_list.locked() = list.clone();
    Ok(Json(json!({ "list": list })))
}

/// Let Forge and its apps carry on now, before the ten minutes are up.
pub async fn carry_on(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let mut s = shared.slow.locked();
    s.aside_until = None;
    s.pause_until = None;
    Ok(Json(json!({ "ok": true })))
}

/// Sample state for the window's screenshots: PresentMon watching, two
/// programs drawing, Forge stepping aside.
#[doc(hidden)]
pub fn demo_state(shared: &Shared) {
    use forge_core::slowdown::AppFrames;
    let mut s = shared.slow.locked();
    s.frames = presentmon::Status::new(
        "watching",
        "Watching the frames of the program in front for stutters.",
    );
    s.frames.version = Some("2.3.1".into());
    s.live = vec![
        AppFrames {
            app: "Cyberpunk2077.exe".into(),
            pid: 4100,
            fps: 118.0,
            low_fps: 41.0,
            hitches_last_minute: 3,
            front: true,
        },
        AppFrames {
            app: "firefox.exe".into(),
            pid: 812,
            fps: 60.0,
            low_fps: 52.0,
            hitches_last_minute: 0,
            front: false,
        },
    ];
    s.aside_until = Some((
        Utc::now() + chrono::Duration::minutes(8),
        "Cyberpunk2077 slowed down while Forge was working".into(),
    ));
}
