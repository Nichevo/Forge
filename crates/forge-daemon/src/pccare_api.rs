//! This PC › Overview, Games, Hardware and Changes: the loop that looks
//! after the PC (its own thread, since every look blocks: PowerShell,
//! NVML, ping, netstat) and the window's API. See `forge_core::pccare`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::Duration as StdDuration;

use axum::extract::{Query, State};
use axum::{Extension, Json};
use chrono::{DateTime, Duration, Utc};
use forge_core::pccare::{
    self, changes, checkup, drives, facts::Facts, games, gpu, network, speed, Finding, Fix, Level,
};
use forge_core::quiet::NoWindow;
use forge_core::store::{Device, Store};
use forge_core::Locked;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::{require_local, ApiResult};
use crate::Shared;

/// Settings keys.
const FACTS_KEY: &str = "pc_facts";
const SNAPSHOT_KEY: &str = "pc_snapshot";
const TALLY_KEY: &str = "pc_gpu_days";
const IGNORED_KEY: &str = "pc_ignored";
const TOLD_KEY: &str = "pc_told";
const GAME_TIME_KEY: &str = "pc_game_time";
const PING_KEY: &str = "pc_ping";

/// The loop's beat.
const TICK: StdDuration = StdDuration::from_secs(10);
/// The first checkup, after Forge starts (ticks).
const FIRST_LOOK: u64 = 18;
/// Checkups after that (ticks): every six hours.
const LOOK_EVERY: u64 = 6 * 360;

/// What Game time holds off while you play.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct GameTime {
    #[serde(default = "yes")]
    pub on: bool,
    /// Unload every model in Ollama, other apps' too.
    #[serde(default = "yes")]
    pub unload_all: bool,
    /// Stop OneDrive syncing (it starts again afterwards).
    #[serde(default)]
    pub onedrive: bool,
    /// Pause Docker containers that use the GPU (not Forge's own).
    #[serde(default)]
    pub containers: bool,
}

fn yes() -> bool {
    true
}

impl Default for GameTime {
    fn default() -> Self {
        Self {
            on: true,
            unload_all: true,
            onedrive: false,
            containers: false,
        }
    }
}

/// Ping settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PingSet {
    #[serde(default = "yes")]
    pub on: bool,
    #[serde(default = "host")]
    pub host: String,
}

fn host() -> String {
    network::PING_HOST.into()
}

impl Default for PingSet {
    fn default() -> Self {
        Self {
            on: true,
            host: host(),
        }
    }
}

/// What PC care knows now.
#[derive(Default)]
pub(crate) struct PcNow {
    pub tracker: games::Tracker,
    pub gpus: Vec<gpu::GpuHealth>,
    pub tally: gpu::Tally,
    pub facts: Option<Facts>,
    pub findings: Vec<Finding>,
    pub looked_at: Option<DateTime<Utc>>,
    pub look_failed: Option<String>,
    /// A checkup was asked for, or is running.
    pub want_look: bool,
    pub looking: bool,
    pub want_speed: bool,
    pub speed_running: bool,
    pub holders: Vec<network::Holder>,
    /// Pings, newest last (a day's worth at most).
    pub pings: VecDeque<(DateTime<Utc>, Option<f64>)>,
    pub drives: Vec<drives::Row>,
    pub drives_checked: Option<String>,
    /// What Game time did, newest last.
    pub game_log: VecDeque<(DateTime<Utc>, String)>,
    /// What Game time holds now, to give back.
    pub held: Held,
    /// The program last in front and whether it runs from a game folder.
    pub front_path: Option<(u32, bool)>,
    loaded: bool,
}

#[derive(Default, Clone)]
pub(crate) struct Held {
    pub active: bool,
    pub onedrive: Option<std::path::PathBuf>,
    pub containers: Vec<String>,
}

impl PcNow {
    fn log(&mut self, words: String) {
        self.game_log.push_back((Utc::now(), words));
        while self.game_log.len() > 30 {
            self.game_log.pop_front();
        }
    }
}

fn setting<T: for<'de> Deserialize<'de> + Default>(store: &Store, key: &str) -> T {
    store
        .get_setting(key)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

pub(crate) fn game_time(shared: &Shared) -> GameTime {
    shared
        .store()
        .map(|s| setting(&s, GAME_TIME_KEY))
        .unwrap_or_default()
}

fn ping_set(shared: &Shared) -> PingSet {
    shared
        .store()
        .map(|s| setting(&s, PING_KEY))
        .unwrap_or_default()
}

/// Called with each reading (every 2 s) from the sampler, with the
/// hitches PresentMon found in each program since the last one.
pub(crate) fn on_reading(shared: &Arc<Shared>, r: &forge_core::resources::Reading) {
    let mut hitches: BTreeMap<u32, u32> = BTreeMap::new();
    for h in &shared.slow.locked().pending {
        *hitches.entry(h.pid).or_default() += 1;
    }
    let hitches = &hitches;
    let live = shared.slow.locked().live.clone();
    let g = r.gpus.first();
    let gpu = (
        g.and_then(|g| g.util_percent),
        g.and_then(|g| g.temperature_c),
        g.and_then(|g| g.power_w),
    );
    let now = Utc::now();
    // The program in front counts as a game when it runs from a game
    // library folder, even windowed and light on the card. Looked up once
    // per program.
    let front = live.iter().find(|a| a.front).map(|a| a.pid);
    let in_library = front.is_some_and(|pid| {
        let mut pc = shared.pc.locked();
        if let Some((p, yes)) = pc.front_path {
            if p == pid {
                return yes;
            }
        }
        let mut sys = sysinfo::System::new();
        let id = sysinfo::Pid::from_u32(pid);
        sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[id]), true);
        let yes = sys
            .process(id)
            .and_then(|p| p.exe())
            .is_some_and(|e| games::in_game_folder(&e.to_string_lossy()));
        pc.front_path = Some((pid, yes));
        yes
    });
    let (done, started, ended) = {
        let mut pc = shared.pc.locked();
        let was = pc.tracker.playing();
        let done = pc.tracker.look(
            now,
            &live,
            r.others.fullscreen.is_some() || in_library,
            gpu,
            hitches,
        );
        let is = pc.tracker.playing();
        (done, !was && is, was && !is)
    };
    if let Some(s) = done {
        if let Err(e) = shared.store().and_then(|st| st.add_game_session(&s)) {
            forge_core::log_err!("could not keep a game session: {e:#}");
        }
    }
    if started || ended {
        let game = shared.pc.locked().tracker.now().map(|s| s.game.clone());
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let shared = shared.clone();
            rt.spawn(async move {
                if started {
                    game_time_start(&shared, game.unwrap_or_default()).await;
                } else {
                    game_time_end(&shared).await;
                }
            });
        }
    }
}

/// Game time begins: hold off what you chose.
async fn game_time_start(shared: &Shared, game: String) {
    let gt = game_time(shared);
    if !gt.on {
        return;
    }
    shared.pc.locked().held.active = true;
    let mut did = Vec::new();
    if gt.unload_all {
        let mut n = 0;
        for cfg in shared.env.config.backends.iter().filter(|b| b.is_local()) {
            if let Ok(b) = forge_core::backend::Backend::connect(cfg) {
                n += b.unload_all().await.unwrap_or(0);
            }
        }
        if n > 0 {
            did.push(format!(
                "unloaded {n} model{}",
                if n == 1 { "" } else { "s" }
            ));
        }
    }
    if gt.onedrive {
        if let Some(exe) = onedrive_running() {
            let ok = tokio::process::Command::new(&exe)
                .arg("/shutdown")
                .no_window()
                .status()
                .await
                .is_ok_and(|s| s.success());
            if ok {
                shared.pc.locked().held.onedrive = Some(exe);
                did.push("paused OneDrive".into());
            }
        }
    }
    if gt.containers {
        if let Ok(bin) = crate::docker_api::docker_bin(shared) {
            if let Ok(list) = forge_core::containers::list(&bin).await {
                for c in list
                    .iter()
                    .filter(|c| c.gpu && c.state == "running" && !c.name.starts_with("forge"))
                {
                    if forge_core::containers::act(&bin, &c.name, "pause")
                        .await
                        .is_ok()
                    {
                        shared.pc.locked().held.containers.push(c.name.clone());
                        did.push(format!("paused {}", c.name));
                    }
                }
            }
        }
    }
    let words = if did.is_empty() {
        format!("{game} started: Forge stepped aside; nothing else to hold off")
    } else {
        format!("{game} started: Forge stepped aside, {}", did.join(", "))
    };
    shared.pc.locked().log(words);
}

/// Game time ends: give back what was held.
async fn game_time_end(shared: &Shared) {
    let held = std::mem::take(&mut shared.pc.locked().held);
    if !held.active {
        return;
    }
    let mut did = Vec::new();
    if let Some(exe) = held.onedrive {
        if tokio::process::Command::new(&exe)
            .arg("/background")
            .no_window()
            .spawn()
            .is_ok()
        {
            did.push("started OneDrive again".to_string());
        }
    }
    if !held.containers.is_empty() {
        if let Ok(bin) = crate::docker_api::docker_bin(shared) {
            for name in &held.containers {
                if forge_core::containers::act(&bin, name, "unpause")
                    .await
                    .is_ok()
                {
                    did.push(format!("unpaused {name}"));
                }
            }
        }
    }
    let words = if did.is_empty() {
        "Game ended: Forge carries on".to_string()
    } else {
        format!("Game ended: {}", did.join(", "))
    };
    shared.pc.locked().log(words);
}

/// OneDrive's program, when it is running.
fn onedrive_running() -> Option<std::path::PathBuf> {
    let mut sys = sysinfo::System::new();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
    sys.processes()
        .values()
        .find(|p| p.name().eq_ignore_ascii_case("OneDrive.exe"))
        .and_then(|p| p.exe().map(|e| e.to_path_buf()))
}

/// Start the loop on its own thread.
pub(crate) fn start(shared: Arc<Shared>) {
    let rt = tokio::runtime::Handle::current();
    let _ = std::thread::Builder::new()
        .name("forge-pccare".into())
        .spawn(move || run(shared, rt));
}

fn load(shared: &Shared) {
    crate::trouble_api::on_start(shared);
    let Ok(store) = shared.store() else { return };
    let facts: Option<Facts> = store
        .get_setting(FACTS_KEY)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok());
    let tally: gpu::Tally = setting(&store, TALLY_KEY);
    let mut pc = shared.pc.locked();
    pc.looked_at = facts.as_ref().and_then(|f| f.read_at);
    pc.facts = facts;
    pc.tally = tally;
    pc.loaded = true;
}

fn run(shared: Arc<Shared>, rt: tokio::runtime::Handle) {
    load(&shared);
    let probe = gpu::GpuProbe::new();
    let mut n: u64 = 0;
    loop {
        // The graphics card, every tick.
        let gpus = probe.read();
        {
            let mut pc = shared.pc.locked();
            if let Some(g) = gpus.first() {
                let day = Utc::now().with_timezone(&chrono::Local).date_naive();
                pc.tally.add(day, g);
            }
            pc.gpus = gpus;
        }
        if n % 30 == 29 {
            let tally = shared.pc.locked().tally.clone();
            if let Ok(s) = shared.store() {
                let _ = s.set_setting(TALLY_KEY, &json!(tally));
            }
        }
        // Ping: every tick while playing, else every five minutes.
        let ps = ping_set(&shared);
        let playing = shared.pc.locked().tracker.playing();
        if ps.on && (playing || n % 30 == 3) {
            let ms = network::ping(&ps.host);
            let mut pc = shared.pc.locked();
            pc.pings.push_back((Utc::now(), ms));
            while pc.pings.len() > 2000
                || pc
                    .pings
                    .front()
                    .is_some_and(|(t, _)| Utc::now() - *t > Duration::days(1))
            {
                pc.pings.pop_front();
            }
            if playing {
                pc.tracker.ping(ms);
            }
        }
        // Who holds the network's connections, every ten minutes.
        if n % 60 == 5 {
            let mut sys = sysinfo::System::new();
            sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);
            let holders = network::holders(|pid| {
                sys.process(sysinfo::Pid::from_u32(pid))
                    .map(|p| p.name().to_string_lossy().to_string())
            });
            shared.pc.locked().holders = holders;
        }
        let want = {
            let mut pc = shared.pc.locked();
            let due =
                n == FIRST_LOOK || (n > FIRST_LOOK && (n - FIRST_LOOK).is_multiple_of(LOOK_EVERY));
            let w = (pc.want_look || due) && !pc.looking;
            if w {
                pc.looking = true;
                pc.want_look = false;
            }
            w
        };
        if want {
            look(&shared, &rt);
            shared.pc.locked().looking = false;
        }
        if n % 60 == 30 || shared.pc.locked().want_speed {
            maybe_speed_test(&shared);
        }
        if n % 8640 == 100 {
            if let Ok(s) = shared.store() {
                let _ = s.prune_pc_care();
                let _ = s.prune_ui_use();
            }
        }
        n += 1;
        std::thread::sleep(TICK);
    }
}

/// The checkup: one look at the PC, the drives, the event logs; the
/// findings, the changes since last time, and a notice for new ones worth
/// fixing.
fn look(shared: &Arc<Shared>, rt: &tokio::runtime::Handle) {
    let now = Utc::now();
    let facts = match forge_core::pccare::facts::read() {
        Ok(f) => {
            shared.pc.locked().look_failed = None;
            Some(f)
        }
        Err(e) => {
            shared.pc.locked().look_failed = Some(format!("{e:#}"));
            None
        }
    };
    let Ok(store) = shared.store() else { return };
    if let Some(f) = &facts {
        let old: Option<changes::Snapshot> = store
            .get_setting(SNAPSHOT_KEY)
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value(v).ok());
        let found = changes::diff(old.as_ref(), f, now);
        if let Err(e) = store.add_pc_changes(&found) {
            forge_core::log_err!("could not keep PC changes: {e:#}");
        }
        let _ = store.set_setting(SNAPSHOT_KEY, &json!(changes::Snapshot::of(f, now)));
        let _ = store.set_setting(FACTS_KEY, &json!(f));
        let mut pc = shared.pc.locked();
        pc.facts = Some(f.clone());
        pc.looked_at = Some(now);
    }
    let findings = build_findings(shared, &store, now);
    let ignored: Vec<String> = setting(&store, IGNORED_KEY);
    let mut told: Vec<String> = setting(&store, TOLD_KEY);
    let new: Vec<&Finding> = findings
        .iter()
        .filter(|f| f.level == Level::Fix && !ignored.contains(&f.key) && !told.contains(&f.key))
        .collect();
    if !new.is_empty() {
        let title = if new.len() == 1 {
            format!("PC: {}", new[0].title)
        } else {
            format!("PC: {} things worth fixing", new.len())
        };
        let body = new
            .iter()
            .map(|f| f.title.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        told.extend(new.iter().map(|f| f.key.clone()));
        let _ = store.set_setting(TOLD_KEY, &json!(told));
        let shared = shared.clone();
        rt.spawn(async move {
            shared
                .notify_as(
                    &title,
                    &format!("{body}. See This PC › Overview."),
                    "wrench",
                    Some(false),
                )
                .await;
        });
    }
}

/// Every finding from what Forge knows now.
fn build_findings(shared: &Shared, store: &Store, now: DateTime<Utc>) -> Vec<Finding> {
    let wear = drives::read_results();
    let (facts, gpus, tally, holders) = {
        let pc = shared.pc.locked();
        (
            pc.facts.clone(),
            pc.gpus.clone(),
            pc.tally.clone(),
            pc.holders.clone(),
        )
    };
    let rows = drives::rows(
        facts.as_ref().map(|f| f.disks.as_slice()).unwrap_or(&[]),
        wear.as_deref().unwrap_or(&[]),
    );
    let events = store
        .win_events_since(now - Duration::days(7))
        .unwrap_or_default();
    let loops = checkup::loops(&events);
    let disk_free = disk_free();
    let findings = checkup::findings(
        &checkup::Inputs {
            facts: facts.as_ref(),
            gpus: &gpus,
            tally: Some(&tally),
            drives: &rows,
            drives_checked: wear.is_some(),
            loops: &loops,
            holders: &holders,
            disk_free: &disk_free,
        },
        now,
    );
    let mut pc = shared.pc.locked();
    pc.drives = rows;
    pc.drives_checked = wear.and_then(|w| w.iter().find_map(|d| d.at.clone()));
    pc.findings = findings.clone();
    findings
}

/// Each fixed drive's free and total space, in MB.
fn disk_free() -> Vec<(String, u64, u64)> {
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let mut out: Vec<(String, u64, u64)> = disks
        .list()
        .iter()
        .filter(|d| !d.is_removable() && d.total_space() > 20 * 1024 * 1024 * 1024)
        .map(|d| {
            (
                d.mount_point()
                    .display()
                    .to_string()
                    .trim_end_matches(['\\', '/'])
                    .to_string(),
                d.available_space() / (1024 * 1024),
                d.total_space() / (1024 * 1024),
            )
        })
        .collect();
    out.sort();
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

/// Run the speed test when asked, or once a month when the PC is quiet:
/// you away, no game, no task running, the CPU calm.
fn maybe_speed_test(shared: &Shared) {
    let asked = shared.pc.locked().want_speed;
    if !asked {
        let Ok(store) = shared.store() else { return };
        let last = store
            .speed_tests()
            .ok()
            .and_then(|l| l.last().map(|r| r.at));
        if last.is_some_and(|l| Utc::now() - l < Duration::days(speed::EVERY_DAYS)) {
            return;
        }
        let away = forge_core::resources::idle_seconds().is_some_and(|s| s >= 15 * 60);
        let quiet = shared
            .readings
            .locked()
            .back()
            .is_some_and(|r| r.others.cpu_percent < 15.0 && r.others.fullscreen.is_none());
        let busy = !shared.running.locked().is_empty() || shared.pc.locked().tracker.playing();
        if !(away && quiet) || busy {
            return;
        }
    }
    {
        let mut pc = shared.pc.locked();
        pc.want_speed = false;
        pc.speed_running = true;
    }
    let dir = shared.paths.data_dir.clone();
    match speed::run(&dir, asked) {
        Ok(r) => {
            if let Ok(s) = shared.store() {
                let _ = s.add_speed_test(&r);
            }
        }
        Err(e) => forge_core::log_err!("speed test: {e:#}"),
    }
    shared.pc.locked().speed_running = false;
}

// ---------- the window ----------

fn ignored(store: &Store) -> Vec<String> {
    setting(store, IGNORED_KEY)
}

/// The counts for Home and the sidebar.
pub(crate) fn headline(shared: &Shared) -> Value {
    let pc = shared.pc.locked();
    let ign = shared.store().map(|s| ignored(&s)).unwrap_or_default();
    let open = |l: Level| {
        pc.findings
            .iter()
            .filter(|f| f.level == l && !ign.contains(&f.key))
            .count()
    };
    json!({
        "fix": open(Level::Fix),
        "look": open(Level::Look),
        "looked_at": pc.looked_at,
        "playing": pc.tracker.now().map(|s| s.game.clone()),
    })
}

/// This PC › Overview.
pub async fn overview(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let now = Utc::now();
    let ign = ignored(&store);
    let (findings, looked_at, looking, failed, gpus, drives, playing, facts_failed) = {
        let pc = shared.pc.locked();
        (
            pc.findings.clone(),
            pc.looked_at,
            pc.looking || pc.want_look,
            pc.look_failed.clone(),
            pc.gpus.clone(),
            pc.drives.clone(),
            pc.tracker.now().cloned(),
            pc.facts
                .as_ref()
                .map(|f| f.failed.clone())
                .unwrap_or_default(),
        )
    };
    // Before the first look of this run, the findings from what was kept.
    let findings = if findings.is_empty() && looked_at.is_some() {
        build_findings(&shared, &store, now)
    } else {
        findings
    };
    let (todo, fine, hidden) = pccare::sorted(findings, &ign);
    let week = store.game_sessions_since(now - Duration::days(7))?;
    let cards = games::report(&week, now);
    let minutes: f64 = cards.iter().map(|c| c.minutes).sum();
    let w = |f: fn(&games::Card) -> f64| {
        if minutes > 0.0 {
            cards.iter().map(|c| f(c) * c.minutes).sum::<f64>() / minutes
        } else {
            0.0
        }
    };
    let resets = store
        .win_events_since(now - Duration::days(90))?
        .into_iter()
        .filter(|e| {
            e.kind.contains("display") || e.kind.contains("gpu") || e.provider.contains("nvlddmkm")
        })
        .map(|e| e.at)
        .max();
    let g = gpus.first();
    Ok(Json(json!({
        "todo": todo,
        "fine": fine,
        "ignored": hidden,
        "looked_at": looked_at,
        "looking": looking,
        "failed": failed,
        "parts_failed": facts_failed,
        "windows": cfg!(windows),
        "games": { "minutes": minutes, "fps": w(|c| c.fps), "low_fps": w(|c| c.low_fps), "count": cards.len(), "playing": playing },
        "gpu": g.map(|g| json!({ "name": g.name, "temp_c": g.temp_c, "held_by": g.held_by, "last_reset": resets })),
        "drives": {
            "count": drives.len(),
            "worst": drives.iter().map(|d| d.level).min(),
            "lowest_life": drives.iter().filter_map(|d| d.life_left.map(|l| (l, d.name.clone()))).min(),
        },
    })))
}

#[derive(Deserialize)]
pub struct KeyBody {
    key: String,
    #[serde(default = "yes")]
    ignore: bool,
}

/// Ignore a finding, or bring it back.
pub async fn ignore(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<KeyBody>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let mut list = ignored(&store);
    list.retain(|k| *k != b.key);
    if b.ignore {
        list.push(b.key.chars().take(200).collect());
    }
    store.set_setting(IGNORED_KEY, &json!(list))?;
    Ok(Json(json!({ "ignored": list })))
}

/// Run the checkup now.
pub async fn look_now(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    shared.pc.locked().want_look = true;
    Ok(Json(json!({ "ok": true })))
}

/// The current finding with this key: only its own fix runs, never one
/// the window sends.
fn finding(shared: &Shared, key: &str) -> anyhow::Result<Finding> {
    shared
        .pc
        .locked()
        .findings
        .iter()
        .find(|f| f.key == key)
        .cloned()
        .ok_or_else(|| {
            anyhow::anyhow!(
                "That finding has gone: the checkup may have run again. Reload the page."
            )
        })
}

/// Open the Windows Settings page or web page a finding points to.
pub async fn open_target(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<KeyBody>,
) -> ApiResult {
    require_local(&device)?;
    let f = finding(&shared, &b.key)?;
    let Some(Fix::Open { target, .. }) = f.fix else {
        return Err(anyhow::anyhow!("this finding has nothing to open").into());
    };
    if !pccare::may_open(&target) || !cfg!(windows) {
        return Err(anyhow::anyhow!(
            "Forge only opens Windows Settings pages and web pages, on Windows"
        )
        .into());
    }
    tokio::process::Command::new("explorer.exe")
        .arg(&target)
        .no_window()
        .spawn()
        .map_err(|e| anyhow::anyhow!("couldn't open {target}: {e}"))?;
    Ok(Json(json!({ "ok": true })))
}

/// A fresh look at the PC and the findings from it, for checking just
/// before and just after a fix. `None` when the look failed.
async fn fresh_findings(shared: &Arc<Shared>) -> Option<Vec<Finding>> {
    let facts = tokio::task::spawn_blocking(forge_core::pccare::facts::read)
        .await
        .ok()?
        .ok()?;
    let store = shared.store().ok()?;
    let _ = store.set_setting(FACTS_KEY, &json!(facts));
    {
        let mut pc = shared.pc.locked();
        pc.facts = Some(facts);
        pc.looked_at = Some(Utc::now());
    }
    Some(build_findings(shared, &store, Utc::now()))
}

/// Run a finding's fix: the command Forge wrote for it. Windows asks you
/// to OK the ones that need administrator rights. Like every fix: checked
/// again first, noted down, run once, then checked again (see
/// `trouble_api`).
pub async fn fix(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<KeyBody>,
) -> ApiResult {
    require_local(&device)?;
    let f = finding(&shared, &b.key)?;
    let Some(Fix::Run {
        command,
        admin,
        label,
        ..
    }) = f.fix.clone()
    else {
        return Err(anyhow::anyhow!("this finding has no fix Forge can run").into());
    };
    if !cfg!(windows) {
        return Ok(Json(
            json!({ "ok": false, "note": "This is for Windows only." }),
        ));
    }
    let store = shared.store()?;
    if let Some(lock) = store.pc_fix_lock(&b.key)? {
        return Ok(Json(
            json!({ "ok": false, "note": format!("This fix ended \"{}\" last time. Forge won't run it again until you look at the fix log on This PC › What's wrong and press Clear.", lock.outcome.words()) }),
        ));
    }
    let _turn = crate::trouble_api::FixTurn::take()?;
    let open = |list: &[Finding]| {
        list.iter()
            .find(|x| x.key == b.key)
            .filter(|x| matches!(x.level, Level::Fix | Level::Look))
            .cloned()
    };
    use forge_core::pccare::trouble::repairs::Outcome;
    // Check again, right before.
    match fresh_findings(&shared).await {
        None => {
            let id = store.add_pc_fix("checkup", &b.key, &label, &command, admin, &f.title)?;
            let note = "Forge couldn't check again just before, so it didn't run the fix.";
            store.finish_pc_fix(id, Outcome::Stopped, note, "")?;
            return Ok(Json(json!({ "ok": false, "note": note })));
        }
        Some(list) if open(&list).is_none() => {
            let id = store.add_pc_fix("checkup", &b.key, &label, &command, admin, &f.title)?;
            let note = "Checked again just before: it's already fine, so nothing was run.";
            store.finish_pc_fix(id, Outcome::Stopped, note, "")?;
            return Ok(Json(json!({ "ok": true, "note": note })));
        }
        Some(_) => {}
    }
    let id = store.add_pc_fix("checkup", &b.key, &label, &command, admin, &f.title)?;
    if let Err(e) = run_ps(&format!("{command}\nexit $LASTEXITCODE"), admin, 900).await {
        store.finish_pc_fix(id, Outcome::Failed, &e, "")?;
        return Ok(Json(json!({ "ok": false, "note": e })));
    }
    tokio::time::sleep(StdDuration::from_secs(2)).await;
    let (outcome, note, after) = match fresh_findings(&shared).await {
        None => (Outcome::Unsure, "It ran, but Forge couldn't check afterwards, so it can't tell whether it worked.".to_string(), "couldn't check".to_string()),
        Some(list) => match open(&list) {
            None => (Outcome::Fixed, format!("Fixed: {}. Checked again and it reads fine now.", f.title), "fine".into()),
            Some(still) => (Outcome::NoChange, "It ran, but checked again Windows still shows it. Some changes need a restart; Forge won't run it again by itself.".into(), still.title),
        },
    };
    store.finish_pc_fix(id, outcome, &note, &after)?;
    Ok(Json(
        json!({ "ok": outcome == Outcome::Fixed, "note": note }),
    ))
}

/// Run a PowerShell script, as administrator (Windows asks) or as you.
/// Exit code 3010 (done, a restart finishes it) counts as done.
pub(crate) async fn run_ps(script: &str, admin: bool, secs: u64) -> Result<(), String> {
    let enc = forge_core::slowdown::presentmon::encode_ps(script);
    let mut c = tokio::process::Command::new("powershell");
    if admin {
        let outer = format!(
            "$p = Start-Process powershell -Verb RunAs -Wait -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile','-NonInteractive','-EncodedCommand','{enc}'; exit $p.ExitCode"
        );
        c.args(["-NoProfile", "-NonInteractive", "-Command", &outer]);
    } else {
        c.args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &enc]);
    }
    let out = tokio::time::timeout(StdDuration::from_secs(secs), c.no_window().output()).await;
    match out {
        Ok(Ok(o)) if o.status.success() || o.status.code() == Some(3010) => Ok(()),
        Ok(Ok(o)) if admin && o.stdout.is_empty() && o.stderr.iter().any(|b| *b != b' ') => Err(
            "Windows didn't get your OK, so nothing changed. Press the button again and choose Yes when Windows asks.".into(),
        ),
        Ok(Ok(o)) => Err(format!(
            "It didn't work (exit code {}). {}",
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stderr).trim().chars().take(300).collect::<String>()
        )),
        Ok(Err(e)) => Err(format!("Couldn't start PowerShell: {e}")),
        Err(_) => Err("It was still running after 15 minutes, so Forge stopped waiting.".into()),
    }
}

/// Set up the daily drive check (Windows asks you to OK it), or remove it.
pub async fn drive_check(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<Value>,
) -> ApiResult {
    require_local(&device)?;
    if !cfg!(windows) {
        return Ok(Json(
            json!({ "ok": false, "note": "This is for Windows only." }),
        ));
    }
    let remove = b["remove"].as_bool().unwrap_or(false);
    let script = if remove {
        drives::remove_script()
    } else {
        drives::allow_script()
    };
    let r = run_ps(&script, true, 120).await;
    if !remove {
        // Its first run takes a few seconds.
        tokio::time::sleep(StdDuration::from_secs(8)).await;
    }
    shared.pc.locked().want_look = true;
    Ok(Json(match r {
        Ok(()) if remove => json!({ "ok": true, "note": "The drive check is gone." }),
        Ok(()) => {
            json!({ "ok": true, "note": "Drive checks are on: once a day at noon, or when the PC is next on." })
        }
        Err(e) => json!({ "ok": false, "note": e }),
    }))
}

#[derive(Deserialize)]
pub struct DaysQuery {
    #[serde(default = "thirty")]
    days: i64,
}

fn thirty() -> i64 {
    30
}

/// This PC › Games.
pub async fn games_page(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<DaysQuery>,
) -> ApiResult {
    let days = q.days.clamp(1, 180);
    let store = shared.store()?;
    let now = Utc::now();
    let sessions = store.game_sessions_since(now - Duration::days(days))?;
    let cards = games::report(&sessions, now);
    let changes = store.pc_changes_since(now - Duration::days(days + 7))?;
    let cards: Vec<Value> = cards
        .into_iter()
        .map(|c| {
            let why: Vec<&changes::Change> = c
                .change
                .as_ref()
                .filter(|ch| ch.pct < 0.0)
                .map(|ch| changes::between(&changes, ch.between.0, ch.between.1))
                .unwrap_or_default();
            let mut v = json!(c);
            v["changed_before"] = json!(why.into_iter().take(5).collect::<Vec<_>>());
            v
        })
        .collect();
    let (playing, log, held) = {
        let pc = shared.pc.locked();
        (
            pc.tracker.now().cloned(),
            pc.game_log
                .iter()
                .rev()
                .take(10)
                .cloned()
                .collect::<Vec<_>>(),
            pc.held.active,
        )
    };
    let frames = shared.slow.locked().frames.clone();
    Ok(Json(json!({
        "days": days,
        "cards": cards,
        "sessions": sessions.iter().take(50).collect::<Vec<_>>(),
        "playing": playing,
        "holding": held,
        "game_time": game_time(&shared),
        "log": log.into_iter().map(|(t, w)| json!({"at": t, "words": w})).collect::<Vec<_>>(),
        "frames": frames,
        "min_minutes": games::MIN_MINUTES,
    })))
}

/// Game time's switches.
pub async fn set_game_time(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<GameTime>,
) -> ApiResult {
    require_local(&device)?;
    shared.store()?.set_setting(GAME_TIME_KEY, &json!(b))?;
    Ok(Json(json!({ "game_time": b })))
}

/// Ping's switch and address.
pub async fn set_ping(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<PingSet>,
) -> ApiResult {
    require_local(&device)?;
    let host = b.host.trim();
    let ok = !host.is_empty()
        && host.len() <= 253
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
        && !host.starts_with('-');
    if !ok {
        return Err(
            anyhow::anyhow!("give an address like 1.1.1.1 or a name like example.com").into(),
        );
    }
    let set = PingSet {
        on: b.on,
        host: host.to_string(),
    };
    shared.store()?.set_setting(PING_KEY, &json!(set))?;
    shared.pc.locked().pings.clear();
    Ok(Json(json!({ "ping": set })))
}

/// This PC › Hardware.
pub async fn hardware(State(shared): State<Arc<Shared>>) -> ApiResult {
    let today = Utc::now().with_timezone(&chrono::Local).date_naive();
    let (gpus, tally, drives_rows, checked, pings, holders, facts) = {
        let pc = shared.pc.locked();
        (
            pc.gpus.clone(),
            pc.tally.clone(),
            pc.drives.clone(),
            pc.drives_checked.clone(),
            pc.pings.iter().cloned().collect::<Vec<_>>(),
            pc.holders.clone(),
            pc.facts.clone(),
        )
    };
    let day = |d: &gpu::Day| {
        json!({
            "busy_minutes": d.busy as f64 * TICK.as_secs_f64() / 60.0,
            "held": gpu::REASONS.iter().map(|(k, label, words)| json!({"key": k, "label": label, "words": words, "pct": d.share(k)})).collect::<Vec<_>>(),
            "max_temp_c": d.max_temp_c,
            "max_power_w": d.max_power_w,
            "busy_gen": d.busy_gen,
            "busy_width": d.busy_width,
        })
    };
    let hour: Vec<Option<f64>> = pings
        .iter()
        .filter(|(t, _)| Utc::now() - *t <= Duration::hours(1))
        .map(|(_, m)| *m)
        .collect();
    let all: Vec<Option<f64>> = pings.iter().map(|(_, m)| *m).collect();
    let stats = |l: &[Option<f64>]| {
        let (a, j, loss) = network::ping_stats(l);
        json!({"avg": a, "jitter": j, "loss": loss, "count": l.len()})
    };
    let ps = ping_set(&shared);
    Ok(Json(json!({
        "gpus": gpus,
        "reasons": gpu::REASONS.iter().map(|(k, l, w)| json!({"key": k, "label": l, "words": w})).collect::<Vec<_>>(),
        "today": day(&tally.since(today)),
        "week": day(&tally.since(today - Duration::days(6))),
        "drives": drives_rows,
        "drive_check": { "on": checked.is_some(), "at": checked, "windows": cfg!(windows) },
        "screens": facts.as_ref().map(|f| f.displays.clone()).unwrap_or_default(),
        "ram": facts.as_ref().map(|f| f.ram.clone()).unwrap_or_default(),
        "network": {
            "ping": ps,
            "hour": stats(&hour),
            "day": stats(&all),
            "recent": pings.iter().rev().take(60).rev().map(|(t, m)| json!([t, m])).collect::<Vec<_>>(),
            "holders": holders,
            "many": network::MANY_CONNECTIONS,
        },
    })))
}

#[derive(Deserialize)]
pub struct ChangesQuery {
    #[serde(default = "ninety")]
    days: i64,
}

fn ninety() -> i64 {
    90
}

/// This PC › Changes: the timeline, each game's speed and model speed by
/// day, and the speed tests.
pub async fn changes_page(
    State(shared): State<Arc<Shared>>,
    Query(q): Query<ChangesQuery>,
) -> ApiResult {
    let days = q.days.clamp(7, 365);
    let store = shared.store()?;
    let now = Utc::now();
    let since = now - Duration::days(days);
    let list = store.pc_changes_since(since)?;
    let sessions = store.game_sessions_since(since)?;
    // Each game's 1% low and frame rate by day.
    let mut by_game: BTreeMap<String, BTreeMap<chrono::NaiveDate, (f64, f64, f64)>> =
        BTreeMap::new();
    for s in &sessions {
        let d = s.started.with_timezone(&chrono::Local).date_naive();
        let e = by_game
            .entry(s.game.clone())
            .or_default()
            .entry(d)
            .or_default();
        let m = s.minutes();
        e.0 += s.fps * m;
        e.1 += s.low_fps * m;
        e.2 += m;
    }
    let mut game_lines: Vec<(f64, Value)> = by_game
        .into_iter()
        .map(|(g, days)| {
            let total: f64 = days.values().map(|v| v.2).sum();
            let pts: Vec<Value> = days
                .into_iter()
                .filter(|(_, v)| v.2 > 0.0)
                .map(|(d, v)| json!([d, v.0 / v.2, v.1 / v.2]))
                .collect();
            (total, json!({"game": g, "points": pts}))
        })
        .collect();
    game_lines.sort_by(|a, b| b.0.total_cmp(&a.0));
    // Model speed: the median tokens a second of each model's runs by day,
    // for the three models used most.
    let runs = store.list_runs(None)?;
    let mut by_model: BTreeMap<String, BTreeMap<chrono::NaiveDate, Vec<f64>>> = BTreeMap::new();
    for r in runs.iter().filter(|r| r.started_at >= since) {
        if let Some(t) = r.tokens_per_second.filter(|t| *t > 0.0) {
            let d = r.started_at.with_timezone(&chrono::Local).date_naive();
            by_model
                .entry(r.model.clone())
                .or_default()
                .entry(d)
                .or_default()
                .push(t);
        }
    }
    let mut model_lines: Vec<(usize, Value)> = by_model
        .into_iter()
        .map(|(m, days)| {
            let n: usize = days.values().map(Vec::len).sum();
            let pts: Vec<Value> = days
                .into_iter()
                .map(|(d, mut v)| {
                    v.sort_by(f64::total_cmp);
                    json!([d, v[v.len() / 2]])
                })
                .collect();
            (n, json!({"model": m, "points": pts}))
        })
        .collect();
    model_lines.sort_by_key(|l| std::cmp::Reverse(l.0));
    let tests = store.speed_tests()?;
    let compare: Vec<Value> = speed::compare(&tests)
        .into_iter()
        .map(|(n, p)| json!({"what": n, "pct": p}))
        .collect();
    let running = shared.pc.locked().speed_running || shared.pc.locked().want_speed;
    Ok(Json(json!({
        "days": days,
        "changes": list,
        "games": game_lines.into_iter().take(4).map(|(_, v)| v).collect::<Vec<_>>(),
        "models": model_lines.into_iter().take(3).map(|(_, v)| v).collect::<Vec<_>>(),
        "tests": tests.iter().rev().take(24).collect::<Vec<_>>(),
        "compare": compare,
        "speed_running": running,
        "every_days": speed::EVERY_DAYS,
    })))
}

/// Run the speed test now.
pub async fn speed_now(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let mut pc = shared.pc.locked();
    if pc.tracker.playing() {
        return Ok(Json(
            json!({ "ok": false, "note": "Not while you're playing: the test would slow your game." }),
        ));
    }
    pc.want_speed = true;
    Ok(Json(
        json!({ "ok": true, "note": "The speed test runs in a moment and takes about 15 seconds." }),
    ))
}

/// This PC › Controls and the quick panel: Game time, the checkup, the speed
/// test, drive checks, the apps paused while the GPU is busy and Forge's
/// limits, in one cheap read.
pub async fn controls(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let ign = ignored(&store);
    let (findings, looked_at, looking, held, playing, speed_running, drives_checked) = {
        let pc = shared.pc.locked();
        (
            pc.findings.clone(),
            pc.looked_at,
            pc.looking || pc.want_look,
            pc.held.active,
            pc.tracker.now().map(|p| p.game.clone()),
            pc.speed_running || pc.want_speed,
            pc.drives_checked.clone(),
        )
    };
    let (todo, _, _) = pccare::sorted(findings, &ign);
    let to_look = todo.len();
    let last_speed = store.speed_tests()?.last().map(|t| t.at);
    let cfg = &shared.env.config;
    Ok(Json(json!({
        "game_time": game_time(&shared),
        "holding": held,
        "playing": playing,
        "checkup": {"looked_at": looked_at, "looking": looking, "to_look": to_look},
        "speed": {"running": speed_running, "last": last_speed, "every_days": speed::EVERY_DAYS},
        "drive_check": {"on": drives_checked.is_some(), "at": drives_checked, "windows": cfg!(windows)},
        "pause": crate::gui_api::pause_section(&shared),
        "limits": cfg.limits,
        "quiet_hours": crate::worker::quiet_hours(&store).map(|(a, b)| json!([a, b])),
    })))
}
