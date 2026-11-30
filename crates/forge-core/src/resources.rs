//! What Forge is using of this PC, and the limits that keep it from
//! overloading it.
//!
//! The background service takes a reading every two seconds: CPU, RAM,
//! network, free disk, each GPU, and the share used by Forge itself and by
//! the model server (Ollama). Before a task starts, `may_start` checks the
//! reading against `[limits]`; a task that would overload the PC waits, and
//! the reason is shown.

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
    /// Remove a finished task's worktree folder after this many days. Its
    /// branch stays in your repository.
    pub keep_worktrees_days: u64,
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
            keep_worktrees_days: 7,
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
}

impl Reading {
    pub fn ram_free_mb(&self) -> u64 {
        self.ram_total_mb.saturating_sub(self.ram_used_mb)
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
        }
    }

    pub fn read(&mut self) -> Reading {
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
        let mut forge = ProcessUse::default();
        let mut model_server = ProcessUse::default();
        for p in self.sys.processes().values() {
            let name = p.name().to_string_lossy().to_ascii_lowercase();
            let group = if is_forge(&name) {
                &mut forge
            } else if is_model_server(&name) {
                &mut model_server
            } else {
                continue;
            };
            group.processes += 1;
            group.ram_mb += p.memory() / MB;
            group.cpu_percent += p.cpu_usage() / cores;
        }
        Reading {
            at: now,
            cpu_percent: system.cpu_percent,
            ram_used_mb: system.ram_used_mb,
            ram_total_mb: system.ram_total_mb,
            net_down_kbps: down as f64 / 1024.0 / secs,
            net_up_kbps: up as f64 / 1024.0 / secs,
            disk_free_mb: disk_free_mb(&self.data_dir),
            gpus: self.monitor.gpus(),
            forge,
            model_server,
        }
    }
}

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
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let disks = Disks::new_with_refreshed_list();
    disks
        .iter()
        .filter(|d| dir.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space() / MB)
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
            "the model needs about {} of VRAM and only {} is free; something else is using the GPU",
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
    fn readings_work_without_a_gpu() {
        let dir = std::env::temp_dir();
        let mut s = Sampler::new(&dir);
        let r = s.read();
        assert!(r.ram_total_mb > 0);
        assert!(r.disk_free_mb.is_some());
    }
}
