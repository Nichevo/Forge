//! The parts of the API the Forge window needs beyond the CLI's: scores,
//! models, roles and playbooks, walkthroughs, ratings, memory and updates.
//! Memory and updates are for this PC only; memory stays private.

use forge_core::Locked;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::{Extension, Json};
use forge_core::memory::{NewFact, Status};
use forge_core::roles::{all_playbooks, all_roles, find_playbook, start_playbook, PlaybookStart};
use forge_core::store::Device;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

pub async fn scores(State(shared): State<Arc<Shared>>) -> ApiResult {
    let scores: Vec<Value> = shared
        .store()?
        .scorecards(None)?
        .into_iter()
        .map(|s| {
            let value = s.value();
            let mut v = json!(s);
            v["score"] = json!(value);
            v
        })
        .collect();
    Ok(Json(json!(scores)))
}

pub async fn models(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!(shared.store()?.list_models(None)?)))
}

pub async fn roles(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!(all_roles(&shared.env.config.roles))))
}

pub async fn playbooks(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!(all_playbooks(&shared.env.config.playbooks))))
}

#[derive(Deserialize)]
pub struct StartPlaybook {
    goal: String,
    #[serde(default = "inbox")]
    project: String,
    #[serde(default)]
    spec: String,
    on: Option<String>,
}

fn inbox() -> String {
    "inbox".into()
}

pub async fn run_playbook(
    State(shared): State<Arc<Shared>>,
    Path(name): Path<String>,
    Json(b): Json<StartPlaybook>,
) -> ApiResult {
    let cfg = &shared.env.config;
    if let Some(on) = &b.on {
        cfg.pick(Some(on))?;
    }
    let pb = find_playbook(&cfg.playbooks, &name)?;
    let store = shared.store()?;
    let (batch, tasks) = start_playbook(
        &store,
        &cfg.roles,
        &pb,
        &PlaybookStart {
            project: b.project,
            goal: b.goal,
            spec: b.spec,
            backend: b.on,
            queued: true,
        },
    )?;
    shared.wake.notify_one();
    Ok(Json(json!({"batch": batch, "tasks": tasks})))
}

/// The walkthrough page of a run, and the pictures next to it.
pub async fn walkthrough(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    let run = store
        .get_run(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no run {id}")))?;
    let path = forge_core::walkthrough::path_for(&shared.paths.data_dir, run.task_id, id);
    let markdown = std::fs::read_to_string(&path).map_err(|_| {
        ApiError(
            StatusCode::NOT_FOUND,
            format!("run {id} has no walkthrough yet; one is written when the run finishes"),
        )
    })?;
    Ok(Json(json!({"run": run, "markdown": markdown})))
}

/// A picture from a run's walkthrough folder.
pub async fn run_file(
    State(shared): State<Arc<Shared>>,
    Path((id, name)): Path<(i64, String)>,
) -> Result<Response, ApiError> {
    // Only pictures this run made, by plain file name.
    let prefix = format!("{id}-");
    let plain = !name.is_empty()
        && !name.contains(['/', '\\'])
        && !name.contains("..")
        && name.starts_with(&prefix);
    let mime = match name
        .rsplit('.')
        .next()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        _ => "",
    };
    if !plain || mime.is_empty() {
        return Err(ApiError(StatusCode::NOT_FOUND, "no such picture".into()));
    }
    let run = shared
        .store()?
        .get_run(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no run {id}")))?;
    let dir = forge_core::walkthrough::path_for(&shared.paths.data_dir, run.task_id, id);
    let file = dir.parent().map(|d| d.join(&name));
    let bytes = file
        .and_then(|f| std::fs::read(f).ok())
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no such picture".into()))?;
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .body(Body::from(bytes))
        .expect("valid response"))
}

#[derive(Deserialize)]
pub struct Rate {
    up: bool,
    note: Option<String>,
}

pub async fn rate(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<Rate>,
) -> ApiResult {
    shared.store()?.rate_run(id, b.up, b.note.as_deref())?;
    Ok(Json(json!({"rated": id, "up": b.up})))
}

#[derive(Deserialize)]
pub struct MemoryQuery {
    q: Option<String>,
}

fn fact_json(f: &forge_core::memory::Fact) -> Value {
    let mut v = json!(f);
    v["body"] = json!(f.body);
    v
}

pub async fn memory_list(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Query(q): Query<MemoryQuery>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let memory = shared.env.memory(&store)?;
    let facts = match q.q.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(query) => memory.search(query, 50)?,
        None => memory
            .all()?
            .into_iter()
            .filter(|f| f.status != Status::Archived)
            .collect(),
    };
    let out: Vec<Value> = facts
        .iter()
        .map(|f| {
            let mut v = fact_json(f);
            // A merge the gardener proposed: the facts it would replace.
            if let Some(list) = f.source.strip_prefix("tidy:") {
                v["replaces"] = json!(list
                    .split(',')
                    .filter_map(|id| memory.get(id).ok())
                    .map(|o| json!({"id": o.id, "body": o.body}))
                    .collect::<Vec<_>>());
            }
            v
        })
        .collect();
    let models: Vec<String> = store
        .list_models(None)?
        .into_iter()
        .map(|m| m.name)
        .collect();
    let stale: Vec<Value> = memory
        .stale(&models)?
        .into_iter()
        .map(|(f, why)| json!({"fact": fact_json(&f), "why": why}))
        .collect();
    let conflicts: Vec<Value> = memory
        .conflicts()
        .into_iter()
        .map(|(c, facts)| {
            json!({
                "id": c.id,
                "question": c.question,
                "found": c.found,
                "facts": facts.iter().map(fact_json).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(Json(json!({
        "folder": memory.dir,
        "history": memory.has_history(),
        "changes": memory.changes(12),
        "facts": out,
        "stale": stale,
        "stale_days": forge_core::memory::STALE_DAYS,
        "conflicts": conflicts,
        "suggested_rules": forge_core::rules::suggestions(&store)?,
        "added_since_tidy": memory.added_since_tidy(),
        "tidy_after_new": shared.env.config.memory.tidy_after_new,
    })))
}

#[derive(Deserialize)]
pub struct AddFact {
    body: String,
    #[serde(default = "fact")]
    kind: String,
    #[serde(default)]
    tags: Vec<String>,
    /// `private` or `shared`; the default for its kind if unset.
    privacy: Option<forge_core::memory::Privacy>,
}

fn fact() -> String {
    "fact".into()
}

pub async fn memory_add(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<AddFact>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let memory = shared.env.memory(&store)?;
    let f = memory.add(
        &NewFact {
            body: b.body,
            kind: b.kind,
            source: "you".into(),
            confidence: "high".into(),
            tags: b.tags,
            pending: false,
            privacy: b.privacy,
        },
        &shared.env.secrets,
    )?;
    Ok(Json(fact_json(&f)))
}

pub async fn memory_approve(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let replaced = shared.env.memory(&store)?.approve(&id)?;
    Ok(Json(json!({"approved": id, "archived": replaced})))
}

pub async fn memory_archive(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let f = shared
        .env
        .memory(&store)?
        .set_status(&id, Status::Archived)?;
    Ok(Json(fact_json(&f)))
}

#[derive(Deserialize)]
pub struct SetPrivacy {
    privacy: forge_core::memory::Privacy,
}

pub async fn memory_privacy(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
    Json(b): Json<SetPrivacy>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let f = shared.env.memory(&store)?.set_privacy(&id, b.privacy)?;
    Ok(Json(fact_json(&f)))
}

/// A fact's saved versions, each with its text.
pub async fn memory_history(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let memory = shared.env.memory(&store)?;
    let versions: Vec<Value> = memory
        .history(&id)?
        .into_iter()
        .map(|c| {
            let v = memory.version(&id, &c.commit).ok();
            json!({
                "commit": c.commit,
                "date": c.date,
                "message": c.message,
                "body": v.as_ref().map(|f| f.body.clone()),
                "status": v.as_ref().map(|f| f.status),
            })
        })
        .collect();
    Ok(Json(
        json!({"id": id, "history": memory.has_history(), "versions": versions}),
    ))
}

#[derive(Deserialize)]
pub struct Restore {
    commit: String,
}

pub async fn memory_restore(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
    Json(b): Json<Restore>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let f = shared.env.memory(&store)?.restore(&id, &b.commit)?;
    Ok(Json(fact_json(&f)))
}

/// Keep a fact the gardener suggested archiving.
pub async fn memory_keep(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let memory = shared.env.memory(&store)?;
    let mut f = memory.get(&id)?;
    f.tags.retain(|t| t != "suggest-archive");
    memory.save(&f)?;
    Ok(Json(fact_json(&f)))
}

/// Say a fact is still true.
pub async fn memory_confirm(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let f = shared.env.memory(&store)?.confirm(&id)?;
    Ok(Json(fact_json(&f)))
}

#[derive(Deserialize)]
pub struct Settle {
    conflict: String,
    /// The fact that is right; none when they all are.
    keep: Option<String>,
}

/// Answer a clash between facts.
pub async fn memory_settle(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<Settle>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let archived = shared
        .env
        .memory(&store)?
        .settle(&b.conflict, b.keep.as_deref())?;
    Ok(Json(json!({"settled": b.conflict, "archived": archived})))
}

/// The export as it would be written, to look at before saving it.
pub async fn memory_export(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let memory = shared.env.memory(&store)?;
    let text = memory.export()?;
    let facts = text.lines().filter(|l| l.starts_with("- ")).count();
    let private = memory
        .all()?
        .iter()
        .filter(|f| f.status == Status::Active && f.privacy != forge_core::memory::Privacy::Shared)
        .count();
    Ok(Json(
        json!({"text": text, "facts": facts, "private_left_out": private}),
    ))
}

#[derive(Deserialize)]
pub struct DismissRule {
    text: String,
}

/// Stop suggesting a rule.
pub async fn dismiss_rule_suggestion(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<DismissRule>,
) -> ApiResult {
    require_local(&device)?;
    forge_core::rules::dismiss_suggestion(&shared.store()?, &b.text)?;
    Ok(Json(json!({"dismissed": b.text})))
}

/// Make a backup now (also used by the nightly one).
pub(crate) fn make_backup(shared: &Shared) -> anyhow::Result<forge_core::backup::Backup> {
    let store = shared.store()?;
    let memory = shared.env.memory(&store).ok();
    forge_core::backup::run(
        &store,
        &shared.env.config.backup,
        &shared.paths.data_dir,
        Some(&shared.paths.config),
        memory.as_ref().map(|m| m.dir.as_path()),
    )
}

pub async fn backups(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let cfg = &shared.env.config.backup;
    Ok(Json(json!({
        "dir": forge_core::backup::dir(cfg, &shared.paths.data_dir),
        "keep": cfg.keep,
        "cron": cfg.cron,
        "backups": forge_core::backup::list(cfg, &shared.paths.data_dir),
    })))
}

pub async fn backup_now(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let b = make_backup(&shared)?;
    Ok(Json(json!(b)))
}

#[derive(Deserialize, Default)]
pub struct InstallUpdate {
    #[serde(default)]
    now: bool,
}

/// Look for a new release now, instead of waiting for the daily check.
pub async fn check_update(State(shared): State<Arc<Shared>>) -> ApiResult {
    let found = crate::worker::check_for_update(&shared)
        .await
        .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
    Ok(Json(json!({
        "found": found,
        "version": forge_core::update::CURRENT_VERSION,
        "update_available": *shared.update.locked(),
        "checked": *shared.update_checked.locked(),
    })))
}

/// How an update started from the window is going. The window asks while
/// the service restarts; once this answers again with a new `version`, the
/// update is in.
pub async fn update_progress(State(shared): State<Arc<Shared>>) -> ApiResult {
    let data = &shared.paths.data_dir;
    let progress = forge_core::update::read_progress(data);
    // When it failed, the end of the log says more than the message.
    let log = progress
        .as_ref()
        .filter(|p| p.stage == forge_core::update::Stage::Failed)
        .and_then(|_| std::fs::read_to_string(data.join("update.log")).ok())
        .map(|text| {
            let lines: Vec<&str> = text.lines().collect();
            lines[lines.len().saturating_sub(15)..].join("\n")
        });
    Ok(Json(json!({
        "version": forge_core::update::CURRENT_VERSION,
        "progress": progress,
        "log": log.map(|l| shared.env.secrets.redact(&l)),
    })))
}

/// Install the newest release: starts `forge update`, which downloads it,
/// stops this service, swaps the programs and starts Forge again. The
/// window follows along with `GET /api/update/progress`.
pub async fn install_update(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    body: Option<Json<InstallUpdate>>,
) -> ApiResult {
    require_local(&device)?;
    let now = body.map(|b| b.0.now).unwrap_or_default();
    let running = shared.running.locked().len();
    if running > 0 && !now {
        return Err(crate::api::conflict(&format!(
            "{running} task(s) are running; wait for them or update now (they run again afterwards)"
        )));
    }
    let dir = forge_core::update::install_dir()?;
    let [forge, _, _] = forge_core::update::program_names();
    let to = shared.update.locked().as_ref().map(|u| u.version.clone());
    // Written now so the window never sees the last update's result.
    forge_core::update::write_progress(
        &shared.paths.data_dir,
        forge_core::update::Stage::Starting,
        to.as_deref(),
        "Starting the update",
    );
    // A fresh log, so a failure shows this attempt's steps only.
    let _ = std::fs::write(shared.paths.data_dir.join("update.log"), "");
    let mut args = vec!["update"];
    if now {
        args.push("--now");
    }
    if let Err(e) = forge_core::service::spawn_hidden(
        &dir.join(forge),
        &args,
        &shared.paths.data_dir.join("update.log"),
    ) {
        let msg = format!("{e:#}");
        forge_core::update::write_progress(
            &shared.paths.data_dir,
            forge_core::update::Stage::Failed,
            to.as_deref(),
            &msg,
        );
        return Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, msg));
    }
    Ok(Json(json!({"updating": true, "to": to})))
}

/// What Forge is using of this PC, live: the latest reading, the last ten
/// minutes, each running task's share, why queued tasks wait, and the
/// limits.
pub async fn resources(State(shared): State<Arc<Shared>>) -> ApiResult {
    let history: Vec<Value> = shared
        .readings
        .locked()
        .iter()
        .map(|r| {
            let gpu = r.gpus.iter().max_by_key(|g| g.vram_total_mb);
            json!({
                "at": r.at,
                "cpu": r.cpu_percent,
                "ram_used_mb": r.ram_used_mb,
                "vram_used_mb": gpu.map(|g| g.vram_used_mb),
                "gpu_util": gpu.and_then(|g| g.util_percent),
                "net_down_kbps": r.net_down_kbps,
                "net_up_kbps": r.net_up_kbps,
                "forge_ram_mb": r.forge.ram_mb,
                "model_ram_mb": r.model_server.ram_mb,
            })
        })
        .collect();
    let now = shared.reading();

    // Models the local model servers have loaded: what each task holds.
    let mut loaded: Vec<Value> = Vec::new();
    for b in shared
        .env
        .config
        .backends
        .iter()
        .filter(|b| b.is_local() && b.kind == forge_core::backend::BackendKind::Ollama)
    {
        let Ok(backend) = forge_core::backend::Backend::connect(b) else {
            continue;
        };
        if let Ok(Some(models)) = backend.loaded_models().await {
            for m in models {
                loaded.push(json!({
                    "backend": b.name,
                    "model": m.name,
                    "vram_mb": m.size_vram / 1_048_576,
                    "ram_mb": m.size.saturating_sub(m.size_vram) / 1_048_576,
                }));
            }
        }
    }
    let running: Vec<Value> = shared
        .running
        .locked()
        .values()
        .map(|(t, _)| {
            let t = t.snapshot();
            let model = loaded
                .iter()
                .find(|m| m["model"] == t.model.as_str() && m["backend"] == t.backend.as_str());
            json!({
                "task_id": t.task_id,
                "title": t.title,
                "backend": t.backend,
                "model": t.model,
                "started_at": t.started_at,
                "web_mb": t.web_mb,
                "vram_mb": model.map(|m| m["vram_mb"].clone()),
                "ram_mb": model.map(|m| m["ram_mb"].clone()),
            })
        })
        .collect();
    let reasons = shared.waiting_reasons.locked().clone();
    let store = shared.store()?;
    let mut waiting = Vec::new();
    for (id, why) in reasons {
        if let Some(t) = store.get_task(id)? {
            if matches!(
                t.status,
                forge_core::store::TaskStatus::Queued | forge_core::store::TaskStatus::HandedBack
            ) {
                waiting.push(json!({"task_id": id, "title": t.title, "why": why}));
            }
        }
    }
    Ok(Json(json!({
        "now": now,
        "history": history,
        "running": running,
        "loaded_models": loaded,
        "waiting": waiting,
        "limits": shared.env.config.limits,
    })))
}

#[derive(Deserialize)]
pub struct UsageRange {
    /// 1h, 6h, 24h, 7d or 30d.
    #[serde(default = "day")]
    range: String,
}

fn day() -> String {
    "24h".into()
}

/// This PC's use over a range, from the minutes kept: averages and peaks,
/// the highest each went and when, and the busiest hours of the day.
pub async fn resources_history(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<UsageRange>,
) -> ApiResult {
    let seconds = forge_core::usage::range_seconds(&q.range).ok_or_else(|| {
        ApiError(
            StatusCode::BAD_REQUEST,
            "range is one of 1h, 6h, 24h, 7d, 30d".into(),
        )
    })?;
    let o = forge_core::usage::over_time(&shared.store()?, chrono::Utc::now(), seconds, 240)?;
    Ok(Json(json!({"range": q.range, "over": o})))
}

#[derive(Deserialize)]
pub struct NoticesQuery {
    /// Only notifications after this one. Left out, none are returned:
    /// just the latest id, so nothing old pops up.
    after: Option<u64>,
    /// Set by the tray icon, so the window leaves notifying to it.
    #[serde(default)]
    tray: bool,
}

/// Notifications since `after`, oldest first.
pub async fn notices(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<NoticesQuery>,
) -> ApiResult {
    if q.tray {
        *shared.tray_seen.locked() = Some(std::time::Instant::now());
    }
    // The tray shows nothing when its notifications are turned off.
    let quiet = q.tray && !tray_notify(&shared.store()?)?;
    let list = shared.notices.locked();
    let latest = list.back().map_or(0, |n| n.id);
    let new: Vec<_> = match q.after {
        None => Vec::new(),
        // Turned off, the tray still gets a test you asked for.
        Some(after) => list
            .iter()
            .filter(|n| n.id > after && (!quiet || n.kind == "test"))
            .cloned()
            .collect(),
    };
    Ok(Json(json!({
        "latest": latest,
        "notices": new,
        "on_hold": *shared.on_hold.locked(),
        "running": shared.running.locked().len(),
        "stepping_aside": *shared.stepping_aside.locked(),
    })))
}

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

fn windows_state_words(s: &str) -> &'static str {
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

/// Why each queued task has not started, in plain words: the step or
/// parts it waits for (and what those wait on), or why there is no room
/// for it yet, as the worker last found.
pub(crate) fn queue_reasons(
    tasks: &[forge_core::store::Task],
    reasons: &std::collections::HashMap<i64, String>,
) -> std::collections::HashMap<i64, String> {
    use forge_core::store::TaskStatus;
    // By id: a linear search per lookup made this quadratic in the queue.
    let by_id: std::collections::HashMap<i64, &forge_core::store::Task> =
        tasks.iter().map(|t| (t.id, t)).collect();
    let find = |id: i64| by_id.get(&id).copied();
    let open = |id: &i64| {
        find(*id).is_some_and(|t| !matches!(t.status, TaskStatus::Done | TaskStatus::Cancelled))
    };
    let describe = |id: i64| -> String {
        let Some(t) = find(id) else {
            return format!("#{id}");
        };
        let state = match t.status {
            TaskStatus::Waiting if t.backend.as_deref() == Some("you") => {
                "yours to do: reply on it or press Mark done".to_string()
            }
            TaskStatus::Waiting => "waiting for you".to_string(),
            TaskStatus::Running | TaskStatus::Checking => "running".to_string(),
            TaskStatus::Queued | TaskStatus::HandedBack => match reasons.get(&t.id) {
                Some(r) => format!("queued: {r}"),
                None => "queued".to_string(),
            },
            TaskStatus::Failed => "failed".to_string(),
            TaskStatus::NeedsReview => "waiting for your review".to_string(),
            other => format!("{other:?}").to_lowercase(),
        };
        format!("#{id} \"{}\" ({state})", t.title.trim())
    };
    let mut out = std::collections::HashMap::new();
    for t in tasks
        .iter()
        .filter(|t| matches!(t.status, TaskStatus::Queued | TaskStatus::HandedBack))
    {
        let parts = tasks
            .iter()
            .filter(|c| c.parent_id == Some(t.id) && open(&c.id))
            .count();
        let before: Vec<String> = t
            .wait_for
            .iter()
            .chain(t.after_task.iter())
            .filter(|id| open(id) && find(**id).is_none_or(|c| c.parent_id != Some(t.id)))
            .map(|id| describe(*id))
            .collect();
        let why = if parts > 0 {
            format!("waits for its {parts} part(s) to finish, then puts them together")
        } else if !before.is_empty() {
            format!(
                "not waiting for the GPU: it waits for {} to finish first",
                before.join(", ")
            )
        } else if let Some(r) = reasons.get(&t.id) {
            r.clone()
        } else {
            "about to start: Forge checks for room every few seconds".to_string()
        };
        out.insert(t.id, why);
    }
    out
}

/// Everything in motion, for the activity map: one lane per place a model
/// runs, with what runs there now and what is queued for it; then what is
/// queued for wherever has room, what waits for you, and what just ended.
pub async fn activity(State(shared): State<Arc<Shared>>) -> ApiResult {
    use forge_core::store::TaskStatus;
    let store = shared.store()?;
    let running: Vec<crate::RunningTask> = shared
        .running
        .locked()
        .values()
        .map(|(t, _)| t.snapshot())
        .collect();
    let reasons = shared.waiting_reasons.locked().clone();
    let tasks = store.list_tasks(None)?;
    let brief = |t: &forge_core::store::Task| {
        json!({
            "id": t.id,
            "title": t.title,
            "project": t.project,
            "status": t.status,
            "backend": t.backend,
            "model": t.model,
            "epic_id": t.epic_id,
            "parent_id": t.parent_id,
            "updated_at": t.updated_at,
            "not_before": t.not_before,
            "away": t.away,
        })
    };
    let mut queued: Vec<&forge_core::store::Task> = tasks
        .iter()
        .filter(|t| matches!(t.status, TaskStatus::Queued | TaskStatus::HandedBack))
        .collect();
    queued.sort_by_key(|t| t.id);
    let why_queued = queue_reasons(&tasks, &reasons);
    let queued_json = |t: &forge_core::store::Task| {
        let mut v = brief(t);
        v["why"] = json!(why_queued.get(&t.id));
        v
    };
    let lanes: Vec<Value> = shared
        .env
        .config
        .backends
        .iter()
        .filter(|b| b.kind != forge_core::backend::BackendKind::Human)
        .map(|b| {
            let here: Vec<Value> = running
                .iter()
                .filter(|r| r.backend == b.name)
                .map(|r| {
                    let mut v = json!(r);
                    v["project"] =
                        json!(tasks.iter().find(|t| t.id == r.task_id).map(|t| &t.project));
                    v
                })
                .collect();
            json!({
                "name": b.name,
                "cloud": b.cloud,
                "local": b.is_local(),
                "agent": b.agent_url.is_some(),
                "running": here,
                "queued": queued
                    .iter()
                    .filter(|t| t.backend.as_deref() == Some(b.name.as_str()))
                    .map(|t| queued_json(t))
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    let named: std::collections::HashSet<&str> = shared
        .env
        .config
        .backends
        .iter()
        .map(|b| b.name.as_str())
        .collect();
    let anywhere: Vec<Value> = queued
        .iter()
        .filter(|t| {
            t.backend
                .as_deref()
                .is_none_or(|b| !named.contains(b) || b == "you")
        })
        .map(|t| queued_json(t))
        .collect();
    let waiting: Vec<Value> = tasks
        .iter()
        .filter(|t| t.status == TaskStatus::Waiting)
        .map(|t| {
            let mut v = brief(t);
            v["why"] = json!(forge_core::waiting::for_task(&store, t).ok().flatten());
            v
        })
        .collect();
    let since = chrono::Utc::now() - chrono::Duration::hours(24);
    let mut ended: Vec<&forge_core::store::Task> = tasks
        .iter()
        .filter(|t| {
            matches!(
                t.status,
                TaskStatus::Done
                    | TaskStatus::Failed
                    | TaskStatus::NeedsReview
                    | TaskStatus::Cancelled
            ) && t.updated_at > since
        })
        .collect();
    ended.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
    Ok(Json(json!({
        "lanes": lanes,
        "queued": anywhere,
        "waiting": waiting,
        "ended": ended.into_iter().take(12).map(brief).collect::<Vec<_>>(),
        "approvals": store.list_approvals(Some(forge_core::store::ApprovalStatus::Pending))?.len(),
    })))
}

#[derive(Deserialize)]
pub struct SessionsQuery {
    /// How many days back; 30 if left out.
    days: Option<i64>,
}

/// Your Claude Code and Codex sessions on this PC, with what each would
/// cost at API prices, in your currency too.
pub async fn sessions(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<SessionsQuery>,
) -> ApiResult {
    let days = q.days.unwrap_or(30).clamp(1, 365);
    let since = chrono::Utc::now() - chrono::Duration::days(days);
    let cfg = shared.env.config.clone();
    let costs = forge_core::costs::effective(&shared.store()?, &cfg.costs)?;
    let (list, claude, codex) = tokio::task::spawn_blocking(move || {
        (
            forge_core::sessions::scan(&cfg.sessions, &cfg.cloud, since),
            forge_core::sessions::claude_dirs(&cfg.sessions),
            forge_core::sessions::codex_dirs(&cfg.sessions),
        )
    })
    .await
    .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let zone = forge_core::everyday::local_zone(shared.env.config.timezone.as_deref());
    let total = |tool: &str| -> f64 {
        list.iter()
            .filter(|s| s.tool == tool)
            .map(|s| s.cost_usd)
            .sum::<f64>()
            + 0.0
    };
    let (cc, cx) = (total("claude-code"), total("codex"));
    let mut unpriced: Vec<String> = list
        .iter()
        .flat_map(|s| s.models.iter())
        .filter(|u| u.cost_usd.is_none())
        .map(|u| u.model.clone())
        .collect();
    unpriced.sort();
    unpriced.dedup();
    Ok(Json(json!({
        "since": since,
        "days": days,
        "daily": forge_core::sessions::by_day(&list, zone),
        "totals": {
            "claude_code_usd": cc,
            "codex_usd": cx,
            "sessions": list.len(),
            "tokens": list.iter().map(|s| s.tokens()).sum::<u64>(),
        },
        "currency": costs.currency,
        "per_usd": costs.per_usd,
        "unpriced": unpriced,
        "looked_in": {"claude_code": claude, "codex": codex},
        "off": shared.env.config.sessions.off,
        "sessions": list.into_iter().take(200).collect::<Vec<_>>(),
    })))
}

/// Tools that tasks can reach beyond Forge's own: MCP servers, coding
/// agents to hand work to, and the local model that gives a second opinion
/// on approvals.
pub async fn task_tools(State(shared): State<Arc<Shared>>) -> ApiResult {
    let cfg = &shared.env.config;
    let mut profiles = cfg.profiles.clone();
    for p in forge_core::permissions::builtin_profiles() {
        if !profiles.iter().any(|c| c.name == p.name) {
            profiles.push(p);
        }
    }
    let mcp_profiles: Vec<Value> = profiles
        .iter()
        .filter(|p| p.mcp != forge_core::permissions::Mode::Off)
        .map(|p| json!({"name": p.name, "mode": p.mcp}))
        .collect();
    let servers: Vec<Value> = cfg
        .mcp_servers
        .iter()
        .map(|s| {
            json!({
                "name": s.name,
                "command": std::iter::once(s.command.clone()).chain(s.args.iter().cloned()).collect::<Vec<_>>().join(" "),
                "tools": s.tools,
                "read_only": s.read_only,
                "trusted": s.trusted,
                "disabled": s.disabled,
            })
        })
        .collect();
    let configured = !cfg.delegates.is_empty();
    let delegates: Vec<Value> = forge_core::tools::DelegateConfig::available(&cfg.delegates)
        .iter()
        .map(|d| json!({"name": d.name, "command": d.command, "found": !configured}))
        .collect();
    let screen = cfg
        .screen
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty());
    Ok(Json(json!({
        "mcp_servers": servers,
        "mcp_profiles": mcp_profiles,
        "delegates": delegates,
        "screen_model": screen,
        "screen_backend": cfg.screen.backend,
        "web_search": {
            "provider": cfg.search.provider,
            "key": shared.env.secrets.resolve_reference(&cfg.search.api_key).is_ok(),
        },
    })))
}

/// Start one MCP server, list its tools, and stop it again.
pub async fn check_mcp_server(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let cfg = shared
        .env
        .config
        .mcp_servers
        .iter()
        .find(|s| s.name == name)
        .ok_or_else(|| {
            ApiError(
                StatusCode::NOT_FOUND,
                format!("no MCP server called {name}"),
            )
        })?
        .clone();
    let server = forge_core::mcp_client::McpServer::start(&cfg, &shared.env.secrets)
        .await
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    let tools = server.tools(&cfg).await;
    server.stop().await;
    let tools = tools.map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(Json(json!({
        "tools": tools
            .iter()
            .map(|t| json!({
                "name": t.tool,
                "about": t.spec.description,
                "read_only": t.read_only,
            }))
            .collect::<Vec<_>>(),
    })))
}

// ---------- Inbox ----------

/// Setting that remembers which finished tasks you have read, as task id →
/// the time it was read. A task that finishes again after that shows again.
const INBOX_READ: &str = "inbox_read";
/// How far back the Inbox looks for results to read.
const TO_READ_DAYS: i64 = 3;
/// At most this many results to read.
const TO_READ_MAX: usize = 15;

fn read_marks(
    store: &forge_core::Store,
) -> anyhow::Result<std::collections::HashMap<i64, chrono::DateTime<chrono::Utc>>> {
    Ok(match store.get_setting(INBOX_READ)? {
        Some(Value::Object(m)) => m
            .into_iter()
            .filter_map(|(k, v)| {
                let id = k.parse().ok()?;
                let at = v.as_str()?.parse().ok()?;
                Some((id, at))
            })
            .collect(),
        _ => Default::default(),
    })
}

/// Tasks that finished in the last few days and that you have not opened
/// or filed away since: the Inbox's "To read". Steps of a split task and
/// of an epic are left out; their parent or epic says how it went.
pub fn to_read(
    store: &forge_core::Store,
    tasks: &[forge_core::store::Task],
) -> anyhow::Result<Vec<Value>> {
    use forge_core::store::TaskStatus;
    let marks = read_marks(store)?;
    let since = chrono::Utc::now() - chrono::Duration::days(TO_READ_DAYS);
    let mut out: Vec<&forge_core::store::Task> = tasks
        .iter()
        .filter(|t| {
            matches!(
                t.status,
                TaskStatus::Done | TaskStatus::Failed | TaskStatus::NeedsReview
            ) && t.parent_id.is_none()
                && t.epic_id.is_none()
                && t.updated_at > since
                && !matches!(marks.get(&t.id), Some(read) if *read >= t.updated_at)
        })
        .collect();
    out.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
    Ok(out
        .into_iter()
        .take(TO_READ_MAX)
        .map(|t| {
            json!({
                "id": t.id,
                "title": t.title,
                "project": t.project,
                "status": t.status,
                "updated_at": t.updated_at,
            })
        })
        .collect())
}

#[derive(Deserialize)]
pub struct InboxRead {
    pub ids: Vec<i64>,
}

/// Mark results as read: they leave the Inbox's "To read" until they finish
/// again. Marks older than the Inbox looks back are dropped.
pub async fn inbox_read(State(shared): State<Arc<Shared>>, Json(b): Json<InboxRead>) -> ApiResult {
    mark_read(&shared, &b.ids)?;
    Ok(Json(json!({ "read": b.ids })))
}

pub fn mark_read(shared: &Shared, ids: &[i64]) -> anyhow::Result<()> {
    let store = shared.store()?;
    let now = chrono::Utc::now();
    let keep_after = now - chrono::Duration::days(TO_READ_DAYS + 1);
    let mut marks = read_marks(&store)?;
    marks.retain(|_, at| *at > keep_after);
    for id in ids {
        marks.insert(*id, now);
    }
    let map: serde_json::Map<String, Value> = marks
        .into_iter()
        .map(|(id, at)| (id.to_string(), json!(at)))
        .collect();
    store.set_setting(INBOX_READ, &Value::Object(map))?;
    Ok(())
}

/// This version's part of CHANGELOG.md, for Settings › Updates.
const CHANGELOG: &str = include_str!("../../../CHANGELOG.md");

pub fn changelog_for(version: &str) -> String {
    let mut out = Vec::new();
    let mut on = false;
    for line in CHANGELOG.lines() {
        if let Some(head) = line.strip_prefix("## ") {
            on = head.split_whitespace().next() == Some(version);
            continue;
        }
        if on {
            out.push(line);
        }
    }
    out.join("\n").trim().to_string()
}

pub async fn changelog() -> ApiResult {
    let v = forge_core::update::CURRENT_VERSION;
    Ok(Json(json!({"version": v, "notes": changelog_for(v)})))
}
