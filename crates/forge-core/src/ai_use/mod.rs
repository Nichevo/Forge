//! Every AI model run on this PC, whichever app ran it: Forge's own runs,
//! apps that use Ollama (Open WebUI, a script that runs every day…),
//! InvokeAI's queue, and GPU work no app owns up to. Plus the problems
//! that come with running models: driver resets, running out of VRAM or
//! memory, model and app crashes, containers that stop.
//!
//! Forge only reads: `netstat`, Ollama's `/api/ps` and log, InvokeAI's
//! queue, `docker inspect` and the Windows event log. Nothing is sent
//! anywhere.

pub mod applog;
pub mod blockout;
pub mod pause;
pub mod probe;
pub mod sharing;
pub mod sources;
pub mod tracker;

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Timelike, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::usage::Minute;

/// `[ai_use]` in forge.toml.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AiUseConfig {
    /// Stop looking at other apps' AI use.
    pub off: bool,
    /// Where InvokeAI answers; empty to leave it out.
    pub invokeai_url: String,
    /// Ollama's log. Unset: `%LOCALAPPDATA%\Ollama\server.log` on Windows,
    /// `~/.ollama/logs/server.log` elsewhere.
    pub ollama_log: Option<String>,
    /// Read the Windows event log for driver resets and crashes.
    pub event_log: bool,
    /// Look at Docker's containers.
    pub docker: bool,
    /// Apps that keep their own AI activity log (`[[ai_use.app_logs]]`).
    /// More can be added in the window.
    pub app_logs: Vec<applog::AppLogConfig>,
    /// Apps Forge pauses while a game or other heavy GPU work is going on
    /// (`[[ai_use.pause_apps]]`). More can be added in the window.
    pub pause_apps: Vec<pause::PausableApp>,
    /// When Forge pauses them (`[ai_use.pause]`).
    pub pause: pause::PauseRules,
}

impl Default for AiUseConfig {
    fn default() -> Self {
        Self {
            off: false,
            invokeai_url: "http://127.0.0.1:9090".into(),
            ollama_log: None,
            event_log: true,
            docker: true,
            app_logs: Vec::new(),
            pause_apps: Vec::new(),
            pause: Default::default(),
        }
    }
}

/// One app using a model (or the GPU) for a stretch of time.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AiRun {
    pub id: i64,
    /// Who: `forge`, `invokeai`, `docker:open-webui`, `proc:newsletter.exe`,
    /// `addr:192.168.1.9` or `gpu` (not known).
    pub app: String,
    pub model: String,
    /// Where the model ran: Ollama, InvokeAI, GPU, or a Forge backend.
    pub source: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub requests: i64,
    pub what: String,
    /// GPU energy over the run, its share when apps overlapped.
    pub energy_wh: f64,
    /// done, failed, running or canceled.
    pub outcome: String,
    #[serde(skip)]
    pub ext_key: Option<String>,
    pub task_id: Option<i64>,
    /// More about a call from an app's own log: kind of job, tokens,
    /// error, source (see `applog`).
    #[serde(skip_serializing_if = "Value::is_null")]
    pub detail: Value,
}

impl AiRun {
    pub fn seconds(&self) -> i64 {
        (self.ended_at - self.started_at).num_seconds().max(0)
    }
}

/// A problem with running models.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AiEvent {
    pub id: i64,
    pub at: DateTime<Utc>,
    /// driver_reset, gpu_error, hardware_error, out_of_vram, out_of_memory,
    /// model_crash, app_crash, container_stopped, pc_restart, blue_screen.
    pub kind: String,
    /// Where Forge read it: "Windows event log", "Ollama's log", "Docker"…
    pub source: String,
    pub summary: String,
    pub detail: String,
    /// What was going on at the time.
    pub context: Value,
    #[serde(skip)]
    pub ext_key: String,
}

/// An app Forge has seen use a model.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Caller {
    pub key: String,
    /// The name you gave it, if any.
    pub name: Option<String>,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    /// The program's command line or the container's image, as a hint.
    pub hint: String,
}

/// Words for each kind of problem.
pub fn kind_words(kind: &str) -> &'static str {
    match kind {
        "driver_reset" => "driver reset",
        "gpu_error" => "GPU driver error",
        "hardware_error" => "hardware error",
        "out_of_vram" => "out of VRAM",
        "out_of_memory" => "out of memory",
        "model_crash" => "model crashed",
        "app_crash" => "app crashed",
        "container_stopped" => "container stopped",
        "pc_restart" => "PC restarted",
        "blue_screen" => "blue screen",
        _ => "problem",
    }
}

/// Serious kinds show red; the rest amber.
pub fn is_serious(kind: &str) -> bool {
    matches!(
        kind,
        "driver_reset"
            | "hardware_error"
            | "out_of_vram"
            | "pc_restart"
            | "blue_screen"
            | "gpu_error"
    )
}

/// What to try, for each kind of problem.
pub fn tips(kind: &str) -> &'static [&'static str] {
    match kind {
        "driver_reset" => &[
            "Update the NVIDIA driver. The Studio driver is usually the steadier one for AI work.",
            "Drop any GPU overclock, and try a slightly lower power limit (90%, in MSI Afterburner or with nvidia-smi -pl).",
            "Look at the GPU's heat and power just before (the red line on Live use). Better airflow helps.",
            "If resets only come in long heavy runs, Windows' TdrDelay setting gives the GPU longer before a reset. It's a registry change, so read up first.",
        ],
        "gpu_error" => &[
            "Update the NVIDIA driver.",
            "Run the GPU at stock settings: no overclock or undervolt.",
            "If it keeps happening with one model, note which one and try another quant of it.",
        ],
        "hardware_error" => &[
            "Hardware errors under load usually come from power, a loose PCIe card or an overclock. Run at stock settings.",
            "Check that the GPU's power cable (12V-2x6) is pushed fully home.",
        ],
        "out_of_vram" => &[
            "Let Ollama keep only one big model loaded: set OLLAMA_MAX_LOADED_MODELS=1.",
            "Use a smaller context or a smaller quant for the model.",
            "When InvokeAI or another GPU app needs the room, add it to Forge's step-aside list. Forge then unloads its models while that app runs.",
        ],
        "out_of_memory" => &[
            "Close big programs while models run, or let fewer models spill into system RAM.",
            "For Docker and WSL, set a memory limit you're happy with in .wslconfig (memory=48GB, say).",
            "Keep the page file on and system-managed.",
        ],
        "model_crash" => &[
            "Update Ollama.",
            "Try the model with a smaller context (num_ctx).",
            "If the same model crashes again and again, pull it again (the file may be damaged) or try another quant.",
        ],
        "app_crash" => &["Update the program.", "Look in the program's own log around the time of the crash."],
        "container_stopped" => &[
            "Exit code 137 means it was killed, usually for memory. Raise the WSL memory limit in .wslconfig.",
            "Read the container's own log: docker logs <name>.",
        ],
        "pc_restart" => &[
            "A sudden restart under GPU load usually points to power: the power supply, its cables or the power limit.",
            "See what was running just before (below).",
        ],
        "blue_screen" => &["Note the stop code, and update the driver it names.", "Run at stock settings."],
        _ => &[],
    }
}

/// A plain name for an app key.
pub fn app_name(key: &str, names: &BTreeMap<String, String>) -> String {
    if let Some(n) = names.get(key) {
        return n.clone();
    }
    if let Some(f) = sources::friendly_name(key) {
        return f.to_string();
    }
    match key {
        "forge" => "Forge".into(),
        tracker::UNKNOWN_GPU => "GPU busy, not known".into(),
        "ollama" => "Ollama, other app".into(),
        _ => {
            if let Some(l) = key.strip_prefix("log:") {
                l.to_string()
            } else if let Some(a) = key.strip_prefix("app:") {
                a.to_string()
            } else if let Some(p) = key.strip_prefix("proc:") {
                p.to_string()
            } else if let Some(c) = key.strip_prefix("docker:") {
                format!("{c} (Docker)")
            } else if let Some(a) = key.strip_prefix("addr:") {
                format!("Another PC, {a}")
            } else {
                key.to_string()
            }
        }
    }
}

/// A steady colour for each app.
pub fn app_color(key: &str, name: &str) -> &'static str {
    let n = name.to_ascii_lowercase();
    if key == "forge" {
        return "#2b59ff";
    }
    if key == tracker::UNKNOWN_GPU {
        return "#9aa1ad";
    }
    if n.contains("invoke") {
        return "#8e5bb5";
    }
    if n.contains("open webui") {
        return "#2f8a4c";
    }
    const MORE: [&str; 6] = [
        "#d9661f", "#0f8b8d", "#c2417a", "#8a7a12", "#5b6ee1", "#b5523b",
    ];
    let h = key
        .bytes()
        .fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize));
    MORE[h % MORE.len()]
}

/// Merge overlapping stretches; the total time the GPU had AI work.
pub fn busy_seconds(runs: &[AiRun]) -> i64 {
    let mut spans: Vec<(DateTime<Utc>, DateTime<Utc>)> =
        runs.iter().map(|r| (r.started_at, r.ended_at)).collect();
    spans.sort();
    let mut total = 0;
    let mut cur: Option<(DateTime<Utc>, DateTime<Utc>)> = None;
    for (s, e) in spans {
        match cur {
            Some((cs, ce)) if s <= ce => cur = Some((cs, ce.max(e))),
            Some((cs, ce)) => {
                total += (ce - cs).num_seconds();
                cur = Some((s, e));
            }
            None => cur = Some((s, e)),
        }
    }
    if let Some((cs, ce)) = cur {
        total += (ce - cs).num_seconds();
    }
    total
}

/// Runs going on within two minutes either side of a moment.
pub fn running_at(runs: &[AiRun], at: DateTime<Utc>) -> Vec<&AiRun> {
    let pad = Duration::minutes(2);
    runs.iter()
        .filter(|r| r.started_at - pad <= at && at <= r.ended_at + pad)
        .collect()
}

/// What problems of one kind had in common, in plain words: which app was
/// at work, how full the VRAM was, how hard the GPU was drawing.
pub fn patterns(
    events: &[AiEvent],
    runs: &[AiRun],
    minutes: &[Minute],
    names: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut by_kind: BTreeMap<&str, Vec<&AiEvent>> = BTreeMap::new();
    for e in events {
        by_kind.entry(e.kind.as_str()).or_default().push(e);
    }
    let top_power = minutes
        .iter()
        .filter_map(|m| m.power_avg_w)
        .fold(0.0, f64::max);
    let minute_at = |at: DateTime<Utc>| {
        minutes
            .iter()
            .filter(|m| (m.at - at).num_seconds().abs() <= 90)
            .max_by(|a, b| {
                a.vram_max_mb
                    .partial_cmp(&b.vram_max_mb)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    };
    let mut out = Vec::new();
    for (kind, list) in by_kind {
        let n = list.len();
        if n < 2 {
            continue;
        }
        let words = kind_words(kind);
        let mut apps: BTreeMap<String, usize> = BTreeMap::new();
        let mut models: BTreeMap<String, usize> = BTreeMap::new();
        let (mut full, mut hot, mut known) = (0, 0, 0);
        for e in &list {
            let mut seen_app = std::collections::BTreeSet::new();
            let mut seen_model = std::collections::BTreeSet::new();
            for r in running_at(runs, e.at) {
                seen_app.insert(r.app.clone());
                for m in r.model.split(", ").filter(|m| !m.is_empty()) {
                    seen_model.insert(m.to_string());
                }
            }
            for a in seen_app {
                *apps.entry(a).or_default() += 1;
            }
            for m in seen_model {
                *models.entry(m).or_default() += 1;
            }
            if let Some(m) = minute_at(e.at) {
                known += 1;
                if let (Some(v), Some(t)) = (m.vram_max_mb, m.vram_total_mb) {
                    if t > 0.0 && v / t >= 0.95 {
                        full += 1;
                    }
                }
                if top_power > 100.0 && m.power_avg_w.is_some_and(|p| p >= top_power * 0.85) {
                    hot += 1;
                }
            }
        }
        let half = |c: usize| c * 2 >= n && c >= 2;
        if let Some((a, c)) = apps
            .iter()
            .max_by_key(|(_, c)| **c)
            .filter(|(_, c)| half(**c))
        {
            out.push(format!(
                "{c} of {n} {words}s happened while {} was running.",
                app_name(a, names)
            ));
        }
        if let Some((m, c)) = models
            .iter()
            .max_by_key(|(_, c)| **c)
            .filter(|(_, c)| half(**c))
        {
            out.push(format!("{c} of {n} {words}s happened with {m} at work."));
        }
        if known > 0 && half(full) {
            out.push(format!(
                "{full} of {n} {words}s happened with the VRAM at least 95% full."
            ));
        }
        if known > 0 && half(hot) {
            out.push(format!("{hot} of {n} {words}s happened with the GPU near the most power it drew in this time."));
        }
        if out.iter().all(|l| !l.contains(words)) {
            out.push(format!("{n} {words}s, with nothing clear in common yet."));
        }
    }
    out
}

/// "Most days around 7 am" for an app that keeps a routine.
pub fn usual_time(starts: &[DateTime<Utc>], tz: Tz) -> Option<String> {
    if starts.len() < 3 {
        return None;
    }
    let mut days = std::collections::BTreeSet::new();
    let mut hours = [0usize; 24];
    for s in starts {
        let l = s.with_timezone(&tz);
        days.insert(l.date_naive());
        hours[l.hour() as usize] += 1;
    }
    let (h, c) = hours.iter().enumerate().max_by_key(|(_, c)| **c)?;
    let near = c + hours[(h + 23) % 24] + hours[(h + 1) % 24];
    if days.len() < 3 || near * 10 < starts.len() * 6 {
        return None;
    }
    let label = match h {
        0 => "midnight".to_string(),
        12 => "noon".to_string(),
        h if h < 12 => format!("{h} am"),
        h => format!("{} pm", h - 12),
    };
    Some(format!("on {} days, mostly around {label}", days.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(app: &str, model: &str, s: i64, e: i64) -> AiRun {
        AiRun {
            app: app.into(),
            model: model.into(),
            started_at: DateTime::from_timestamp(1_765_000_000 + s, 0).unwrap(),
            ended_at: DateTime::from_timestamp(1_765_000_000 + e, 0).unwrap(),
            ..Default::default()
        }
    }

    #[test]
    fn busy_time_counts_overlap_once() {
        let r = [
            run("forge", "a", 0, 100),
            run("invokeai", "b", 50, 150),
            run("x", "c", 300, 310),
        ];
        assert_eq!(busy_seconds(&r), 160);
    }

    #[test]
    fn names_and_colours() {
        let mut names = BTreeMap::new();
        assert_eq!(app_name("docker:open-webui", &names), "Open WebUI");
        assert_eq!(app_name("proc:python main.py", &names), "python main.py");
        names.insert("proc:python main.py".to_string(), "Newsletter".to_string());
        assert_eq!(app_name("proc:python main.py", &names), "Newsletter");
        assert_eq!(app_color("docker:invokeai", "InvokeAI"), "#8e5bb5");
        assert_eq!(app_color("proc:a", "a"), app_color("proc:a", "a"));
    }

    #[test]
    fn patterns_say_what_problems_share() {
        let runs = [
            run("invokeai", "FLUX.1 schnell", 0, 1000),
            run("forge", "qwen3.8:27b", 5000, 6000),
        ];
        let ev = |s: i64| AiEvent {
            at: DateTime::from_timestamp(1_765_000_000 + s, 0).unwrap(),
            kind: "driver_reset".into(),
            ..Default::default()
        };
        let events = [ev(100), ev(900), ev(5500)];
        let minutes: Vec<Minute> = [100, 900, 5500]
            .iter()
            .map(|s| Minute {
                at: DateTime::from_timestamp(1_765_000_000 + s, 0).unwrap(),
                vram_max_mb: Some(32_000.0),
                vram_total_mb: Some(32_600.0),
                power_avg_w: Some(560.0),
                ..Default::default()
            })
            .collect();
        let p = patterns(&events, &runs, &minutes, &BTreeMap::new());
        assert!(
            p.contains(&"2 of 3 driver resets happened while InvokeAI was running.".to_string()),
            "{p:?}"
        );
        assert!(
            p.iter()
                .any(|l| l.starts_with("3 of 3 driver resets happened with the VRAM")),
            "{p:?}"
        );
        assert!(patterns(&events[..1], &runs, &minutes, &BTreeMap::new()).is_empty());
    }

    #[test]
    fn a_daily_routine_is_spotted() {
        let tz: Tz = "Pacific/Auckland".parse().unwrap();
        // 7:05 am NZ (18:05 UTC the day before) on four days.
        let starts: Vec<DateTime<Utc>> = (0..4)
            .map(|d| DateTime::from_timestamp(1_764_957_900 + d * 86_400, 0).unwrap())
            .collect();
        let u = usual_time(&starts, tz).unwrap();
        assert!(u.starts_with("on 4 days, mostly around"), "{u}");
        assert!(usual_time(&starts[..2], tz).is_none());
    }
}
