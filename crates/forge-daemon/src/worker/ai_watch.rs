//! Every AI model run on this PC, not only Forge's: who is using Ollama,
//! InvokeAI's queue, GPU work nobody owns up to, and the problems that
//! come with running models (driver resets, out of memory, crashes).
//! See `forge_core::ai_use`.

use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, Duration as Span, Utc};
use forge_core::ai_use::applog::{self, AppLogConfig, LogReader};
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
    /// Apps whose own AI activity log shows a call in the last two
    /// minutes: their latest call (from the start of this stretch of
    /// work), and whether Forge steps aside for them.
    pub log_busy: Vec<(AiRun, bool)>,
    /// Programs seen connected to Ollama that are an app with its own
    /// log: program key to the log's app key.
    pub log_links: BTreeMap<String, String>,
    /// An app log was added or removed in the window: read the list again.
    pub reload_logs: bool,
    /// VRAM Ollama's loaded models hold (Forge's and other apps'), from
    /// the last look; `None` when Ollama didn't answer.
    pub ollama_vram_mb: Option<u64>,
}

/// The store setting with the app logs added in the window.
pub(crate) const APP_LOGS_KEY: &str = "ai_use_app_logs";
/// The store setting with which program each app log lines up with.
const LOG_LINKS_KEY: &str = "ai_use_log_links";
/// A log with a call this recent means the app is at work.
pub(crate) const LOG_BUSY_SECS: i64 = 120;

/// Every app log: from forge.toml, then the ones added in the window
/// (true).
pub(crate) fn app_logs(shared: &Shared) -> Vec<(AppLogConfig, bool)> {
    let mut out: Vec<(AppLogConfig, bool)> = shared
        .env
        .config
        .ai_use
        .app_logs
        .iter()
        .filter(|l| !l.name.trim().is_empty() && !l.folder.trim().is_empty())
        .map(|l| (l.clone(), false))
        .collect();
    let added: Vec<AppLogConfig> = shared
        .store()
        .ok()
        .and_then(|s| s.get_setting(APP_LOGS_KEY).ok().flatten())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    for l in added {
        if !out.iter().any(|(o, _)| o.key() == l.key()) {
            out.push((l, true));
        }
    }
    out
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
    logs: Vec<(AppLogConfig, bool)>,
    readers: BTreeMap<String, LogReader>,
    /// Each log's latest call, and when its stretch of work began.
    last_call: BTreeMap<String, (AiRun, DateTime<Utc>)>,
    /// Calls by each log that lined up with each program.
    link_counts: BTreeMap<String, BTreeMap<String, usize>>,
}

impl Watch {
    async fn look_ollama(&mut self, shared: &Arc<Shared>) {
        let docker_key = probe::docker_caller(&self.last_containers);
        let mut models = Vec::new();
        let mut ollama_ok = false;
        let mut ollama_vram: u64 = 0;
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
                    ollama_vram += list.iter().map(|m| m.size_vram / 1_048_576).sum::<u64>();
                    models.extend(list.into_iter().map(|m| (m.name, m.expires_at)));
                }
            }
        }
        shared.ai_now.locked().ollama_vram_mb = ollama_ok.then_some(ollama_vram);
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
        // Forge's own calls name their models, background work too.
        for m in forge_core::backend::own_models_now(Duration::from_secs(5)) {
            if !forge_models.contains(&m) {
                forge_models.push(m);
            }
        }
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
            // Apps Forge looks after say their process id.
            let known: Vec<(u32, String)> = shared
                .pausing
                .locked()
                .apps
                .iter()
                .filter(|a| a.running)
                .filter_map(|a| Some((a.state.as_ref()?.pid?, a.app.name.trim().to_string())))
                .collect();
            match self.conns.callers(self.port, &known).await {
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
        // Apps that say what they are at work with.
        let claims: Vec<(String, String)> = shared
            .pausing
            .locked()
            .apps
            .iter()
            .filter(|a| a.running)
            .flat_map(|a| {
                // Every model it has at work (Worldmodel can run two).
                let app = format!("app:{}", a.app.name.trim());
                a.state
                    .as_ref()
                    .filter(|st| st.busy)
                    .map(|st| st.models_now())
                    .unwrap_or_default()
                    .into_iter()
                    .map(move |m| (app.clone(), m))
            })
            .collect();
        let tick = Tick {
            at: Utc::now(),
            conns: keyed.iter().map(|(k, p, _)| (k.clone(), *p)).collect(),
            models,
            forge_models,
            claims,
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
                    if self.log_has(&store, r) {
                        continue;
                    }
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
        if self.tickn % 4 == 1 && !self.cfg.invokeai_url.is_empty() {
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

/// Look every two seconds at who is using Ollama and the GPU; every 8 s
/// at InvokeAI; every 30 s at Docker; every minute at Ollama's log; every
/// five minutes at the Windows event log.
pub(crate) async fn watch_ai_use(shared: Arc<Shared>) {
    let cfg = shared.env.config.ai_use.clone();
    if cfg.off {
        return;
    }
    let mut w = Watch::new(&shared, cfg);
    w.load_links(&shared);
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
        w.look_app_logs(&shared);
    }
}

/// Read every app log once, as the watcher does every 10 s: for tests.
pub fn read_app_logs_once(shared: &Arc<Shared>) {
    let mut w = Watch::new(shared, shared.env.config.ai_use.clone());
    w.load_links(shared);
    w.tickn = 5;
    w.look_app_logs(shared);
}

/// Which program each log lines up with: the one that covered the most
/// of its calls, once it has covered three.
fn links_from(counts: &BTreeMap<String, BTreeMap<String, usize>>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (log, by) in counts {
        if let Some((caller, n)) = by.iter().max_by_key(|(_, n)| **n) {
            if *n >= 3 {
                out.insert(caller.clone(), log.clone());
            }
        }
        // An app named by its gpu-state.json that is this log's app.
        let log_name = log.strip_prefix("log:").unwrap_or(log);
        for caller in by.keys() {
            if caller
                .strip_prefix("app:")
                .is_some_and(|a| forge_core::ai_use::pause::same_app(a, log_name))
            {
                out.insert(caller.clone(), log.clone());
            }
        }
    }
    out
}

impl Watch {
    fn new(shared: &Shared, cfg: forge_core::ai_use::AiUseConfig) -> Self {
        Watch {
            port: ollama_port(shared),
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
            logs: Vec::new(),
            readers: BTreeMap::new(),
            last_call: BTreeMap::new(),
            link_counts: BTreeMap::new(),
        }
    }

    fn load_links(&mut self, shared: &Shared) {
        if let Some(v) = shared
            .store()
            .ok()
            .and_then(|s| s.get_setting(LOG_LINKS_KEY).ok().flatten())
        {
            self.link_counts = serde_json::from_value(v).unwrap_or_default();
            shared.ai_now.locked().log_links = links_from(&self.link_counts);
        }
    }

    /// A run by a program that is an app with its own log, which the log
    /// already has: the same work twice.
    fn log_has(&self, store: &forge_core::store::Store, r: &AiRun) -> bool {
        let Some(log) = shared_link(&self.link_counts, &r.app) else {
            return false;
        };
        let calls: Vec<AiRun> = store
            .ai_runs_since(r.started_at - Span::minutes(1))
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c.app == log && c.started_at <= r.ended_at + Span::seconds(5))
            .collect();
        applog::covered_by(r, &calls)
    }

    /// Every 10 s: read what apps added to their own AI activity logs.
    fn look_app_logs(&mut self, shared: &Arc<Shared>) {
        if !self.tickn.is_multiple_of(5) {
            return;
        }
        let reload = std::mem::take(&mut shared.ai_now.locked().reload_logs);
        if reload || self.tickn.is_multiple_of(30) || self.tickn == 5 {
            self.logs = app_logs(shared);
            let keys: HashSet<String> = self.logs.iter().map(|(l, _)| l.key()).collect();
            self.readers.retain(|k, _| keys.contains(k));
            self.last_call.retain(|k, _| keys.contains(k));
            shared.ai_now.locked().sources.retain(|k, _| {
                !k.starts_with("applog:") || keys.contains(&format!("log:{}", &k[7..]))
            });
        }
        let now = Utc::now();
        let mut busy = Vec::new();
        for (cfg, _) in self.logs.clone() {
            let key = cfg.key();
            let src = format!("applog:{}", cfg.name.trim());
            let path = applog::expand(&cfg.folder);
            if !path.exists() {
                set_source(
                    shared,
                    &src,
                    false,
                    format!(
                        "{} isn't there yet. If the app makes it at its first AI call, this is fine.",
                        path.display()
                    ),
                );
                continue;
            }
            let read = self
                .readers
                .entry(key.clone())
                .or_default()
                .read_new(&path, forge_core::store::AI_KEEP_DAYS);
            match read {
                Ok(out) => {
                    let mut runs: Vec<AiRun> = out.calls.iter().map(|c| c.to_run(&key)).collect();
                    runs.sort_by_key(|r| r.ended_at);
                    for r in runs.iter_mut() {
                        if r.detail["energy_known"] != true && r.detail["provider"] != "anthropic" {
                            if let Some(w) = power_between(shared, r.started_at, r.ended_at) {
                                r.energy_wh = w * r.seconds() as f64 / 3600.0;
                            }
                        }
                    }
                    for r in &runs {
                        let streak = match self.last_call.get(&key) {
                            Some((last, from))
                                if r.started_at - last.ended_at < Span::seconds(LOG_BUSY_SECS) =>
                            {
                                *from
                            }
                            _ => r.started_at,
                        };
                        if self
                            .last_call
                            .get(&key)
                            .is_none_or(|(l, _)| l.ended_at <= r.ended_at)
                        {
                            self.last_call.insert(key.clone(), (r.clone(), streak));
                        }
                    }
                    if !runs.is_empty() {
                        self.keep_log_runs(shared, &cfg, &runs);
                    }
                    let last = self
                        .last_call
                        .get(&key)
                        .map(|(r, _)| {
                            let tz = forge_core::everyday::local_zone(
                                shared.env.config.timezone.as_deref(),
                            );
                            format!(
                                ", last call {}",
                                r.ended_at.with_timezone(&tz).format("%-d %b %H:%M")
                            )
                        })
                        .unwrap_or_default();
                    set_source(
                        shared,
                        &src,
                        true,
                        format!(
                            "{}: {} log {}{last}{}",
                            path.display(),
                            out.files,
                            if out.files == 1 { "file" } else { "files" },
                            if out.skipped > 0 {
                                format!(", {} lines Forge couldn't read", out.skipped)
                            } else {
                                String::new()
                            }
                        ),
                    );
                }
                Err(e) => set_source(
                    shared,
                    &src,
                    false,
                    format!("{}: {}", path.display(), short(&e)),
                ),
            }
            if let Some((last, from)) = self.last_call.get(&key) {
                let cloud = last.detail["provider"] == "anthropic";
                if !cloud && now - last.ended_at < Span::seconds(LOG_BUSY_SECS) {
                    let mut r = last.clone();
                    r.started_at = *from;
                    r.outcome = "running".into();
                    busy.push((r, cfg.step_aside));
                }
            }
        }
        shared.ai_now.locked().log_busy = busy;
    }

    /// Keep a log's new calls, note failures for lack of memory as
    /// problems, and drop the runs Forge guessed from Ollama connections
    /// that were these same calls.
    fn keep_log_runs(&mut self, shared: &Arc<Shared>, cfg: &AppLogConfig, runs: &[AiRun]) {
        let Ok(store) = shared.store() else { return };
        let mut new: Vec<AiRun> = Vec::new();
        for r in runs {
            match store.add_ai_run(r) {
                Ok(true) => new.push(r.clone()),
                Ok(false) => {}
                Err(e) => {
                    forge_core::log_err!("could not keep a call from {}'s log: {e:#}", cfg.name)
                }
            }
        }
        if new.is_empty() {
            return;
        }
        let _ = store.see_caller(&cfg.key(), &cfg.folder, new[new.len() - 1].ended_at);
        for r in new.iter().filter(|r| r.outcome == "failed") {
            let err = r.detail["error"].as_str().unwrap_or("");
            if !applog::is_out_of_memory(err) {
                continue;
            }
            keep_event(
                shared,
                AiEvent {
                    at: r.ended_at,
                    kind: "out_of_vram".into(),
                    source: format!("{}'s AI activity log", cfg.name),
                    summary: format!("{} ran out of memory with {}.", cfg.name, r.model),
                    detail: err.to_string(),
                    context: json!({}),
                    ext_key: r.ext_key.clone().unwrap_or_default(),
                    ..Default::default()
                },
            );
        }
        // Which program these calls were, by the runs Forge saw at the
        // same time with the same model.
        let since = new
            .iter()
            .map(|r| r.started_at)
            .min()
            .unwrap_or_else(Utc::now)
            - Span::minutes(2);
        let others: Vec<AiRun> = store
            .ai_runs_since(since)
            .unwrap_or_default()
            .into_iter()
            .filter(|o| !o.app.starts_with("log:"))
            .collect();
        let key = cfg.key();
        let counts = applog::overlapping_callers(&new, &others);
        if !counts.is_empty() {
            let mine = self.link_counts.entry(key.clone()).or_default();
            for (k, n) in counts {
                *mine.entry(k).or_default() += n;
            }
            let _ = store.set_setting(LOG_LINKS_KEY, &json!(self.link_counts));
            let links = links_from(&self.link_counts);
            // A program you haven't named takes the app's name.
            let names = store.caller_names().unwrap_or_default();
            for (caller, log) in &links {
                if log == &key && !names.contains_key(caller) {
                    let _ = store.name_caller(caller, cfg.name.trim());
                }
            }
            shared.ai_now.locked().log_links = links;
        }
        let drop: Vec<i64> = others
            .iter()
            .filter(|o| shared_link(&self.link_counts, &o.app).as_deref() == Some(key.as_str()))
            .filter(|o| applog::covered_by(o, &new))
            .map(|o| o.id)
            .collect();
        if !drop.is_empty() {
            let _ = store.drop_ai_runs(&drop);
        }
    }
}

/// The log a program lines up with, if any.
fn shared_link(counts: &BTreeMap<String, BTreeMap<String, usize>>, app: &str) -> Option<String> {
    links_from(counts).get(app).cloned()
}

fn short(e: &anyhow::Error) -> String {
    e.to_string().chars().take(160).collect()
}
