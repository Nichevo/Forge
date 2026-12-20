//! This PC › Windows events: the loop that reads the Windows event logs
//! every few minutes into Forge's store, the page's summary with trends,
//! one kind's events, hiding a kind, and looking now. See
//! `forge_core::winlog`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::extract::{Query, State};
use axum::{Extension, Json};
use chrono::Utc;
use forge_core::store::{Device, Store};
use forge_core::winlog::{self, read, LogEvent};
use serde::Deserialize;
use serde_json::json;

use crate::api::{require_local, ApiResult};
use crate::Shared;

/// Where Forge is in each log: log name to the last record read.
const CURSOR_KEY: &str = "winlog_cursor";
/// Kinds you hid, as `kind|subject`.
const HIDDEN_KEY: &str = "winlog_hidden";
/// Each log's state from the last look.
const STATE_KEY: &str = "winlog_state";
/// The page's switch: false stops reading the logs.
const ON_KEY: &str = "winlog_on";

/// How often Forge reads the logs.
const EVERY: Duration = Duration::from_secs(300);
/// Wait after start, so reading 90 days of logs doesn't slow sign-in.
const FIRST_WAIT: Duration = Duration::from_secs(120);
/// Most batches read from one log in one look.
const MAX_BATCHES: usize = 25;
/// Only events this recent can pop up a notification.
const ALERT_HOURS: i64 = 24;

/// One look at a time (the loop and Look now).
static LOOKING: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(tokio::sync::Mutex::default);

fn hidden(store: &Store) -> BTreeSet<String> {
    store
        .get_setting(HIDDEN_KEY)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

fn is_on(store: &Store) -> bool {
    store
        .get_setting(ON_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// Read every log once: new events kept, each log's state saved, and a
/// notification for new events that need you. Returns how many were new.
pub(crate) async fn look(shared: &Shared, alerts: bool) -> anyhow::Result<usize> {
    let _one = LOOKING.lock().await;
    let store = shared.store()?;
    let mut cursor: BTreeMap<String, u64> = store
        .get_setting(CURSOR_KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let mut states = Vec::new();
    let mut all_new: Vec<LogEvent> = Vec::new();
    for (log, label) in read::LOGS {
        let mut state = read::state(log, label).await;
        state.last_look = Some(Utc::now());
        if state.status != "ok" {
            states.push(state);
            continue;
        }
        let mut at = cursor.get(*log).copied().unwrap_or(0);
        // Cleared since the last look: start again (kept events aren't
        // kept twice).
        if state.newest_record > 0 && at > state.newest_record {
            at = 0;
        }
        for _ in 0..MAX_BATCHES {
            let batch = match read::read_after(log, at).await {
                Ok(b) => b,
                Err(e) => {
                    let (st, note) = read::error_state(&e.to_string());
                    state.status = st.into();
                    state.note = note;
                    break;
                }
            };
            let n = batch.len();
            at = batch
                .iter()
                .map(|(e, _)| e.record)
                .max()
                .unwrap_or(at)
                .max(at);
            let kept: Vec<LogEvent> = batch
                .iter()
                .filter_map(|(e, data)| winlog::keep(log, e, data))
                .collect();
            let new = store.add_win_events(&kept)?;
            state.new_events += new.len();
            all_new.extend(new);
            if n < read::BATCH {
                break;
            }
        }
        cursor.insert((*log).to_string(), at);
        states.push(state);
    }
    store.set_setting(CURSOR_KEY, &json!(cursor))?;
    store.set_setting(STATE_KEY, &json!(states))?;
    if alerts {
        let since = Utc::now() - chrono::Duration::hours(ALERT_HOURS);
        let recent: Vec<LogEvent> = all_new.iter().filter(|e| e.at >= since).cloned().collect();
        for (title, todo) in winlog::alert_lines(&recent, &hidden(&store))
            .into_iter()
            .take(3)
        {
            shared
                .notify(&format!("Windows: {title}"), &todo, "warning")
                .await;
        }
    }
    Ok(all_new.len())
}

/// Read the logs every five minutes. The first look reads 90 days back
/// and doesn't notify; later ones notify about new events that need you.
pub(crate) async fn watch(shared: Arc<Shared>) {
    if !cfg!(windows) {
        return;
    }
    tokio::time::sleep(FIRST_WAIT).await;
    let mut first = true;
    let mut n: u64 = 0;
    loop {
        if let Ok(store) = shared.store() {
            if is_on(&store) {
                let had_cursor = store.get_setting(CURSOR_KEY).ok().flatten().is_some();
                if let Err(e) = look(&shared, !first || had_cursor).await {
                    eprintln!("Windows events: {e:#}");
                }
                first = false;
            }
            if n.is_multiple_of(288) {
                let _ = store.prune_win_events();
            }
        }
        n += 1;
        tokio::time::sleep(EVERY).await;
    }
}

#[derive(Deserialize)]
pub struct DaysQuery {
    #[serde(default = "seven")]
    days: i64,
}

fn seven() -> i64 {
    7
}

/// The page: summary with trends, each log's state, what is kept.
pub async fn summary(State(shared): State<Arc<Shared>>, Query(q): Query<DaysQuery>) -> ApiResult {
    let days = q.days.clamp(1, 365);
    let store = shared.store()?;
    let now = Utc::now();
    let events = store.win_events_since(now - chrono::Duration::days(days * 2))?;
    let tz = forge_core::everyday::local_zone(shared.env.config.timezone.as_deref());
    let hid = hidden(&store);
    let s = winlog::summarize(&events, now, days, tz, &hid);
    let (kept, oldest) = store.win_events_kept()?;
    let logs = store.get_setting(STATE_KEY)?.unwrap_or(json!([]));
    Ok(Json(json!({
        "summary": s,
        "logs": logs,
        "kept": kept,
        "oldest_kept": oldest,
        "on": is_on(&store),
        "windows": cfg!(windows),
        "areas": winlog::rules::AREAS,
    })))
}

#[derive(Deserialize)]
pub struct KindQuery {
    key: String,
}

/// One kind's newest events, with its words.
pub async fn kind_events(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<KindQuery>,
) -> ApiResult {
    let (kind, subject) = q.key.split_once('|').unwrap_or((q.key.as_str(), ""));
    let store = shared.store()?;
    let events = store.win_events_of(kind, subject, 500)?;
    let info = winlog::rules::info(kind);
    Ok(Json(json!({
        "title": winlog::rules::title(kind, subject),
        "info": info,
        "events": events,
    })))
}

#[derive(Deserialize)]
pub struct HideBody {
    key: String,
    hidden: bool,
}

/// Hide a kind (it moves to Routine) or show it again.
pub async fn hide(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<HideBody>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let mut set = hidden(&store);
    if b.hidden {
        set.insert(b.key);
    } else {
        set.remove(&b.key);
    }
    store.set_setting(HIDDEN_KEY, &json!(set))?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct OnBody {
    on: bool,
}

/// The page's switch: read the logs or not.
pub async fn set_on(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<OnBody>,
) -> ApiResult {
    require_local(&device)?;
    shared.store()?.set_setting(ON_KEY, &json!(b.on))?;
    Ok(Json(json!({ "ok": true })))
}

/// Read the logs now.
pub async fn look_now(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    if !cfg!(windows) {
        return Ok(Json(
            json!({ "new": 0, "note": "The Windows event log is only on Windows." }),
        ));
    }
    let new = look(&shared, true).await?;
    Ok(Json(json!({ "new": new })))
}
