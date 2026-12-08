//! Stepping aside for your programs, and sampling what Forge uses.

use super::*;

/// While Forge steps aside: tell you once, and when every running task has
/// paused, unload Forge's models so their VRAM is free for you.
pub(crate) async fn watch_stepping_aside(shared: Arc<Shared>) {
    let mut told = false;
    let mut unloaded = false;
    loop {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let why = shared.stepping_aside.locked().clone();
        let Some(why) = why else {
            if told {
                shared.wake.notify_one();
            }
            told = false;
            unloaded = false;
            continue;
        };
        if !told {
            told = true;
            forge_core::log_err!("stepping aside: {why}");
        }
        let all_paused = shared
            .running
            .locked()
            .values()
            .all(|(t, _)| t.paused.is_some());
        if !unloaded && all_paused && shared.env.config.limits.unload_when_stepping_aside {
            unloaded = true;
            // Only Forge's own models: one another app is using (the model
            // you have open in Open WebUI, say) stays loaded for it.
            let keep = models_others_use(&shared);
            for b in shared
                .env
                .config
                .backends
                .iter()
                .filter(|b| b.is_local() && b.kind == BackendKind::Ollama)
            {
                if let Ok(backend) = Backend::connect(b) {
                    match backend.unload_own(&keep).await {
                        Ok(gone) if !gone.is_empty() => forge_core::log_err!(
                            "unloaded Forge's {} from {} to step aside",
                            gone.join(", "),
                            b.name
                        ),
                        Ok(_) => {}
                        Err(e) => {
                            forge_core::log_err!("could not unload models from {}: {e:#}", b.name)
                        }
                    }
                }
            }
        }
    }
}

/// Models other apps on this PC have used through Ollama lately.
fn models_others_use(shared: &Shared) -> Vec<String> {
    shared
        .ai_now
        .locked()
        .runs
        .iter()
        .filter(|r| r.source == "Ollama")
        .chain(
            shared
                .ai_now
                .locked()
                .log_busy
                .iter()
                .map(|(r, _)| r)
                .filter(|r| r.source == "Ollama"),
        )
        .flat_map(|r| r.model.split(", ").map(str::to_string).collect::<Vec<_>>())
        .filter(|m| !m.is_empty())
        .collect()
}

/// Readings in a row (two seconds apart) a busy CPU or GPU must keep up
/// before Forge steps aside for it: a moment's spike (a page loading, a
/// model warming up, a quick question in another app) is not a reason.
const BUSY_HITS: u32 = 10;

/// When the GPU is busy with another app's model work that Forge can name
/// (Open WebUI through Ollama, InvokeAI), say so instead of "something
/// else".
fn name_gpu_users(shared: &Shared, a: &forge_core::resources::AsideWhy) -> String {
    if !a.gpu_busy || !a.why.starts_with("something else") {
        return a.why.clone();
    }
    let recent = Utc::now() - chrono::Duration::seconds(15);
    let runs: Vec<forge_core::ai_use::AiRun> = shared
        .ai_now
        .locked()
        .runs
        .iter()
        .filter(|r| r.app != forge_core::ai_use::tracker::UNKNOWN_GPU && r.ended_at >= recent)
        .cloned()
        .collect();
    let mut runs = runs;
    runs.extend(
        shared
            .ai_now
            .locked()
            .log_busy
            .iter()
            .map(|(r, _)| r.clone()),
    );
    if runs.is_empty() {
        return a.why.clone();
    }
    let names = shared
        .store()
        .and_then(|s| s.caller_names())
        .unwrap_or_default();
    let mut who: Vec<String> = Vec::new();
    for r in &runs {
        let n = forge_core::ai_use::app_name(&r.app, &names);
        let n = if r.model.is_empty() {
            n
        } else {
            format!("{n} ({})", r.model)
        };
        if !who.contains(&n) {
            who.push(n);
        }
    }
    let rest = a
        .why
        .strip_prefix("something else")
        .unwrap_or(&a.why)
        .to_string();
    format!("{}{rest}", who.join(" and "))
}

/// An app whose own AI activity log shows it at work, when you let Forge
/// step aside for it: a firm reason, even while Forge itself is using the
/// GPU (when a busy GPU can't tell who is at work).
fn log_aside(shared: &Shared) -> Option<forge_core::resources::AsideWhy> {
    let now = Utc::now();
    let busy = shared.ai_now.locked().log_busy.clone();
    let (r, _) = busy.iter().find(|(r, step)| {
        *step && (now - r.ended_at).num_seconds() < crate::worker::LOG_BUSY_SECS
    })?;
    let name = forge_core::ai_use::app_name(&r.app, &Default::default());
    Some(forge_core::resources::AsideWhy {
        why: format!(
            "{name} is at work with {} (seen in its AI activity log)",
            r.model
        ),
        firm: true,
        gpu_busy: false,
    })
}

/// Take a reading of this PC every two seconds, for the limits and the
/// window. Runs on its own thread: GPU and process readings block.
pub(crate) fn start_sampler(shared: Arc<Shared>) {
    let data_dir = shared.paths.data_dir.clone();
    let _ = std::thread::Builder::new()
        .name("forge-sampler".into())
        .spawn(move || {
            let mut sampler = forge_core::resources::Sampler::new(&data_dir);
            // Hits and clear readings in a row, so Forge neither jumps at a
            // moment's spike nor carries on the moment it dips.
            let (mut hits, mut clear) = (0u32, 0u32);
            // Readings since the last minute was kept (This PC > Over time).
            let mut minute: Vec<forge_core::resources::Reading> = Vec::new();
            loop {
                let limits = &shared.env.config.limits;
                let mut list = limits.step_aside_for.clone();
                list.extend(shared.step_aside_list.locked().iter().cloned());
                let mut r = sampler.read(&list, limits.lower_model_priority);
                let mut never = limits.never_step_aside_for.clone();
                never.extend(shared.never_aside_list.locked().iter().cloned());
                forge_core::aside::ignore(&mut r, &never);
                // Forge's own model calls outside tasks (scores, the
                // variety map, quick chat) busy the GPU too: not a reason to
                // step aside from itself.
                let generating = shared
                    .running
                    .locked()
                    .values()
                    .any(|(t, _)| t.paused.is_none())
                    || forge_core::backend::own_model_work(Duration::from_secs(6));
                let why = match (r.step_aside_why(limits, generating), log_aside(&shared)) {
                    (Some(a), _) if a.firm => Some(a),
                    (_, Some(l)) if limits.step_aside => Some(l),
                    (w, _) => w,
                };
                let named = why.as_ref().map(|a| name_gpu_users(&shared, a));
                {
                    let mut now = shared.stepping_aside.locked();
                    match why {
                        Some(a) => {
                            clear = 0;
                            hits += 1;
                            let need = if a.firm { 2 } else { BUSY_HITS };
                            if hits >= need || now.is_some() {
                                *now = named;
                            }
                        }
                        None => {
                            hits = 0;
                            clear += 1;
                            if clear >= 15 {
                                *now = None;
                            }
                        }
                    }
                }
                // Keep how long Forge stood aside, and whether work waited.
                let state = shared.stepping_aside.locked().clone();
                let running = !shared.running.locked().is_empty();
                let starting = state.is_some() && shared.aside.locked().open.is_none();
                let work = running
                    || (starting
                        && shared
                            .store()
                            .and_then(|s| {
                                s.tasks_with_status(forge_core::store::TaskStatus::Queued)
                            })
                            .is_ok_and(|q| !q.is_empty()));
                let done = shared
                    .aside
                    .locked()
                    .note(Utc::now(), state.as_deref(), work);
                if let Some(span) = done {
                    if let Err(e) = shared
                        .store()
                        .and_then(|s| forge_core::aside::keep(&s, span))
                    {
                        forge_core::log_err!("could not keep the step-aside time: {e:#}");
                    }
                }
                minute.push(r.clone());
                if minute.len() >= 30 {
                    let tasks = shared.running.locked().len();
                    if let Some(m) = forge_core::usage::summarise(&minute, tasks) {
                        if let Err(e) = shared.store().and_then(|s| s.add_usage_minute(&m)) {
                            forge_core::log_err!("could not keep a minute of use: {e:#}");
                        }
                    }
                    minute.clear();
                }
                {
                    let mut readings = shared.readings.locked();
                    readings.push_back(r);
                    while readings.len() > crate::READINGS_KEPT {
                        readings.pop_front();
                    }
                }
                std::thread::sleep(Duration::from_secs(2));
                if Arc::strong_count(&shared) == 1 {
                    return; // the service has gone
                }
            }
        });
}
