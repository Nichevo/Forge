//! Models › Variety map: how differently your models answer, its settings,
//! and the loop that learns it (see `forge_core::variety`).
//!
//! The loop keeps answers to tasks two models did (no GPU needed), turns
//! kept answers into vectors with the embedding model, and runs the probe
//! questions on one model at a time. Model work waits until no task runs,
//! Forge is not stepping aside and the PC has been idle for a while,
//! unless you press Map now.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Query, State};
use axum::Json;
use forge_core::backend::{Backend, BackendKind};
use forge_core::chat::{ChatMessage, ChatOptions};
use forge_core::variety::{self, Settings};
use serde::Deserialize;
use serde_json::json;

use crate::api::ApiResult;
use crate::Shared;

/// Map now was pressed: skip the idle wait once.
static NOW: AtomicBool = AtomicBool::new(false);
/// What the loop is doing, for the page.
static DOING: Mutex<String> = Mutex::new(String::new());

/// Keyboard and mouse still this long before probes run on their own.
pub(crate) const IDLE_FOR: u64 = 10 * 60;
/// Probes per model per turn of the loop, so a task never waits long.
const PROBES_AT_ONCE: usize = 6;
/// Answers turned into vectors per turn.
const EMBED_AT_ONCE: usize = 32;

fn doing(text: &str) {
    *DOING.lock().unwrap() = text.to_string();
}

pub(crate) fn busy(shared: &Shared) -> bool {
    !shared.running.lock().unwrap().is_empty()
        || shared.stepping_aside.lock().unwrap().is_some()
        || *shared.on_hold.lock().unwrap()
}

/// The backend the map is for.
pub(crate) fn backend(shared: &Shared, s: &Settings) -> anyhow::Result<Backend> {
    let cfg = shared.env.config.pick(s.backend.as_deref())?;
    Backend::connect_with(cfg, Some(&shared.env.secrets))
}

fn is_embedder(name: &str, caps: &[String]) -> bool {
    caps.iter().any(|c| c == "embedding") || name.to_ascii_lowercase().contains("embed")
}

/// Installed chat models that fit the GPU, with their sizes.
pub(crate) async fn chat_models(
    shared: &Shared,
    be: &Backend,
) -> anyhow::Result<Vec<(String, Option<u64>)>> {
    let installed = be.list_models().await?;
    {
        let mut store = shared.store()?;
        forge_core::router::sync_registry(&mut store, be, &installed).await;
    }
    let records = shared.store()?.list_models(Some(be.name()))?;
    let vram = forge_core::router::vram_mb(be);
    Ok(installed
        .into_iter()
        .filter_map(|m| {
            let rec = records.iter().find(|r| r.name == m.name);
            let caps = rec.map(|r| r.capabilities.clone()).unwrap_or_default();
            if is_embedder(&m.name, &caps) {
                return None;
            }
            let size = m.size_bytes.map(|b| b / 1_048_576);
            // Too big for the GPU: probing it would crawl on the CPU.
            if let (Some(s), Some(v)) = (size, vram) {
                if s > v {
                    return None;
                }
            }
            Some((m.name, size))
        })
        .collect())
}

#[derive(Deserialize)]
pub struct MapQuery {
    skill: Option<String>,
}

/// The map for one kind of work (or all), the settings and any warnings.
pub async fn map(State(shared): State<Arc<Shared>>, Query(q): Query<MapQuery>) -> ApiResult {
    let s = variety::load(&shared.store()?)?;
    let skill = q
        .skill
        .as_deref()
        .filter(|s| !s.is_empty() && *s != "all")
        .map(str::to_string);
    let (models, reach) = match backend(&shared, &s) {
        Ok(be) => match chat_models(&shared, &be).await {
            Ok(m) => (m, None),
            Err(e) => (Vec::new(), Some(format!("{e:#}"))),
        },
        Err(e) => (Vec::new(), Some(format!("{e:#}"))),
    };
    let store = shared.store()?;
    let map = variety::build(&store, &models, skill.as_deref())?;
    // Second opinions that are near twins of the models doing the work.
    let names: Vec<String> = models.iter().map(|(m, _)| m.clone()).collect();
    let mut warnings = Vec::new();
    let grading = forge_core::grading::load(&store)?;
    let screen = shared.env.config.screen.model.clone();
    for (what, model) in [
        (
            "The review model that scores answers",
            grading.model.clone(),
        ),
        ("The second opinion on approvals ([screen] model)", screen),
    ] {
        let Some(model) = model.filter(|m| !m.trim().is_empty()) else {
            continue;
        };
        let twins = variety::twins_of(&store, &model, &names)?;
        if !twins.is_empty() {
            warnings.push(format!(
                "{what}, {model}, is a near twin of {}. It will not be used on their work; choose one far from them on the map for fairer opinions.",
                twins.join(", ")
            ));
        }
    }
    Ok(Json(json!({
        "map": map,
        "settings": s,
        "builtin_probes": variety::builtin_probes().len(),
        "doing": DOING.lock().unwrap().clone(),
        "warnings": warnings,
        "unreachable": reach,
    })))
}

pub async fn save_settings(
    State(shared): State<Arc<Shared>>,
    Json(s): Json<Settings>,
) -> ApiResult {
    let saved = variety::save(&shared.store()?, &s)?;
    Ok(Json(json!({"settings": saved})))
}

/// Map now: run the probes without waiting for the PC to be idle.
pub async fn map_now(State(shared): State<Arc<Shared>>) -> ApiResult {
    NOW.store(true, Ordering::SeqCst);
    doing("starting");
    let sh = shared.clone();
    tokio::spawn(async move {
        if let Err(e) = tick(&sh).await {
            doing("");
            sh.error("mapping how models answer", &e);
        }
    });
    Ok(Json(json!({"started": true})))
}

/// Learn the map in the background.
pub(crate) async fn run_variety(shared: Arc<Shared>) {
    tokio::time::sleep(Duration::from_secs(90)).await;
    loop {
        if let Err(e) = tick(&shared).await {
            doing("");
            shared.error("mapping how models answer", &e);
        }
        tokio::time::sleep(Duration::from_secs(5 * 60)).await;
        if Arc::strong_count(&shared) == 1 {
            return;
        }
    }
}

static TICKING: AtomicBool = AtomicBool::new(false);

async fn tick(shared: &Arc<Shared>) -> anyhow::Result<()> {
    if TICKING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let r = tick_inner(shared).await;
    TICKING.store(false, Ordering::SeqCst);
    r
}

async fn tick_inner(shared: &Arc<Shared>) -> anyhow::Result<()> {
    let s = variety::load(&shared.store()?)?;
    let forced = NOW.load(Ordering::SeqCst);
    if !s.on && !forced {
        return Ok(());
    }
    // Learn from real work: no model needed.
    {
        let store = shared.store()?;
        for a in variety::new_task_answers(&store)? {
            store.put_variety_answer(&a)?;
        }
    }
    if busy(shared) {
        return Ok(());
    }
    let idle = forge_core::resources::idle_seconds().map_or(true, |s| s >= IDLE_FOR);
    if !idle && !forced {
        return Ok(());
    }
    let be = backend(shared, &s)?;
    if be.config().kind == BackendKind::Human {
        return Ok(());
    }
    // Probes, one model at a time, loaded ones first so nothing swaps.
    let mut models = chat_models(shared, &be).await?;
    let loaded: Vec<String> = be
        .loaded_models()
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
        .into_iter()
        .map(|m| m.name)
        .collect();
    models.sort_by_key(|(m, _)| !loaded.contains(m));
    let mut probed_any = false;
    for (model, _) in &models {
        let due = variety::probes_due(&shared.store()?, &s, model, PROBES_AT_ONCE)?;
        if due.is_empty() {
            continue;
        }
        for p in due {
            if busy(shared) {
                doing("");
                return Ok(());
            }
            doing(&format!("asking {model} probe questions"));
            let messages = [
                ChatMessage::system("Answer the question directly and briefly."),
                ChatMessage::user(p.prompt.clone()),
            ];
            let opts = ChatOptions {
                num_ctx: Some(4096),
                temperature: Some(0.0),
                ..Default::default()
            };
            let reply = tokio::time::timeout(
                Duration::from_secs(240),
                be.chat(model, &messages, &[], &opts, |_| {}),
            )
            .await;
            match reply {
                Ok(Ok(r)) => {
                    let a = variety::probe_answer(&p, model, &r.content);
                    shared.store()?.put_variety_answer(&a)?;
                }
                Ok(Err(e)) => {
                    doing("");
                    return Err(e.context(format!("asking {model} a probe question")));
                }
                Err(_) => {
                    // Too slow: keep a blank wrong answer so it is not
                    // asked again and again.
                    let a = variety::probe_answer(&p, model, "");
                    shared.store()?.put_variety_answer(&a)?;
                }
            }
        }
        probed_any = true;
        // One model per turn of the loop.
        break;
    }
    // Vectors for kept answers.
    let missing: Vec<variety::Answer> = shared
        .store()?
        .variety_answers()?
        .into_iter()
        .filter(|a| a.embedding.is_none())
        .take(EMBED_AT_ONCE)
        .collect();
    if !missing.is_empty() && !busy(shared) {
        let installed = be.list_models().await?;
        let have = installed
            .iter()
            .any(|m| m.name == s.embed_model || m.name == format!("{}:latest", s.embed_model));
        if !have && be.manages_models() {
            doing(&format!(
                "downloading {} (about 300 MB) for the variety map",
                s.embed_model
            ));
            be.pull_model(&s.embed_model, |_, _, _| {}).await?;
        }
        doing("comparing answers");
        let texts: Vec<String> = missing
            .iter()
            .map(|a| {
                if a.text.trim().is_empty() {
                    "(no answer)".to_string()
                } else {
                    a.text.clone()
                }
            })
            .collect();
        let vectors = be.embed(&s.embed_model, &texts).await?;
        let store = shared.store()?;
        for (a, v) in missing.iter().zip(vectors) {
            store.set_variety_embedding(&a.item, &a.model, &v)?;
        }
    }
    if !probed_any {
        NOW.store(false, Ordering::SeqCst);
    }
    doing("");
    Ok(())
}

/// Near twins among the installed models, by model: for the window's
/// pickers (Two minds, review model, epic lock).
pub async fn twins(State(shared): State<Arc<Shared>>) -> ApiResult {
    let s = variety::load(&shared.store()?)?;
    let models: Vec<String> = match backend(&shared, &s) {
        Ok(be) => chat_models(&shared, &be)
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|(m, _)| m)
            .collect(),
        Err(_) => Vec::new(),
    };
    let store = shared.store()?;
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for m in &models {
        out.insert(m.clone(), variety::twins_of(&store, m, &models)?);
    }
    Ok(Json(json!({"twins": out, "models": models})))
}
