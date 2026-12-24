//! What the PC is using now and over time, and the notices Forge sent.

use super::*;

#[derive(Deserialize)]
pub struct RecentRange {
    /// How many minutes of readings: 10 to 120.
    #[serde(default = "ten")]
    minutes: i64,
}

fn ten() -> i64 {
    10
}

/// Most points sent for the recent charts; longer spans are thinned by
/// taking the highest reading in each step, so peaks still show.
const RECENT_POINTS: usize = 300;

/// What Forge is using of this PC, live: the latest reading, the last ten
/// minutes (or up to two hours), each running task's share, who is using
/// the GPU, why queued tasks wait, and the limits.
pub async fn resources(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<RecentRange>,
) -> ApiResult {
    let minutes = q.minutes.clamp(5, 120);
    let from = chrono::Utc::now() - chrono::Duration::minutes(minutes);
    let recent: Vec<forge_core::resources::Reading> = shared
        .readings
        .locked()
        .iter()
        .filter(|r| r.at >= from)
        .cloned()
        .collect();
    let step = recent.len().div_ceil(RECENT_POINTS).max(1);
    let top = |v: Vec<Option<f64>>| v.into_iter().flatten().reduce(f64::max);
    let history: Vec<Value> = recent
        .chunks(step)
        .map(|c| {
            let gpu = |r: &forge_core::resources::Reading| r.gpus.iter().max_by_key(|g| g.vram_total_mb).cloned();
            let last = &c[c.len() - 1];
            json!({
                "at": last.at,
                "cpu": top(c.iter().map(|r| Some(r.cpu_percent as f64)).collect()),
                "ram_used_mb": top(c.iter().map(|r| Some(r.ram_used_mb as f64)).collect()),
                "vram_used_mb": top(c.iter().map(|r| gpu(r).map(|g| g.vram_used_mb as f64)).collect()),
                "gpu_util": top(c.iter().map(|r| gpu(r).and_then(|g| g.util_percent).map(f64::from)).collect()),
                "power_w": top(c.iter().map(|r| gpu(r).and_then(|g| g.power_w)).collect()),
                "net_down_kbps": top(c.iter().map(|r| Some(r.net_down_kbps)).collect()),
                "net_up_kbps": top(c.iter().map(|r| Some(r.net_up_kbps)).collect()),
                "forge_ram_mb": top(c.iter().map(|r| Some(r.forge.ram_mb as f64)).collect()),
                "model_ram_mb": top(c.iter().map(|r| Some(r.model_server.ram_mb as f64)).collect()),
            })
        })
        .collect();
    // Who used models in that time, and the problems, for the charts.
    let store = shared.store()?;
    let names = store.caller_names()?;
    let who: Vec<Value> = super::all_runs(&shared, from)?
        .into_iter()
        .filter(|r| r.ended_at >= from)
        .map(|r| {
            let n = forge_core::ai_use::app_name(&r.app, &names);
            json!({"app": r.app, "name": n, "color": forge_core::ai_use::app_color(&r.app, &n), "model": r.model,
                   "start": r.started_at, "end": r.ended_at, "running": r.outcome == "running"})
        })
        .collect();
    let marks: Vec<Value> = store
        .ai_events_since(from)?
        .into_iter()
        .map(|e| json!({"at": e.at, "kind": e.kind, "words": forge_core::ai_use::kind_words(&e.kind), "summary": e.summary}))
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
                    "expires_at": m.expires_at,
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
    let gpu_now = gpu_now(&shared, &running, &loaded, now.as_ref(), &names);
    Ok(Json(json!({
        "now": now,
        "minutes": minutes,
        "since": from,
        "history": history,
        // Web searches a minute at a time over the same range.
        "searches": forge_core::web_searches::slots(&shared.store()?, from, chrono::Utc::now(), 60)?,
        // Forge tasks running, a minute at a time.
        "tasks_going": forge_core::usage::runs_going(&shared.store()?, from, chrono::Utc::now(), 60)?,
        "who": who,
        "marks": marks,
        "gpu_now": gpu_now,
        "running": running,
        "loaded_models": loaded,
        "waiting": waiting,
        "limits": shared.env.config.limits,
    })))
}

/// An app is idle once it has done no work for this long, though it may
/// still be connected to Ollama.
const IDLE_SECS: i64 = 60;

/// Using the GPU right now: Forge's tasks, other apps at work or connected
/// but idle, models that only sit loaded (and when Ollama lets them go),
/// and VRAM held by other programs.
fn gpu_now(
    shared: &Shared,
    running: &[Value],
    loaded: &[Value],
    now: Option<&forge_core::resources::Reading>,
    names: &std::collections::BTreeMap<String, String>,
) -> Vec<Value> {
    let at = chrono::Utc::now();
    let mut out: Vec<Value> = Vec::new();
    for r in running {
        out.push(json!({"app": "forge", "name": "Forge", "color": forge_core::ai_use::app_color("forge", "Forge"),
            "detail": format!("task #{} {}", r["task_id"], r["title"].as_str().unwrap_or("")), "model": r["model"], "where": r["backend"],
            "since": r["started_at"], "vram_mb": r["vram_mb"], "task_id": r["task_id"], "state": "working"}));
    }
    for r in shared.ai_now.locked().runs.iter() {
        let n = forge_core::ai_use::app_name(&r.app, names);
        // Ollama runs end a minute after the app's last work; until then
        // the app is connected but idle. InvokeAI's queue items are at work
        // while they run.
        let idle = r.source == "Ollama" && (at - r.ended_at).num_seconds() > IDLE_SECS;
        let model_vram = |m: &str| {
            loaded
                .iter()
                .find(|l| l["model"] == m)
                .map(|l| l["vram_mb"].clone())
        };
        out.push(json!({"app": r.app, "name": n, "color": forge_core::ai_use::app_color(&r.app, &n), "detail": r.what,
            "model": r.model, "where": r.source, "since": r.started_at,
            "state": if idle { "idle" } else { "working" },
            "last_work": idle.then_some(r.ended_at),
            "vram_mb": r.model.split(", ").find_map(model_vram)}));
    }
    // Apps whose own AI log shows them at work, unless Forge already
    // shows the program behind it.
    {
        let now = shared.ai_now.locked();
        for (r, _) in &now.log_busy {
            let shown = out.iter_mut().find(|g| {
                g["app"]
                    .as_str()
                    .is_some_and(|a| now.log_links.get(a) == Some(&r.app))
            });
            if let Some(g) = shown {
                g["state"] = json!("working");
                g["detail"] = json!(r.what);
                continue;
            }
            let n = forge_core::ai_use::app_name(&r.app, names);
            out.push(json!({"app": r.app, "name": n, "color": forge_core::ai_use::app_color(&r.app, &n), "detail": r.what,
                "model": r.model, "where": r.source, "since": r.started_at, "state": "working",
                "vram_mb": r.model.split(", ").find_map(|m| loaded.iter().find(|l| l["model"] == m).map(|l| l["vram_mb"].clone()))}));
        }
    }
    // The models someone is at work on right now.
    let busy: Vec<String> = out
        .iter()
        .filter(|g| g["state"] == "working")
        .filter_map(|g| g["model"].as_str())
        .flat_map(|x| x.split(", ").map(String::from))
        .collect();
    for m in loaded {
        let name = m["model"].as_str().unwrap_or("");
        if busy.iter().any(|b| b == name) {
            continue;
        }
        // A running Forge task would only load it again.
        let can_free = !running.iter().any(|r| r["model"] == name);
        let uses = |g: &Value| {
            g["model"]
                .as_str()
                .is_some_and(|x| x.split(", ").any(|y| y == name))
        };
        // The idle app that last used it shows it on its own row.
        if let Some(g) = out.iter_mut().find(|g| g["state"] == "idle" && uses(g)) {
            g["state"] = json!("loaded");
            g["model"] = json!(name);
            g["where"] = m["backend"].clone();
            g["vram_mb"] = m["vram_mb"].clone();
            g["expires_at"] = m["expires_at"].clone();
            g["can_free"] = json!(can_free);
            continue;
        }
        out.push(json!({"app": "", "name": "", "detail": "", "model": name, "where": m["backend"], "vram_mb": m["vram_mb"],
            "state": "loaded", "expires_at": m["expires_at"], "can_free": can_free}));
    }
    // VRAM held by other programs, where Windows names them, and what is
    // left over that nobody can be named for.
    if let Some(r) = now {
        let gpu = r.gpus.iter().max_by_key(|g| g.vram_total_mb);
        let mut named: u64 = 0;
        for a in r
            .others
            .top
            .iter()
            .filter(|a| a.vram_mb.unwrap_or(0) >= 500)
        {
            let v = a.vram_mb.unwrap_or(0);
            named += v;
            out.push(
                json!({"app": "", "name": a.name, "detail": "", "model": "", "where": "",
                "vram_mb": v, "state": "program"}),
            );
        }
        if let Some(g) = gpu {
            let models: u64 = loaded.iter().filter_map(|m| m["vram_mb"].as_u64()).sum();
            let rest = g.vram_used_mb.saturating_sub(models + named);
            if rest >= 2048 {
                out.push(
                    json!({"app": "", "name": "", "detail": "", "model": "", "where": "",
                    "vram_mb": rest, "state": "unnamed"}),
                );
            }
        }
    }
    out
}

#[derive(Deserialize)]
pub struct FreeModel {
    backend: String,
    model: String,
}

/// Unload a model that only sits loaded, to give its VRAM back now rather
/// than when Ollama's keep-alive runs out.
pub async fn free_model(State(shared): State<Arc<Shared>>, Json(b): Json<FreeModel>) -> ApiResult {
    let in_use = shared.running.locked().values().any(|(t, _)| {
        let t = t.snapshot();
        t.model == b.model && t.backend == b.backend
    });
    if in_use {
        return Err(ApiError(
            StatusCode::CONFLICT,
            format!(
                "A running Forge task uses {}; stop the task first, or wait for it to finish.",
                b.model
            ),
        ));
    }
    let Some(cfg) = shared
        .env
        .config
        .backends
        .iter()
        .find(|x| x.name == b.backend && x.is_local())
    else {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            format!(
                "There is no model server called '{}' on this PC.",
                b.backend
            ),
        ));
    };
    let backend = forge_core::backend::Backend::connect(cfg)
        .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
    backend.unload(&b.model).await.map_err(|e| {
        ApiError(
            StatusCode::BAD_GATEWAY,
            format!("Could not unload {}: {e:#}. Is Ollama running?", b.model),
        )
    })?;
    Ok(Json(json!({"freed": b.model})))
}

#[derive(Deserialize)]
pub struct UsageRange {
    /// 1h, 6h, 24h, 7d or 30d.
    #[serde(default = "day")]
    range: String,
}

pub(super) fn day() -> String {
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
    let store = shared.store()?;
    let o = forge_core::usage::over_time(&store, chrono::Utc::now(), seconds, 240)?;
    // Web searches in the same steps as the chart's points.
    let searches = forge_core::web_searches::slots(&store, o.since, o.until, o.step_s)?;
    Ok(Json(
        json!({"range": q.range, "over": o, "searches": searches}),
    ))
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
    let needs_you = needs_you(&shared.store()?).unwrap_or(0);
    let tray_ask = if q.tray { take_tray_ask() } else { None };
    let list = shared.notices.locked();
    let latest = list.back().map_or(0, |n| n.id);
    let new: Vec<_> = match q.after {
        None => Vec::new(),
        // Turned off, the tray still gets a test you asked for.
        Some(after) => list
            .iter()
            .filter(|n| n.id > after && n.pops && (!quiet || n.kind == "test"))
            .cloned()
            .collect(),
    };
    Ok(Json(json!({
        "latest": latest,
        "notices": new,
        "on_hold": *shared.on_hold.locked(),
        "pause_all": crate::pause_all_api::status(&shared),
        "running": shared.running.locked().len(),
        // Tasks waiting for you, approvals and epic plans to OK, for the
        // tray icon's dot.
        "needs_you": needs_you,
        "stepping_aside": *shared.stepping_aside.locked(),
        // What minimizing the window does, and an ask from the window to
        // open or close the mini view (only the tray takes it).
        "window": WindowPrefs::load(&shared.store()?).for_tray(),
        "tray_ask": tray_ask,
        // The bench round now running, for the tray's Stop.
        "bench_batch": shared
            .store()
            .ok()
            .and_then(|st| forge_core::bench::rounds(&st).ok())
            .and_then(|r| r.into_iter().find(|r| !r.done()))
            .map(|r| r.batch),
    })))
}

/// Commands tasks run in the background, running or ended in the last day,
/// with each task's title.
pub async fn background_commands(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let jobs: Vec<Value> = forge_core::background::list()
        .into_iter()
        .map(|j| {
            let title = j
                .task_id
                .and_then(|id| store.get_task(id).ok().flatten())
                .map(|t| t.title)
                .unwrap_or_default();
            let mut v = serde_json::to_value(&j).unwrap_or_default();
            v["seconds"] = json!(j.seconds());
            v["task_title"] = json!(title);
            v
        })
        .collect();
    Ok(Json(json!({ "commands": jobs })))
}

/// Stop a background command and the programs it started.
pub async fn stop_background_command(Path(id): Path<u64>) -> ApiResult {
    if !forge_core::background::stop(id, "you stopped it") {
        return Err(
            anyhow::anyhow!("Command #{id} is not running any more; refresh the list").into(),
        );
    }
    Ok(Json(json!({"ok": true})))
}

/// How many things wait for you: tasks waiting on an answer, actions to
/// approve, epic plans to OK and outside tools waiting for you.
pub(crate) fn needs_you(store: &forge_core::store::Store) -> anyhow::Result<usize> {
    let waiting = store
        .tasks_with_status(forge_core::store::TaskStatus::Waiting)?
        .len();
    let approvals = store
        .list_approvals(Some(forge_core::store::ApprovalStatus::Pending))?
        .len();
    let plans = store
        .list_epics()?
        .iter()
        .filter(|e| !e.archived && e.stage == "review" && e.proposal.is_some())
        .count();
    Ok(waiting + approvals + plans + crate::outside_api::waiting())
}
