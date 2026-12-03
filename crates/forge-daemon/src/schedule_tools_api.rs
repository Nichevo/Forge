//! Look back › Schedule tools: how well each model uses create_schedule,
//! report_outcome and check_back_later over time, and the weekly practice
//! set that asks every model the same made-up requests (see
//! `forge_core::schedule_plan::drills`).
//!
//! Practice runs one model at a time, with pretend tools: nothing is
//! scheduled or changed, only the first tool call is scored. Like the
//! variety map, it waits until no task runs, Forge is not stepping aside
//! and the PC has been idle for a while, unless you press Practise now.

use forge_core::Locked;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::{Extension, Json};
use chrono::Utc;
use forge_core::backend::BackendKind;
use forge_core::chat::{ChatMessage, ChatOptions};
use forge_core::schedule_plan;
use forge_core::store::{Device, Store};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api::{require_local, ApiResult};
use crate::variety_api::{busy, chat_models, IDLE_FOR};
use crate::Shared;

/// Settings key for the practice set.
const KEY: &str = "schedule_practice";
/// Days between practice sets for one model.
const EVERY_DAYS: i64 = 7;

/// Practise now was pressed: skip the idle wait once.
static NOW: AtomicBool = AtomicBool::new(false);
static DOING: Mutex<String> = Mutex::new(String::new());
static TICKING: AtomicBool = AtomicBool::new(false);

fn doing(text: &str) {
    *DOING.locked() = text.to_string();
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Practice {
    #[serde(default = "on")]
    on: bool,
    /// When each model last did the set.
    #[serde(default)]
    last: HashMap<String, chrono::DateTime<Utc>>,
}

fn on() -> bool {
    true
}

impl Default for Practice {
    fn default() -> Self {
        Self {
            on: true,
            last: HashMap::new(),
        }
    }
}

fn load(store: &Store) -> anyhow::Result<Practice> {
    Ok(store
        .get_setting(KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

fn save(store: &Store, p: &Practice) -> anyhow::Result<()> {
    store.set_setting(KEY, &serde_json::to_value(p)?)
}

/// The Look back section: tiles, weekly series, a row per model, the
/// practice set and its settings.
pub async fn summary(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let now = Utc::now();
    let scores = store.tool_scores_since(now - chrono::Duration::weeks(9))?;
    let mut v = schedule_plan::tracking(&scores, now, 8);
    let p = load(&store)?;
    v["practice"] = json!({
        "on": p.on,
        "last": p.last,
        "doing": DOING.locked().clone(),
        "drills": schedule_plan::drills(),
    });
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct PracticeBody {
    #[serde(default)]
    on: Option<bool>,
    /// Practise now, every model due or not.
    #[serde(default)]
    run: bool,
}

pub async fn set_practice(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<PracticeBody>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let mut p = load(&store)?;
    if let Some(on) = b.on {
        p.on = on;
    }
    if b.run {
        p.last.clear();
        NOW.store(true, Ordering::SeqCst);
        let sh = shared.clone();
        tokio::spawn(async move {
            if let Err(e) = tick(&sh).await {
                doing("");
                sh.error("practising the schedule tools", &e);
            }
        });
    }
    save(&store, &p)?;
    Ok(Json(json!({"on": p.on, "running": b.run})))
}

pub(crate) async fn run_practice(shared: Arc<Shared>) {
    tokio::time::sleep(Duration::from_secs(120)).await;
    loop {
        if let Err(e) = tick(&shared).await {
            doing("");
            shared.error("practising the schedule tools", &e);
        }
        tokio::time::sleep(Duration::from_secs(10 * 60)).await;
        if Arc::strong_count(&shared) == 1 {
            return;
        }
    }
}

async fn tick(shared: &Arc<Shared>) -> anyhow::Result<()> {
    if TICKING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let r = tick_inner(shared).await;
    TICKING.store(false, Ordering::SeqCst);
    r
}

async fn tick_inner(shared: &Arc<Shared>) -> anyhow::Result<()> {
    let forced = NOW.load(Ordering::SeqCst);
    let mut p = load(&shared.store()?)?;
    if !p.on && !forced {
        return Ok(());
    }
    if busy(shared) {
        return Ok(());
    }
    let idle = forge_core::resources::idle_seconds().is_none_or(|s| s >= IDLE_FOR);
    if !idle && !forced {
        return Ok(());
    }
    let settings = forge_core::variety::load(&shared.store()?)?;
    let be = crate::variety_api::backend(shared, &settings)?;
    if be.config().kind == BackendKind::Human {
        return Ok(());
    }
    let now = Utc::now();
    let models = chat_models(shared, &be).await?;
    let due: Vec<String> = models
        .into_iter()
        .map(|(m, _)| m)
        .filter(|m| {
            p.last
                .get(m)
                .is_none_or(|t| now - *t >= chrono::Duration::days(EVERY_DAYS))
        })
        .collect();
    let Some(model) = due.first().cloned() else {
        NOW.store(false, Ordering::SeqCst);
        return Ok(());
    };
    let specs = vec![
        forge_core::tools::schedule_spec(),
        forge_core::tools::report_outcome_spec(),
        forge_core::tools::check_back_spec(),
    ];
    let system = format!(
        "{}\n\nThis is practice: nothing you call will run. Answer by calling the one tool that fits the request, \
         with its arguments, or reply in words if no tool fits.",
        schedule_plan::GUIDE
    );
    let opts = ChatOptions {
        num_ctx: Some(4096),
        temperature: Some(0.0),
        ..Default::default()
    };
    for d in schedule_plan::drills() {
        if busy(shared) {
            doing("");
            return Ok(());
        }
        doing(&format!(
            "asking {model} practice questions about schedules"
        ));
        let messages = [
            ChatMessage::system(system.clone()),
            ChatMessage::user(d.ask.to_string()),
        ];
        let reply = tokio::time::timeout(
            Duration::from_secs(180),
            be.chat(&model, &messages, &specs, &opts, |_| {}),
        )
        .await;
        let ok = match reply {
            Ok(Ok(r)) => {
                let first = r.tool_calls.first();
                schedule_plan::drill_ok(&d, first.map(|c| (c.name.as_str(), &c.arguments)))
            }
            Ok(Err(e)) if format!("{e:#}").contains("does not support tools") => {
                // A model that takes no tools can't use schedules at all.
                false
            }
            Ok(Err(e)) => {
                doing("");
                return Err(e.context(format!("asking {model} a practice question")));
            }
            Err(_) => false,
        };
        shared
            .store()?
            .add_tool_score(&model, "practice", ok, None, "practice", d.id)?;
    }
    p = load(&shared.store()?)?;
    p.last.insert(model, Utc::now());
    save(&shared.store()?, &p)?;
    if due.len() <= 1 {
        NOW.store(false, Ordering::SeqCst);
    }
    doing("");
    Ok(())
}
