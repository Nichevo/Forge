//! Stepping aside for your programs, and sampling what Forge uses.

use super::*;

/// While Forge steps aside: tell you once, and when every running task has
/// paused, unload Forge's models so their VRAM is free for you.
pub(crate) async fn watch_stepping_aside(shared: Arc<Shared>) {
    let mut told = false;
    let mut unloaded = false;
    // While everything is paused: when idle models were last swept out.
    let mut swept: Option<std::time::Instant> = None;
    loop {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let why = shared.stepping_aside.locked().clone();
        let Some(why) = why else {
            if told {
                shared.wake.notify_one();
            }
            told = false;
            unloaded = false;
            swept = None;
            *shared.aside_freed_mb.locked() = 0;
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
        // Pausing everything always frees the graphics card, and every
        // Ollama model nobody is using goes too, whoever loaded it (the
        // one left open in Open WebUI, say). Looked at again every 30
        // seconds, as an app may load one and leave it.
        let pause_all = crate::pause_all_api::active(&shared).is_some();
        if pause_all && all_paused && swept.is_none_or(|t| t.elapsed() >= IDLE_SWEEP) {
            swept = Some(std::time::Instant::now());
            unload_idle_models(&shared).await;
        }
        if !pause_all {
            swept = None;
        }
        // A block-out time frees it of Forge's own models too.
        let blocked = crate::blockout_api::forge_why_at(&shared, chrono::Utc::now()).is_some();
        let free_gpu = shared.env.config.limits.unload_when_stepping_aside || pause_all || blocked;
        if !unloaded && all_paused && free_gpu {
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
                    // What each holds now, so Forge knows how much its
                    // paused tasks will need back.
                    let held: Vec<(String, u64)> = backend
                        .loaded_models()
                        .await
                        .ok()
                        .flatten()
                        .unwrap_or_default()
                        .into_iter()
                        .map(|m| (m.name, m.size_vram / 1_048_576))
                        .collect();
                    match backend.unload_own(&keep).await {
                        Ok(gone) if !gone.is_empty() => {
                            let freed: u64 = held
                                .iter()
                                .filter(|(n, _)| gone.contains(n))
                                .map(|(_, mb)| mb)
                                .sum();
                            *shared.aside_freed_mb.locked() += freed;
                            forge_core::log_err!(
                                "unloaded Forge's {} from {} to step aside",
                                gone.join(", "),
                                b.name
                            )
                        }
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

/// How often idle models are swept out while everything is paused.
const IDLE_SWEEP: Duration = Duration::from_secs(30);
/// A model asked within this long counts as in use: it stays loaded.
const IN_USE_SECS: i64 = 60;

/// Models some app asked Ollama for in the last [`IN_USE_SECS`], or is
/// asking now.
pub(crate) fn models_in_use(shared: &Shared) -> Vec<String> {
    let recent = Utc::now() - chrono::Duration::seconds(IN_USE_SECS);
    let now = shared.ai_now.locked();
    now.runs
        .iter()
        .chain(now.log_busy.iter().map(|(r, _)| r))
        .filter(|r| r.source == "Ollama" && (r.ended_at >= recent || r.outcome == "running"))
        .flat_map(|r| r.model.split(", ").map(str::to_string).collect::<Vec<_>>())
        .filter(|m| !m.is_empty())
        .collect()
}

/// Everything is paused: unload every Ollama model on this PC that no
/// app is using, not only Forge's.
pub(crate) async fn unload_idle_models(shared: &Shared) {
    let keep = models_in_use(shared);
    for b in shared
        .env
        .config
        .backends
        .iter()
        .filter(|b| b.is_local() && b.kind == BackendKind::Ollama)
    {
        let Ok(backend) = Backend::connect(b) else {
            continue;
        };
        match backend.unload_idle(&keep).await {
            Ok(gone) if !gone.is_empty() => forge_core::log_err!(
                "everything is paused: unloaded {} from {}, nobody was using them",
                gone.join(", "),
                b.name
            ),
            Ok(_) => {}
            Err(e) => forge_core::log_err!("could not unload idle models from {}: {e:#}", b.name),
        }
    }
}

/// Models other apps on this PC have used through Ollama lately.
///
/// One lock for both lists: taking `ai_now` a second time while the first
/// guard is still alive (as 0.64.0 did, in one chained expression) never
/// returns, which froze stepping aside and every page that reads `ai_now`,
/// This PC among them.
pub(crate) fn models_others_use(shared: &Shared) -> Vec<String> {
    let now = shared.ai_now.locked();
    now.runs
        .iter()
        .chain(now.log_busy.iter().map(|(r, _)| r))
        .filter(|r| r.source == "Ollama")
        .flat_map(|r| r.model.split(", ").map(str::to_string).collect::<Vec<_>>())
        .filter(|m| !m.is_empty())
        .collect()
}

/// Forge's tasks on this PC that want the GPU now (running, or paused to
/// step aside; not waiting for your answer): the first, in words.
pub(crate) fn forge_wants(shared: &Shared) -> Option<String> {
    let config = &shared.env.config;
    let running = shared.running.locked();
    let mut list: Vec<&RunningTask> = running
        .values()
        .map(|(t, _)| t)
        .filter(|t| !t.waiting && config.find(&t.backend).is_none_or(|b| b.is_local()))
        .collect();
    list.sort_by_key(|t| t.task_id);
    let first = list.first()?;
    let more = match list.len() {
        1 => String::new(),
        n => format!(" and {} more", n - 1),
    };
    Some(format!("#{} \"{}\"{more}", first.task_id, first.title))
}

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
fn log_aside(shared: &Shared, held: &[String]) -> Option<forge_core::resources::AsideWhy> {
    let now = Utc::now();
    let busy = shared.ai_now.locked().log_busy.clone();
    let is_held = |name: &str| {
        held.iter()
            .any(|h| forge_core::ai_use::pause::same_app(h, name))
    };
    let (r, name) = busy.iter().find_map(|(r, step)| {
        let name = forge_core::ai_use::app_name(&r.app, &Default::default());
        (*step
            && (now - r.ended_at).num_seconds() < crate::worker::LOG_BUSY_SECS
            && !is_held(&name)
            && !is_held(&r.app))
        .then(|| (r.clone(), name))
    })?;
    Some(forge_core::resources::AsideWhy {
        why: format!(
            "{name} is at work with {} (seen in its AI activity log)",
            r.model
        ),
        firm: true,
        gpu_busy: false,
    })
}

/// Another app at work on a model right now. While Forge itself is
/// generating, a busy GPU can't say who else is at work, so this is how
/// Forge sees them then: an app's own AI log (as [`log_aside`]), an
/// InvokeAI queue item in progress (at once: an image takes seconds, and
/// sharing the GPU with it slows both to a crawl), or an app asking Ollama
/// for a model that isn't Forge's in the last 15 s (once it keeps up, like
/// a busy GPU). Apps on the never-step-aside list are left out.
fn apps_aside(
    shared: &Shared,
    never: &[String],
    held: &[String],
) -> Option<forge_core::resources::AsideWhy> {
    if let Some(l) = log_aside(shared, held) {
        return Some(l);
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
    if runs.is_empty() {
        return None;
    }
    let names = shared
        .store()
        .and_then(|s| s.caller_names())
        .unwrap_or_default();
    let mut best: Option<forge_core::resources::AsideWhy> = None;
    for r in &runs {
        let name = forge_core::ai_use::app_name(&r.app, &names);
        if forge_core::aside::matches(&name, never) || forge_core::aside::matches(&r.app, never) {
            continue;
        }
        if held.iter().any(|h| {
            forge_core::ai_use::pause::same_app(h, &name)
                || forge_core::ai_use::pause::same_app(h, &r.app)
        }) {
            continue;
        }
        let with = if r.model.is_empty() {
            String::new()
        } else {
            format!(" with {}", r.model)
        };
        if r.source == "InvokeAI" {
            return Some(forge_core::resources::AsideWhy {
                why: format!("{name} is making an image{with}"),
                firm: true,
                gpu_busy: true,
            });
        }
        if best.is_none() {
            best = Some(forge_core::resources::AsideWhy {
                why: format!("{name} is at work{with} through Ollama"),
                firm: false,
                gpu_busy: true,
            });
        }
    }
    best
}

/// After Forge unloaded its models to step aside, its paused tasks would
/// load them straight back once the other app goes quiet. An app such as
/// InvokeAI keeps its own model in VRAM after it finishes, and loading
/// Forge's next to it overfills the GPU: Windows then spills into system
/// memory and both crawl, the GPU "busy" at a fraction of its power. So
/// Forge keeps waiting, and says so, until what it freed fits again.
fn hold_for_room(
    r: &forge_core::resources::Reading,
    limits: &forge_core::resources::LimitsConfig,
    freed_mb: u64,
) -> Option<forge_core::resources::AsideWhy> {
    if freed_mb == 0 {
        return None;
    }
    let gpu = r.gpus.iter().max_by_key(|g| g.vram_total_mb)?;
    let free = gpu
        .vram_total_mb
        .saturating_sub(gpu.vram_used_mb)
        .saturating_sub(limits.vram_reserve_mb);
    if free >= freed_mb {
        return None;
    }
    let held = r
        .others
        .vram_mb
        .filter(|v| *v >= 1024)
        .map(|v| {
            format!(
                "other programs hold {}{}",
                if r.others.vram_estimated {
                    "about "
                } else {
                    ""
                },
                forge_core::resources::fmt_mb(v)
            )
        })
        .unwrap_or_else(|| "the GPU is in use".into());
    Some(forge_core::resources::AsideWhy {
        why: format!(
            "waiting for room on the GPU: {held}, and Forge's paused work needs {} back but only {} is free",
            forge_core::resources::fmt_mb(freed_mb),
            forge_core::resources::fmt_mb(free)
        ),
        firm: false,
        gpu_busy: false,
    })
}

/// Keep what every program uses, for This PC › Live use. A failed write is
/// said once in a while, not every two seconds.
fn note_programs(shared: &Shared, procs: Vec<forge_core::programs::Proc>) {
    let now = Utc::now();
    let windows = forge_core::programs::windows();
    let mut t = shared.programs.locked();
    t.note(now, procs, &windows);
    if let Err(e) = shared.store().and_then(|s| t.save(&s, now)) {
        forge_core::log_err!("could not keep what programs use: {e:#}");
    }
}

/// Ask Windows what each app sent and received, every half hour. It can
/// take a while, so it has a thread of its own.
pub(crate) fn start_network_record(shared: Arc<Shared>) {
    if !cfg!(windows) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("forge-app-network".into())
        .spawn(move || {
            // Let the PC finish starting first.
            let mut wait = 60;
            loop {
                for _ in 0..wait {
                    std::thread::sleep(Duration::from_secs(1));
                    if Arc::strong_count(&shared) == 1 {
                        return; // the service has gone
                    }
                }
                wait = 30 * 60;
                let packages = shared
                    .programs
                    .locked()
                    .procs
                    .iter()
                    .filter_map(|p| {
                        let package = forge_core::programs::network::package_of(&p.path)?;
                        Some((package, forge_core::programs::key_of(p)))
                    })
                    .collect();
                let got = forge_core::programs::network::read(&packages);
                *shared.program_net.locked() = Some(got.map_err(|e| format!("{e:#}")));
            }
        });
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
                let tuning = aside_tuning(&shared);
                let limits = &tuning.apply(&shared.env.config.limits);
                let mut list = limits.step_aside_for.clone();
                list.extend(shared.step_aside_list.locked().iter().cloned());
                let mut r = sampler.read(&list, limits.lower_model_priority);
                note_programs(&shared, sampler.take_programs());
                // Windows often can't say which program holds VRAM (and
                // never for one in Docker or WSL): work it out from what
                // Ollama's models hold.
                if let Some(ollama) = shared.ai_now.locked().ollama_vram_mb {
                    r.estimate_other_vram(ollama);
                }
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
                // Apps waiting for Forge finish the step they are on: not
                // a reason to step aside for them.
                let held = shared.pausing.locked().held_names();
                let apps = apps_aside(&shared, &never, &held).filter(|_| limits.step_aside);
                shared.pausing.locked().seen.app_work = apps.as_ref().map(|a| a.why.clone());
                let wants = forge_wants(&shared);
                // Stutters and strain you felt, what was busy, and Forge's
                // reaction (stepping aside, pausing its apps).
                // Games and Game time (This PC › Games).
                crate::pccare_api::on_reading(&shared, &r);
                check_slowdowns(&shared, &r, generating);
                let slow = limits
                    .step_aside
                    .then(|| slow_aside(&shared, Utc::now()))
                    .flatten();
                let why = match (r.step_aside_why(limits, generating), apps) {
                    (Some(a), _) if a.firm => Some(a),
                    (_, Some(l)) if l.firm => Some(l),
                    (a, l) if slow.is_some() => slow.or(a).or(l),
                    (Some(a), _) => Some(a),
                    (None, l) => l,
                };
                // A busy GPU or VRAM that an app Forge looks after says is
                // its own work: name it rather than "other programs".
                let why = why.map(|a| {
                    if a.firm {
                        return a;
                    }
                    let busy = shared.pausing.locked().busy_app();
                    match busy.filter(|(n, _)| !forge_core::aside::matches(n, &never)) {
                        Some((name, what)) => forge_core::resources::AsideWhy {
                            why: format!("{name} is at work{what}, as its gpu-state.json says"),
                            ..a
                        },
                        None => a,
                    }
                });
                // Already stepped aside and unloaded: wait until what was
                // freed fits again, rather than overfill the GPU.
                let why = why.or_else(|| {
                    let paused = shared
                        .running
                        .locked()
                        .values()
                        .any(|(t, _)| t.paused.is_some());
                    let aside = shared.stepping_aside.locked().is_some();
                    let freed = *shared.aside_freed_mb.locked();
                    (aside && paused && limits.step_aside)
                        .then(|| hold_for_room(&r, limits, freed))
                        .flatten()
                });
                // Apps that run models on a timer: pause them while a game
                // or a render keeps the GPU busy.
                pause_for_heavy_use(&shared, &r, generating, wants);
                let named = why.as_ref().map(|a| name_gpu_users(&shared, a));
                // You paused everything: that comes first, whatever else
                // is going on, and whether or not stepping aside is on.
                // So does a block-out time with Forge's tasks in it.
                let all = crate::pause_all_api::aside_why(&shared)
                    .or_else(|| crate::blockout_api::aside_why(&shared));
                let (why, named) = match all {
                    Some(a) => (Some(a.clone()), Some(a.why)),
                    None => (why, named),
                };
                {
                    let mut now = shared.stepping_aside.locked();
                    match why {
                        Some(a) => {
                            clear = 0;
                            hits += 1;
                            let need = if a.firm {
                                2
                            } else {
                                (tuning.after_secs() / 2).max(2) as u32
                            };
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

#[cfg(test)]
mod tests {
    use super::*;
    use forge_core::monitor::GpuSnapshot;
    use forge_core::resources::{LimitsConfig, Reading};

    fn gpu(used: u64) -> Reading {
        Reading {
            at: Utc::now(),
            gpus: vec![GpuSnapshot {
                index: 0,
                name: "GPU".into(),
                vram_used_mb: used,
                vram_total_mb: 32_000,
                util_percent: Some(3),
                temperature_c: None,
                power_w: None,
            }],
            cpu_percent: 5.0,
            ram_used_mb: 30_000,
            ram_total_mb: 96_000,
            net_down_kbps: 0.0,
            net_up_kbps: 0.0,
            disk_free_mb: None,
            forge: Default::default(),
            model_server: Default::default(),
            others: Default::default(),
        }
    }

    #[test]
    fn models_others_use_returns_rather_than_lock_twice() {
        let dir = std::env::temp_dir().join(format!("forge-others-use-{}", std::process::id()));
        let paths = crate::Paths {
            config: dir.join("forge.toml"),
            db: dir.join("forge.db"),
            data_dir: dir,
        };
        let shared = Shared::new(paths, Default::default());
        let run = |model: &str| forge_core::ai_use::AiRun {
            app: "proc:node.exe".into(),
            model: model.into(),
            source: "Ollama".into(),
            ..Default::default()
        };
        shared.ai_now.locked().runs = vec![run("gemma3:27b")];
        shared.ai_now.locked().log_busy = vec![(run("devstral:24b, nomic-embed-text"), true)];
        // On a separate thread, so a deadlock fails the test instead of
        // hanging it.
        let (tx, rx) = std::sync::mpsc::channel();
        let s = std::sync::Arc::new(shared);
        let s2 = s.clone();
        std::thread::spawn(move || tx.send(models_others_use(&s2)).unwrap());
        let got = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("models_others_use locked ai_now twice and never returned");
        assert_eq!(got, ["gemma3:27b", "devstral:24b", "nomic-embed-text"]);
    }

    #[test]
    fn paused_work_waits_until_what_it_freed_fits_again() {
        let l = LimitsConfig::default();
        // Forge freed 21 GB; another app still holds 10 GB.
        let mut r = gpu(11_000);
        r.estimate_other_vram(0);
        let a = hold_for_room(&r, &l, 21_400).unwrap();
        assert!(!a.firm);
        assert!(
            a.why
                .starts_with("waiting for room on the GPU: other programs hold about 10.7 GB"),
            "{}",
            a.why
        );
        // The app let its VRAM go: carry on.
        let r = gpu(1_500);
        assert!(hold_for_room(&r, &l, 21_400).is_none());
        // Nothing was freed: nothing to wait for.
        assert!(hold_for_room(&gpu(30_000), &l, 0).is_none());
    }
}
