//! GPU, RAM and CPU readings.
//!
//! NVIDIA GPUs are read through NVML (`nvml.dll` on Windows, shipped with the
//! driver). When NVML is not available, GPU readings are simply empty and the
//! rest still works.

use chrono::{DateTime, Utc};
use nvml_wrapper::enum_wrappers::device::TemperatureSensor;
use nvml_wrapper::Nvml;
use serde::{Deserialize, Serialize};
use sysinfo::System;

const MB: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuSnapshot {
    pub index: u32,
    pub name: String,
    pub vram_used_mb: u64,
    pub vram_total_mb: u64,
    pub util_percent: Option<u32>,
    pub temperature_c: Option<u32>,
    pub power_w: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SystemSnapshot {
    pub ram_used_mb: u64,
    pub ram_total_mb: u64,
    pub cpu_percent: f32,
}

/// One combined reading, as stored against a run.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sample {
    pub taken_at: DateTime<Utc>,
    pub gpu: Option<GpuSnapshot>,
    pub system: SystemSnapshot,
}

pub struct Monitor {
    nvml: Option<Nvml>,
    nvml_error: Option<String>,
    sys: System,
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

impl Monitor {
    pub fn new() -> Self {
        let (nvml, nvml_error) = match Nvml::init() {
            Ok(n) => (Some(n), None),
            Err(e) => (None, Some(e.to_string())),
        };
        let mut sys = System::new();
        sys.refresh_memory();
        sys.refresh_cpu_usage();
        Self {
            nvml,
            nvml_error,
            sys,
        }
    }

    /// Why GPU readings are unavailable, if they are.
    pub fn gpu_unavailable_reason(&self) -> Option<&str> {
        self.nvml_error.as_deref()
    }

    /// Readings for every NVIDIA GPU. Empty when NVML is not available.
    pub fn gpus(&self) -> Vec<GpuSnapshot> {
        let Some(nvml) = &self.nvml else {
            return Vec::new();
        };
        let count = nvml.device_count().unwrap_or(0);
        (0..count)
            .filter_map(|i| {
                let dev = nvml.device_by_index(i).ok()?;
                let mem = dev.memory_info().ok()?;
                Some(GpuSnapshot {
                    index: i,
                    name: dev.name().unwrap_or_else(|_| format!("GPU {i}")),
                    vram_used_mb: mem.used / MB,
                    vram_total_mb: mem.total / MB,
                    util_percent: dev.utilization_rates().ok().map(|u| u.gpu),
                    temperature_c: dev.temperature(TemperatureSensor::Gpu).ok(),
                    power_w: dev.power_usage().ok().map(|mw| mw as f64 / 1000.0),
                })
            })
            .collect()
    }

    /// VRAM each program holds, by process id, where the driver reports it.
    /// On Windows the driver does not say, so this is usually empty there.
    pub fn vram_by_process(&self) -> std::collections::HashMap<u32, u64> {
        use nvml_wrapper::enums::device::UsedGpuMemory;
        let mut out = std::collections::HashMap::new();
        let Some(nvml) = &self.nvml else {
            return out;
        };
        for i in 0..nvml.device_count().unwrap_or(0) {
            let Ok(dev) = nvml.device_by_index(i) else {
                continue;
            };
            let procs = dev
                .running_compute_processes()
                .unwrap_or_default()
                .into_iter()
                .chain(dev.running_graphics_processes().unwrap_or_default());
            for p in procs {
                if let UsedGpuMemory::Used(bytes) = p.used_gpu_memory {
                    *out.entry(p.pid).or_insert(0) += bytes / MB;
                }
            }
        }
        out
    }

    /// RAM and CPU. CPU usage is measured since the previous call, so the
    /// first reading after `new()` may be 0.
    pub fn system(&mut self) -> SystemSnapshot {
        self.sys.refresh_memory();
        self.sys.refresh_cpu_usage();
        SystemSnapshot {
            ram_used_mb: self.sys.used_memory() / MB,
            ram_total_mb: self.sys.total_memory() / MB,
            cpu_percent: self.sys.global_cpu_usage(),
        }
    }

    /// One combined reading using the first GPU.
    pub fn sample(&mut self) -> Sample {
        let gpu = self.gpus().into_iter().next();
        Sample {
            taken_at: Utc::now(),
            gpu,
            system: self.system(),
        }
    }
}
