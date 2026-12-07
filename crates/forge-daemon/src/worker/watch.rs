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
            eprintln!("stepping aside: {why}");
        }
        let all_paused = shared
            .running
            .locked()
            .values()
            .all(|(t, _)| t.paused.is_some());
        if !unloaded && all_paused && shared.env.config.limits.unload_when_stepping_aside {
            unloaded = true;
            for b in shared
                .env
                .config
                .backends
                .iter()
                .filter(|b| b.is_local() && b.kind == BackendKind::Ollama)
            {
                if let Ok(backend) = Backend::connect(b) {
                    match backend.unload_all().await {
                        Ok(n) if n > 0 => {
                            eprintln!("unloaded {n} model(s) from {} to step aside", b.name)
                        }
                        Ok(_) => {}
                        Err(e) => eprintln!("could not unload models from {}: {e:#}", b.name),
                    }
                }
            }
        }
    }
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
                let why = r.step_aside(limits, generating);
                {
                    let mut now = shared.stepping_aside.locked();
                    match why {
                        Some(why) => {
                            clear = 0;
                            hits += 1;
                            if hits >= 2 || now.is_some() {
                                *now = Some(why);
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
                        eprintln!("could not keep the step-aside time: {e:#}");
                    }
                }
                minute.push(r.clone());
                if minute.len() >= 30 {
                    let tasks = shared.running.locked().len();
                    if let Some(m) = forge_core::usage::summarise(&minute, tasks) {
                        if let Err(e) = shared.store().and_then(|s| s.add_usage_minute(&m)) {
                            eprintln!("could not keep a minute of use: {e:#}");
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
