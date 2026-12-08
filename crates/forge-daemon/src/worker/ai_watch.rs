//! Every AI model run on this PC, not only Forge's: who is using Ollama,
//! InvokeAI's queue, GPU work nobody owns up to, and the problems that
//! come with running models (driver resets, out of memory, crashes).
//! See `forge_core::ai_use`.

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, Duration as Span, Utc};
use forge_core::ai_use::probe::{self, Connections, LogTail, Source};
use forge_core::ai_use::sources::Container;
use forge_core::ai_use::tracker::{Tick, Tracker};
use forge_core::ai_use::{AiEvent, AiRun};
use serde_json::json;

use super::*;

/// What the AI use watcher knows now, for the window.
#[derive(Debug, Clone, Default)]
pub(crate) struct AiNow {
    /// Runs going on now that Forge didn't start.
    pub runs: Vec<AiRun>,
    pub containers: Vec<Container>,
    /// Each place Forge looks, and how the last look went.
    pub sources: BTreeMap<String, Source>,
}

fn set_source(shared: &Shared, name: &str, ok: bool, note: impl Into<String>) {
    shared.ai_now.locked().sources.insert(
        name.into(),
        Source {
            name: name.into(),
            ok,
            note: note.into(),
        },
    );
}

/// The port the local Ollama listens on.
fn ollama_port(shared: &Shared) -> u16 {
    shared
        .env
        .config
        .backends
        .iter()
        .find(|b| b.is_local() && b.kind == BackendKind::Ollama)
        .and_then(|b| {
            b.url
                .rsplit(':')
                .next()
                .and_then(|p| p.trim_end_matches('/').parse().ok())
        })
        .unwrap_or(11434)
}

/// Average GPU power between two moments from the readings kept (two
/// hours of them), or `None` when they don't reach back that far.
pub(crate) fn power_between(
    shared: &Shared,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Option<f64> {
    let r = shared.readings.locked();
    let w: Vec<f64> = r
        .iter()
        .filter(|x| x.at >= from && x.at <= to)
        .filter_map(|x| {
            x.gpus
                .iter()
                .max_by_key(|g| g.vram_total_mb)
                .and_then(|g| g.power_w)
        })
        .collect();
    (!w.is_empty()).then(|| w.iter().sum::<f64>() / w.len() as f64)
}

/// What was going on at a moment: who was using models, how full the GPU
/// was, how hot and how hard it was drawing.
pub(crate) fn context_now(shared: &Shared) -> Value {
    let r = shared.reading();
    let g = r
        .as_ref()
        .and_then(|r| r.gpus.iter().max_by_key(|g| g.vram_total_mb).cloned());
    let mut running: Vec<String> = shared
        .running
        .locked()
        .values()
        .map(|(t, _)| format!("Forge task #{} on {}", t.task_id, t.model))
        .collect();
    let names = shared
        .store()
        .and_then(|s| s.caller_names())
        .unwrap_or_default();
    running.extend(shared.ai_now.locked().runs.iter().map(|r| {
        let who = forge_core::ai_use::app_name(&r.app, &names);
        if r.model.is_empty() {
            who
        } else {
            format!("{who} on {}", r.model)
        }
    }));
    json!({
        "running": running,
        "vram_used_mb": g.as_ref().map(|g| g.vram_used_mb),
        "vram_total_mb": g.as_ref().map(|g| g.vram_total_mb),
        "gpu_temp_c": g.as_ref().and_then(|g| g.temperature_c),
        "power_w": g.as_ref().and_then(|g| g.power_w),
        "ram_used_mb": r.as_ref().map(|r| r.ram_used_mb),
        "ram_total_mb": r.as_ref().map(|r| r.ram_total_mb),
    })
}

/// Keep a problem; new and recent ones also go to the Problems page.
fn keep_event(shared: &Shared, mut e: AiEvent) {
    let fresh = Utc::now() - e.at < Span::minutes(10);
    if fresh && e.context.as_object().is_none_or(|o| o.is_empty()) {
        e.context = context_now(shared);
    }
    let Ok(store) = shared.store() else { return };
    match store.add_ai_event(&e) {
        Ok(Some(_)) if Utc::now() - e.at < Span::hours(1) => {
            let serious = forge_core::ai_use::is_serious(&e.kind);
            let mut p = forge_core::problems::NewProblem::new(
                if serious {
                    forge_core::problems::Level::Error
                } else {
                    forge_core::problems::Level::Warning
                },
                "ai use",
                e.summary.clone(),
            );
            p.detail = e.detail.clone();
            p.context = json!({"kind": e.kind, "from": e.source, "pc": e.context});
            shared.problem(p);
        }
        Ok(_) => {}
        Err(err) => forge_core::log_err!("could not keep an AI problem: {err:#}"),
    }
}

/// What the watcher keeps between looks.
struct Watch {
    cfg: forge_core::ai_use::AiUseConfig,
    port: u16,
    tracker: Tracker,
    conns: Connections,
    tail: LogTail,
    invoke_seen: HashSet<i64>,
    invoke_running: Vec<AiRun>,
    last_containers: Vec<Container>,
    docker_wait: u32,
    tickn: u64,
    seen_callers: HashSet<String>,
}

impl Watch {
    async fn look_ollama(&mut self, shared: &Arc<Shared>) {
        let docker_key = probe::docker_caller(&self.last_containers);
        let mut models = Vec::new();
        let mut ollama_ok = false;
        for b in shared
            .env
            .config
            .backends
            .iter()
            .filter(|b| b.is_local() && b.kind == BackendKind::Ollama)
        {
            if let Ok(backend) = Backend::connect(b) {
                if let Ok(Some(list)) = backend.loaded_models().await {
                    ollama_ok = true;
                    models.extend(list.into_iter().map(|m| (m.name, m.expires_at)));
                }
            }
        }
        if self.tickn % 30 == 1 {
            set_source(
                shared,
                "ollama",
                ollama_ok,
                if ollama_ok {
                    "Models loaded, and when each was last asked".to_string()
                } else {
                    "Ollama didn't answer".to_string()
                },
            );
        }
        let mut forge_models: Vec<String> = shared
            .running
            .locked()
            .values()
            .map(|(t, _)| t.model.clone())
            .collect();
        if forge_core::backend::own_model_work(Duration::from_secs(5)) {
            forge_models.push("(Forge, in the background)".into());
        }
        let reading = shared.reading();
        let gpu = reading
            .as_ref()
            .and_then(|r| r.gpus.iter().max_by_key(|g| g.vram_total_mb).cloned());
        // Who is connected to Ollama. Reading it starts netstat, so it is
        // done only when it can tell something: a model other than
        // Forge's is loaded, or the GPU is busy without Forge (an app can
        // only be at work then), and every 30 s to keep the list of apps
        // seen up to date. Otherwise a connected app is only waiting.
        let worth_looking = models.iter().any(|(m, _)| !forge_models.contains(m))
            || (forge_models.is_empty()
                && gpu.as_ref().and_then(|g| g.util_percent).unwrap_or(0) >= 10)
            || self.tickn % 15 == 1;
        let callers = if !worth_looking {
            Vec::new()
        } else {
            match self.conns.callers(self.port).await {
                Ok(c) => {
                    if self.tickn % 30 == 1 {
                        set_source(
                            shared,
                            "connections",
                            cfg!(windows),
                            if cfg!(windows) {
                                format!(
                                    "Who is connected to Ollama's port {}, by program",
                                    self.port
                                )
                            } else {
                                "Only on Windows".into()
                            },
                        );
                    }
                    c
                }
                Err(e) => {
                    if self.tickn % 30 == 1 {
                        set_source(shared, "connections", false, format!("{e:#}"));
                    }
                    Vec::new()
                }
            }
        };
        let gpu_hint = reading.as_ref().and_then(|r| {
            r.others
                .top
                .iter()
                .filter(|a| a.vram_mb.unwrap_or(0) > 500)
                .max_by_key(|a| a.vram_mb)
                .map(|a| a.name.clone())
        });
        let keyed: Vec<(String, u16, String)> = callers
            .into_iter()
            .map(|c| {
                (
                    if c.key == "docker" {
                        docker_key.clone()
                    } else {
                        c.key
                    },
                    c.port,
                    c.hint,
                )
            })
            .collect();
        let tick = Tick {
            at: Utc::now(),
            conns: keyed.iter().map(|(k, p, _)| (k.clone(), *p)).collect(),
            models,
            forge_models,
            // While InvokeAI works, the GPU being busy is not a mystery.
            gpu_util: gpu.as_ref().and_then(|g| g.util_percent).map(|u| {
                if self.invoke_running.is_empty() {
                    u
                } else {
                    u.min(39)
                }
            }),
            power_w: gpu.as_ref().and_then(|g| g.power_w),
            gpu_hint,
        };
        let ended = self.tracker.tick(&tick);
        // Once a minute is enough to say an app was seen.
        let seen: Vec<&(String, u16, String)> = keyed
            .iter()
            .filter(|(k, _, _)| self.seen_callers.insert(format!("{k}@{}", self.tickn / 30)))
            .collect();
        // The database is opened only when there is something to keep.
        if !ended.is_empty() || !seen.is_empty() {
            if let Ok(store) = shared.store() {
                for r in &ended {
                    if let Err(e) = store.add_ai_run(r) {
                        forge_core::log_err!("could not keep an AI run: {e:#}");
                    }
                }
                for (k, _, hint) in seen {
                    let _ = store.see_caller(k, hint, tick.at);
                }
            }
        }
        {
            let mut now = shared.ai_now.locked();
            now.runs = self.tracker.open_runs();
            now.runs.extend(self.invoke_running.iter().cloned());
        }
        if self.seen_callers.len() > 500 {
            self.seen_callers.clear();
        }
    }

    async fn look_invoke(&mut self, shared: &Arc<Shared>) {
        // InvokeAI's queue.
        if self.tickn % 8 == 1 && !self.cfg.invokeai_url.is_empty() {
            match probe::invoke_queue(&shared.http, &self.cfg.invokeai_url).await {
                Ok(items) => {
                    set_source(
                        shared,
                        "invokeai",
                        true,
                        format!("InvokeAI's queue at {}", self.cfg.invokeai_url),
                    );
                    let first = self.invoke_seen.is_empty();
                    self.invoke_running.clear();
                    for it in items {
                        if it.status == "in_progress" {
                            if let Some(s) = it.started_at {
                                self.invoke_running.push(AiRun {
                                    app: "invokeai".into(),
                                    model: it.model.clone().unwrap_or_default(),
                                    source: "InvokeAI".into(),
                                    started_at: s,
                                    ended_at: Utc::now(),
                                    requests: 1,
                                    what: format!("Queue item {}", it.item_id),
                                    outcome: "running".into(),
                                    ..Default::default()
                                });
                            }
                            continue;
                        }
                        if !matches!(it.status.as_str(), "completed" | "failed" | "canceled")
                            || !self.invoke_seen.insert(it.item_id)
                        {
                            continue;
                        }
                        let (Some(s), Some(e)) = (it.started_at, it.completed_at) else {
                            continue;
                        };
                        // On the first look, older items are already kept.
                        if first && Utc::now() - e > Span::days(30) {
                            continue;
                        }
                        let model = match it.model.clone() {
                            Some(m) => m,
                            None => {
                                probe::invoke_item(&shared.http, &self.cfg.invokeai_url, it.item_id)
                                    .await
                                    .and_then(|x| x.model)
                                    .unwrap_or_default()
                            }
                        };
                        let secs = (e - s).num_milliseconds().max(0) as f64 / 1000.0;
                        let others = self.tracker.open_runs().len() + shared.running.locked().len();
                        let energy = power_between(shared, s, e)
                            .map(|w| w * secs / 3600.0 / (1 + others) as f64)
                            .unwrap_or(0.0);
                        let run = AiRun {
                            app: "invokeai".into(),
                            model,
                            source: "InvokeAI".into(),
                            started_at: s,
                            ended_at: e,
                            requests: 1,
                            what: match &it.error {
                                Some(err) => format!("Image generation: {err}"),
                                None => "Image generation".into(),
                            },
                            energy_wh: energy,
                            outcome: it.status.replace("completed", "done"),
                            ext_key: Some(format!("invokeai:{}:{}", it.item_id, s.timestamp())),
                            ..Default::default()
                        };
                        if let Ok(store) = shared.store() {
                            let _ = store.add_ai_run(&run);
                            let _ = store.see_caller("invokeai", &self.cfg.invokeai_url, e);
                        }
                        if let Some(err) = &it.error {
                            if err.to_ascii_lowercase().contains("out of memory") {
                                keep_event(
                                    shared,
                                    AiEvent {
                                        at: e,
                                        kind: "out_of_vram".into(),
                                        source: "InvokeAI's queue".into(),
                                        summary: format!(
                                            "InvokeAI ran out of VRAM{}.",
                                            if run.model.is_empty() {
                                                String::new()
                                            } else {
                                                format!(" with {}", run.model)
                                            }
                                        ),
                                        detail: err.clone(),
                                        context: json!({}),
                                        ext_key: format!(
                                            "invokeai:{}:{}",
                                            it.item_id,
                                            s.timestamp()
                                        ),
                                        ..Default::default()
                                    },
                                );
                            }
                        }
                    }
                }
                Err(e) => {
                    self.invoke_running.clear();
                    set_source(
                        shared,
                        "invokeai",
                        false,
                        format!("Not found at {} ({})", self.cfg.invokeai_url, short(&e)),
                    );
                }
            }
        }
    }

    async fn look_docker(&mut self, shared: &Arc<Shared>) {
        // Docker's containers, and the ones that stopped badly.
        if self.cfg.docker && self.tickn % 15 == 2 {
            if self.docker_wait > 0 {
                self.docker_wait -= 1;
            } else {
                match probe::containers().await {
                    Ok(list) => {
                        let ai: Vec<&Container> = list
                            .iter()
                            .filter(|c| {
                                c.uses_gpu
                                    || c.calls_ollama
                                    || forge_core::ai_use::sources::friendly_name(&c.name).is_some()
                            })
                            .collect();
                        set_source(
                            shared,
                            "docker",
                            true,
                            format!("{} containers, {} with AI work", list.len(), ai.len()),
                        );
                        for c in ai {
                            let Some(at) = c.finished_at else { continue };
                            if c.status == "running" && c.restart_count == 0 {
                                continue;
                            }
                            // 0 and 143 (asked to stop) are normal stops.
                            if !c.oom_killed && matches!(c.exit_code, 0 | 143) {
                                continue;
                            }
                            if Utc::now() - at > Span::days(30) {
                                continue;
                            }
                            let why = if c.oom_killed || c.exit_code == 137 {
                                "killed for using too much memory"
                            } else {
                                "stopped with an error"
                            };
                            keep_event(
                                shared,
                                AiEvent {
                                    at,
                                    kind: if c.oom_killed {
                                        "out_of_memory".into()
                                    } else {
                                        "container_stopped".into()
                                    },
                                    source: "Docker".into(),
                                    summary: format!(
                                        "The {} container was {why} (exit code {}){}.",
                                        c.name,
                                        c.exit_code,
                                        if c.status == "running" {
                                            ", and Docker started it again"
                                        } else {
                                            ""
                                        }
                                    ),
                                    detail: format!(
                                        "image {} · restarted {} times",
                                        c.image, c.restart_count
                                    ),
                                    context: json!({}),
                                    ext_key: format!("docker:{}:{}", c.name, at.timestamp()),
                                    ..Default::default()
                                },
                            );
                        }
                        shared.ai_now.locked().containers = list.clone();
                        self.last_containers = list;
                    }
                    Err(e) => {
                        set_source(
                            shared,
                            "docker",
                            false,
                            format!("Docker didn't answer ({})", short(&e)),
                        );
                        self.docker_wait = 10; // look again in five minutes
                    }
                }
            }
        }
    }

    async fn look_log(&mut self, shared: &Arc<Shared>) {
        // Ollama's log.
        if self.tickn % 30 == 3 {
            match probe::ollama_log_path(self.cfg.ollama_log.as_deref()) {
                Some(path) => match self.tail.findings(&path) {
                    Ok(found) => {
                        set_source(
                            shared,
                            "ollama_log",
                            true,
                            format!("Ollama's log, {}", path.display()),
                        );
                        for f in found {
                            let at = f.at.unwrap_or_else(Utc::now);
                            keep_event(
                                shared,
                                AiEvent {
                                    at,
                                    kind: f.kind.into(),
                                    source: "Ollama's log".into(),
                                    summary: format!("Ollama: {}", f.summary),
                                    detail: f.line.clone(),
                                    context: json!({}),
                                    ext_key: format!(
                                        "ollama:{}:{}",
                                        at.timestamp_millis(),
                                        f.summary.chars().take(80).collect::<String>()
                                    ),
                                    ..Default::default()
                                },
                            );
                        }
                    }
                    Err(e) => set_source(shared, "ollama_log", false, short(&e)),
                },
                None => set_source(shared, "ollama_log", false, "No log folder known"),
            }
        }
    }

    async fn look_events(&mut self, shared: &Arc<Shared>) {
        // The Windows event log.
        if self.cfg.event_log && self.tickn % 150 == 4 {
            match probe::windows_events().await {
                Ok(list) => {
                    let mut n = 0;
                    for (log, e) in list {
                        let Some((kind, summary)) = forge_core::ai_use::sources::classify_event(&e)
                        else {
                            continue;
                        };
                        n += 1;
                        keep_event(
                            shared,
                            AiEvent {
                                at: e.at,
                                kind: kind.into(),
                                source: format!(
                                    "Windows event log ({log}: {} {})",
                                    e.provider, e.id
                                ),
                                summary,
                                detail: e.message.clone(),
                                context: json!({}),
                                ext_key: format!(
                                    "winevent:{log}:{}:{}",
                                    e.record,
                                    e.at.timestamp()
                                ),
                                ..Default::default()
                            },
                        );
                    }
                    set_source(shared, "event_log", true, format!("Driver resets, hardware errors, crashes and low memory: {n} in the last 30 days"));
                }
                Err(e) => set_source(shared, "event_log", false, short(&e)),
            }
        }
    }
}

/// Look every two seconds at who is using Ollama and the GPU; every 15 s
/// at InvokeAI; every 30 s at Docker; every minute at Ollama's log; every
/// five minutes at the Windows event log.
pub(crate) async fn watch_ai_use(shared: Arc<Shared>) {
    let cfg = shared.env.config.ai_use.clone();
    if cfg.off {
        return;
    }
    let mut w = Watch {
        port: ollama_port(&shared),
        cfg,
        tracker: Tracker::new(),
        conns: Connections::new(),
        tail: LogTail::default(),
        invoke_seen: HashSet::new(),
        invoke_running: Vec::new(),
        last_containers: Vec::new(),
        docker_wait: 0,
        tickn: 0,
        seen_callers: HashSet::new(),
    };
    if let Ok(s) = shared.store() {
        let _ = s.prune_ai();
    }
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        w.tickn += 1;
        // Runs and problems past 90 days go once a day too, as Forge can
        // run for weeks without a restart.
        if w.tickn.is_multiple_of(43_200) {
            if let Ok(s) = shared.store() {
                let _ = s.prune_ai();
            }
        }
        if Arc::strong_count(&shared) == 1 {
            return;
        }
        w.look_ollama(&shared).await;
        w.look_invoke(&shared).await;
        w.look_docker(&shared).await;
        w.look_log(&shared).await;
        w.look_events(&shared).await;
    }
}

fn short(e: &anyhow::Error) -> String {
    e.to_string().chars().take(160).collect()
}
