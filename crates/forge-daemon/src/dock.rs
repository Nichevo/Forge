//! Sharing a few numbers and what waits for you with a side dock.
//!
//! A dock (a bar at the side of the screen) can show numbers from several
//! apps: each app writes one small JSON file into the dock's `feeds` folder
//! under `%LOCALAPPDATA%`, and the dock shows what is in it. Forge writes
//! `forge.json` there every few seconds while it runs: CPU, RAM, the
//! graphics card, its memory and heat, which app is using the graphics card
//! for AI, and the alerts that wait for you. The file goes when Forge stops.
//!
//! Nothing is measured twice: the numbers are the sampler's latest reading
//! (the one This PC shows), and the alerts come from the same places Home
//! and the Inbox read. Writing is done on its own thread, and a write that
//! fails (the dock reading the file at that moment) is skipped until the
//! next round, so it never holds Forge up.
//!
//! The file names the window's browser profile folder, so the dock can tell
//! which window is Forge's, and the program that opens Forge. It never holds
//! the window's command line or a token.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use forge_core::resources::{fmt_mb, GpuUsers, Reading};
use forge_core::store::{ApprovalStatus, TaskStatus};
use forge_core::Locked;
use serde_json::{json, Value};

use crate::Shared;

/// The dock's folder under `%LOCALAPPDATA%`, and Forge's file in it.
const DOCK_FOLDER: &[&str] = &["WindowDock", "feeds"];
const FILE: &str = "forge.json";
/// How often the file is written. The dock greys the numbers out after 30
/// seconds without a new file.
const EVERY: Duration = Duration::from_secs(3);
/// Most alerts in the file.
const MOST_ALERTS: usize = 10;
/// Slowdowns older than this are not alerts any more, seen or not.
const SLOWDOWN_HOURS: i64 = 24;
/// When you last opened This PC › Slowdowns (store setting): slowdowns up
/// to then have been seen.
pub(crate) const SLOWDOWNS_SEEN_KEY: &str = "dock_slowdowns_seen";

/// The writer's state, kept in `Shared`.
#[derive(Default)]
pub(crate) struct Dock {
    /// Forge is stopping: write no more.
    stopped: AtomicBool,
    /// Held while a file is written, so stopping never races a write.
    writing: Mutex<()>,
    /// Where the file goes, once known.
    file: Mutex<Option<PathBuf>>,
}

/// The dock's folder on this PC: `%LOCALAPPDATA%\WindowDock\feeds`. Only on
/// Windows, where the dock runs.
pub(crate) fn dock_dir() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let base = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
    let mut p = PathBuf::from(base);
    for part in DOCK_FOLDER {
        p.push(part);
    }
    Some(p)
}

/// Start writing the file, on Windows.
pub(crate) fn start(shared: Arc<Shared>) {
    let Some(dir) = dock_dir() else { return };
    *shared.dock.file.locked() = Some(dir.join(FILE));
    let _ = std::thread::Builder::new()
        .name("forge-dock".into())
        .spawn(move || loop {
            std::thread::sleep(EVERY);
            if Arc::strong_count(&shared) == 1 {
                return;
            }
            let feed = feed(&shared);
            let _guard = shared.dock.writing.locked();
            if shared.dock.stopped.load(Ordering::SeqCst) {
                return;
            }
            write_feed(&dir, &feed);
        });
}

/// Forge is stopping: write no more, and take the file away.
pub(crate) fn stop(shared: &Shared) {
    shared.dock.stopped.store(true, Ordering::SeqCst);
    let _guard = shared.dock.writing.locked();
    if let Some(f) = shared.dock.file.locked().take() {
        let _ = std::fs::remove_file(&f);
        let _ = std::fs::remove_file(f.with_extension("json.tmp"));
    }
}

/// Write the file whole: a `.tmp` first, then moved over the old one, so
/// the dock never reads half a file. False when it could not be written
/// this time (the dock may be reading it): the next round tries again.
pub(crate) fn write_feed(dir: &Path, feed: &Value) -> bool {
    // The feeds folder is made only for a dock that is there: its own
    // folder (`WindowDock`) must exist already.
    if !dir.is_dir()
        && (!dir.parent().is_some_and(Path::is_dir) || std::fs::create_dir(dir).is_err())
    {
        return false;
    }
    let Ok(text) = serde_json::to_vec_pretty(feed) else {
        return false;
    };
    let tmp = dir.join(format!("{FILE}.tmp"));
    if std::fs::write(&tmp, text).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    if std::fs::rename(&tmp, dir.join(FILE)).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    true
}

/// The program that opens Forge's window: `forge-desktop.exe` next to the
/// service, as the Start menu shortcut runs it.
fn opener() -> Option<String> {
    let dir = forge_core::update::install_dir().ok()?;
    let exe = dir.join(if cfg!(windows) {
        "forge-desktop.exe"
    } else {
        "forge-desktop"
    });
    exe.is_file().then(|| exe.display().to_string())
}

/// Everything in the file.
fn feed(shared: &Shared) -> Value {
    let reading = shared.reading();
    let ai = ai_now(shared);
    let tz = forge_core::everyday::local_zone(shared.env.config.timezone.as_deref());
    let alerts = alerts(shared).unwrap_or_default();
    let views = crate::dock_views::views(shared, reading.as_ref(), ai.as_ref(), &alerts, &tz);
    let mut out = json!({
        "app": "Forge",
        "profile": crate::desktop::window_profile(&shared.paths).display().to_string(),
        "numbers": numbers(reading.as_ref(), ai.as_ref(), &tz),
        "alerts": finish(alerts).iter().map(Alert::to_json).collect::<Vec<_>>(),
        "views": views,
    });
    if let Some(open) = opener() {
        out["open"] = json!(open);
    }
    out
}

/// Cut words to `most` characters, with … when cut.
pub(crate) fn cut(s: &str, most: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= most {
        return s.to_string();
    }
    let mut out: String = s.chars().take(most.saturating_sub(1)).collect();
    out = out.trim_end().to_string();
    out.push('…');
    out
}

/// One number for the dock.
fn number(label: &str, name: &str, value: String, detail: Vec<String>, level: &str) -> Value {
    let mut v = json!({"label": cut(label, 4), "name": name, "value": cut(&value, 9)});
    let detail: Vec<String> = detail.into_iter().filter(|l| !l.is_empty()).collect();
    if !detail.is_empty() {
        v["detail"] = json!(detail.join("\n"));
    }
    if level != "ok" {
        v["level"] = json!(level);
    }
    v
}

/// GB with one decimal under 10, whole above.
pub(crate) fn gb(mb: u64) -> String {
    let g = mb as f64 / 1024.0;
    if g < 10.0 {
        format!("{g:.1}")
    } else {
        format!("{g:.0}")
    }
}

/// A size as the dock shows it: `14 GB`, `3.1 GB`, `512 MB`.
pub(crate) fn size(mb: u64) -> String {
    if mb >= 1024 {
        format!("{} GB", gb(mb))
    } else {
        format!("{mb} MB")
    }
}

fn percent(part: u64, whole: u64) -> Option<f64> {
    (whole > 0).then_some(part as f64 * 100.0 / whole as f64)
}

/// Yellow and red, from Forge's own limits for slowdowns (the strain it
/// counts as slowing the PC down is red), and otherwise from these.
struct Levels {
    cpu_warn: f32,
    ram_warn: f64,
    ram_bad: f64,
    vram_warn: f64,
    temp_warn: u32,
}

const LEVELS: Levels = Levels {
    cpu_warn: 90.0,
    ram_warn: 85.0,
    ram_bad: 95.0,
    vram_warn: 95.0,
    temp_warn: 80,
};

fn level(bad: bool, warn: bool) -> &'static str {
    if bad {
        "bad"
    } else if warn {
        "warn"
    } else {
        "ok"
    }
}

/// Who uses the most of something, for a number's detail: Forge, its model
/// server and the busiest other programs.
fn top_users(r: &Reading, by_cpu: bool) -> Vec<(String, f64)> {
    let mut all: Vec<(String, f64)> = vec![("Forge".into(), 0.0), ("Model server".into(), 0.0)];
    let pick = |cpu: f32, ram: u64| {
        if by_cpu {
            f64::from(cpu)
        } else {
            ram as f64
        }
    };
    all[0].1 = pick(r.forge.cpu_percent, r.forge.ram_mb);
    all[1].1 = pick(r.model_server.cpu_percent, r.model_server.ram_mb);
    if r.model_server.processes == 0 {
        all.pop();
    }
    all.extend(
        r.others
            .top
            .iter()
            .map(|a| (a.name.clone(), pick(a.cpu_percent, a.ram_mb))),
    );
    all.sort_by(|a, b| b.1.total_cmp(&a.1));
    let floor = if by_cpu { 1.0 } else { 256.0 };
    all.into_iter().filter(|(_, v)| *v >= floor).collect()
}

/// The programs using the graphics card most: at most three at 1% or more.
fn gpu_detail(users: Option<&GpuUsers>) -> Vec<String> {
    users
        .map(|u| {
            u.gpu
                .iter()
                .filter(|a| a.gpu_percent >= 1.0)
                .take(3)
                .map(|a| format!("{} {:.0}%", a.name, a.gpu_percent))
                .collect()
        })
        .unwrap_or_default()
}

/// The programs holding the most VRAM: at most three of 256 MB or more,
/// then what nobody can be named for (work in Docker or WSL often isn't
/// listed) when that is 1 GB or more. The total comes from the driver.
fn vram_detail(users: Option<&GpuUsers>, used_mb: u64) -> Vec<String> {
    let Some(u) = users else { return Vec::new() };
    let mut out: Vec<String> = u
        .vram
        .iter()
        .filter(|a| a.vram_mb >= 256)
        .take(3)
        .map(|a| format!("{} {}", a.name, size(a.vram_mb)))
        .collect();
    let unknown = used_mb.saturating_sub(u.vram_counted_mb);
    if unknown >= 1024 {
        out.push(format!("Unknown {}", size(unknown)));
    }
    out
}

/// One of the PC's numbers, before it is shaped for the dock's number row
/// or for a view.
#[derive(Debug, Clone)]
pub(crate) struct Metric {
    pub label: &'static str,
    pub name: &'static str,
    pub value: String,
    /// How full, 0 to 1, when that means something (not for heat).
    pub share: Option<f64>,
    pub detail: Vec<String>,
    /// The program using the most of it, as "editor 12%".
    pub top: Option<String>,
    pub level: &'static str,
}

/// The PC's numbers in their order; one Forge can't read is left out.
pub(crate) fn metrics(r: &Reading) -> Vec<Metric> {
    let mut out = Vec::new();
    let strain: HashSet<&str> = forge_core::slowdown::strain(r)
        .iter()
        .map(|s| s.kind)
        .collect();
    let cpu = r.cpu_percent;
    let cpu_top: Vec<String> = top_users(r, true)
        .into_iter()
        .take(3)
        .map(|(n, v)| format!("{n} {v:.0}%"))
        .collect();
    out.push(Metric {
        label: "CPU",
        name: "Processor",
        value: format!("{cpu:.0}%"),
        share: Some((f64::from(cpu) / 100.0).clamp(0.0, 1.0)),
        top: cpu_top.first().cloned(),
        detail: cpu_top,
        level: level(strain.contains("cpu"), cpu >= LEVELS.cpu_warn),
    });
    if let Some(p) = percent(r.ram_used_mb, r.ram_total_mb) {
        let ram_top: Vec<String> = top_users(r, false)
            .into_iter()
            .take(2)
            .map(|(n, mb)| format!("{n} {}", fmt_mb(mb as u64)))
            .collect();
        let mut detail = vec![format!(
            "{} of {} GB",
            gb(r.ram_used_mb),
            gb(r.ram_total_mb)
        )];
        detail.extend(ram_top.iter().cloned());
        out.push(Metric {
            label: "RAM",
            name: "Memory",
            value: format!("{p:.0}%"),
            share: Some((p / 100.0).clamp(0.0, 1.0)),
            top: ram_top.first().cloned(),
            detail,
            level: level(
                strain.contains("ram") || p >= LEVELS.ram_bad,
                p >= LEVELS.ram_warn,
            ),
        });
    }
    // The biggest graphics card, as This PC shows.
    if let Some(g) = biggest_gpu(r) {
        let users = r.others.gpu_users.as_ref();
        if let Some(u) = g.util_percent {
            let mut detail = gpu_detail(users);
            let top = detail.first().cloned();
            detail.extend(g.power_w.map(|w| format!("{w:.0} W")));
            out.push(Metric {
                label: "GPU",
                name: "Graphics card",
                value: format!("{u}%"),
                share: Some((f64::from(u) / 100.0).clamp(0.0, 1.0)),
                top,
                detail,
                level: "ok",
            });
        }
        if let Some(p) = percent(g.vram_used_mb, g.vram_total_mb) {
            let holders = vram_detail(users, g.vram_used_mb);
            let mut detail = vec![format!(
                "{} of {} GB",
                gb(g.vram_used_mb),
                gb(g.vram_total_mb)
            )];
            let top = holders.first().cloned();
            detail.extend(holders);
            out.push(Metric {
                label: "VRAM",
                name: "Graphics memory",
                value: format!("{p:.0}%"),
                share: Some((p / 100.0).clamp(0.0, 1.0)),
                top,
                detail,
                level: level(strain.contains("vram"), p >= LEVELS.vram_warn),
            });
        }
        if let Some(t) = g.temperature_c {
            out.push(Metric {
                label: "Temp",
                name: "Graphics card temperature",
                value: format!("{t}°C"),
                share: None,
                top: None,
                detail: Vec::new(),
                level: level(strain.contains("heat"), t >= LEVELS.temp_warn),
            });
        }
    }
    out
}

/// The graphics card the dock's numbers are about: the one with the most
/// memory, as This PC shows.
pub(crate) fn biggest_gpu(r: &Reading) -> Option<&forge_core::monitor::GpuSnapshot> {
    r.gpus.iter().max_by_key(|g| g.vram_total_mb)
}

/// The six numbers, in their order; one Forge can't read is left out.
fn numbers(r: Option<&Reading>, ai: Option<&AiNow>, tz: &chrono_tz::Tz) -> Vec<Value> {
    let mut out: Vec<Value> = r
        .map(metrics)
        .unwrap_or_default()
        .into_iter()
        .map(|m| number(m.label, m.name, m.value, m.detail, m.level))
        .collect();
    if let Some(ai) = ai {
        out.push(ai_number(ai, tz));
    }
    out
}

/// One app using the graphics card for AI.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AiUser {
    pub app: String,
    pub model: String,
    pub since: DateTime<Utc>,
}

/// Who uses the graphics card for AI now, and the apps paused for it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct AiNow {
    pub users: Vec<AiUser>,
    pub paused: Vec<String>,
}

fn ai_number(ai: &AiNow, tz: &chrono_tz::Tz) -> Value {
    let first = &ai.users[0];
    let mut detail = Vec::new();
    let since = first.since.with_timezone(tz).format("%H:%M");
    detail.push(if first.model.is_empty() {
        format!("since {since}")
    } else {
        format!("{}, since {since}", first.model)
    });
    for u in ai.users.iter().skip(1).take(2) {
        detail.push(if u.model.is_empty() {
            format!("Also: {}", u.app)
        } else {
            format!("Also: {} ({})", u.app, u.model)
        });
    }
    if !ai.paused.is_empty() {
        detail.push(format!("Paused: {}", ai.paused.join(", ")));
    }
    number(
        "AI",
        "Using the graphics card",
        first.app.clone(),
        detail,
        "ok",
    )
}

/// Who is using the graphics card for AI now, the earliest first: Forge's
/// own tasks, then other apps' runs as This PC › AI use sees them. `None`
/// when nothing is.
fn ai_now(shared: &Shared) -> Option<AiNow> {
    let mut users: Vec<AiUser> = Vec::new();
    {
        let running = shared.running.locked();
        let mut forge: Vec<_> = running
            .values()
            .map(|(t, _)| t)
            .filter(|t| t.paused.is_none() && !t.waiting)
            .collect();
        forge.sort_by_key(|t| t.started_at);
        if let Some(t) = forge.first() {
            users.push(AiUser {
                app: "Forge".into(),
                model: t.model.clone(),
                since: t.started_at,
            });
        }
    }
    let names = shared
        .store()
        .and_then(|s| s.caller_names())
        .unwrap_or_default();
    {
        let now = shared.ai_now.locked();
        let others = now
            .runs
            .iter()
            .chain(now.log_busy.iter().map(|(r, _)| r))
            .filter(|r| r.app != "forge");
        for r in others {
            let app = forge_core::ai_use::app_name(&r.app, &names);
            if users.iter().any(|u| u.app == app) {
                continue;
            }
            users.push(AiUser {
                app,
                model: r.model.clone(),
                since: r.started_at,
            });
        }
    }
    let paused = {
        let p = shared.pausing.locked();
        let mut list: Vec<String> = p.paused_apps.clone();
        list.extend(p.holds.values().map(|h| h.name.trim().to_string()));
        list.sort();
        list.dedup();
        list
    };
    users.sort_by_key(|u| u.since);
    (!users.is_empty()).then_some(AiNow { users, paused })
}

/// One alert for the dock.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Alert {
    pub id: String,
    pub at: DateTime<Utc>,
    pub title: String,
    pub detail: String,
    /// A shorter line for a view's row: what to do, then what it is about.
    pub short: String,
}

impl Alert {
    pub(crate) fn new(id: String, at: DateTime<Utc>, title: String, detail: &str) -> Self {
        Self {
            id,
            at,
            short: cut(&title, 40),
            title: cut(&title, 80),
            detail: cut(&detail.replace('\n', " "), 160),
        }
    }

    /// Give it a shorter line for a view's row.
    fn short(mut self, words: &str) -> Self {
        self.short = cut(&words.replace('\n', " "), 40);
        self
    }

    fn to_json(&self) -> Value {
        let mut v = json!({"id": self.id, "title": self.title});
        if !self.detail.is_empty() {
            v["detail"] = json!(self.detail);
        }
        v
    }
}

/// Newest first, one per id, at most ten.
fn finish(list: Vec<Alert>) -> Vec<Alert> {
    let mut list = newest_first(list);
    list.truncate(MOST_ALERTS);
    list
}

/// Newest first, one per id.
fn newest_first(mut list: Vec<Alert>) -> Vec<Alert> {
    list.sort_by_key(|a| std::cmp::Reverse(a.at));
    let mut seen = HashSet::new();
    list.retain(|a| seen.insert(a.id.clone()));
    list
}

/// What waits for you (approvals, questions, tasks waiting for an answer,
/// epic plans to check) until you deal with it, and failed tasks and
/// slowdowns until you have seen them in Forge. Finished tasks, reports,
/// updates and GPU pauses are left out: they come too often for an alert.
/// All of them, newest first: the file's alerts are the first ten, and the
/// "Waiting for you" view shows as many as it has room for.
pub(crate) fn alerts(shared: &Shared) -> anyhow::Result<Vec<Alert>> {
    let store = shared.store()?;
    let mut out = Vec::new();
    let approvals = store.list_approvals(Some(ApprovalStatus::Pending))?;
    let asking: HashSet<i64> = approvals.iter().map(|a| a.task_id).collect();
    for a in &approvals {
        let title = store.get_task(a.task_id)?.map(|t| t.title);
        let short = match &title {
            Some(t) => format!("Approve: {t}"),
            None => format!("Approve: task {}", a.task_id),
        };
        let detail = if a.reason.trim().is_empty() {
            a.action.clone()
        } else {
            a.reason.clone()
        };
        out.push(
            Alert::new(
                format!("approval-{}", a.id),
                a.created_at,
                match title {
                    Some(t) => format!("Approve? Task {}: {t}", a.task_id),
                    None => format!("Approve? Task {}", a.task_id),
                },
                &detail,
            )
            .short(&short),
        );
    }
    for t in store.tasks_with_status(TaskStatus::Waiting)? {
        if asking.contains(&t.id) {
            continue;
        }
        let why = forge_core::waiting::for_task(&store, &t).ok().flatten();
        let detail = why.map_or_else(|| t.title.clone(), |w| w.why);
        out.push(
            Alert::new(
                format!("waiting-{}", t.id),
                t.updated_at,
                format!("Waiting for you: task {}", t.id),
                &format!("{}. {detail}", t.title.trim_end_matches('.')),
            )
            .short(&format!("Answer: {}", t.title)),
        );
    }
    for e in store.list_epics()? {
        if e.archived || e.stage != "review" || e.proposal.is_none() {
            continue;
        }
        let at = DateTime::parse_from_rfc3339(&e.created_at)
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now());
        out.push(
            Alert::new(
                format!("epic-{}", e.id),
                at,
                format!("Epic #{}: plan to check", e.id),
                &e.goal,
            )
            .short(&format!("Check plan: {}", e.goal)),
        );
    }
    // Failed tasks you haven't opened since: the Inbox's "To read".
    let failed = store.tasks_with_status(TaskStatus::Failed)?;
    for v in crate::gui_api::to_read(&store, &failed)? {
        let (Some(id), Some(at)) = (
            v["id"].as_i64(),
            v["updated_at"]
                .as_str()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok()),
        ) else {
            continue;
        };
        out.push(
            Alert::new(
                format!("failed-{id}"),
                at.with_timezone(&Utc),
                format!("Failed: task {id}"),
                v["title"].as_str().unwrap_or_default(),
            )
            .short(&format!(
                "Failed: {}",
                v["title"].as_str().unwrap_or_default()
            )),
        );
    }
    out.extend(slowdown_alerts(shared, &store)?);
    Ok(newest_first(out))
}

/// Slowdowns since you last opened This PC › Slowdowns, and the one going
/// on now. Each keeps its start time in its id, so the one going on keeps
/// its id once it has ended.
fn slowdown_alerts(shared: &Shared, store: &forge_core::Store) -> anyhow::Result<Vec<Alert>> {
    let now = Utc::now();
    let seen: Option<DateTime<Utc>> = store
        .get_setting(SLOWDOWNS_SEEN_KEY)?
        .and_then(|v| serde_json::from_value(v).ok());
    let since = (now - chrono::Duration::hours(SLOWDOWN_HOURS)).max(seen.unwrap_or_default());
    let mut list = store.slowdowns_since(since)?;
    if let Some(s) = shared.slow.locked().watcher.now() {
        if s.at >= since {
            list.push(s.clone());
        }
    }
    Ok(list
        .iter()
        .map(|s| {
            Alert::new(
                format!("slowdown-{}", s.at.timestamp()),
                s.at,
                match s.app.as_deref() {
                    Some(a) if !a.is_empty() => format!("Slowdown in {a}"),
                    _ => "Slowdown".to_string(),
                },
                &s.words,
            )
        })
        .collect())
}

/// You opened This PC › Slowdowns: the slowdowns so far have been seen.
pub(crate) fn slowdowns_seen(store: &forge_core::Store) {
    let _ = store.set_setting(SLOWDOWNS_SEEN_KEY, &json!(Utc::now()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_core::monitor::GpuSnapshot;
    use forge_core::resources::{GpuUser, OtherApp, Others, ProcessUse};

    fn reading(cpu: f32, ram_used: u64, vram_used: u64, temp: u32) -> Reading {
        Reading {
            at: Utc::now(),
            cpu_percent: cpu,
            ram_used_mb: ram_used,
            ram_total_mb: 65536,
            net_down_kbps: 0.0,
            net_up_kbps: 0.0,
            disk_free_mb: None,
            gpus: vec![GpuSnapshot {
                index: 0,
                name: "Card".into(),
                vram_used_mb: vram_used,
                vram_total_mb: 24576,
                util_percent: Some(87),
                temperature_c: Some(temp),
                power_w: Some(289.4),
            }],
            forge: ProcessUse {
                processes: 2,
                ram_mb: 300,
                cpu_percent: 2.0,
            },
            model_server: ProcessUse::default(),
            others: Others {
                top: vec![
                    OtherApp {
                        name: "editor".into(),
                        cpu_percent: 12.0,
                        ram_mb: 10035,
                        ..Default::default()
                    },
                    OtherApp {
                        name: "player".into(),
                        cpu_percent: 6.0,
                        ram_mb: 900,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
        }
    }

    fn by_label<'a>(list: &'a [Value], label: &str) -> &'a Value {
        list.iter()
            .find(|v| v["label"] == label)
            .unwrap_or_else(|| panic!("no {label} in {list:?}"))
    }

    #[test]
    fn the_numbers_come_in_order_with_short_values() {
        let r = reading(28.0, 31744, 20480, 65);
        let list = numbers(Some(&r), None, &chrono_tz::UTC);
        let labels: Vec<&str> = list.iter().filter_map(|v| v["label"].as_str()).collect();
        assert_eq!(labels, ["CPU", "RAM", "GPU", "VRAM", "Temp"]);
        let cpu = by_label(&list, "CPU");
        assert_eq!(cpu["value"], "28%");
        assert_eq!(cpu["detail"], "editor 12%\nplayer 6%\nForge 2%");
        assert!(cpu.get("level").is_none(), "ok is left out");
        let ram = by_label(&list, "RAM");
        assert_eq!(ram["value"], "48%");
        assert!(ram["detail"]
            .as_str()
            .unwrap()
            .starts_with("31 of 64 GB\neditor "));
        assert_eq!(by_label(&list, "GPU")["detail"], "289 W");
        assert_eq!(by_label(&list, "VRAM")["detail"], "20 of 24 GB");
        assert_eq!(by_label(&list, "Temp")["value"], "65°C");
        for v in &list {
            assert!(v["label"].as_str().unwrap().chars().count() <= 4);
            assert!(v["value"].as_str().unwrap().chars().count() <= 9);
        }
    }

    #[test]
    fn gpu_and_vram_name_their_biggest_users() {
        let user = |name: &str, gpu_percent: f32, vram_mb: u64| GpuUser {
            name: name.into(),
            gpu_percent,
            vram_mb,
        };
        let mut r = reading(28.0, 31744, 20480, 65);
        r.others.gpu_users = Some(GpuUsers {
            gpu: vec![
                user("game", 80.4, 2000),
                user("browser", 5.0, 3174),
                user("Forge", 1.2, 0),
                user("player", 0.6, 0),
            ],
            vram: vec![
                user("Model server", 0.2, 14336),
                user("browser", 5.0, 3174),
                user("game", 80.4, 2000),
                user("tray", 0.0, 100),
            ],
            vram_counted_mb: 19610,
        });
        let list = numbers(Some(&r), None, &chrono_tz::UTC);
        assert_eq!(
            by_label(&list, "GPU")["detail"],
            "game 80%\nbrowser 5%\nForge 1%\n289 W"
        );
        assert_eq!(
            by_label(&list, "VRAM")["detail"],
            "20 of 24 GB\nModel server 14 GB\nbrowser 3.1 GB\ngame 2.0 GB"
        );
        // Work the counters don't see (Docker, WSL) is named as unknown.
        r.others.gpu_users.as_mut().unwrap().vram_counted_mb = 14000;
        let list = numbers(Some(&r), None, &chrono_tz::UTC);
        assert!(by_label(&list, "VRAM")["detail"]
            .as_str()
            .unwrap()
            .ends_with("\nUnknown 6.3 GB"));
        // The numbers themselves still come from the driver.
        assert_eq!(by_label(&list, "GPU")["value"], "87%");
        assert_eq!(by_label(&list, "VRAM")["value"], "83%");
    }

    #[test]
    fn levels_follow_forges_slowdown_limits() {
        // 91% CPU, 86% RAM, 96% VRAM, 81 °C: yellow.
        let r = reading(91.0, 56360, 23600, 81);
        let list = numbers(Some(&r), None, &chrono_tz::UTC);
        for l in ["CPU", "RAM", "VRAM", "Temp"] {
            assert_eq!(by_label(&list, l)["level"], "warn", "{l}");
        }
        assert!(
            by_label(&list, "GPU").get("level").is_none(),
            "a busy GPU is normal"
        );
        // Flat out, RAM and VRAM full, 88 °C: red.
        let r = reading(97.0, 63500, 24400, 88);
        let list = numbers(Some(&r), None, &chrono_tz::UTC);
        for l in ["CPU", "RAM", "VRAM", "Temp"] {
            assert_eq!(by_label(&list, l)["level"], "bad", "{l}");
        }
    }

    #[test]
    fn numbers_forge_cannot_read_are_left_out() {
        let mut r = reading(10.0, 1000, 0, 0);
        r.gpus.clear();
        let list = numbers(Some(&r), None, &chrono_tz::UTC);
        let labels: Vec<&str> = list.iter().filter_map(|v| v["label"].as_str()).collect();
        assert_eq!(labels, ["CPU", "RAM"]);
        assert!(numbers(None, None, &chrono_tz::UTC).is_empty());
    }

    #[test]
    fn the_ai_number_names_the_app_its_model_and_who_is_paused() {
        let since = DateTime::parse_from_rfc3339("2026-12-24T11:20:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let ai = AiNow {
            users: vec![
                AiUser {
                    app: "A long app name".into(),
                    model: "some-model".into(),
                    since,
                },
                AiUser {
                    app: "Forge".into(),
                    model: "other-model".into(),
                    since,
                },
            ],
            paused: vec!["Helper".into()],
        };
        let v = ai_number(&ai, &chrono_tz::UTC);
        assert_eq!(v["label"], "AI");
        assert_eq!(v["value"], "A long a…");
        assert_eq!(
            v["detail"],
            "some-model, since 11:20\nAlso: Forge (other-model)\nPaused: Helper"
        );
    }

    #[test]
    fn alerts_are_newest_first_once_each_and_at_most_ten() {
        let now = Utc::now();
        let list: Vec<Alert> = (0..14)
            .map(|i| {
                Alert::new(
                    format!("a-{}", i % 12),
                    now - chrono::Duration::minutes(i),
                    format!("Alert {i}"),
                    "",
                )
            })
            .collect();
        let out = finish(list);
        assert_eq!(out.len(), 10);
        assert_eq!(out[0].title, "Alert 0");
        let ids: HashSet<&str> = out.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids.len(), 10);
        assert!(out[0].to_json().get("detail").is_none());
    }

    #[test]
    fn the_file_is_swapped_in_whole() {
        let dir = std::env::temp_dir().join(format!("forge-dock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let feeds = dir.join("feeds");
        // No dock folder: nothing is made.
        assert!(!write_feed(&feeds, &json!({"app": "Forge"})));
        assert!(!dir.exists());
        std::fs::create_dir_all(&dir).unwrap();
        assert!(write_feed(&feeds, &json!({"app": "Forge", "numbers": []})));
        assert!(write_feed(&feeds, &json!({"app": "Forge", "numbers": [1]})));
        let got: Value = serde_json::from_slice(&std::fs::read(feeds.join(FILE)).unwrap()).unwrap();
        assert_eq!(got["numbers"], json!([1]));
        assert!(!feeds.join("forge.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_feed_holds_what_waits_and_drops_what_was_seen() {
        let shared = crate::moments_api::tests::shared("dock", "");
        let store = shared.store().unwrap();
        let new = |title: &str| {
            store
                .add_task(&forge_core::store::NewTask {
                    project: "p".into(),
                    title: title.into(),
                    ..Default::default()
                })
                .unwrap()
        };
        let failed = new("Broke");
        store
            .set_task_status(failed.id, TaskStatus::Failed)
            .unwrap();
        let asks = new("Needs a yes");
        store
            .create_approval(asks.id, None, "run_command: ls", "To look", None)
            .unwrap();
        shared
            .readings
            .locked()
            .push_back(reading(20.0, 20000, 1000, 50));
        let f = feed(&shared);
        assert_eq!(f["app"], "Forge");
        assert!(f["profile"].as_str().unwrap().ends_with("window"));
        assert_eq!(f["numbers"].as_array().unwrap().len(), 5, "no AI user now");
        let ids: Vec<&str> = f["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|a| a["id"].as_str())
            .collect();
        assert!(
            ids.contains(&format!("failed-{}", failed.id).as_str()),
            "{ids:?}"
        );
        assert!(ids.iter().any(|i| i.starts_with("approval-")), "{ids:?}");
        assert!(!f.to_string().contains("token"));
        // Opened in Forge: the failed task is no longer an alert.
        crate::gui_api::mark_read(&shared, &[failed.id]).unwrap();
        let f = feed(&shared);
        assert!(!f["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["id"] == format!("failed-{}", failed.id)));
    }
}
