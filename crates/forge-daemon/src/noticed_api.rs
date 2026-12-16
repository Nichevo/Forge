//! Forge noticed in the window and in the background: the nightly look
//! while the PC is idle, the once-a-minute watch for busy programs and
//! (when you turn it on) your day, and the Noticed page's API. See
//! `forge_core::noticed`.

use forge_core::Locked;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use axum::extract::{Path, State};
use axum::Json;
use chrono::Utc;
use forge_core::backend::Backend;
use forge_core::noticed::{self, day, Act, Settings};
use serde::Deserialize;
use serde_json::json;

use crate::api::ApiResult;
use crate::Shared;

fn zone(shared: &Shared) -> chrono_tz::Tz {
    forge_core::everyday::local_zone(shared.env.config.timezone.as_deref())
}

/// A model on a backend on this PC, for the light work here. Nothing goes
/// to a cloud model or another PC.
fn local_model(shared: &Shared, wanted: Option<&str>) -> Result<Option<(Backend, String)>> {
    let cfg = &shared.env.config;
    let local: Vec<_> = cfg
        .backends
        .iter()
        .filter(|b| b.is_local() && !b.cloud)
        .collect();
    if local.is_empty() {
        return Ok(None);
    }
    let store = shared.store()?;
    let models = store.list_models(None)?;
    let name = match wanted {
        Some(m) => Some(m.to_string()),
        None => {
            let others: Vec<String> = cfg
                .backends
                .iter()
                .filter(|b| !(b.is_local() && !b.cloud))
                .map(|b| b.name.clone())
                .collect();
            noticed::smallest_model(&store, &others)?
        }
    };
    let Some(name) = name else { return Ok(None) };
    let on = models
        .iter()
        .find(|m| m.name == name && local.iter().any(|b| b.name == m.backend))
        .map(|m| m.backend.clone());
    let b = match on {
        Some(on) => local.iter().find(|b| b.name == on).copied(),
        None => local.first().copied(),
    };
    let Some(b) = b else { return Ok(None) };
    Ok(Some((
        Backend::connect_with(b, Some(&shared.env.secrets))?,
        name,
    )))
}

/// Look now: every source that is on, then keep the best few. Returns
/// `None` when a look is already running.
pub(crate) async fn look(shared: &Arc<Shared>, by_hand: bool) -> Result<Option<noticed::LastLook>> {
    if shared.noticed_looking.swap(true, Ordering::SeqCst) {
        return Ok(None);
    }
    let r = look_inner(shared, by_hand).await;
    shared.noticed_looking.store(false, Ordering::SeqCst);
    r.map(Some)
}

async fn look_inner(shared: &Arc<Shared>, by_hand: bool) -> Result<noticed::LastLook> {
    let started = Utc::now();
    let zone = zone(shared);
    let mut settings = noticed::load(&shared.store()?)?;
    // The sources on this PC, off the async threads: they read files and
    // run git.
    let (mut found, mut checked) = {
        let shared = shared.clone();
        let s = settings.clone();
        tokio::task::spawn_blocking(move || -> Result<_> {
            let store = shared.store()?;
            let memory = if s.sources.memory {
                shared.env.memory(&store).ok()
            } else {
                None
            };
            Ok(noticed::look_local(
                &store,
                &s,
                &shared.paths.data_dir,
                memory.as_ref(),
                Utc::now(),
                zone,
            ))
        })
        .await??
    };
    // Connections you let Noticed use: try each, so a broken link shows up,
    // and add their feeds to the news.
    let mut conn_feeds: Vec<String> = Vec::new();
    if settings.sources.connections {
        let list: Vec<_> = forge_core::connections::load(&shared.store()?)?
            .into_iter()
            .filter(|c| c.access.noticed && !c.disabled)
            .filter(|c| !matches!(c.kind, forge_core::connections::Kind::Mcp { .. }))
            .collect();
        if !list.is_empty() {
            let http = reqwest::Client::builder()
                .user_agent(concat!("Forge/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(Duration::from_secs(10))
                .build()?;
            let ctx = forge_core::connections::Ctx::new(&http, &shared.env.secrets, zone);
            let mut reads = Vec::new();
            for c in list {
                let r = forge_core::connections::read(&c, "", &ctx).await;
                forge_core::connections::record(
                    &shared.store()?,
                    &c.name,
                    "noticed",
                    "nightly look",
                    &r,
                )?;
                // A feed at a private (secret) address is checked but not
                // ranked as news, so its address never shows on a card.
                if let forge_core::connections::Kind::Feed { url } = &c.kind {
                    if r.is_ok() && url.starts_with("http") {
                        conn_feeds.push(url.clone());
                    }
                }
                reads.push((c, r.map(|t| t.len()).map_err(|e| format!("{e:#}"))));
            }
            let (c, k) = noticed::from_connection_reads(&reads);
            found.extend(c);
            checked.push(k);
        }
    }
    // Open WebUI's built-in tools that let a model change the server, when
    // its key is saved. With no key there is nothing to check.
    if settings.sources.openwebui {
        if let Ok((key, _)) = shared.env.secrets.get(noticed::openwebui::SECRET) {
            let (c, k) = openwebui_look(&settings.openwebui_url, &key).await;
            found.extend(c);
            checked.push(k);
        }
    }
    if settings.sources.news || !conn_feeds.is_empty() {
        let model = local_model(shared, settings.model.as_deref()).unwrap_or(None);
        // Topics from memory, picked by the local model once a week.
        if settings.sources.news && settings.news.topics_from_memory {
            let stale = settings
                .news
                .memory_topics_at
                .is_none_or(|t| Utc::now() - t > chrono::Duration::days(7));
            if let (true, Some((backend, name))) = (stale, &model) {
                let facts: Vec<String> = {
                    let store = shared.store()?;
                    shared
                        .env
                        .memory(&store)
                        .and_then(|m| m.all())
                        .unwrap_or_default()
                        .into_iter()
                        .map(|f| f.body)
                        .collect()
                };
                if let Ok(topics) = noticed::topics_from_memory(backend, name, &facts).await {
                    settings.news.memory_topics = topics;
                    settings.news.memory_topics_at = Some(Utc::now());
                    noticed::save(&shared.store()?, &settings)?;
                }
            }
        }
        let (liked, disliked) = noticed::news_taste(&shared.store()?, Utc::now())?;
        // What this look reads: your news settings plus the feeds of your
        // connections, or only those feeds when News for you is off.
        let mut reading = settings.news.clone();
        if settings.sources.news {
            reading.feeds.extend(conn_feeds.iter().cloned());
        } else {
            reading = noticed::NewsSettings {
                feeds: conn_feeds.clone(),
                releases: Vec::new(),
                search: false,
                topics_from_memory: false,
                ..reading
            };
        }
        let paid = forge_core::web_searches::provider(
            &shared.store()?,
            &shared.env.config.search.provider,
        ) == "brave";
        let brave_key = if reading.search && paid {
            shared
                .env
                .secrets
                .resolve_reference(&shared.env.config.search.api_key)
                .ok()
        } else {
            None
        };
        let ctx = noticed::NewsCtx {
            http: reqwest::Client::builder()
                .user_agent(concat!("Forge/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(Duration::from_secs(10))
                .build()?,
            brave_key,
            brave_url: std::env::var("FORGE_BRAVE_URL")
                .unwrap_or_else(|_| "https://api.search.brave.com".into()),
            searches: Some(forge_core::web_searches::Ledger::for_db(
                &shared.paths.db,
                forge_core::web_searches::limits(&shared.store()?),
            )),
            github_url: std::env::var("FORGE_NOTICED_GITHUB_URL")
                .unwrap_or_else(|_| "https://github.com".into()),
            model: model.as_ref().map(|(b, n)| (b, n.clone())),
            liked,
            disliked,
        };
        let (news, c) = noticed::from_news(&reading, &ctx, Utc::now()).await;
        found.extend(news);
        checked.push(c);
    }
    let store = shared.store()?;
    let total = found.len();
    // First bring what is already showing up to date, then add what is new.
    let refreshed = noticed::refresh(&store, &found, &checked, Utc::now())?;
    let kept = noticed::keep(&store, &settings, found, Utc::now(), zone)?;
    let last = noticed::finish(
        &store,
        started,
        checked,
        total,
        kept.len(),
        by_hand,
        refreshed,
    )?;
    if !kept.is_empty() {
        let titles: Vec<String> = kept.iter().map(|f| f.title.clone()).collect();
        shared
            .notify(
                &if kept.len() == 1 {
                    "Forge noticed something".to_string()
                } else {
                    format!("Forge noticed {} things", kept.len())
                },
                &format!("{}\nSee Noticed in the Forge window.", titles.join("\n")),
                "mag",
            )
            .await;
    }
    Ok(last)
}

/// The nightly look, when it is due and you are away: no task running,
/// nothing to step aside for, and no keyboard or mouse for a while.
pub(crate) async fn look_if_due(shared: &Arc<Shared>) -> Result<()> {
    let (settings, last) = {
        let store = shared.store()?;
        (noticed::load(&store)?, noticed::last_look(&store)?)
    };
    if !noticed::due(&settings, last.at, Utc::now(), zone(shared)) {
        return Ok(());
    }
    if !shared.running.locked().is_empty() || shared.stepping_aside.locked().is_some() {
        return Ok(());
    }
    if let Some(idle) = forge_core::resources::idle_seconds() {
        if idle < settings.idle_minutes * 60 {
            return Ok(());
        }
    }
    look(shared, false).await?;
    Ok(())
}

/// Once a minute: note busy programs, and, when "watch my day" is on, the
/// program in front. Every half hour or so, sum the time up with a small
/// local model.
pub(crate) async fn watch(shared: Arc<Shared>) {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        if Arc::strong_count(&shared) == 1 {
            return;
        }
        if let Err(e) = watch_once(&shared).await {
            forge_core::log_err!("noticed: {e:#}");
        }
    }
}

async fn watch_once(shared: &Arc<Shared>) -> Result<()> {
    let s = noticed::load(&shared.store()?)?;
    if !s.enabled {
        return Ok(());
    }
    let now = Utc::now();
    let zone = zone(shared);
    let data = shared.paths.data_dir.clone();
    if s.sources.apps {
        let reading = shared.readings.locked().back().cloned();
        if let Some(r) = reading {
            noticed::note_busy(&data, &r, now.with_timezone(&zone).date_naive())?;
        }
    }
    if !s.sources.day || s.day.paused(now) {
        return Ok(());
    }
    // Step aside for games and presentations: nothing written, nothing run.
    if forge_core::resources::fullscreen().is_some() {
        return Ok(());
    }
    if let Some((app, title)) = day::foreground() {
        day::record(&data, &s.day, &app, &title, now, zone)?;
    }
    summarise_if_due(shared, &s, now, zone).await
}

async fn summarise_if_due(
    shared: &Arc<Shared>,
    s: &Settings,
    now: chrono::DateTime<Utc>,
    zone: chrono_tz::Tz,
) -> Result<()> {
    let data = shared.paths.data_dir.clone();
    let every = chrono::Duration::minutes(i64::from(s.day.every_minutes));
    let from = day::last_note_at(&data, now, zone).unwrap_or(now - every);
    if now - from < every {
        return Ok(());
    }
    let today = now.with_timezone(&zone).date_naive();
    let list: Vec<_> = day::samples(&data, today)
        .into_iter()
        .filter(|x| x.at > from)
        .collect();
    if list.len() < 5 {
        return Ok(());
    }
    let roots: Vec<std::path::PathBuf> = shared
        .store()?
        .list_projects()?
        .into_iter()
        .filter_map(|p| p.root.map(std::path::PathBuf::from))
        .collect();
    let mut folders = roots.clone();
    if s.sources.folders {
        folders.extend(s.watched_folders.iter().map(std::path::PathBuf::from));
    }
    let skip = s.day.skip_folders.clone();
    let (files, commits) = tokio::task::spawn_blocking(move || {
        (
            day::changed_files(&folders, &skip, from),
            day::commits(&roots, from),
        )
    })
    .await?;
    let about = day::describe(&list, &files, &commits);
    // The model only while nothing else needs the PC.
    let quiet = shared.running.locked().is_empty() && shared.stepping_aside.locked().is_none();
    let (note, suggestion) = match (
        quiet,
        local_model(shared, s.day.model.as_deref().or(s.model.as_deref()))?,
    ) {
        (true, Some((backend, model))) => day::advise(&backend, &model, &about)
            .await
            .unwrap_or_default(),
        _ => (String::new(), None),
    };
    day::save_note(
        &data,
        &day::Note {
            at: now,
            from,
            apps: day::minutes_by_app(&list),
            note,
            suggestion: suggestion.clone(),
        },
        zone,
    )?;
    if let Some(sg) = suggestion {
        let store = shared.store()?;
        noticed::keep(&store, s, vec![day::candidate(&sg, now)], now, zone)?;
    }
    Ok(())
}

// ---------- the window ----------

pub async fn page(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let now = Utc::now();
    let s = noticed::load(&store)?;
    let showing = noticed::showing(&store, now)?;
    let recent: Vec<_> = store
        .list_findings(now - chrono::Duration::days(14))?
        .into_iter()
        .filter(|f| !f.showing(now) && f.status != "later")
        .take(20)
        .collect();
    let models: Vec<String> = store
        .list_models(None)?
        .into_iter()
        .filter(|m| {
            shared
                .env
                .config
                .backends
                .iter()
                .any(|b| b.name == m.backend && b.is_local() && !b.cloud)
        })
        .map(|m| m.name)
        .collect();
    Ok(Json(json!({
        "findings": showing,
        "recent": recent,
        "settings": s,
        "sources": noticed::source_names(),
        "last": noticed::last_look(&store)?,
        "looking": shared.noticed_looking.load(Ordering::SeqCst),
        "learned": noticed::learned(&store)?,
        "day": day::today(&shared.paths.data_dir, &s.day, now, zone(&shared)),
        "models": models,
        "search_key": shared.env.secrets.resolve_reference(&shared.env.config.search.api_key).is_ok(),
        "windows": cfg!(windows),
    })))
}

pub async fn look_now(State(shared): State<Arc<Shared>>) -> ApiResult {
    if shared.noticed_looking.load(Ordering::SeqCst) {
        return Ok(Json(json!({"started": false, "looking": true})));
    }
    let bg = shared.clone();
    tokio::spawn(async move {
        if let Err(e) = look(&bg, true).await {
            bg.error("noticed", &e);
        }
    });
    Ok(Json(json!({"started": true})))
}

pub async fn save_settings(
    State(shared): State<Arc<Shared>>,
    Json(s): Json<Settings>,
) -> ApiResult {
    let store = shared.store()?;
    // The window does not send what the model picked; keep it.
    let old = noticed::load(&store)?;
    let mut s = s;
    s.news.memory_topics = old.news.memory_topics;
    s.news.memory_topics_at = old.news.memory_topics_at;
    s.day.paused_until = old.day.paused_until;
    Ok(Json(json!({"settings": noticed::save(&store, &s)?})))
}

#[derive(Deserialize)]
pub struct ActBody {
    pub action: String,
    #[serde(default)]
    pub fix: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
}

pub async fn act(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<ActBody>,
) -> ApiResult {
    let what = Act::parse(&b.action)?;
    let task = noticed::act(
        &shared.store()?,
        id,
        what,
        b.fix.as_deref(),
        b.project.as_deref(),
    )?;
    if task.is_some() {
        shared.wake.notify_one();
    }
    Ok(Json(json!({"task_id": task})))
}

#[derive(Deserialize)]
pub struct PauseBody {
    /// 0 resumes.
    pub minutes: i64,
}

pub async fn pause_day(State(shared): State<Arc<Shared>>, Json(b): Json<PauseBody>) -> ApiResult {
    let store = shared.store()?;
    let mut s = noticed::load(&store)?;
    s.day.paused_until = (b.minutes > 0)
        .then(|| Utc::now() + chrono::Duration::minutes(b.minutes.min(60 * 24 * 30)));
    let s = noticed::save(&store, &s)?;
    Ok(Json(json!({"paused_until": s.day.paused_until})))
}

pub async fn forget_today(State(shared): State<Arc<Shared>>) -> ApiResult {
    day::forget_today(&shared.paths.data_dir, Utc::now(), zone(&shared))?;
    Ok(Json(json!({"forgotten": true})))
}

/// How many findings show now, and the best few, for the menu and Home.
pub(crate) fn showing(store: &forge_core::store::Store, top: usize) -> serde_json::Value {
    let list = noticed::showing(store, Utc::now()).unwrap_or_default();
    json!({
        "count": list.len(),
        "top": list.into_iter().take(top).collect::<Vec<_>>(),
    })
}

fn openwebui_http() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("Forge/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .build()?)
}

/// Open WebUI's part of a look: its finding, or why it could not look.
async fn openwebui_look(url: &str, key: &str) -> (Vec<noticed::Candidate>, noticed::Checked) {
    let read = match openwebui_http() {
        Ok(http) => noticed::openwebui::read(&http, url, key).await,
        Err(e) => Err(e),
    };
    match read {
        Ok(list) => noticed::openwebui::candidate(&list, url),
        Err(e) => (
            Vec::new(),
            noticed::Checked {
                source: "openwebui".into(),
                note: Some(format!("{e:#}")),
                ..Default::default()
            },
        ),
    }
}

fn openwebui_key(shared: &Shared) -> Result<String, crate::api::ApiError> {
    shared
        .env
        .secrets
        .get(noticed::openwebui::SECRET)
        .map(|(k, _)| k)
        .map_err(|e| {
            crate::api::ApiError(
                axum::http::StatusCode::BAD_REQUEST,
                format!("No Open WebUI key: save an admin's API key with forge secrets set openwebui ({e:#})"),
            )
        })
}

/// Turn off Open WebUI's built-in tools on every model that has not set
/// them, keep what changed for Undo, and mark the finding dealt with.
pub async fn openwebui_off(State(shared): State<Arc<Shared>>) -> ApiResult {
    let key = openwebui_key(&shared)?;
    let url = noticed::load(&shared.store()?)?.openwebui_url;
    let changed =
        noticed::openwebui::turn_off(&openwebui_http()?, &url, &key, &shared.paths.data_dir)
            .await?;
    let store = shared.store()?;
    store.set_setting(noticed::openwebui::UNDO_SETTING, &json!(changed))?;
    for f in store.findings_with_key(noticed::openwebui::KEY)? {
        if matches!(f.status.as_str(), "new" | "later") {
            store.set_finding_status(f.id, "done", None, None)?;
        }
    }
    Ok(Json(json!({"models": changed.len(), "changed": changed})))
}

/// Turn back on what the last Turn off turned off.
pub async fn openwebui_undo(State(shared): State<Arc<Shared>>) -> ApiResult {
    let key = openwebui_key(&shared)?;
    let store = shared.store()?;
    let url = noticed::load(&store)?.openwebui_url;
    let changed: Vec<noticed::openwebui::Changed> = store
        .get_setting(noticed::openwebui::UNDO_SETTING)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    drop(store);
    if changed.is_empty() {
        return Err(crate::api::ApiError(
            axum::http::StatusCode::BAD_REQUEST,
            "Nothing to undo: Forge has not turned anything off in Open WebUI".into(),
        ));
    }
    let n = noticed::openwebui::undo(&openwebui_http()?, &url, &key, &changed).await?;
    shared
        .store()?
        .set_setting(noticed::openwebui::UNDO_SETTING, &serde_json::Value::Null)?;
    Ok(Json(json!({"models": n})))
}
