//! What the PC is using now and over time, and the notices Forge sent.

use super::*;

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
            .filter(|n| n.id > after && n.pops && (!quiet || n.kind == "test"))
            .cloned()
            .collect(),
    };
    Ok(Json(json!({
        "latest": latest,
        "notices": new,
        "on_hold": *shared.on_hold.locked(),
        "running": shared.running.locked().len(),
        "stepping_aside": *shared.stepping_aside.locked(),
        // The bench round now running, for the tray's Stop.
        "bench_batch": shared
            .store()
            .ok()
            .and_then(|st| forge_core::bench::rounds(&st).ok())
            .and_then(|r| r.into_iter().find(|r| !r.done()))
            .map(|r| r.batch),
    })))
}
