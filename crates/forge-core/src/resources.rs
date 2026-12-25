//! What Forge is using of this PC, and the limits that keep it from
//! overloading it.
//!
//! The background service takes a reading every two seconds: CPU, RAM,
//! network, free disk, each GPU, and the share used by Forge itself and by
//! the model server (Ollama). Before a task starts, `may_start` checks the
//! reading against `[limits]`; a task that would overload the PC waits, and
//! the reason is shown.
//!
//! Forge also steps aside for you: while a full-screen game or app runs,
//! while another program keeps the CPU or GPU busy, or while a program on
//! your "step aside for" list is open, no task starts and running tasks
//! pause between steps.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sysinfo::{Disks, Networks, ProcessesToUpdate, System};

use crate::monitor::{GpuSnapshot, Monitor};

const MB: u64 = 1024 * 1024;

/// `[limits]` in forge.toml. The defaults are cautious: one model task at a
/// time, never spill a model into system RAM, and leave headroom for you.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LimitsConfig {
    /// Most tasks running at once, across every backend.
    pub max_running: usize,
    /// VRAM kept free for Windows, games and other apps.
    pub vram_reserve_mb: u64,
    /// Let a model that does not fit in VRAM run partly on the CPU and in
    /// system RAM. Slow and heavy on RAM, so off by default.
    pub allow_cpu_offload: bool,
    /// Do not start a task when less RAM than this is free.
    pub min_free_ram_mb: u64,
    /// Do not start a task while total CPU use is above this.
    pub max_cpu_percent: f32,
    /// Do not start a task while a GPU is hotter than this.
    pub max_gpu_temp_c: u32,
    /// Do not start a task when the data folder's drive has less free space.
    pub min_free_disk_mb: u64,
    /// Stop a run that has been working longer than this. Time spent
    /// waiting for you to answer an approval does not count.
    pub max_task_minutes: u64,
    /// Most a task may download with its web tools.
    pub max_web_mb_per_task: u64,
    /// Schedules never fire more often than this.
    pub min_schedule_minutes: u64,
    /// The service log is started afresh when it grows past this.
    pub max_log_mb: u64,
    /// PC readings taken during runs (power, VRAM, heat) are kept this
    /// many days; 0 keeps them for good. Each run keeps its average power,
    /// so costs are not affected.
    pub keep_samples_days: u64,
    /// Remove a finished task's worktree folder after this many days. Its
    /// branch stays in your repository.
    pub keep_worktrees_days: u64,
    /// Step aside for other programs: full-screen games and apps, programs
    /// keeping the CPU or GPU busy, and the ones in `step_aside_for`.
    pub step_aside: bool,
    /// Programs Forge always steps aside for while they run, by name, e.g.
    /// `["obs64", "Resolve", "Premiere"]`. The window adds to this list.
    pub step_aside_for: Vec<String>,
    /// Programs Forge never steps aside for, even full screen or busy, e.g.
    /// `["Steam", "Wallpaper Engine"]`. The window adds to this list.
    pub never_step_aside_for: Vec<String>,
    /// Other programs together using more CPU than this.
    pub max_other_cpu_percent: f32,
    /// The GPU busier than this while Forge is not using it.
    pub max_other_gpu_percent: u32,
    /// Other programs holding more VRAM than this (where the driver says).
    pub max_other_vram_mb: u64,
    /// While stepping aside, unload Forge's models so the VRAM is free.
    pub unload_when_stepping_aside: bool,
    /// Run the model server (Ollama) at below-normal priority, like Forge.
    pub lower_model_priority: bool,
    /// Step aside while a laptop runs on battery, so work waits for mains
    /// power. A desktop PC has no battery, so this never applies to it.
    pub step_aside_on_battery: bool,
    /// Tasks set to start "when I'm away" wait until the keyboard and mouse
    /// have been still this long.
    pub away_minutes: u64,
}

impl Default for LimitsConfig {
    fn default() -> Self {
        Self {
            max_running: 1,
            vram_reserve_mb: 1024,
            allow_cpu_offload: false,
            min_free_ram_mb: 4096,
            max_cpu_percent: 90.0,
            max_gpu_temp_c: 83,
            min_free_disk_mb: 5120,
            max_task_minutes: 60,
            max_web_mb_per_task: 200,
            min_schedule_minutes: 5,
            max_log_mb: 10,
            keep_samples_days: 180,
            keep_worktrees_days: 7,
            step_aside: true,
            step_aside_for: Vec::new(),
            never_step_aside_for: Vec::new(),
            max_other_cpu_percent: 60.0,
            max_other_gpu_percent: 50,
            max_other_vram_mb: 4096,
            unload_when_stepping_aside: true,
            lower_model_priority: true,
            step_aside_on_battery: true,
            away_minutes: 10,
        }
    }
}

/// RAM and CPU used by a group of processes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProcessUse {
    pub processes: usize,
    pub ram_mb: u64,
    /// Share of the whole CPU (all cores), 0 to 100.
    pub cpu_percent: f32,
}

/// One reading of the whole PC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub at: DateTime<Utc>,
    pub cpu_percent: f32,
    pub ram_used_mb: u64,
    pub ram_total_mb: u64,
    /// Network use of the whole PC, kilobytes per second.
    pub net_down_kbps: f64,
    pub net_up_kbps: f64,
    /// Free space on the drive with Forge's data folder.
    pub disk_free_mb: Option<u64>,
    pub gpus: Vec<GpuSnapshot>,
    /// Forge's own programs.
    pub forge: ProcessUse,
    /// The model server on this PC (Ollama or llama.cpp).
    pub model_server: ProcessUse,
    /// Everything else on the PC.
    #[serde(default)]
    pub others: Others,
}

/// Programs other than Forge, its model server and what its tasks started.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Others {
    /// Their share of the whole CPU, 0 to 100.
    pub cpu_percent: f32,
    pub ram_mb: u64,
    /// VRAM they hold, where the driver reports it per program.
    pub vram_mb: Option<u64>,
    /// `vram_mb` is worked out (VRAM in use less what Ollama's models
    /// hold), not reported program by program: Windows often doesn't say,
    /// and a program in Docker or WSL never shows.
    #[serde(default)]
    pub vram_estimated: bool,
    /// The busiest few, for the window.
    pub top: Vec<OtherApp>,
    /// A full-screen game or app, a presentation, or nothing.
    pub fullscreen: Option<String>,
    /// Programs from the step-aside list that are running.
    pub listed: Vec<String>,
    /// A laptop running on its battery.
    #[serde(default)]
    pub on_battery: bool,
    /// Seconds since the keyboard or mouse was last used, where known.
    #[serde(default)]
    pub idle_secs: Option<u64>,
    /// Their reading and writing of the disk together, kilobytes per
    /// second.
    #[serde(default)]
    pub disk_kb_s: f64,
    /// Who uses the biggest graphics card most, Forge and its model server
    /// included, from Windows' performance counters. For showing only:
    /// nothing decides when to start or step aside from this. `None` when
    /// the counters can't be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_users: Option<GpuUsers>,
}

/// The programs using a graphics card most, biggest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GpuUsers {
    /// By GPU use, as Task Manager's GPU column.
    pub gpu: Vec<GpuUser>,
    /// By dedicated VRAM held, as Task Manager's Dedicated GPU memory.
    pub vram: Vec<GpuUser>,
    /// The VRAM of every program the counters list, added up. Shared
    /// memory counts for each program that holds it, so this can be more
    /// than the card has in use; work in Docker or WSL may not show at all.
    pub vram_counted_mb: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GpuUser {
    pub name: String,
    /// 0 to 100.
    pub gpu_percent: f32,
    pub vram_mb: u64,
}

/// Most programs kept in each of the lists.
const GPU_USERS_KEPT: usize = 5;

/// Add up the counters' readings by program (`group` names the program a
/// process id belongs to) and keep the biggest few of each list.
pub fn gpu_users(
    per_pid: &std::collections::HashMap<u32, crate::gpu_counters::PidUse>,
    group: impl Fn(u32) -> Option<String>,
) -> GpuUsers {
    let mut by: std::collections::HashMap<String, GpuUser> = Default::default();
    let mut counted = 0u64;
    for (pid, u) in per_pid {
        counted += u.vram_mb;
        let Some(name) = group(*pid) else { continue };
        let e = by.entry(name.clone()).or_insert_with(|| GpuUser {
            name,
            ..Default::default()
        });
        e.gpu_percent = (e.gpu_percent + u.gpu_percent).min(100.0);
        e.vram_mb += u.vram_mb;
    }
    let all: Vec<GpuUser> = by.into_values().collect();
    let mut gpu: Vec<GpuUser> = all
        .iter()
        .filter(|u| u.gpu_percent > 0.0)
        .cloned()
        .collect();
    gpu.sort_by(|a, b| b.gpu_percent.total_cmp(&a.gpu_percent));
    gpu.truncate(GPU_USERS_KEPT);
    let mut vram: Vec<GpuUser> = all.into_iter().filter(|u| u.vram_mb > 0).collect();
    vram.sort_by_key(|u| std::cmp::Reverse(u.vram_mb));
    vram.truncate(GPU_USERS_KEPT);
    GpuUsers {
        gpu,
        vram,
        vram_counted_mb: counted,
    }
}

/// Why Forge should step aside, and how sure that is.
#[derive(Debug, Clone, PartialEq)]
pub struct AsideWhy {
    pub why: String,
    /// A game, a presentation, a program on your list, the battery: step
    /// aside at once. Otherwise (a busy CPU or GPU) only once it has kept
    /// up for a while, so a moment's spike doesn't stop Forge.
    pub firm: bool,
    /// The GPU is busy with something that isn't Forge.
    pub gpu_busy: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OtherApp {
    pub name: String,
    pub processes: usize,
    pub cpu_percent: f32,
    pub ram_mb: u64,
    pub vram_mb: Option<u64>,
    /// Reading and writing the disk, kilobytes per second.
    #[serde(default)]
    pub disk_kb_s: f64,
}

impl Reading {
    pub fn ram_free_mb(&self) -> u64 {
        self.ram_total_mb.saturating_sub(self.ram_used_mb)
    }

    /// Fill in the VRAM other programs hold where Windows doesn't say it
    /// program by program (it often doesn't, and a program in Docker or WSL,
    /// such as InvokeAI, never shows): the VRAM in use on the biggest GPU
    /// less what Ollama's loaded models hold (`ollama_mb`, Forge's and other
    /// apps'). Only the larger of that and what was reported is kept.
    pub fn estimate_other_vram(&mut self, ollama_mb: u64) {
        let Some(gpu) = self.gpus.iter().max_by_key(|g| g.vram_total_mb) else {
            return;
        };
        if gpu.vram_total_mb == 0 {
            return;
        }
        let est = gpu.vram_used_mb.saturating_sub(ollama_mb);
        let reported = self.others.vram_mb.unwrap_or(0);
        if est > reported {
            self.others.vram_mb = Some(est);
            self.others.vram_estimated = true;
        }
    }

    /// Why Forge should step aside for something else on the PC right now,
    /// if it should. `forge_on_gpu`: a Forge task is generating, so a busy
    /// GPU is Forge's own doing.
    pub fn step_aside(&self, limits: &LimitsConfig, forge_on_gpu: bool) -> Option<String> {
        self.step_aside_why(limits, forge_on_gpu).map(|a| a.why)
    }

    /// Like [`Reading::step_aside`], with how sure it is. Forge respects a
    /// program that is actually using the PC, not one that is only open:
    /// a full-screen app or a program on your list counts while you are at
    /// the PC or while the PC is busy with it; left open while you are away
    /// and the GPU and CPU are quiet, it isn't using anything Forge needs.
    /// VRAM another program holds counts only while the GPU is busy with
    /// something else or nearly full; idle VRAM is left to the fit check.
    pub fn step_aside_why(&self, limits: &LimitsConfig, forge_on_gpu: bool) -> Option<AsideWhy> {
        if !limits.step_aside {
            return None;
        }
        let o = &self.others;
        let firm = |why: String| {
            Some(AsideWhy {
                why,
                firm: true,
                gpu_busy: false,
            })
        };
        let busy_util = (!forge_on_gpu)
            .then(|| {
                self.gpus
                    .iter()
                    .filter_map(|g| g.util_percent)
                    .find(|u| *u > limits.max_other_gpu_percent)
            })
            .flatten();
        let cpu_busy = o.cpu_percent > limits.max_other_cpu_percent;
        let here = o
            .idle_secs
            .is_none_or(|s| s < limits.away_minutes.max(1) * 60);
        let in_use = here || busy_util.is_some() || cpu_busy;
        if let Some(what) = &o.fullscreen {
            if what == "a presentation" || in_use {
                return firm(format!("{what} is running"));
            }
        }
        if o.on_battery && limits.step_aside_on_battery {
            return firm("this PC is running on battery; work waits for mains power".into());
        }
        if let Some(name) = o.listed.first() {
            if in_use {
                return firm(format!(
                    "{name} is running, and it is on your step-aside list"
                ));
            }
        }
        if cpu_busy {
            let top = o
                .top
                .first()
                .map(|a| format!(", mostly {}", a.name))
                .unwrap_or_default();
            return Some(AsideWhy {
                why: format!(
                    "other programs are using {:.0}% of the CPU{top} ([limits] max_other_cpu_percent is {:.0}%)",
                    o.cpu_percent, limits.max_other_cpu_percent
                ),
                firm: false,
                gpu_busy: false,
            });
        }
        let nearly_full = self.gpus.iter().any(|g| {
            g.vram_total_mb > 0
                && g.vram_total_mb.saturating_sub(g.vram_used_mb) < limits.vram_reserve_mb
        });
        if let Some(v) = o
            .vram_mb
            .filter(|v| *v > limits.max_other_vram_mb && (busy_util.is_some() || nearly_full))
        {
            let doing = if busy_util.is_some() {
                "are using the GPU"
            } else {
                "the GPU is nearly full"
            };
            return Some(AsideWhy {
                why: format!(
                    "other programs hold {}{} of VRAM and {doing} ([limits] max_other_vram_mb is {})",
                    if o.vram_estimated { "about " } else { "" },
                    fmt_mb(v),
                    fmt_mb(limits.max_other_vram_mb)
                ),
                firm: false,
                gpu_busy: busy_util.is_some(),
            });
        }
        if let Some(u) = busy_util {
            return Some(AsideWhy {
                why: format!(
                    "something else is keeping the GPU {u}% busy ([limits] max_other_gpu_percent is {}%)",
                    limits.max_other_gpu_percent
                ),
                firm: false,
                gpu_busy: true,
            });
        }
        None
    }
}

/// Takes readings. Keep one and call `read` regularly: CPU and network are
/// measured since the previous call.
pub struct Sampler {
    monitor: Monitor,
    sys: System,
    networks: Networks,
    data_dir: PathBuf,
    last: Option<DateTime<Utc>>,
    /// Model server processes already lowered to below-normal priority.
    lowered: std::collections::HashSet<u32>,
}

impl Sampler {
    pub fn new(data_dir: &Path) -> Self {
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::All, true);
        Self {
            monitor: Monitor::new(),
            sys,
            networks: Networks::new_with_refreshed_list(),
            data_dir: data_dir.to_path_buf(),
            last: None,
            lowered: Default::default(),
        }
    }

    /// Take a reading. `step_aside_for` names programs to look for;
    /// `lower_model_priority` puts the model server at below-normal priority.
    pub fn read(&mut self, step_aside_for: &[String], lower_model_priority: bool) -> Reading {
        let now = Utc::now();
        let system = self.monitor.system();
        self.sys.refresh_processes(ProcessesToUpdate::All, true);
        self.networks.refresh();
        let secs = self
            .last
            .map(|l| (now - l).num_milliseconds() as f64 / 1000.0)
            .filter(|s| *s > 0.1)
            .unwrap_or(1.0);
        self.last = Some(now);
        let (down, up) = self.networks.iter().fold((0u64, 0u64), |(d, u), (_, n)| {
            (d + n.received(), u + n.transmitted())
        });
        let cores = self.sys.cpus().len().max(1) as f32;
        let cores = if cores <= 1.0 {
            std::thread::available_parallelism()
                .map(|n| n.get() as f32)
                .unwrap_or(1.0)
        } else {
            cores
        };
        let gpu_use = self.monitor.vram_by_process();
        let gpus = self.monitor.gpus();
        // Per program on the card the window and the dock show.
        let counters = gpus
            .iter()
            .max_by_key(|g| g.vram_total_mb)
            .and_then(|g| crate::gpu_counters::latest(&g.name));
        let mut group: std::collections::HashMap<u32, String> = Default::default();
        let procs = self.sys.processes();
        // A process belongs to Forge if it or a parent is Forge's: commands
        // a task runs count as Forge's work, not as someone else's.
        let ours = |pid: sysinfo::Pid| -> Option<bool> {
            let mut at = Some(pid);
            for _ in 0..12 {
                let p = procs.get(&at?)?;
                let name = p.name().to_string_lossy().to_ascii_lowercase();
                if is_forge(&name) {
                    return Some(true);
                }
                if is_model_server(&name) {
                    return Some(false);
                }
                at = p.parent();
            }
            None
        };
        let mut forge = ProcessUse::default();
        let mut model_server = ProcessUse::default();
        let mut others = Others::default();
        let mut by_name: std::collections::HashMap<String, OtherApp> = Default::default();
        let wanted: Vec<String> = step_aside_for
            .iter()
            .map(|w| w.trim().trim_end_matches(".exe").to_ascii_lowercase())
            .filter(|w| !w.is_empty())
            .collect();
        let mut other_vram: Option<u64> = None;
        for (pid, p) in procs {
            let name = p.name().to_string_lossy().to_string();
            let lower = name.to_ascii_lowercase();
            let cpu = p.cpu_usage() / cores;
            let ram = p.memory() / MB;
            let du = p.disk_usage();
            let disk = (du.read_bytes + du.written_bytes) as f64 / 1024.0 / secs;
            if counters.is_some() {
                let who = match (is_model_server(&lower), ours(*pid)) {
                    (true, _) | (_, Some(false)) => "Model server".to_string(),
                    (_, Some(true)) => "Forge".to_string(),
                    _ => name.trim_end_matches(".exe").to_string(),
                };
                group.insert(pid.as_u32(), who);
            }
            if is_model_server(&lower) {
                model_server.processes += 1;
                model_server.ram_mb += ram;
                model_server.cpu_percent += cpu;
                if lower_model_priority && self.lowered.insert(pid.as_u32()) {
                    lower_priority(Some(pid.as_u32()));
                }
                continue;
            }
            match ours(*pid) {
                Some(true) => {
                    forge.processes += 1;
                    forge.ram_mb += ram;
                    forge.cpu_percent += cpu;
                    continue;
                }
                Some(false) => continue,
                None => {}
            }
            let vram = gpu_use.get(&pid.as_u32()).copied();
            if let Some(v) = vram {
                other_vram = Some(other_vram.unwrap_or(0) + v);
            }
            others.cpu_percent += cpu;
            others.ram_mb += ram;
            others.disk_kb_s += disk;
            let short = lower.trim_end_matches(".exe");
            if wanted
                .iter()
                .any(|w| short == w || short.contains(w.as_str()))
                && !others.listed.contains(&name)
            {
                others.listed.push(name.clone());
            }
            let e = by_name.entry(lower.clone()).or_insert_with(|| OtherApp {
                name: name.trim_end_matches(".exe").to_string(),
                ..Default::default()
            });
            e.processes += 1;
            e.cpu_percent += cpu;
            e.ram_mb += ram;
            e.disk_kb_s += disk;
            if let Some(v) = vram {
                e.vram_mb = Some(e.vram_mb.unwrap_or(0) + v);
            }
        }
        others.vram_mb = other_vram;
        let mut top: Vec<OtherApp> = by_name.into_values().collect();
        top.sort_by(|a, b| {
            let score = |x: &OtherApp| {
                x.cpu_percent as f64 * 100.0
                    + x.vram_mb.unwrap_or(0) as f64 / 10.0
                    + x.ram_mb as f64 / 100.0
            };
            score(b).total_cmp(&score(a))
        });
        top.truncate(8);
        others.top = top;
        // Made before the list above is cut to the busiest: the program
        // holding the most VRAM may hardly use the CPU.
        others.gpu_users = counters
            .as_ref()
            .map(|c| gpu_users(c, |pid| group.get(&pid).cloned()));
        others.fullscreen = fullscreen();
        others.on_battery = on_battery();
        others.idle_secs = idle_seconds();
        Reading {
            at: now,
            cpu_percent: system.cpu_percent,
            ram_used_mb: system.ram_used_mb,
            ram_total_mb: system.ram_total_mb,
            net_down_kbps: down as f64 / 1024.0 / secs,
            net_up_kbps: up as f64 / 1024.0 / secs,
            disk_free_mb: disk_free_mb(&self.data_dir),
            gpus,
            forge,
            model_server,
            others,
        }
    }
}

/// What Windows says the person is doing: a full-screen game or app, or a
/// presentation. `None` otherwise, and on other systems.
#[cfg(windows)]
pub fn fullscreen() -> Option<String> {
    #[link(name = "shell32")]
    extern "system" {
        fn SHQueryUserNotificationState(state: *mut i32) -> i32;
    }
    let mut state = 0i32;
    // SAFETY: a plain out-parameter call.
    let hr = unsafe { SHQueryUserNotificationState(&mut state) };
    if hr != 0 {
        return None;
    }
    match state {
        2 => Some("a full-screen app".into()),
        3 => Some("a full-screen game".into()),
        4 => Some("a presentation".into()),
        7 => Some("a full-screen app".into()),
        _ => None,
    }
}

#[cfg(not(windows))]
pub fn fullscreen() -> Option<String> {
    None
}

/// The program whose window is in front, by process id: the one you are
/// looking at. `None` when it can't be told, and on other systems.
#[cfg(windows)]
pub fn foreground_pid() -> Option<u32> {
    #[link(name = "user32")]
    extern "system" {
        // The same signatures as in noticed/day.rs: Rust wants one.
        fn GetForegroundWindow() -> *mut std::ffi::c_void;
        fn GetWindowThreadProcessId(hwnd: *mut std::ffi::c_void, pid: *mut u32) -> u32;
    }
    // SAFETY: no arguments; the result may be 0 (no window in front).
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: a window handle (possibly gone by now, which only gives 0)
    // and a plain out-parameter.
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    (pid != 0).then_some(pid)
}

#[cfg(not(windows))]
pub fn foreground_pid() -> Option<u32> {
    None
}

/// How long since the keyboard or mouse was last used, in seconds.
#[cfg(windows)]
pub fn idle_seconds() -> Option<u64> {
    #[repr(C)]
    struct LastInputInfo {
        size: u32,
        time: u32,
    }
    #[link(name = "user32")]
    extern "system" {
        fn GetLastInputInfo(info: *mut LastInputInfo) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetTickCount() -> u32;
    }
    let mut info = LastInputInfo {
        size: std::mem::size_of::<LastInputInfo>() as u32,
        time: 0,
    };
    // SAFETY: a plain out-parameter call with the size filled in.
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return None;
    }
    // SAFETY: no arguments. Both counts wrap after 49 days, together.
    let now = unsafe { GetTickCount() };
    Some(u64::from(now.wrapping_sub(info.time)) / 1000)
}

/// Not known on other systems.
#[cfg(not(windows))]
pub fn idle_seconds() -> Option<u64> {
    None
}

/// True while a laptop runs on its battery. False for a desktop PC, and
/// when it can't be told.
#[cfg(windows)]
pub fn on_battery() -> bool {
    #[repr(C)]
    struct PowerStatus {
        ac_line: u8,
        battery_flag: u8,
        battery_percent: u8,
        status: u8,
        life_time: u32,
        full_life_time: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemPowerStatus(status: *mut PowerStatus) -> i32;
    }
    let mut p = PowerStatus {
        ac_line: 255,
        battery_flag: 0,
        battery_percent: 0,
        status: 0,
        life_time: 0,
        full_life_time: 0,
    };
    // SAFETY: a plain out-parameter call.
    if unsafe { GetSystemPowerStatus(&mut p) } == 0 {
        return false;
    }
    // 0 is offline (on battery); 128 in the flag means no battery.
    p.ac_line == 0 && p.battery_flag != 128
}

#[cfg(not(windows))]
pub fn on_battery() -> bool {
    // Linux: a mains supply that says it is offline.
    let Ok(dir) = std::fs::read_dir("/sys/class/power_supply") else {
        return false;
    };
    let mut mains_seen = false;
    for e in dir.flatten() {
        let p = e.path();
        let kind = std::fs::read_to_string(p.join("type")).unwrap_or_default();
        if kind.trim() == "Mains" {
            mains_seen = true;
            if std::fs::read_to_string(p.join("online"))
                .unwrap_or_default()
                .trim()
                == "1"
            {
                return false;
            }
        }
    }
    mains_seen
}

/// Why a task set to start "when I'm away" should wait, if it should.
pub fn away_wait(limits: &LimitsConfig, idle: Option<u64>) -> Option<String> {
    let need = limits.away_minutes * 60;
    match idle {
        Some(s) if s >= need => None,
        Some(s) => Some(format!(
            "starts when you have been away from the PC for {} minutes (now {} min)",
            limits.away_minutes,
            s / 60
        )),
        // Without a way to tell, wait for quiet hours or a free evening:
        // treat late night as away.
        None => {
            use chrono::Timelike;
            let h = chrono::Local::now().hour();
            (6..23).contains(&h).then(|| {
                "starts when you are away; this PC can't tell, so it waits until 11pm".to_string()
            })
        }
    }
}

/// Put a process (this one when `None`) at below-normal priority, so the
/// programs you are using come first. Windows only; elsewhere it does nothing.
#[cfg(windows)]
pub fn lower_priority(pid: Option<u32>) {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn SetPriorityClass(process: *mut c_void, class: u32) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    const PROCESS_SET_INFORMATION: u32 = 0x0200;
    // SAFETY: handles are checked before use and closed after.
    unsafe {
        match pid {
            None => {
                SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
            }
            Some(pid) => {
                let h = OpenProcess(PROCESS_SET_INFORMATION, 0, pid);
                if !h.is_null() {
                    SetPriorityClass(h, BELOW_NORMAL_PRIORITY_CLASS);
                    CloseHandle(h);
                }
            }
        }
    }
}

#[cfg(not(windows))]
pub fn lower_priority(_pid: Option<u32>) {}

fn is_forge(name: &str) -> bool {
    let n = name.trim_end_matches(".exe");
    matches!(n, "forge" | "forged" | "forge-desktop")
}

fn is_model_server(name: &str) -> bool {
    let n = name.trim_end_matches(".exe");
    n == "ollama" || n.starts_with("ollama_") || n.starts_with("ollama-") || n == "llama-server"
}

/// Free space on the drive holding `dir` (the longest matching mount).
pub fn disk_free_mb(dir: &Path) -> Option<u64> {
    let dir = plain_path(dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf()));
    let disks = Disks::new_with_refreshed_list();
    disks
        .iter()
        .filter(|d| dir.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space() / MB)
}

/// Windows gives canonical paths a `\\?\` prefix (`\\?\D:\Forge`), which
/// never starts with a drive's mount point (`D:\`). Drop it.
fn plain_path(p: std::path::PathBuf) -> std::path::PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => std::path::PathBuf::from(rest),
        _ => p,
    }
}

/// What a task needs to start: its model's size and whether that model is
/// already loaded, and how much VRAM the model server could free by
/// unloading idle models.
#[derive(Debug, Clone, Default)]
pub struct Need {
    pub model_mb: Option<u64>,
    pub loaded: bool,
    /// VRAM held by models the server has loaded but no task is using.
    pub idle_models_mb: u64,
    /// Is the model's GPU on this PC (so this PC's readings apply)?
    pub local_gpu: bool,
}

/// The total VRAM a model needs: its size plus a fifth for its context.
pub fn vram_needed(model_mb: u64) -> u64 {
    model_mb + model_mb / 5
}

/// Check a reading against the limits for one more task. `Err` says why it
/// has to wait, in words for the person.
pub fn may_start(
    r: &Reading,
    limits: &LimitsConfig,
    running_total: usize,
    need: &Need,
) -> Result<(), String> {
    // Only the firm reasons from one reading: a busy CPU or GPU must keep
    // up for a while first, which the service tracks across readings.
    if let Some(a) = r
        .step_aside_why(limits, running_total > 0)
        .filter(|a| a.firm)
    {
        return Err(format!("Forge is stepping aside: {}", a.why));
    }
    if running_total >= limits.max_running.max(1) {
        return Err(format!(
            "{} task(s) already running; the limit is {} at a time ([limits] max_running)",
            running_total,
            limits.max_running.max(1)
        ));
    }
    let free_ram = r.ram_free_mb();
    if free_ram < limits.min_free_ram_mb {
        return Err(format!(
            "only {} free of RAM; Forge keeps at least {} free ([limits] min_free_ram_mb)",
            fmt_mb(free_ram),
            fmt_mb(limits.min_free_ram_mb)
        ));
    }
    if r.cpu_percent > limits.max_cpu_percent {
        return Err(format!(
            "the CPU is {:.0}% busy; Forge waits below {:.0}% ([limits] max_cpu_percent)",
            r.cpu_percent, limits.max_cpu_percent
        ));
    }
    if let Some(free) = r.disk_free_mb {
        if free < limits.min_free_disk_mb {
            return Err(format!(
                "only {} free on the data drive; Forge keeps at least {} free ([limits] min_free_disk_mb)",
                fmt_mb(free),
                fmt_mb(limits.min_free_disk_mb)
            ));
        }
    }
    if !need.local_gpu {
        return Ok(());
    }
    if let Some(hot) = r
        .gpus
        .iter()
        .filter_map(|g| g.temperature_c)
        .find(|t| *t > limits.max_gpu_temp_c)
    {
        return Err(format!(
            "the GPU is {hot}°C; Forge waits for it to cool below {}°C ([limits] max_gpu_temp_c)",
            limits.max_gpu_temp_c
        ));
    }
    if need.loaded || limits.allow_cpu_offload {
        return Ok(());
    }
    let Some(gpu) = r.gpus.iter().max_by_key(|g| g.vram_total_mb) else {
        // No GPU readings (no NVIDIA driver): nothing to check against.
        return Ok(());
    };
    let Some(model) = need.model_mb else {
        return Ok(());
    };
    let needed = vram_needed(model);
    let usable_total = gpu.vram_total_mb.saturating_sub(limits.vram_reserve_mb);
    if needed > usable_total {
        return Err(format!(
            "the model needs about {} of VRAM but the GPU has {} to give ({} minus {} kept free); it would spill into system RAM. Pick a smaller model, or set [limits] allow_cpu_offload = true",
            fmt_mb(needed),
            fmt_mb(usable_total),
            fmt_mb(gpu.vram_total_mb),
            fmt_mb(limits.vram_reserve_mb)
        ));
    }
    let free = gpu
        .vram_total_mb
        .saturating_sub(gpu.vram_used_mb)
        .saturating_add(need.idle_models_mb)
        .saturating_sub(limits.vram_reserve_mb);
    if needed > free {
        return Err(format!(
            "the model needs about {} of VRAM and only {} is free; another program (a game, a render, or a model loaded outside Forge) is using the GPU, and it starts once that frees up (see This PC for what uses it)",
            fmt_mb(needed),
            fmt_mb(free)
        ));
    }
    Ok(())
}

pub fn fmt_mb(mb: u64) -> String {
    if mb >= 1024 {
        format!("{:.1} GB", mb as f64 / 1024.0)
    } else {
        format!("{mb} MB")
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn gpu_users_add_up_by_program_and_keep_each_lists_biggest() {
        use crate::gpu_counters::PidUse;
        let u = |gpu_percent, vram_mb| PidUse {
            gpu_percent,
            vram_mb,
        };
        let per_pid = std::collections::HashMap::from([
            (1, u(60.0, 1000)),
            (2, u(20.0, 500)),
            (3, u(0.5, 14000)),
            (4, u(0.0, 300)),
            // A process that is gone counts toward the total only.
            (9, u(10.0, 700)),
        ]);
        let names = std::collections::HashMap::from([
            (1, "game"),
            (2, "game"),
            (3, "Model server"),
            (4, "tray"),
        ]);
        let got = super::gpu_users(&per_pid, |p| names.get(&p).map(|n| n.to_string()));
        let gpu: Vec<(&str, f32)> = got
            .gpu
            .iter()
            .map(|a| (a.name.as_str(), a.gpu_percent))
            .collect();
        assert_eq!(gpu, [("game", 80.0), ("Model server", 0.5)]);
        let vram: Vec<(&str, u64)> = got
            .vram
            .iter()
            .map(|a| (a.name.as_str(), a.vram_mb))
            .collect();
        assert_eq!(
            vram,
            [("Model server", 14000), ("game", 1500), ("tray", 300)]
        );
        assert_eq!(got.vram_counted_mb, 16500);
    }

    #[test]
    fn away_tasks_wait_until_the_pc_has_been_still() {
        let limits = LimitsConfig::default();
        assert!(away_wait(&limits, Some(11 * 60)).is_none());
        assert!(away_wait(&limits, Some(3 * 60))
            .unwrap()
            .contains("(now 3 min)"));
        let mut r = reading();
        r.others.on_battery = true;
        assert!(r.step_aside(&limits, false).unwrap().contains("battery"));
        let off = LimitsConfig {
            step_aside_on_battery: false,
            ..LimitsConfig::default()
        };
        assert!(r.step_aside(&off, false).is_none());
    }

    use super::*;

    fn reading() -> Reading {
        Reading {
            at: Utc::now(),
            cpu_percent: 20.0,
            ram_used_mb: 30_000,
            ram_total_mb: 96_000,
            net_down_kbps: 0.0,
            net_up_kbps: 0.0,
            disk_free_mb: Some(200_000),
            gpus: vec![GpuSnapshot {
                index: 0,
                name: "GPU".into(),
                vram_used_mb: 2_000,
                vram_total_mb: 32_000,
                util_percent: Some(5),
                temperature_c: Some(50),
                power_w: None,
            }],
            forge: ProcessUse::default(),
            model_server: ProcessUse::default(),
            others: Others::default(),
        }
    }

    fn need(mb: u64) -> Need {
        Need {
            model_mb: Some(mb),
            local_gpu: true,
            ..Default::default()
        }
    }

    #[test]
    fn a_model_that_fits_may_start() {
        assert!(may_start(&reading(), &LimitsConfig::default(), 0, &need(18_000)).is_ok());
    }

    #[test]
    fn too_many_tasks_wait() {
        let e = may_start(&reading(), &LimitsConfig::default(), 1, &need(1_000)).unwrap_err();
        assert!(e.contains("max_running"), "{e}");
    }

    #[test]
    fn a_model_bigger_than_the_gpu_never_spills_by_default() {
        let e = may_start(&reading(), &LimitsConfig::default(), 0, &need(40_000)).unwrap_err();
        assert!(e.contains("spill"), "{e}");
        let allow = LimitsConfig {
            allow_cpu_offload: true,
            ..Default::default()
        };
        assert!(may_start(&reading(), &allow, 0, &need(40_000)).is_ok());
    }

    #[test]
    fn a_busy_gpu_waits_unless_idle_models_can_be_unloaded() {
        let mut r = reading();
        r.gpus[0].vram_used_mb = 25_000;
        let e = may_start(&r, &LimitsConfig::default(), 0, &need(18_000)).unwrap_err();
        assert!(e.contains("only"), "{e}");
        let mut n = need(18_000);
        n.idle_models_mb = 20_000;
        assert!(may_start(&r, &LimitsConfig::default(), 0, &n).is_ok());
        n.idle_models_mb = 0;
        n.loaded = true;
        assert!(may_start(&r, &LimitsConfig::default(), 0, &n).is_ok());
    }

    #[test]
    fn low_ram_busy_cpu_hot_gpu_and_full_disk_wait() {
        let l = LimitsConfig::default();
        let mut r = reading();
        r.ram_used_mb = 94_000;
        assert!(may_start(&r, &l, 0, &need(1)).unwrap_err().contains("RAM"));
        let mut r = reading();
        r.cpu_percent = 97.0;
        assert!(may_start(&r, &l, 0, &need(1)).unwrap_err().contains("CPU"));
        let mut r = reading();
        r.gpus[0].temperature_c = Some(90);
        assert!(may_start(&r, &l, 0, &need(1)).unwrap_err().contains("cool"));
        let mut r = reading();
        r.disk_free_mb = Some(100);
        assert!(may_start(&r, &l, 0, &need(1))
            .unwrap_err()
            .contains("drive"));
    }

    #[test]
    fn remote_gpus_are_not_judged_by_this_pcs_readings() {
        let mut r = reading();
        r.gpus[0].temperature_c = Some(95);
        let n = Need {
            model_mb: Some(90_000),
            local_gpu: false,
            ..Default::default()
        };
        assert!(may_start(&r, &LimitsConfig::default(), 0, &n).is_ok());
    }

    #[test]
    fn forge_steps_aside_for_games_listed_apps_and_heavy_users() {
        let l = LimitsConfig::default();
        assert_eq!(reading().step_aside(&l, false), None);

        let mut r = reading();
        r.others.fullscreen = Some("A full-screen game or app".into());
        let e = may_start(&r, &l, 0, &need(1)).unwrap_err();
        assert!(
            e.starts_with("Forge is stepping aside: A full-screen"),
            "{e}"
        );
        let off = LimitsConfig {
            step_aside: false,
            ..Default::default()
        };
        assert!(may_start(&r, &off, 0, &need(1)).is_ok());

        let mut r = reading();
        r.others.listed = vec!["Resolve.exe".into()];
        assert!(r.step_aside(&l, false).unwrap().contains("step-aside list"));

        let mut r = reading();
        r.others.cpu_percent = 75.0;
        r.others.top = vec![OtherApp {
            name: "HandBrake.exe".into(),
            processes: 1,
            cpu_percent: 70.0,
            ram_mb: 900,
            vram_mb: None,
            ..Default::default()
        }];
        let why = r.step_aside(&l, false).unwrap();
        assert!(why.contains("mostly HandBrake.exe"), "{why}");

        // VRAM held by another program counts while the GPU is busy with
        // it, or nearly full; held idle, the fit check deals with it.
        let mut r = reading();
        r.others.vram_mb = Some(8_000);
        assert_eq!(r.step_aside(&l, false), None);
        r.gpus[0].vram_used_mb = 31_500;
        assert!(r.step_aside(&l, false).unwrap().contains("VRAM"));

        // A busy GPU counts only when Forge is not the one using it.
        let mut r = reading();
        r.gpus[0].util_percent = Some(95);
        assert!(r.step_aside(&l, false).unwrap().contains("GPU"));
        assert_eq!(r.step_aside(&l, true), None);
    }

    #[test]
    fn vram_windows_cant_name_still_counts_while_forge_generates() {
        // Forge's 22 GB model generating, a program in Docker (InvokeAI)
        // holding 10 GB that Windows can't name: the GPU is nearly full.
        let l = LimitsConfig::default();
        let mut r = reading();
        r.gpus[0].vram_used_mb = 31_200;
        r.gpus[0].util_percent = Some(99);
        assert_eq!(r.step_aside(&l, true), None, "nothing named, nothing seen");
        r.estimate_other_vram(21_400);
        assert_eq!(r.others.vram_mb, Some(9_800));
        assert!(r.others.vram_estimated);
        let a = r.step_aside_why(&l, true).unwrap();
        assert!(!a.firm);
        assert!(
            a.why
                .starts_with("other programs hold about 9.6 GB of VRAM and the GPU is nearly full"),
            "{}",
            a.why
        );
        // Only the desktop's own VRAM besides Forge's model: no reason.
        let mut r = reading();
        r.gpus[0].vram_used_mb = 23_000;
        r.estimate_other_vram(21_400);
        assert_eq!(r.step_aside(&l, true), None);
        // What Windows reports wins when it is more.
        let mut r = reading();
        r.others.vram_mb = Some(5_000);
        r.estimate_other_vram(0);
        assert_eq!(r.others.vram_mb, Some(5_000));
        assert!(!r.others.vram_estimated);
    }

    #[test]
    fn a_program_left_open_while_you_are_away_is_not_in_use() {
        let l = LimitsConfig::default();
        let away = Some(l.away_minutes * 60 + 1);
        // Full screen, you away, the GPU and CPU quiet: not in use.
        let mut r = reading();
        r.others.fullscreen = Some("a full-screen app".into());
        r.others.idle_secs = away;
        assert_eq!(r.step_aside(&l, false), None);
        // You came back: Forge steps aside at once.
        r.others.idle_secs = Some(5);
        let a = r.step_aside_why(&l, false).unwrap();
        assert!(a.firm && a.why.contains("full-screen"), "{a:?}");
        // Still away, but the game keeps the GPU busy: it is in use.
        r.others.idle_secs = away;
        r.gpus[0].util_percent = Some(90);
        assert!(r.step_aside_why(&l, false).unwrap().firm);
        // A presentation counts even with nobody at the keyboard.
        let mut r = reading();
        r.others.fullscreen = Some("a presentation".into());
        r.others.idle_secs = away;
        assert!(r.step_aside(&l, false).is_some());
        // The same for a program on your list.
        let mut r = reading();
        r.others.listed = vec!["Resolve.exe".into()];
        r.others.idle_secs = away;
        assert_eq!(r.step_aside(&l, false), None);
        r.others.cpu_percent = 80.0;
        assert!(r.step_aside(&l, false).unwrap().contains("Resolve"));
    }

    #[test]
    fn busy_reasons_are_not_firm() {
        let l = LimitsConfig::default();
        let mut r = reading();
        r.gpus[0].util_percent = Some(95);
        let a = r.step_aside_why(&l, false).unwrap();
        assert!(!a.firm && a.gpu_busy, "{a:?}");
        let mut r = reading();
        r.others.cpu_percent = 75.0;
        let a = r.step_aside_why(&l, false).unwrap();
        assert!(!a.firm && !a.gpu_busy, "{a:?}");
    }

    #[test]
    fn windows_long_paths_match_their_drive() {
        assert_eq!(
            plain_path(r"\\?\D:\Forge\data".into()),
            std::path::PathBuf::from(r"D:\Forge\data")
        );
        let unc = std::path::PathBuf::from(r"\\?\UNC\server\share");
        assert_eq!(plain_path(unc.clone()), unc);
        assert_eq!(
            plain_path("/home/x".into()),
            std::path::PathBuf::from("/home/x")
        );
    }

    #[test]
    fn readings_work_without_a_gpu() {
        let dir = std::env::temp_dir();
        let mut s = Sampler::new(&dir);
        let r = s.read(&[], false);
        assert!(r.ram_total_mb > 0);
        assert!(r.disk_free_mb.is_some());
    }
}
