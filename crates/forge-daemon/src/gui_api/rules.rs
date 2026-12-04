//! Notification settings, command rules, the tray's report and holding new tasks.

use super::*;

/// Whether the tray icon shows Windows notifications (on unless turned off).
pub fn tray_notify(store: &forge_core::store::Store) -> anyhow::Result<bool> {
    Ok(store.get_setting("tray_notify")? != Some(Value::Bool(false)))
}

#[derive(Deserialize)]
pub struct NotifySettings {
    tray: bool,
}

/// Turn the tray icon's Windows notifications on or off.
pub async fn set_notify(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<NotifySettings>,
) -> ApiResult {
    shared
        .store()?
        .set_setting("tray_notify", &Value::Bool(b.tray))?;
    Ok(Json(json!({"tray": b.tray})))
}

/// Your rules for commands that go ahead without asking, and the latest
/// ones that did.
pub async fn command_rules(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let screen = shared
        .env
        .config
        .screen
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_string);
    Ok(Json(json!({
        "rules": forge_core::allow::CommandRules::load(&store),
        "log": forge_core::allow::read_log(&store).into_iter().take(50).collect::<Vec<_>>(),
        "screen_model": screen,
    })))
}

#[derive(Deserialize)]
pub struct RuleSwitches {
    read_only: Option<bool>,
    in_folder: Option<bool>,
    in_container: Option<bool>,
    epic_container: Option<bool>,
    ask_model: Option<bool>,
    safe_words: Option<Vec<String>>,
    danger_words: Option<Vec<String>>,
    /// Put both word lists back to how they began.
    reset_words: Option<bool>,
}

/// Turn the rules on or off. Tasks that start after this use them.
pub async fn set_command_rules(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<RuleSwitches>,
) -> ApiResult {
    let store = shared.store()?;
    let mut r = forge_core::allow::CommandRules::load(&store);
    if let Some(v) = b.read_only {
        r.read_only = v;
    }
    if let Some(v) = b.in_folder {
        r.in_folder = v;
    }
    if let Some(v) = b.in_container {
        r.in_container = v;
    }
    if let Some(v) = b.epic_container {
        r.epic_container = v;
    }
    if let Some(v) = b.ask_model {
        r.ask_model = v;
    }
    let tidy = |ws: Vec<String>| {
        let mut out: Vec<String> = Vec::new();
        for w in ws.iter().flat_map(|w| w.split([',', '\n'])) {
            let w = w.trim().to_string();
            if !w.is_empty() && !out.contains(&w) {
                out.push(w);
            }
        }
        out
    };
    if let Some(v) = b.safe_words {
        r.safe_words = tidy(v);
    }
    if let Some(v) = b.danger_words {
        r.danger_words = tidy(v);
    }
    if b.reset_words == Some(true) {
        let d = forge_core::allow::CommandRules::default();
        r.safe_words = d.safe_words;
        r.danger_words = d.danger_words;
    }
    r.save(&store)?;
    Ok(Json(json!(r)))
}

#[derive(Deserialize)]
pub struct RemoveKind {
    kind: String,
}

/// Stop always allowing a kind of command.
pub async fn remove_command_kind(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<RemoveKind>,
) -> ApiResult {
    let store = shared.store()?;
    let mut r = forge_core::allow::CommandRules::load(&store);
    if !r.remove(&b.kind) {
        return Err(anyhow::anyhow!("'{}' was not on the always-allow list", b.kind).into());
    }
    r.save(&store)?;
    Ok(Json(json!(r)))
}

/// Send a notification now, to check that they reach you.
pub async fn test_notification(State(shared): State<Arc<Shared>>) -> ApiResult {
    shared
        .notify(
            "Test notification from Forge",
            "If you can see this, Windows notifications from Forge work.",
            "test",
        )
        .await;
    Ok(Json(json!({"sent": true, "tray": shared.tray_running()})))
}

#[derive(Deserialize)]
pub struct TrayReport {
    /// Windows took the notification.
    shown: bool,
    /// What Windows said it is doing: accepts, busy, full-screen, quiet…
    #[serde(default)]
    windows: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    error: String,
}

/// The tray icon says how its last notification went. A refusal, or
/// Windows holding notifications back, goes on the Problems page.
pub async fn tray_report(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<TrayReport>,
) -> ApiResult {
    // Locked or away is normal; anything else holding them back is worth a note.
    let held = !b.windows.is_empty() && b.windows != "accepts" && b.windows != "away";
    if !b.shown || held {
        let summary = if !b.shown {
            format!("Windows did not take the notification \"{}\"", b.title)
        } else {
            format!(
                "Windows is holding notifications back ({}), so \"{}\" may not pop up",
                windows_state_words(&b.windows),
                b.title
            )
        };
        shared.problem(forge_core::problems::NewProblem {
            level: forge_core::problems::Level::Warning,
            source: "tray".into(),
            task_id: None,
            run_id: None,
            summary,
            detail: b.error.clone(),
            context: json!({"windows_state": b.windows}),
        });
    }
    *shared.tray_report.locked() = Some(json!({
        "at": chrono::Utc::now(),
        "shown": b.shown,
        "windows": b.windows,
        "windows_words": windows_state_words(&b.windows),
        "title": b.title,
        "error": b.error,
    }));
    Ok(Json(json!({"ok": true})))
}

pub(super) fn windows_state_words(s: &str) -> &'static str {
    match s {
        "accepts" => "Windows is showing notifications",
        "busy" => "an app is in full-screen or busy mode",
        "full-screen" => "a full-screen game or video is running",
        "presentation" => "presentation mode is on",
        "quiet" => "Windows' quiet time after an update or sign-in",
        "app" => "a full-screen app asked for no interruptions",
        "away" => "the screen is locked or no one is signed in",
        _ => "unknown",
    }
}

#[derive(Deserialize)]
pub struct Hold {
    on_hold: bool,
}

/// Put new tasks on hold, or let them start again. Running tasks carry on.
pub async fn set_hold(State(shared): State<Arc<Shared>>, Json(b): Json<Hold>) -> ApiResult {
    shared
        .store()?
        .set_setting("on_hold", &Value::Bool(b.on_hold))?;
    *shared.on_hold.locked() = b.on_hold;
    if !b.on_hold {
        shared.wake.notify_one();
    }
    Ok(Json(json!({"on_hold": b.on_hold})))
}
