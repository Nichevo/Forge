//! Pause everything: for a while (30 minutes, an hour, two hours) or until
//! you say, so you can get on with something without Forge or its apps
//! starting up. While it is on:
//!
//! - no new task starts, scheduled ones included (they wait in the queue);
//! - running tasks pause at the end of the step they are on, and Forge's
//!   own models are unloaded to free the graphics card;
//! - the apps Forge looks after (Settings › GPU sharing) are asked to wait,
//!   with no two-hour limit;
//! - runbooks don't start their next step;
//! - notifications are kept in the bell's history but don't pop up.
//!
//! It ends by itself at the time you picked, or when you press Carry on,
//! and everything starts again. It is kept in the store, so it lasts
//! through a restart of Forge.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::Json;
use chrono::{DateTime, Local, Utc};
use forge_core::Locked;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::{ApiError, ApiResult};
use crate::Shared;

/// The store setting with the pause in force.
pub(crate) const PAUSE_ALL_KEY: &str = "pause_all";
/// The longest pause with an end time: a day.
const MAX_MINUTES: u32 = 24 * 60;

/// A pause of everything, in force or just ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PauseAll {
    pub since: DateTime<Utc>,
    /// When it ends by itself; `None` is until you say.
    pub until: Option<DateTime<Utc>>,
    /// Notifications kept quiet so far.
    #[serde(default)]
    pub held: u32,
}

impl PauseAll {
    /// Still in force at `now`.
    pub fn on_at(&self, now: DateTime<Utc>) -> bool {
        self.until.is_none_or(|u| u > now)
    }

    /// Why Forge holds back, in words for the status line and the apps'
    /// pause files.
    pub fn why(&self) -> String {
        match self.until {
            Some(u) => format!(
                "you paused everything until {}",
                u.with_timezone(&Local).format("%-I:%M %P")
            ),
            None => "you paused everything until you say".into(),
        }
    }

    fn json(&self) -> Value {
        json!({
            "since": self.since,
            "until": self.until,
            "why": self.why(),
            "held_notices": self.held,
        })
    }
}

/// The pause in force now, if any.
pub(crate) fn active(shared: &Shared) -> Option<PauseAll> {
    active_at(shared, Utc::now())
}

/// [`active`] at a given time: for tests.
pub(crate) fn active_at(shared: &Shared, now: DateTime<Utc>) -> Option<PauseAll> {
    shared.pause_all.locked().clone().filter(|p| p.on_at(now))
}

/// Why Forge steps aside while everything is paused.
pub(crate) fn aside_why(shared: &Shared) -> Option<forge_core::resources::AsideWhy> {
    active(shared).map(|p| forge_core::resources::AsideWhy {
        why: p.why(),
        firm: true,
        gpu_busy: false,
    })
}

/// A notification while everything is paused: kept, not popped up.
/// Returns true when it was held.
pub(crate) fn hold_notice(shared: &Shared) -> bool {
    let now = Utc::now();
    let mut g = shared.pause_all.locked();
    match g.as_mut().filter(|p| p.on_at(now)) {
        Some(p) => {
            p.held += 1;
            true
        }
        None => false,
    }
}

/// Read a pause kept before Forge restarted.
pub(crate) fn load(shared: &Shared, store: &forge_core::Store) -> anyhow::Result<()> {
    if let Some(v) = store.get_setting(PAUSE_ALL_KEY)? {
        if let Ok(p) = serde_json::from_value::<PauseAll>(v) {
            *shared.pause_all.locked() = Some(p.clone());
            if p.on_at(Utc::now()) {
                *shared.on_hold.locked() = true;
                *shared.stepping_aside.locked() = Some(p.why());
            }
        }
    }
    Ok(())
}

/// Pause everything from now: for `minutes`, or until you say (`None`).
/// Pausing again while paused sets the new end.
pub(crate) fn start(shared: &Shared, minutes: Option<u32>) -> anyhow::Result<PauseAll> {
    start_at(shared, minutes, Utc::now())
}

fn start_at(shared: &Shared, minutes: Option<u32>, now: DateTime<Utc>) -> anyhow::Result<PauseAll> {
    let until = minutes
        .filter(|m| *m > 0)
        .map(|m| now + chrono::Duration::minutes(m.min(MAX_MINUTES) as i64));
    let p = {
        let mut g = shared.pause_all.locked();
        let p = match g.as_ref().filter(|p| p.on_at(now)) {
            Some(old) => PauseAll {
                until,
                ..old.clone()
            },
            None => PauseAll {
                since: now,
                until,
                held: 0,
            },
        };
        *g = Some(p.clone());
        p
    };
    shared
        .store()?
        .set_setting(PAUSE_ALL_KEY, &serde_json::to_value(&p)?)?;
    *shared.on_hold.locked() = true;
    // At once, rather than at the sampler's next reading: a task about to
    // take its next step pauses for it.
    *shared.stepping_aside.locked() = Some(p.why());
    shared.pausing.locked().reload = true;
    forge_core::log_err!("pausing everything: {}", p.why());
    Ok(p)
}

/// End the pause: everything starts again. `by_itself` when its time
/// came. Returns the pause that ended, if one was in force.
pub(crate) fn end(shared: &Shared, by_itself: bool) -> anyhow::Result<Option<PauseAll>> {
    let Some(p) = shared.pause_all.locked().take() else {
        return Ok(None);
    };
    let store = shared.store()?;
    store.set_setting(PAUSE_ALL_KEY, &Value::Null)?;
    // Back to "Hold new tasks" as you left it.
    let held = store
        .get_setting("on_hold")?
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    *shared.on_hold.locked() = held;
    {
        let mut aside = shared.stepping_aside.locked();
        if aside.as_deref() == Some(p.why().as_str()) {
            // The sampler steps aside again at once if a game or an app
            // still needs it.
            *aside = None;
        }
    }
    shared.pausing.locked().reload = true;
    shared.wake.notify_one();
    shared.wake_runbooks();
    let minutes = (Utc::now() - p.since).num_minutes().max(0);
    forge_core::log_err!(
        "everything carries on after {minutes} minutes{}",
        if by_itself { " (its time was up)" } else { "" }
    );
    let quiet = match p.held {
        0 => "No notifications came in.".to_string(),
        1 => "1 notification came in while it was paused: see the bell.".into(),
        n => format!("{n} notifications came in while it was paused: see the bell."),
    };
    let more = if held {
        " New tasks stay on hold, as you had them before."
    } else {
        ""
    };
    shared.add_notice_as(
        "Everything carries on",
        &format!(
            "{} after {}. Paused tasks pick up where they were, queued ones start and the apps Forge looks after carry on. {quiet}{more}",
            if by_itself { "Your pause ended" } else { "You ended the pause" },
            minutes_words(minutes)
        ),
        "arrow_forward",
        Some(true),
    );
    Ok(Some(p))
}

fn minutes_words(m: i64) -> String {
    match m {
        0 => "under a minute".into(),
        1 => "1 minute".into(),
        m if m < 120 => format!("{m} minutes"),
        m if m % 60 == 0 => format!("{} hours", m / 60),
        m => format!("{} hours {} minutes", m / 60, m % 60),
    }
}

/// Every few seconds: end the pause when its time comes, and keep new
/// tasks held while it lasts (so unticking Hold new tasks doesn't let one
/// start halfway through).
pub(crate) async fn watch(shared: Arc<Shared>) {
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        if Arc::strong_count(&shared) == 1 {
            return;
        }
        tick(&shared, Utc::now());
    }
}

fn tick(shared: &Shared, now: DateTime<Utc>) {
    let p = shared.pause_all.locked().clone();
    match p {
        Some(p) if p.on_at(now) => {
            *shared.on_hold.locked() = true;
        }
        Some(_) => {
            if let Err(e) = end(shared, true) {
                forge_core::log_err!("could not end the pause: {e:#}");
            }
        }
        None => {}
    }
}

/// What is paused now, for the window and the tray.
pub(crate) fn status(shared: &Shared) -> Value {
    active(shared).map_or(Value::Null, |p| p.json())
}

pub async fn get(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!({ "pause_all": status(&shared) })))
}

#[derive(Deserialize)]
pub struct StartBody {
    /// How long; none (or 0) is until you say.
    #[serde(default)]
    minutes: Option<u32>,
}

/// Pause everything, or set a new end for the pause in force.
pub async fn post_start(State(shared): State<Arc<Shared>>, Json(b): Json<StartBody>) -> ApiResult {
    let p = start(&shared, b.minutes).map_err(ApiError::from)?;
    Ok(Json(json!({ "pause_all": p.json() })))
}

/// Carry on now: everything starts again.
pub async fn post_end(State(shared): State<Arc<Shared>>) -> ApiResult {
    let ended = end(&shared, false).map_err(ApiError::from)?;
    Ok(Json(
        json!({ "ended": ended.is_some(), "pause_all": Value::Null }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_ends_at_its_time_and_until_you_say_never_does() {
        let now = Utc::now();
        let p = PauseAll {
            since: now,
            until: Some(now + chrono::Duration::minutes(30)),
            held: 0,
        };
        assert!(p.on_at(now + chrono::Duration::minutes(29)));
        assert!(!p.on_at(now + chrono::Duration::minutes(30)));
        assert!(p.why().starts_with("you paused everything until "));
        let open = PauseAll { until: None, ..p };
        assert!(open.on_at(now + chrono::Duration::days(3)));
        assert_eq!(open.why(), "you paused everything until you say");
    }

    #[test]
    fn minutes_read_as_words() {
        assert_eq!(minutes_words(0), "under a minute");
        assert_eq!(minutes_words(45), "45 minutes");
        assert_eq!(minutes_words(120), "2 hours");
        assert_eq!(minutes_words(150), "2 hours 30 minutes");
    }
}
