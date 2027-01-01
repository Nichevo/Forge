//! The Forge background service (`forged`, or `forge serve`).
//!
//! It runs queued tasks on the right backend when there is room (free VRAM
//! for local GPUs, a slot limit for every backend), fires schedules and
//! catches up the ones missed while the PC slept, holds approvals until
//! someone answers, and serves a small JSON API for the CLI and for paired
//! devices on your tailnet.
//!
//! It listens only on this PC (127.0.0.1) or a Tailscale address. Every API
//! call needs a device token: the CLI on this PC reads its token from the
//! data folder; phones and laptops are paired once with `forge devices pair`.

mod agent;
mod api;
mod auth;
mod bench_api;
mod bin_api;
mod blockout_api;
mod carry_on_api;
mod clips_api;
mod code_api;
mod code_notes_api;
mod connections_api;
pub mod desktop;
mod dock;
mod dock_views;
mod docker_api;
pub(crate) mod docs_api;
mod editor_api;
mod events_api;
mod feedback_api;
mod grading_api;
mod guardrails_api;
mod gui_api;
mod health_api;
mod helpers_api;
mod home_api;
mod lineup_api;
pub mod mcp;
mod memory_api;
mod metrics;
mod mockups_api;
mod models_api;
mod moments_api;
mod next_ask_api;
mod notes_api;
mod noticed_api;
mod notices_api;
mod oldchats_api;
mod ollama_card_api;
mod outside_api;
mod pairing;
mod pause_all_api;
mod pccare_api;
mod pictures_api;
mod plan_api;
mod preview_api;
mod programs_api;
mod projects_api;
mod quick_api;
mod race_api;
mod reading_api;
mod reports_api;
mod review_api;
mod runbooks_api;
mod sandbox_api;
mod schedule_api;
mod schedule_tools_api;
mod scout_api;
pub mod slowdowns_api;
mod snips_api;
mod task_manager_api;
mod terminal_api;
mod timetable_api;
mod toolkit_api;
#[cfg(windows)]
pub mod tray;
mod trouble_api;
mod try_api;
mod tuning_api;
mod ui;
mod variety_api;
mod vocab_api;
mod voice_api;
mod winlog_api;
mod worker;

use forge_core::Locked;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use forge_core::runner::{Answer, Env};
use forge_core::secrets::Secrets;
use forge_core::{ForgeConfig, Store};
use serde::Serialize;
use tokio::sync::{oneshot, Notify};

pub use agent::{agent_router, new_agent_token, serve_agent};
pub use auth::{hash_token, new_token, read_local_token, LOCAL_TOKEN_FILE};

/// Fire due schedules once (the scheduler does this every 30 seconds).
pub async fn fire_due_schedules(shared: &Arc<Shared>) -> Result<Vec<i64>> {
    worker::fire_due(shared).await
}

/// Where the service finds its files.
#[derive(Debug, Clone)]
pub struct Paths {
    pub config: PathBuf,
    pub db: PathBuf,
    pub data_dir: PathBuf,
}

impl Paths {
    pub fn from_env() -> Result<Self> {
        Ok(Self {
            config: forge_core::config::config_path()?,
            db: forge_core::config::db_path()?,
            data_dir: forge_core::config::data_dir()?,
        })
    }
}

/// A task that is running now.
#[derive(Debug, Clone, Serialize)]
pub struct RunningTask {
    pub task_id: i64,
    pub title: String,
    pub backend: String,
    pub model: String,
    pub started_at: DateTime<Utc>,
    /// The last part of what the model has written, for the live view.
    pub live: String,
    /// What the task has downloaded with its web tools so far.
    #[serde(skip)]
    pub net_bytes: Arc<std::sync::atomic::AtomicU64>,
    /// Megabytes downloaded, filled in when shown.
    pub web_mb: f64,
    /// Time spent waiting for you to answer an approval, which does not
    /// count towards the run time limit.
    #[serde(skip)]
    pub clock: Arc<RunClock>,
    /// Why the task is paused to step aside for another program.
    pub paused: Option<String>,
    /// Tokens of context in use, and the window's size, after the last turn.
    pub context: Option<(u64, u64)>,
    /// What it is doing now, in plain words (its last tool step).
    pub step: Option<String>,
    /// Tool steps so far in this run.
    pub steps: u32,
    /// Waiting for you to answer an approval. A waiting task gives up its
    /// place: it does not count against `max_running` or `max_parallel`,
    /// and when you answer it waits for a turn before carrying on.
    pub waiting: bool,
    /// How long tasks like it usually take on its model, in seconds.
    #[serde(skip)]
    pub typical_secs: Option<f64>,
    /// Its checklist, for the time-left guess.
    #[serde(skip)]
    pub plan: Option<forge_core::eta::Plan>,
    /// How far it says it is (0 to 1), and the working time when it said so.
    #[serde(skip)]
    pub percent: Option<(f64, f64)>,
    /// The time-left guess, filled in when shown.
    pub eta: Option<forge_core::eta::Eta>,
}

/// How long a run has been working, leaving out the time it waited for
/// an approval.
#[derive(Debug)]
pub struct RunClock {
    started: std::time::Instant,
    paused: Mutex<(std::time::Duration, Option<std::time::Instant>)>,
}

impl Default for RunClock {
    fn default() -> Self {
        Self {
            started: std::time::Instant::now(),
            paused: Mutex::new((std::time::Duration::ZERO, None)),
        }
    }
}

impl RunClock {
    pub fn pause(&self) {
        let mut p = self.paused.locked();
        if p.1.is_none() {
            p.1 = Some(std::time::Instant::now());
        }
    }
    pub fn resume(&self) {
        let mut p = self.paused.locked();
        if let Some(since) = p.1.take() {
            p.0 += since.elapsed();
        }
    }
    /// Working time so far.
    pub fn active(&self) -> std::time::Duration {
        let p = self.paused.locked();
        let waiting = p.0 + p.1.map(|s| s.elapsed()).unwrap_or_default();
        self.started.elapsed().saturating_sub(waiting)
    }
}

impl RunningTask {
    /// A copy with `web_mb` filled in from the live counter.
    pub fn snapshot(&self) -> Self {
        let mut t = self.clone();
        t.web_mb = self.net_bytes.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1_048_576.0;
        t.eta = self.eta();
        t
    }

    /// How long it may still take, if Forge has anything to go on. None
    /// while it waits for you or steps aside: its clock is stopped.
    pub fn eta(&self) -> Option<forge_core::eta::Eta> {
        if self.waiting || self.paused.is_some() {
            return None;
        }
        forge_core::eta::estimate(&forge_core::eta::Progress {
            elapsed: self.clock.active().as_secs_f64(),
            typical: self.typical_secs,
            plan: self.plan,
            percent: self.percent,
        })
    }

    /// A checklist the model sent: lines done and in all, and when the
    /// last one was finished.
    pub fn saw_checklist(&mut self, items: &serde_json::Value) {
        let list = items.as_array().map(Vec::as_slice).unwrap_or_default();
        let total = list.len() as u32;
        let done = list.iter().filter(|i| i["state"] == "done").count() as u32;
        let at = self.clock.active().as_secs_f64();
        let mut plan = self.plan.unwrap_or(forge_core::eta::Plan {
            done_at_start: done,
            ..Default::default()
        });
        if done > plan.done && done > plan.done_at_start {
            plan.last_done_at = Some(at);
        }
        plan.done = done;
        plan.total = total;
        plan.done_at_start = plan.done_at_start.min(done);
        self.plan = Some(plan);
    }
}

/// A schedule that fired late because the PC was off or asleep.
#[derive(Debug, Clone, Serialize)]
pub struct Missed {
    pub schedule: String,
    pub missed: usize,
    pub first: DateTime<Utc>,
    pub last: DateTime<Utc>,
    pub caught_up_as_task: i64,
}

/// State shared by the API and the workers.
pub struct Shared {
    pub paths: Paths,
    pub env: Env,
    pub(crate) approvals: Mutex<HashMap<i64, oneshot::Sender<Answer>>>,
    /// Why Forge is stepping aside for another program right now, if it is.
    pub(crate) stepping_aside: Arc<Mutex<Option<String>>>,
    /// VRAM Forge freed by unloading its own models to step aside, which
    /// its paused tasks will need back (0 when none was freed).
    pub(crate) aside_freed_mb: Mutex<u64>,
    /// The other PCs' GPU readings, and when they were last asked for.
    /// The window's status shows these rather than waiting on each PC.
    pub(crate) agent_reports: Mutex<(Option<std::time::Instant>, serde_json::Value)>,
    /// Programs you added in the window to always step aside for.
    pub(crate) step_aside_list: Mutex<Vec<String>>,
    /// Programs you said Forge never steps aside for.
    pub(crate) never_aside_list: Mutex<Vec<String>>,
    /// Stepping aside as it happens, for the time it costs.
    pub(crate) aside: Mutex<forge_core::aside::Tracker>,
    pub(crate) running: Mutex<HashMap<i64, (RunningTask, tokio::task::AbortHandle)>>,
    pub(crate) missed: Mutex<Vec<Missed>>,
    pub(crate) wake: Notify,
    /// Wakes the runbook loop (a step ended, a run started).
    pub(crate) runbook_wake: Notify,
    /// Set by `POST /api/shutdown` (used by `forge update`).
    pub(crate) shutdown: Notify,
    /// A newer release, if the daily check found one.
    pub(crate) update: Mutex<Option<AvailableUpdate>>,
    /// When Forge last looked for a new release, and whether it reached GitHub.
    pub(crate) update_checked: Mutex<Option<UpdateCheck>>,
    /// "Update when quiet": when you asked. No new task starts, and the
    /// update installs once no task is working (tasks waiting for your
    /// answer are put back in the queue).
    pub(crate) update_when_quiet: Mutex<Option<DateTime<Utc>>>,
    /// Container profiles whose image is being built.
    pub(crate) building: Mutex<std::collections::HashSet<String>>,
    /// Runs going on now that Forge didn't start, Docker's containers, and
    /// how each place the AI use watcher looks is doing.
    pub(crate) ai_now: Mutex<worker::AiNow>,
    /// Apps Forge pauses while the GPU is in heavy use, and how each is.
    pub(crate) pausing: Mutex<worker::PauseNow>,
    /// Slowdowns you felt: the one going on, frame times, PresentMon.
    pub(crate) slow: Mutex<worker::SlowNow>,
    /// PC care: games, the graphics card, the checkup (This PC).
    pub(crate) pc: Mutex<pccare_api::PcNow>,
    /// Where apps that can be paused keep their folders (`%LOCALAPPDATA%`).
    pub(crate) apps_root: Mutex<Option<std::path::PathBuf>>,
    /// The latest readings of this PC, newest last (two hours' worth).
    pub(crate) readings: Mutex<std::collections::VecDeque<forge_core::resources::Reading>>,
    /// Every program now, its graph, usual range and marks.
    pub(crate) programs: Mutex<forge_core::programs::usual::Tracker>,
    /// Each app's network use as Windows recorded it, or why not.
    pub(crate) program_net: Mutex<Option<Result<forge_core::programs::network::Use, String>>>,
    /// Writing Forge's numbers and alerts for a side dock (`dock.rs`).
    pub(crate) dock: dock::Dock,
    /// Why each queued task has not started yet.
    pub(crate) waiting_reasons: Mutex<HashMap<i64, String>>,
    /// When each project last had a task started, so projects take turns.
    pub(crate) last_start: Mutex<HashMap<String, chrono::DateTime<chrono::Utc>>>,
    /// The last epic log line a notice was sent for (`None` until read).
    pub(crate) epic_log_seen: Mutex<Option<i64>>,
    /// Short-lived links that show one mockup in a sandboxed frame.
    pub(crate) frame_tickets: Mutex<HashMap<String, (i64, std::time::Instant)>>,
    /// The latest notifications, for the tray icon and the window.
    pub(crate) notices: Mutex<std::collections::VecDeque<Notice>>,
    /// When the tray icon last asked for notifications.
    pub(crate) tray_seen: Mutex<Option<std::time::Instant>>,
    /// What the tray icon said about the last notification it showed.
    pub(crate) tray_report: Mutex<Option<serde_json::Value>>,
    /// True while you have put new tasks on hold (or everything is paused).
    pub(crate) on_hold: Mutex<bool>,
    /// Pause everything: in force until its time, or until you say.
    pub(crate) pause_all: Mutex<Option<pause_all_api::PauseAll>>,
    /// Block-out times, read from the store once and after a change.
    pub(crate) blockouts: Mutex<Option<Vec<forge_core::ai_use::blockout::Blockout>>>,
    /// Model downloads, by "backend/model".
    pub(crate) pulls: Mutex<HashMap<String, models_api::Pull>>,
    /// Runs whose answers are being scored now.
    pub(crate) scoring: Mutex<std::collections::HashSet<i64>>,
    /// Projects whose summary is being rewritten on request now.
    pub(crate) refreshing_note: Mutex<std::collections::HashSet<String>>,
    /// True while a Noticed look runs, so two never overlap. Kept per
    /// service, not for the whole program, so the tests' many services
    /// don't wait on each other's looks.
    pub(crate) noticed_looking: std::sync::atomic::AtomicBool,
    /// Held while a model is asked for a suggested next ask, so the window
    /// and the quiet-time loop never both ask for the same answer.
    pub(crate) next_ask: tokio::sync::Mutex<()>,
    http: reqwest::Client,
}

/// A notification: a task finished, failed or needs you, and so on.
#[derive(Debug, Clone, Serialize)]
pub struct Notice {
    pub id: u64,
    pub at: chrono::DateTime<chrono::Utc>,
    pub title: String,
    pub body: String,
    /// done, failed, question, waiting, info.
    pub kind: String,
    /// What it is about (see `notice_topic`), so one sort can be quieted.
    pub topic: String,
    /// Where in the window it leads, e.g. `#/tasks/12`.
    pub link: String,
    /// It pops up; false: kept in the history only.
    pub pops: bool,
}

/// What a notification is about, finer than its kind, from its title.
pub(crate) fn notice_topic(title: &str, tags: &str) -> String {
    let t = title.to_lowercase();
    let topic = if t.starts_with("reminder: ") {
        "reminder"
    } else if t.starts_with("approve?") {
        "approval"
    } else if t.starts_with("waiting for you") {
        "task-waiting"
    } else if t.starts_with("done: task") && t.ends_with("(important)") {
        // Its own kind, so quieting everyday Done notices keeps these.
        "task-important"
    } else if t.starts_with("done: task") {
        "task-done"
    } else if t.starts_with("failed: task") || t.contains("could not run") {
        "task-failed"
    } else if t.starts_with("for you: task") {
        "your-step"
    } else if t.starts_with("epic #") {
        match tags {
            "white_check_mark" => "epic-done",
            "warning" => "epic-stuck",
            "question" => "epic-review",
            "moneybag" => "epic-budget",
            _ => "epic-milestone",
        }
    } else if t.starts_with("bench round") {
        "bench"
    } else if t.starts_with("model scout") {
        "scout"
    } else if t.starts_with("tried ") {
        "model-trial"
    } else if t.contains("morning report") {
        "report"
    } else if t.contains("memory") {
        "memory"
    } else if t.starts_with("gpu: ") {
        "app-pause"
    } else if t.starts_with("windows: ") {
        "windows-events"
    } else if t.starts_with("slowdown: ") {
        "slowdowns"
    } else if t.starts_with("pc: ") {
        "pc-care"
    } else if t.contains("is available") {
        "update"
    } else if tags == "test" {
        "test"
    } else {
        return notice_kind(tags).to_string();
    };
    topic.to_string()
}

/// Sorts of notification that stay in the history without popping up:
/// progress you can see in the window when you look.
const QUIET_BY_DEFAULT: &[&str] = &["bench", "epic-milestone", "memory", "app-pause"];

/// Sorts you asked not to pop up (Settings key), from "Didn't need this".
pub(crate) const QUIET_TOPICS_KEY: &str = "notices_quiet_topics";

/// Notifications kept for the tray and the window.
const NOTICES_KEPT: usize = 100;

/// The kind of notification from its ntfy tags.
fn notice_kind(tags: &str) -> &'static str {
    match tags {
        "white_check_mark" => "done",
        "x" | "warning" => "failed",
        "question" | "raising_hand" => "question",
        "hourglass" => "waiting",
        "test" => "test",
        _ => "info",
    }
}

/// The page a notification leads to: the task it names, if any.
fn notice_link(title: &str) -> String {
    let lower = title.to_lowercase();
    // Your own words, which may name a task: Home shows the note itself.
    if lower.starts_with("reminder: ") {
        return "#/".into();
    }
    if let Some(i) = lower.find("task ") {
        let digits: String = lower[i + 5..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if !digits.is_empty() {
            return format!("#/tasks/{digits}");
        }
    }
    if lower.contains("morning report") {
        return "#/report".into();
    }
    if lower.contains("memory") {
        return "#/memory".into();
    }
    if lower.starts_with("gpu: ") {
        return "#/ai-use".into();
    }
    if lower.starts_with("windows: ") {
        return "#/events".into();
    }
    "#/".into()
}

/// Readings kept for the window's charts: one every 2 seconds for two hours.
pub(crate) const READINGS_KEPT: usize = 3600;

/// A newer version of Forge that has been published.
#[derive(Debug, Clone, Serialize)]
pub struct AvailableUpdate {
    pub version: String,
    pub page: String,
    pub notes: String,
}

/// The last look for a new release.
#[derive(Debug, Clone, Serialize)]
pub struct UpdateCheck {
    pub at: chrono::DateTime<chrono::Utc>,
    /// Why the look failed, if it did.
    pub error: Option<String>,
    /// A newer release whose downloads are still being built.
    pub building: Option<String>,
}

impl Shared {
    /// Show a task as running, for tests and sample windows: it started
    /// `minutes` ago, tasks like it took `typical` seconds, and its
    /// checklist and step are as given. Nothing runs; it stays until the
    /// service stops.
    #[doc(hidden)]
    pub fn demo_running(
        &self,
        task_id: i64,
        model: &str,
        minutes: u64,
        typical: Option<f64>,
        checklist: Option<&serde_json::Value>,
        step: Option<&str>,
    ) {
        let title = self
            .store()
            .ok()
            .and_then(|s| s.get_task(task_id).ok().flatten())
            .map(|t| t.title)
            .unwrap_or_default();
        let ago = std::time::Duration::from_secs(minutes * 60);
        let clock = RunClock {
            started: std::time::Instant::now()
                .checked_sub(ago)
                .unwrap_or_else(std::time::Instant::now),
            paused: Mutex::new((std::time::Duration::ZERO, None)),
        };
        let mut t = RunningTask {
            task_id,
            title,
            backend: "local".into(),
            model: model.into(),
            started_at: Utc::now() - chrono::Duration::minutes(minutes as i64),
            live: String::new(),
            net_bytes: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            web_mb: 0.0,
            clock: Arc::new(clock),
            paused: None,
            context: None,
            step: step.map(str::to_string),
            steps: 12,
            waiting: false,
            typical_secs: typical,
            plan: None,
            percent: None,
            eta: None,
        };
        if let Some(list) = checklist {
            // As if the lines done so far were finished one by one, the
            // last a minute ago.
            let done = list
                .as_array()
                .map_or(0, |a| a.iter().filter(|i| i["state"] == "done").count())
                as u32;
            t.plan = Some(forge_core::eta::Plan {
                done,
                total: list.as_array().map_or(0, Vec::len) as u32,
                done_at_start: 0,
                last_done_at: Some(ago.as_secs_f64() - 60.0),
            });
        }
        let handle = tokio::spawn(std::future::pending::<()>()).abort_handle();
        self.running.locked().insert(task_id, (t, handle));
    }

    pub fn new(paths: Paths, config: ForgeConfig) -> Self {
        let secrets = Arc::new(Secrets::new(config.secrets.clone()));
        Self {
            env: Env {
                config,
                secrets,
                data_dir: paths.data_dir.clone(),
            },
            paths,
            approvals: Mutex::new(HashMap::new()),
            stepping_aside: Arc::new(Mutex::new(None)),
            noticed_looking: std::sync::atomic::AtomicBool::new(false),
            next_ask: tokio::sync::Mutex::new(()),
            aside_freed_mb: Mutex::new(0),
            agent_reports: Mutex::new((None, serde_json::Value::Array(Vec::new()))),
            step_aside_list: Mutex::new(Vec::new()),
            never_aside_list: Mutex::new(Vec::new()),
            aside: Mutex::new(Default::default()),
            running: Mutex::new(HashMap::new()),
            missed: Mutex::new(Vec::new()),
            wake: Notify::new(),
            runbook_wake: Notify::new(),
            shutdown: Notify::new(),
            update: Mutex::new(None),
            update_checked: Mutex::new(None),
            update_when_quiet: Mutex::new(None),
            readings: Mutex::new(std::collections::VecDeque::new()),
            programs: Mutex::default(),
            program_net: Mutex::new(None),
            dock: dock::Dock::default(),
            ai_now: Mutex::new(Default::default()),
            pausing: Mutex::new(Default::default()),
            slow: Mutex::new(Default::default()),
            pc: Mutex::new(Default::default()),
            apps_root: Mutex::new(std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from)),
            building: Mutex::new(std::collections::HashSet::new()),
            waiting_reasons: Mutex::new(HashMap::new()),
            last_start: Mutex::new(HashMap::new()),
            epic_log_seen: Mutex::new(None),
            frame_tickets: Mutex::new(HashMap::new()),
            notices: Mutex::new(std::collections::VecDeque::new()),
            tray_seen: Mutex::new(None),
            tray_report: Mutex::new(None),
            on_hold: Mutex::new(false),
            pause_all: Mutex::new(None),
            blockouts: Mutex::new(None),
            pulls: Mutex::new(HashMap::new()),
            scoring: Mutex::new(std::collections::HashSet::new()),
            refreshing_note: Mutex::new(std::collections::HashSet::new()),
            http: reqwest::Client::new(),
        }
    }

    /// The latest reading of this PC, if the sampler has taken one.
    pub(crate) fn reading(&self) -> Option<forge_core::resources::Reading> {
        self.readings.locked().back().cloned()
    }

    /// Set the runs other apps have going now, as the AI use watcher does:
    /// for tests and the screenshot demo.
    pub fn set_ai_runs_now(&self, runs: Vec<forge_core::ai_use::AiRun>) {
        self.ai_now.locked().runs = runs;
    }

    /// Read every app's own AI log once, as the AI use watcher does every
    /// 10 s: for tests and the screenshot demo.
    pub fn read_app_logs_once(self: &Arc<Self>) {
        worker::read_app_logs_once(self);
    }

    /// Unload every idle Ollama model, as Forge does every 30 seconds
    /// while everything is paused: for tests.
    pub async fn unload_idle_models(&self) {
        worker::unload_idle_models(self).await;
    }

    /// Decide on pausing apps for one reading at `now`, as the sampler
    /// does every 2 seconds: for tests.
    pub fn pause_apps_tick(
        &self,
        r: &forge_core::resources::Reading,
        now: chrono::DateTime<chrono::Utc>,
    ) {
        worker::pause_for_heavy_use_at(self, r, false, None, now);
    }

    /// Look for apps that can be paused under `root` instead of
    /// `%LOCALAPPDATA%`: for tests.
    pub fn set_apps_root(&self, root: Option<std::path::PathBuf>) {
        *self.apps_root.locked() = root;
        self.pausing.locked().reload = true;
    }

    /// [`Shared::pause_apps_tick`] while Forge's tasks want the GPU (`wants`
    /// names them): for tests.
    pub fn pause_apps_tick_wanting(
        &self,
        r: &forge_core::resources::Reading,
        wants: Option<&str>,
        now: chrono::DateTime<chrono::Utc>,
    ) {
        worker::pause_for_heavy_use_at(self, r, false, wants.map(str::to_string), now);
    }

    /// Take in a made-up list of programs, for tests and screenshots.
    pub fn note_programs(
        &self,
        at: chrono::DateTime<chrono::Utc>,
        procs: Vec<forge_core::programs::Proc>,
        windows: &forge_core::programs::Windows,
    ) -> Result<()> {
        let store = self.store()?;
        let mut t = self.programs.locked();
        t.note(at, procs, windows);
        t.save(&store, at)
    }

    /// Add a reading of this PC, as the sampler does: for tests and the
    /// screenshot demo.
    pub fn add_reading(&self, r: forge_core::resources::Reading) {
        let mut list = self.readings.locked();
        list.push_back(r);
        while list.len() > READINGS_KEPT {
            list.pop_front();
        }
    }

    /// Write a problem to the service's log and the failure log.
    pub(crate) fn problem(&self, p: forge_core::problems::NewProblem) {
        let store = self.store().ok();
        forge_core::problems::log(store.as_ref(), &self.env.secrets, p);
    }

    /// Log an error from one of the service's own loops.
    pub(crate) fn error(&self, source: &str, e: &anyhow::Error) {
        self.problem(forge_core::problems::NewProblem::from_error(source, e));
    }

    /// What the PC was doing, for a problem's context.
    pub(crate) fn pc_now(&self) -> serde_json::Value {
        let r = self.reading();
        serde_json::json!({
            "cpu_percent": r.as_ref().map(|r| r.cpu_percent),
            "ram_used_mb": r.as_ref().map(|r| r.ram_used_mb),
            "ram_total_mb": r.as_ref().map(|r| r.ram_total_mb),
            "disk_free_mb": r.as_ref().and_then(|r| r.disk_free_mb),
            "gpus": r.as_ref().map(|r| &r.gpus),
            "forge": r.as_ref().map(|r| &r.forge),
            "model_server": r.as_ref().map(|r| &r.model_server),
            "others_cpu_percent": r.as_ref().map(|r| r.others.cpu_percent),
            "fullscreen": r.as_ref().and_then(|r| r.others.fullscreen.clone()),
            "stepping_aside": *self.stepping_aside.locked(),
            "running": self.running.locked().len(),
        })
    }

    pub(crate) fn set_waiting_reason(&self, task_id: i64, why: Option<String>) {
        let mut w = self.waiting_reasons.locked();
        match why {
            Some(why) => {
                w.insert(task_id, why);
            }
            None => {
                w.remove(&task_id);
            }
        }
    }

    /// The sorts of notification you asked not to pop up.
    pub(crate) fn quiet_topics(&self) -> Vec<String> {
        self.store()
            .ok()
            .and_then(|s| s.get_setting(QUIET_TOPICS_KEY).ok().flatten())
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    /// Keep a notification: in the history, and (if it pops) for the tray
    /// and the window. `pops: None` decides by its sort.
    pub(crate) fn add_notice_as(&self, title: &str, body: &str, tags: &str, pops: Option<bool>) {
        let topic = notice_topic(title, tags);
        let kind = notice_kind(tags);
        let pops = kind == "test"
            || (pops.unwrap_or(!QUIET_BY_DEFAULT.contains(&topic.as_str()))
                && !self.quiet_topics().contains(&topic)
                // While everything is paused: kept in the bell, not popped up.
                && !pause_all_api::hold_notice(self));
        let body = self.env.secrets.redact(body);
        let link = notice_link(title);
        let stored = self
            .store()
            .and_then(|s| s.add_notice(title, &body, kind, &topic, &link, pops))
            .ok();
        let mut list = self.notices.locked();
        let id = stored
            .map(|i| i as u64)
            .filter(|i| list.back().is_none_or(|n| *i > n.id))
            .unwrap_or_else(|| list.back().map_or(1, |n| n.id + 1));
        list.push_back(Notice {
            id,
            at: chrono::Utc::now(),
            title: title.to_string(),
            body,
            kind: kind.into(),
            topic,
            link,
            pops,
        });
        while list.len() > NOTICES_KEPT {
            list.pop_front();
        }
    }

    pub(crate) fn wake_runbooks(&self) {
        self.runbook_wake.notify_one();
    }

    pub(crate) fn add_notice(&self, title: &str, body: &str, tags: &str) {
        self.add_notice_as(title, body, tags, None);
    }

    /// True if the tray icon has asked for notifications in the last 30
    /// seconds, so the window leaves notifying to it.
    pub(crate) fn tray_running(&self) -> bool {
        self.tray_seen
            .locked()
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(30))
    }

    pub fn store(&self) -> Result<Store> {
        Store::open(&self.paths.db)
    }

    /// Notify you: in the tray and the window on this PC, and on your phone
    /// through ntfy if it is set up. Failures are ignored: a notification is
    /// a convenience, not part of the work.
    pub(crate) async fn notify(&self, title: &str, body: &str, tags: &str) {
        self.notify_as(title, body, tags, None).await;
    }

    /// `notify`, saying whether it pops up (`None`: by its sort). One that
    /// doesn't pop up is kept in the history and not sent to your phone.
    pub(crate) async fn notify_as(&self, title: &str, body: &str, tags: &str, pops: Option<bool>) {
        self.add_notice_as(title, body, tags, pops);
        if !self.notices.locked().back().is_some_and(|n| n.pops) {
            return;
        }
        let Some(url) = self.env.config.daemon.ntfy_url.as_deref() else {
            return;
        };
        let body = self.env.secrets.redact(body);
        let _ = self
            .http
            .post(url)
            .header("Title", title)
            .header("Tags", tags)
            .body(body)
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await;
    }
}

/// Wait until someone asks the service to stop through the API.
pub async fn wait_for_shutdown(shared: &Shared) {
    shared.shutdown.notified().await
}

/// Only this PC or a Tailscale address may be listened on.
pub fn check_listen_address(addr: &str) -> Result<SocketAddr> {
    let sa: SocketAddr = addr
        .parse()
        .with_context(|| format!("'{addr}' is not an address like 127.0.0.1:7171"))?;
    let ok = match sa.ip() {
        IpAddr::V4(ip) => {
            let o = ip.octets();
            ip.is_loopback() || (o[0] == 100 && (64..128).contains(&o[1]))
        }
        IpAddr::V6(ip) => {
            let s = ip.segments();
            ip.is_loopback() || (s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0)
        }
    };
    if !ok {
        bail!(
            "Forge only listens on this PC (127.0.0.1) or a Tailscale address (100.x.y.z), not {}. \
             To reach Forge from your other devices, keep 127.0.0.1 and run `tailscale serve 7171`",
            sa.ip()
        );
    }
    Ok(sa)
}

/// The HTTP API.
pub fn app(shared: Arc<Shared>) -> axum::Router {
    api::router(shared)
}

/// Start the queue worker and the scheduler.
pub fn spawn_workers(shared: Arc<Shared>) -> Vec<tokio::task::JoinHandle<()>> {
    worker::start_sampler(shared.clone());
    worker::start_network_record(shared.clone());
    worker::start_frames(shared.clone());
    dock::start(shared.clone());
    pccare_api::start(shared.clone());
    if let Ok(store) = shared.store() {
        forge_core::conda::load_choice(&store);
    }
    vec![
        tokio::spawn(worker::watch_stepping_aside(shared.clone())),
        tokio::spawn(worker::watch_ai_use(shared.clone())),
        tokio::spawn(worker::keep_command_history(shared.clone())),
        tokio::spawn(docker_api::watch_containers(shared.clone())),
        tokio::spawn(docker_api::start_docker_at_launch(shared.clone())),
        tokio::spawn(programs_api::watch_programs(shared.clone())),
        tokio::spawn(ollama_card_api::watch(shared.clone())),
        tokio::spawn(winlog_api::watch(shared.clone())),
        tokio::spawn(runbooks_api::run_runbooks(shared.clone())),
        tokio::spawn(timetable_api::run_timetable(shared.clone())),
        tokio::spawn(docs_api::embed_loop(shared.clone())),
        tokio::spawn(worker::run_queue(shared.clone())),
        tokio::spawn(worker::run_schedules(shared.clone())),
        tokio::spawn(grading_api::run_scoring(shared.clone())),
        tokio::spawn(notes_api::run_notes(shared.clone())),
        tokio::spawn(moments_api::run_quiet_work(shared.clone())),
        tokio::spawn(bin_api::run_bin(shared.clone())),
        tokio::spawn(feedback_api::run_lookback(shared.clone())),
        tokio::spawn(variety_api::run_variety(shared.clone())),
        tokio::spawn(bench_api::run_bench(shared.clone())),
        tokio::spawn(scout_api::run_scout(shared.clone())),
        tokio::spawn(schedule_tools_api::run_practice(shared.clone())),
        tokio::spawn(memory_api::keep_in_sync(shared.clone())),
        tokio::spawn(noticed_api::watch(shared.clone())),
        tokio::spawn(events_api::run_github(shared.clone())),
        tokio::spawn(worker::update_when_quiet(shared.clone())),
        tokio::spawn(pause_all_api::watch(shared.clone())),
        tokio::spawn(worker::check_updates(shared)),
    ]
}

/// Prepare the database after a crash or restart and write this PC's
/// token for the CLI.
pub fn prepare(shared: &Shared) -> Result<()> {
    let store = shared.store()?;
    forge_core::problems::import_crashes(&store, &shared.env.secrets, &shared.paths.data_dir)?;
    // Repeats logged by older versions, one line each, become one.
    store.merge_repeat_problems()?;
    if let Some(held) = store.get_setting("on_hold")? {
        *shared.on_hold.locked() = held.as_bool().unwrap_or(false);
    }
    // A pause of everything kept from before the restart.
    pause_all_api::load(shared, &store)?;
    // A doc pack left half built when Forge stopped is marked as failed.
    let _ = forge_core::docs::Library::new(&shared.paths.data_dir).recover();
    if let Some(list) = store.get_setting("step_aside_for")? {
        *shared.step_aside_list.locked() = serde_json::from_value(list).unwrap_or_default();
    }
    if let Some(list) = store.get_setting(forge_core::aside::NEVER_KEY)? {
        *shared.never_aside_list.locked() = serde_json::from_value(list).unwrap_or_default();
    }
    // Each task's run that was going when Forge stopped.
    let mut stopped: std::collections::HashMap<i64, i64> = Default::default();
    for run in store.list_runs(None)? {
        if run.status == forge_core::store::RunStatus::Running {
            store.expire_approvals(Some(run.id))?;
            let e = stopped.entry(run.task_id).or_insert(run.id);
            *e = (*e).max(run.id);
        }
    }
    store.cancel_stale_runs()?;
    // Background commands the restart stopped: each task is told which.
    let saved_jobs = shared.paths.data_dir.join("keep").join("background.json");
    let cut_off = forge_core::background::stopped_by_restart(&saved_jobs);
    forge_core::background::set_save_path(saved_jobs);
    for t in store.tasks_with_status(forge_core::store::TaskStatus::Running)? {
        // Carry on from where it was, when its steps were kept; the run
        // is told its last calls may or may not have happened.
        let from = stopped
            .get(&t.id)
            .copied()
            .filter(|r| store.messages_until(*r, None).is_ok_and(|m| m.len() > 2));
        store.set_task_resume(t.id, from)?;
        store.add_note(
            t.id,
            "forge",
            "message",
            if from.is_some() {
                "Forge restarted while this task was running; it carries on from where it stopped."
            } else {
                "Forge restarted while this task was running; it will run again."
            },
        )?;
        let mine: Vec<_> = cut_off
            .iter()
            .filter(|j| j.task_id == Some(t.id))
            .cloned()
            .collect();
        if let Some(note) = forge_core::background::restart_note(&mine) {
            store.add_note(t.id, "forge", "message", &note)?;
        }
        store.set_task_status(t.id, forge_core::store::TaskStatus::Queued)?;
    }
    auth::write_local_token(&store, &shared.paths.data_dir)
}

/// Your shells, the Code page's runs and its Python prompt run under
/// keepers from now on, and the ones that kept running while Forge was
/// stopped are picked up again.
fn keep_shells(shared: &Shared) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    forge_core::live::set_keeping(
        shared.paths.data_dir.join("keep"),
        forge_core::keep::Launcher::Program(exe),
    );
    let kept = forge_core::live::reattach(Some(shared.env.secrets.clone()));
    editor_api::restore_prompts();
    if kept > 0 {
        forge_core::log_out!("Picked up {kept} shell(s) that kept running while Forge was stopped");
    }
}

/// Keep the service log from growing without end: past `max_mb`, the old
/// log becomes `forged.log.old` (replacing an older one).
fn start_log_afresh_if_big(data_dir: &std::path::Path, max_mb: u64) {
    let log = data_dir.join("forged.log");
    let big = std::fs::metadata(&log)
        .map(|m| m.len() > max_mb.max(1) * 1024 * 1024)
        .unwrap_or(false);
    if big {
        let old = data_dir.join("forged.log.old");
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::rename(&log, &old);
    }
}

/// How long open requests get to finish once a stop is asked for.
const SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// Run the service until Ctrl+C.
pub async fn serve(paths: Paths) -> Result<()> {
    let config = ForgeConfig::load(&paths.config)?;
    let addr = check_listen_address(&config.daemon.listen)?;
    std::fs::create_dir_all(&paths.data_dir)?;
    // Take the port first. A second copy started at the same moment (the
    // tray and an update both starting the service) stops here, before it
    // touches the running marker or logs anything.
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("listening on {addr}; is Forge already running?"))?;
    start_log_afresh_if_big(&paths.data_dir, config.limits.max_log_mb);
    forge_core::problems::install_panic_hook(&paths.data_dir);
    let restarted = forge_core::problems::pc_restarted_since_marker(&paths.data_dir);
    let unclean = forge_core::problems::mark_started(&paths.data_dir);
    if let Ok(dir) = forge_core::update::install_dir() {
        forge_core::update::remove_leftovers(&dir);
    }
    // Forge runs at below-normal priority so the programs you use come first.
    forge_core::resources::lower_priority(None);
    let shared = Arc::new(Shared::new(paths, config));

    prepare(&shared)?;
    keep_shells(&shared);
    // Windows restarting or shutting down is expected: noted in the log
    // only. A warning is kept when the service ended some other way.
    if unclean && restarted {
        forge_core::log_err!("Windows restarted or shut down while Forge was running; tasks that were running start again");
    } else if unclean {
        shared.problem(forge_core::problems::NewProblem::new(
            forge_core::problems::Level::Warning,
            "service",
            "The service did not shut down cleanly last time: it was ended from outside or crashed",
        ));
    }

    forge_core::log_out!(
        "Forge {} is running on http://{addr}",
        forge_core::update::CURRENT_VERSION
    );
    forge_core::log_out!("  config: {}", shared.paths.config.display());
    forge_core::log_out!("  data:   {}", shared.paths.data_dir.display());
    forge_core::log_out!("Press Ctrl+C to stop.");

    let workers = spawn_workers(shared.clone());
    let app = api::router(shared.clone());
    let stop_asked = Arc::new(tokio::sync::Notify::new());
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown({
        let shared = shared.clone();
        let stop_asked = stop_asked.clone();
        async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = wait_for_shutdown(&shared) => {}
            }
            // A planned stop: the next start should not call it a crash,
            // even if it comes before this process has quite finished.
            forge_core::problems::mark_stopping(&shared.paths.data_dir);
            stop_asked.notify_one();
        }
    });
    // Open requests get a few seconds to finish; one that hangs must not
    // keep the old service alive while an update starts the new one.
    tokio::select! {
        r = server => r?,
        _ = async {
            stop_asked.notified().await;
            tokio::time::sleep(SHUTDOWN_GRACE).await;
        } => {
            forge_core::log_err!("Some requests were still open after {SHUTDOWN_GRACE:?}; stopping anyway.");
        }
    }
    for w in workers {
        w.abort();
    }
    dock::stop(&shared);
    if let Err(e) = shared
        .store()
        .and_then(|s| shared.programs.locked().flush(&s))
    {
        forge_core::log_err!("could not keep what programs used: {e:#}");
    }
    let running: Vec<i64> = shared.running.locked().keys().copied().collect();
    for id in running {
        worker::stop_task(&shared, id, "Forge was stopped")?;
    }
    forge_core::problems::mark_stopped(&shared.paths.data_dir);
    forge_core::log_out!("Forge stopped.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_are_sorted_by_what_they_are_about() {
        assert_eq!(
            notice_topic("Approve? Task 4: Fix it", "question"),
            "approval"
        );
        assert_eq!(
            notice_topic("Done: task 12", "white_check_mark"),
            "task-done"
        );
        assert_eq!(
            notice_topic("Done: task 12 (important)", "white_check_mark"),
            "task-important"
        );
        assert_eq!(
            notice_topic("Epic #3: Disk check", "triangular_flag_on_post"),
            "epic-milestone"
        );
        assert_eq!(notice_topic("Epic #3: Disk check", "warning"), "epic-stuck");
        assert_eq!(notice_topic("Bench round finished", "bar_chart"), "bench");
        assert_eq!(notice_topic("Something else", "x"), "failed");
        assert!(QUIET_BY_DEFAULT.contains(&"bench"));
    }

    #[test]
    fn only_local_and_tailscale_addresses_are_allowed() {
        assert!(check_listen_address("127.0.0.1:7171").is_ok());
        assert!(check_listen_address("100.101.102.103:7171").is_ok());
        assert!(check_listen_address("[::1]:7171").is_ok());
        assert!(check_listen_address("0.0.0.0:7171").is_err());
        assert!(check_listen_address("192.168.1.10:7171").is_err());
        assert!(check_listen_address("100.200.1.1:7171").is_err());
        assert!(check_listen_address("localhost").is_err());
    }
}

#[cfg(test)]
mod clock_tests {
    use super::RunClock;
    use std::time::Duration;

    #[test]
    fn approval_waits_do_not_count() {
        let c = RunClock::default();
        std::thread::sleep(Duration::from_millis(30));
        c.pause();
        std::thread::sleep(Duration::from_millis(200));
        assert!(c.active() < Duration::from_millis(150), "{:?}", c.active());
        c.resume();
        std::thread::sleep(Duration::from_millis(30));
        let a = c.active();
        assert!(
            a >= Duration::from_millis(55) && a < Duration::from_millis(200),
            "{a:?}"
        );
    }
}
