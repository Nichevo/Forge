//! The model scout (see `forge_core::scout`): once a month, at night while
//! you are away, read Ollama's newest models, pick the few that best fill
//! your gaps and fit the GPU, download each and run the bench on it. The
//! results wait on Models › Bench with Keep or Remove.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::{Extension, Json};
use chrono::Timelike;
use forge_core::backend::{Backend, BackendKind};
use forge_core::scout::{self, Trial};
use forge_core::store::Device;
use serde::Deserialize;
use serde_json::json;

use crate::api::{require_local, ApiError, ApiResult};
use crate::variety_api::{busy, chat_models, IDLE_FOR};
use crate::Shared;

/// What the scout card shows.
pub async fn page(State(shared): State<Arc<Shared>>) -> ApiResult {
    let s = scout::load(&shared.store()?)?;
    let verdicts: Vec<String> = s
        .trials
        .iter()
        .map(|t| scout::verdict(t, s.to_beat))
        .collect();
    let answers = bench_answers(&shared.store()?)?;
    let advice: Vec<Option<String>> = s
        .trials
        .iter()
        .map(|t| t.undecided().then(|| advice_for(t, s.to_beat, &answers).1))
        .collect();
    let next = s
        .last_look
        .map(|t| t + chrono::Duration::days(s.every_days.max(1)));
    let waiting: Vec<&Trial> = s.trials.iter().filter(|t| t.state == "waiting").collect();
    // Waiting models you already put on the PC yourself: only the bench is left.
    let mut installed: Vec<String> = Vec::new();
    if !waiting.is_empty() {
        if let Ok(be) = scout_backend(&shared) {
            if let Ok(list) = be.list_models().await {
                let names: Vec<String> = list.into_iter().map(|m| m.name).collect();
                installed = waiting
                    .iter()
                    .filter(|t| on_pc(&names, &t.model))
                    .map(|t| t.model.clone())
                    .collect();
            }
        }
    }
    let download_gb: f64 = waiting
        .iter()
        .filter(|t| !installed.contains(&t.model))
        .filter_map(|t| t.gb)
        .sum();
    let free_gb = forge_core::resources::disk_free_mb(&ollama_models_dir())
        .map(|mb| (mb as f64 / 1024.0 * 10.0).round() / 10.0);
    let waiting_for = if waiting.is_empty() {
        None
    } else {
        Some(waiting_for(&shared)?)
    };
    Ok(Json(json!({
        "scout": s,
        "verdicts": verdicts,
        "advice": advice,
        "next_look": next,
        "waiting_for": waiting_for,
        "download_gb": download_gb,
        "free_gb": free_gb,
        "installed": installed,
    })))
}

/// Is this model already in Ollama's list? A name without a tag is
/// listed as `name:latest`.
fn on_pc(names: &[String], model: &str) -> bool {
    names
        .iter()
        .any(|n| n == model || (!model.contains(':') && *n == format!("{model}:latest")))
}

/// Where Ollama keeps its models on this PC: OLLAMA_MODELS, or the
/// .ollama folder in your home folder.
fn ollama_models_dir() -> std::path::PathBuf {
    std::env::var_os("OLLAMA_MODELS")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|h| std::path::PathBuf::from(h).join(".ollama"))
        })
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

/// In plain words, what the waiting trials wait for before Forge downloads
/// them on its own.
pub(crate) fn waiting_for(shared: &Shared) -> anyhow::Result<String> {
    let models = &shared.env.config.models;
    let (a, b) = models.hours();
    let hour = |h: u32| match h {
        0 => "midnight".to_string(),
        12 => "noon".to_string(),
        h if h < 12 => format!("{h} AM"),
        h => format!("{} PM", h - 12),
    };
    let mut why = Vec::new();
    let bench = forge_core::bench::settings(&shared.store()?)?;
    if bench.mode() != forge_core::bench::Mode::On {
        why.push("the bench to be switched On (it is set to run only when you press Run, or off); Try now still works".to_string());
    } else if bench.skipping() {
        why.push("tomorrow night, since you skipped tonight".to_string());
    }
    if !models.in_trial_hours(chrono::Local::now().hour()) {
        why.push(format!("the trial hours ({} to {})", hour(a), hour(b)));
    }
    if forge_core::resources::idle_seconds().is_some_and(|s| s < IDLE_FOR) {
        why.push(format!(
            "the PC to be left alone for {} minutes",
            IDLE_FOR / 60
        ));
    }
    if busy(shared) {
        why.push("other work to finish".into());
    }
    if forge_core::bench::rounds(&shared.store()?)?
        .iter()
        .any(|r| !r.done())
    {
        why.push("the bench round now running".into());
    }
    Ok(if why.is_empty() {
        "Forge downloads the next one within a few minutes.".into()
    } else {
        format!(
            "Forge downloads these itself, one at a time, then runs the bench on each. It waits for {}. You don't need to do anything, or press Try now.",
            why.join(" and ")
        )
    })
}

#[derive(Deserialize)]
pub struct ModelBody {
    pub model: String,
}

/// Download and bench one waiting model now, without waiting for the night.
pub async fn try_now(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<ModelBody>,
) -> ApiResult {
    require_local(&device)?;
    let s = scout::load(&shared.store()?)?;
    let t = s
        .trials
        .iter()
        .find(|t| t.model == b.model)
        .cloned()
        .ok_or_else(|| {
            ApiError(
                StatusCode::NOT_FOUND,
                format!("the scout is not trying {}", b.model),
            )
        })?;
    if t.state != "waiting" {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("{} is {} already", t.model, t.state),
        ));
    }
    if let Some(other) = s
        .trials
        .iter()
        .find(|t| matches!(t.state.as_str(), "downloading" | "on the bench"))
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!("{} is being tried now; one at a time", other.model),
        ));
    }
    scout_backend(&shared).map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    let sh = shared.clone();
    tokio::spawn(async move {
        if let Err(e) = try_one(&sh, t).await {
            forge_core::log_err!("model scout: {e:#}");
        }
    });
    Ok(Json(json!({"started": b.model})))
}

/// Skip a waiting model: it is not downloaded.
pub async fn skip(State(shared): State<Arc<Shared>>, Json(b): Json<ModelBody>) -> ApiResult {
    let t = scout::skip(&shared.store()?, &b.model)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    report_if_done(&shared).await.ok();
    Ok(Json(json!({"trial": t})))
}

#[derive(Deserialize)]
pub struct SettingsBody {
    pub on: bool,
    #[serde(default)]
    pub every_days: Option<i64>,
    #[serde(default)]
    pub try_at_most: Option<usize>,
    #[serde(default)]
    pub max_gb: Option<f64>,
}

pub async fn save_settings(
    State(shared): State<Arc<Shared>>,
    Json(b): Json<SettingsBody>,
) -> ApiResult {
    let store = shared.store()?;
    let mut s = scout::load(&store)?;
    s.on = b.on;
    if let Some(d) = b.every_days {
        s.every_days = d.clamp(1, 365);
    }
    if let Some(n) = b.try_at_most {
        s.try_at_most = n.clamp(1, 5);
    }
    if let Some(g) = b.max_gb {
        s.max_gb = g.clamp(1.0, 200.0);
    }
    scout::save(&store, &s)?;
    Ok(Json(json!({"scout": s})))
}

/// Look now, whatever the date: the trials still wait for the night.
pub async fn look_now(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    if let Some(t) = scout::load(&shared.store()?)?.busy() {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "the scout is still trying {}; wait for it to finish",
                t.model
            ),
        ));
    }
    let s = look(&shared)
        .await
        .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
    Ok(Json(json!({"scout": s})))
}

#[derive(Deserialize)]
pub struct DecideBody {
    pub model: String,
    pub keep: bool,
}

/// Keep a tried model, or remove it from the PC.
pub async fn decide(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<DecideBody>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let t = scout::decide(&store, &b.model, b.keep)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    if !b.keep {
        let be = scout_backend(&shared)?;
        // A failed download may have left nothing to remove.
        if let Err(e) = be.delete_model(&b.model).await {
            if be.list_models().await?.iter().any(|m| m.name == b.model) {
                return Err(ApiError(StatusCode::BAD_GATEWAY, format!("{e:#}")));
            }
        }
        store.forget_model(be.name(), &b.model)?;
        store.forget_variety_model(&b.model)?;
        if !store.list_models(None)?.iter().any(|m| m.name == b.model) {
            forge_core::lineup::forget(&store, &b.model)?;
            crate::lineup_api::forget_cards();
        }
    }
    Ok(Json(json!({"trial": t})))
}

/// The backend the scout downloads to: the variety map's, which must be
/// an Ollama on this PC.
fn scout_backend(shared: &Shared) -> anyhow::Result<Backend> {
    let s = forge_core::variety::load(&shared.store()?)?;
    let be = crate::variety_api::backend(shared, &s)?;
    let cfg = be.config();
    if cfg.kind != BackendKind::Ollama || !cfg.is_local() {
        anyhow::bail!(
            "the model scout downloads to an Ollama on this PC, and '{}' is not one; \
             pick one for the variety map in Models › Variety",
            be.name()
        );
    }
    Ok(be)
}

fn http() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("forge/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(30))
        .build()?)
}

async fn get_text(url: &str) -> anyhow::Result<String> {
    let r = http()?.get(url).send().await?;
    if !r.status().is_success() {
        anyhow::bail!("{url} answered {}", r.status());
    }
    Ok(r.text().await?)
}

/// Read the library and choose what to try.
async fn look(shared: &Arc<Shared>) -> anyhow::Result<scout::State> {
    let be = scout_backend(shared)?;
    let store = shared.store()?;
    let s = scout::load(&store)?;
    let html = match get_text(scout::SEARCH_URL).await {
        Ok(h) => h,
        Err(e) => {
            return scout::start_look(
                &store,
                Vec::new(),
                &format!("Could not read Ollama's library ({e:#}). The scout will look again next month, or press Look now."),
            );
        }
    };
    let listings = scout::parse_search(&html);
    if listings.is_empty() {
        return scout::start_look(
            &store,
            Vec::new(),
            "Ollama's library page has changed and the scout could not read it. Nothing was downloaded.",
        );
    }
    let models = chat_models(shared, &be).await.unwrap_or_default();
    let installed: Vec<String> = be
        .list_models()
        .await
        .map(|l| l.into_iter().map(|m| m.name).collect())
        .unwrap_or_default();
    let gaps: Vec<String> = forge_core::variety::build(&store, &models, None)
        .map(|m| {
            m.gaps
                .into_iter()
                .filter(|g| g.state == "gap")
                .map(|g| g.skill)
                .collect()
        })
        .unwrap_or_default();
    let vram_gb = forge_core::router::vram_mb(&be).map_or(24.0, |m| m as f64 / 1024.0);
    let picks = scout::pick(
        &listings,
        &installed,
        &s.seen,
        &gaps,
        vram_gb,
        s.max_gb,
        s.try_at_most,
    );
    let mut trials = Vec::new();
    for (name, billions, why) in picks {
        let url = scout::TAGS_URL.replace("{}", &name);
        let tags = get_text(&url)
            .await
            .map(|h| scout::parse_tags(&h, &name))
            .unwrap_or_default();
        let (model, gb) = scout::tag_for(&name, billions, &tags);
        if gb.is_some_and(|g| g > s.max_gb) {
            continue;
        }
        trials.push(Trial::new(&model, gb, &why));
    }
    let gap_words = if gaps.is_empty() {
        "no clear gaps yet".to_string()
    } else {
        format!("gaps: {}", gaps.join(", "))
    };
    let note = if trials.is_empty() {
        format!(
            "Read {} models with tools; none new that fit your GPU ({gap_words}).",
            listings.len()
        )
    } else {
        format!(
            "Read {} models with tools ({gap_words}). Trying {} on the bench tonight.",
            listings.len(),
            trials
                .iter()
                .map(|t| t.model.clone())
                .collect::<Vec<_>>()
                .join(" and ")
        )
    };
    scout::start_look(&store, trials, &note)
}

/// Every few minutes: finish trials whose bench round ended, start the
/// next one at night, and look once a month.
pub(crate) async fn run_scout(shared: Arc<Shared>) {
    tokio::time::sleep(Duration::from_secs(120)).await;
    loop {
        if let Err(e) = tick(&shared).await {
            shared.error("the model scout", &e);
        }
        tokio::time::sleep(Duration::from_secs(300)).await;
        if Arc::strong_count(&shared) == 1 {
            return;
        }
    }
}

async fn tick(shared: &Arc<Shared>) -> anyhow::Result<()> {
    let store = shared.store()?;
    let s = scout::load(&store)?;
    // A trial on the bench: done when its round is.
    if let Some(t) = s.trials.iter().find(|t| t.state == "on the bench") {
        let round = forge_core::bench::rounds(&store)?
            .into_iter()
            .find(|r| Some(&r.batch) == t.batch.as_ref());
        match round {
            Some(r) if !r.done() => return Ok(()),
            // Stopped before any task could be judged: nothing to go on.
            Some(r) if r.judged() == 0 => {
                scout::update(&store, &t.model, |t| {
                    t.state = "failed".into();
                    t.note = "its bench round was stopped before any result".into();
                    t.tried_at = Some(chrono::Utc::now());
                })?;
            }
            Some(r) => {
                scout::update(&store, &t.model, |t| {
                    t.state = "tried".into();
                    t.passed = Some(r.passed());
                    t.judged = Some(r.judged());
                    t.tried_at = Some(chrono::Utc::now());
                })?;
            }
            None => {
                scout::update(&store, &t.model, |t| {
                    t.state = "failed".into();
                    t.note = "its bench round was stopped".into();
                    t.tried_at = Some(chrono::Utc::now());
                })?;
            }
        }
        report_if_done(shared).await?;
        return Ok(());
    }
    remind_undecided(shared, &s).await?;
    let night = shared
        .env
        .config
        .models
        .in_trial_hours(chrono::Local::now().hour());
    let away = forge_core::resources::idle_seconds().is_none_or(|s| s >= IDLE_FOR);
    let bench_running = forge_core::bench::rounds(&store)?.iter().any(|r| !r.done());
    // Skip tonight, or a bench that isn't On: no trial by itself.
    let skipped = !forge_core::bench::settings(&store)?.runs_by_itself();
    if !night || !away || busy(shared) || bench_running || skipped {
        return Ok(());
    }
    let s = scout::load(&store)?;
    if let Some(t) = s.trials.iter().find(|t| t.state == "waiting").cloned() {
        return try_one(shared, t).await;
    }
    if s.due() {
        look(shared).await?;
    }
    Ok(())
}

/// Download one model and put it on the bench.
async fn try_one(shared: &Arc<Shared>, t: Trial) -> anyhow::Result<()> {
    let store = shared.store()?;
    let be = scout_backend(shared)?;
    // Already on the PC (you pulled it yourself): skip the download.
    let have = be
        .list_models()
        .await
        .map(|l| on_pc(&l.into_iter().map(|m| m.name).collect::<Vec<_>>(), &t.model))
        .unwrap_or(false);
    scout::update(&store, &t.model, |t| {
        t.state = "downloading".into();
        t.progress = Some(if have { 100.0 } else { 0.0 });
    })?;
    // Note how far it has got every few percent, for the card.
    let mut shown = 0.0;
    let db = shared.paths.db.clone();
    let model = t.model.clone();
    drop(store);
    let pulled = if have {
        Ok(())
    } else {
        be.pull_model(&t.model, move |_, done, total| {
            if let (Some(d), Some(n)) = (done, total) {
                let pct = (d as f64 * 100.0 / n.max(1) as f64).min(100.0);
                if pct - shown >= 2.0 {
                    shown = pct;
                    if let Ok(st) = forge_core::store::Store::open(&db) {
                        let _ = scout::update(&st, &model, |t| t.progress = Some(pct.round()));
                    }
                }
            }
        })
        .await
    };
    let store = shared.store()?;
    let _ = scout::update(&store, &t.model, |t| t.progress = None);
    if let Err(e) = pulled {
        scout::update(&store, &t.model, |t| {
            t.state = "failed".into();
            t.note = format!("download failed: {e:#}");
            t.tried_at = Some(chrono::Utc::now());
        })?;
        report_if_done(shared).await?;
        return Ok(());
    }
    let facts = be.model_facts(&t.model).await.ok().flatten();
    let size = be
        .list_models()
        .await
        .ok()
        .and_then(|l| l.into_iter().find(|m| m.name == t.model))
        .and_then(|m| m.size_bytes)
        .map(|b| b / 1_048_576);
    store.upsert_model(be.name(), &t.model, size, facts.as_ref())?;
    // A model you named had no size until now.
    if let (None, Some(mb)) = (t.gb, size) {
        scout::update(&store, &t.model, |t| {
            t.gb = Some((mb as f64 / 1024.0 * 10.0).round() / 10.0)
        })?;
    }
    match forge_core::bench::start_round(
        &store,
        &shared.paths.data_dir,
        "scout",
        Some(&t.model),
        Some(be.name()),
    ) {
        Ok(r) => {
            scout::update(&store, &t.model, |t| {
                t.state = "on the bench".into();
                t.batch = Some(r.batch.clone());
            })?;
            shared.wake.notify_one();
        }
        // Another round started meanwhile: try again next time.
        Err(_) => {
            scout::update(&store, &t.model, |t| t.state = "waiting".into())?;
        }
    }
    Ok(())
}

/// When every trial of this look is over, say how they did.
async fn report_if_done(shared: &Arc<Shared>) -> anyhow::Result<()> {
    let s = scout::load(&shared.store()?)?;
    let open = s
        .trials
        .iter()
        .any(|t| matches!(t.state.as_str(), "waiting" | "downloading" | "on the bench"));
    let fresh: Vec<&Trial> = s
        .trials
        .iter()
        .filter(|t| matches!(t.state.as_str(), "tried" | "failed"))
        .collect();
    if open || fresh.is_empty() {
        return Ok(());
    }
    let lines: Vec<String> = fresh
        .iter()
        .map(|t| {
            format!(
                "{}: {}. {}",
                t.model,
                scout::verdict(t, s.to_beat),
                scout::advice(t, s.to_beat).1
            )
        })
        .collect();
    shared
        .notify(
            "Model scout: Keep or Remove?",
            &format!(
                "{} Answer in the Inbox under Needs you; a model you remove is deleted from the PC.",
                lines.join(" ")
            ),
            "mag",
        )
        .await;
    Ok(())
}

/// A tried model left waiting for Keep or Remove for a week: say so once,
/// since it takes room on the disk until you answer.
async fn remind_undecided(shared: &Arc<Shared>, s: &scout::State) -> anyhow::Result<()> {
    let due = chrono::Utc::now() - chrono::Duration::days(scout::REMIND_AFTER_DAYS);
    for t in s
        .trials
        .iter()
        .filter(|t| t.undecided() && !t.reminded && t.tried_at.is_some_and(|at| at < due))
    {
        let size = t.gb.map(|g| format!(" ({g:.1} GB)")).unwrap_or_default();
        shared
            .notify(
                "Model scout: still waiting for you",
                &format!(
                    "{}{size} has been on the PC for a week since its test. {} Keep or Remove it in the Inbox.",
                    t.model,
                    scout::advice(t, s.to_beat).1
                ),
                "mag",
            )
            .await;
        scout::update(&shared.store()?, &t.model, |t| t.reminded = true)?;
    }
    Ok(())
}

fn bench_answers(
    store: &forge_core::store::Store,
) -> anyhow::Result<Vec<forge_core::verdict::Verdict>> {
    forge_core::verdict::all(store, &crate::lineup_api::installed(store)?)
}

/// Forge's suggestion for a tried model: the bench's answer when it has
/// one (the same Yes / No / Not sure as Models › Bench), else the scout's.
fn advice_for(
    t: &Trial,
    to_beat: Option<(usize, usize)>,
    verdicts: &[forge_core::verdict::Verdict],
) -> (bool, String) {
    use forge_core::verdict::Answer;
    let Some(v) = verdicts.iter().find(|v| v.model == t.model) else {
        return scout::advice(t, to_beat);
    };
    let more = if v.another_round {
        " Forge runs a second round by itself while the bench is On, then answers Yes or No."
    } else {
        ""
    };
    match v.answer {
        Answer::Yes => (
            true,
            format!(
                "Yes, promote it for {}. {}",
                forge_core::reputation::skill_label(v.skill.as_deref().unwrap_or("general")),
                v.why
            ),
        ),
        Answer::No => (false, format!("No, remove it. {}", v.why)),
        _ => (false, format!("Not sure yet. {}{more}", v.why)),
    }
}

/// Tried models waiting for your Keep or Remove, with Forge's advice: for
/// the Inbox.
pub(crate) fn to_decide(store: &forge_core::store::Store) -> anyhow::Result<serde_json::Value> {
    let s = scout::load(store)?;
    if !s.trials.iter().any(Trial::undecided) {
        return Ok(json!([]));
    }
    let verdicts = bench_answers(store)?;
    Ok(json!(s
        .trials
        .iter()
        .filter(|t| t.undecided())
        .map(|t| {
            let (keep, advice) = advice_for(t, s.to_beat, &verdicts);
            let v = verdicts.iter().find(|v| v.model == t.model);
            json!({
                "verdict": v,
                "model": t.model, "gb": t.gb, "why": t.why, "state": t.state,
                "tried_at": t.tried_at, "by_you": t.by_you,
                "result": scout::verdict(t, s.to_beat),
                "keep": keep, "advice": advice,
            })
        })
        .collect::<Vec<_>>()))
}

/// Add a model to try by name.
pub async fn add(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<ModelBody>,
) -> ApiResult {
    require_local(&device)?;
    let t = scout::add_by_name(&shared.store()?, &b.model)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({"trial": t})))
}
