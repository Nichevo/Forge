//! Room on a PC for a model: memory, GPU, and whether it fits.

use super::*;

/// May this task start on `backend` now? Checks the per-backend slots,
/// the overall `[limits]` and, for a GPU on this PC, whether the model fits
/// in VRAM without spilling into system RAM. `Err` says why it waits.
pub(super) async fn check_room(
    shared: &Shared,
    backend: &Backend,
    model: &str,
) -> Result<(), String> {
    let config = &shared.env.config;
    let (busy, total) = {
        let running = shared.running.locked();
        // A task waiting for your answer gives up its place.
        let running: Vec<&RunningTask> = running
            .values()
            .map(|(t, _)| t)
            .filter(|t| !t.waiting)
            .collect();
        let busy = running
            .iter()
            .filter(|t| t.backend == backend.name())
            .count();
        // With automatic placement each PC has its own GPU: tasks on another
        // PC do not count against this PC's max_running, and a task for
        // another PC is limited by that PC's max_parallel and free VRAM.
        let total = if !config.placement.auto {
            running.len()
        } else if backend.config().is_local() {
            running
                .iter()
                .filter(|t| config.find(&t.backend).is_none_or(|b| b.is_local()))
                .count()
        } else {
            0
        };
        (busy, total)
    };
    // What is running now, so a wait names what it waits for.
    let running_now = {
        let running = shared.running.locked();
        let mut list: Vec<String> = running
            .values()
            .map(|(t, _)| {
                format!(
                    "#{} \"{}\" with {} on {}",
                    t.task_id, t.title, t.model, t.backend
                )
            })
            .collect();
        list.sort();
        list
    };
    let frees = |why: String| -> String {
        if running_now.is_empty() {
            why
        } else {
            format!(
                "{why}. Running now: {}; it can start when that finishes",
                running_now.join(", ")
            )
        }
    };
    let limit = backend.config().max_parallel.unwrap_or(1).max(1) as usize;
    if busy >= limit {
        return Err(frees(format!(
            "waits for {model}: {} is busy ({busy} of {limit} at a time; max_parallel in forge.toml)",
            backend.name()
        )));
    }
    let cfg = backend.config();
    let local_gpu = cfg.is_local() && cfg.kind == BackendKind::Ollama;
    let mut need = forge_core::resources::Need {
        local_gpu,
        ..Default::default()
    };
    if cfg.kind == BackendKind::Ollama {
        if let Ok(Some(loaded)) = backend.loaded_models().await {
            // A waiting task's model may be unloaded to make room.
            let in_use: Vec<String> = shared
                .running
                .locked()
                .values()
                .filter(|(t, _)| t.backend == backend.name() && !t.waiting)
                .map(|(t, _)| t.model.clone())
                .collect();
            need.loaded = loaded.iter().any(|m| m.name == model);
            need.idle_models_mb = loaded
                .iter()
                .filter(|m| !in_use.contains(&m.name))
                .map(|m| m.size_vram / 1_048_576)
                .sum();
        }
        need.model_mb = backend
            .list_models()
            .await
            .ok()
            .and_then(|ms| ms.into_iter().find(|m| m.name == model))
            .and_then(|m| m.size_bytes)
            .map(|b| b / 1_048_576);
    }
    let aside = shared.stepping_aside.locked().clone();
    if let Some(why) = aside {
        return Err(frees(format!(
            "waits for {model} on {}: Forge is stepping aside: {why}",
            backend.name()
        )));
    }
    // Just started: the first reading of this PC comes within moments.
    // Without one nothing can tell whether the model fits next to what
    // else is on the GPU (a task resumed after an update once loaded a
    // 22 GB model next to another app's 10 GB that way), so wait for it.
    let mut reading = shared.reading();
    if reading.is_none() && local_gpu {
        for _ in 0..25 {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            reading = shared.reading();
            if reading.is_some() {
                break;
            }
        }
    }
    if let Some(r) = &reading {
        forge_core::resources::may_start(r, &shared.env.config.limits, total, &need)
            .map_err(|why| frees(format!("waits for {model} on {}: {why}", backend.name())))?;
    } else if local_gpu {
        return Err(format!(
            "waits for {model} on {}: Forge has only just started and is taking its first reading of this PC",
            backend.name()
        ));
    } else if total >= shared.env.config.limits.max_running.max(1) {
        return Err(frees(format!(
            "waits for {model} on {}: another task is running",
            backend.name()
        )));
    }
    // A GPU on another PC: ask its agent whether the model fits.
    if !cfg.is_local() && cfg.agent_url.is_some() && cfg.kind == BackendKind::Ollama && !need.loaded
    {
        let free_mb = forge_core::agent::report(cfg, &shared.env.secrets)
            .await
            .ok()
            .flatten()
            .and_then(|r| r.free_vram_mb());
        if busy > 0 && !fits(need.model_mb, free_mb) {
            return Err(format!(
                "the model does not fit in {}'s free VRAM",
                cfg.name
            ));
        }
    }
    Ok(())
}

/// A model fits if its size plus a fifth for context fits in free VRAM.
/// Unknown sizes do not start alongside another task.
pub(crate) fn fits(model_mb: Option<u64>, free_mb: Option<u64>) -> bool {
    match (model_mb, free_mb) {
        (Some(m), Some(f)) => m + m / 5 <= f,
        _ => false,
    }
}
