//! The graphics card in depth, from NVML: what holds it back, its clocks,
//! fans, power and PCIe link, and a tally of each day.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

/// Why the card ran slower than it could, as NVML says.
pub const REASONS: [(&str, &str, &str); 6] = [
    ("power", "Power limit", "It reached the power limit the card is set to. Normal at full load: a 5090 lives at its limit in heavy games."),
    ("heat", "Heat", "It got hot enough to slow itself down. Check the case airflow and the fan curve."),
    ("power_brake", "Power brake", "The power supply or the power cable told the card to slow right down. Check the 16-pin cable is pushed fully home at both ends, and the power supply is big enough."),
    ("hw_slowdown", "Hardware slowdown", "The card halved its clocks for heat or power. Once in a while is fine; often means a cooling or power problem."),
    ("display", "Display clock", "The display settings capped the clocks."),
    ("clocks_set", "Clock setting", "A program set the clocks lower (an overclocking tool, or a power-saving setting)."),
];

/// One reading of the card.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GpuHealth {
    pub index: u32,
    pub name: String,
    pub util: Option<u32>,
    pub temp_c: Option<u32>,
    /// Where the card starts slowing itself for heat.
    pub slowdown_c: Option<u32>,
    pub gfx_mhz: Option<u32>,
    pub gfx_max_mhz: Option<u32>,
    pub mem_mhz: Option<u32>,
    pub mem_max_mhz: Option<u32>,
    pub power_w: Option<f64>,
    pub power_limit_w: Option<f64>,
    pub power_default_w: Option<f64>,
    pub fans: Vec<u32>,
    pub pcie_gen: Option<u32>,
    pub pcie_gen_max: Option<u32>,
    pub pcie_width: Option<u32>,
    pub pcie_width_max: Option<u32>,
    pub bar1_mb: Option<u64>,
    pub vram_mb: Option<u64>,
    pub driver: Option<String>,
    /// Keys from [`REASONS`] holding it back right now.
    pub held_by: Vec<String>,
}

impl GpuHealth {
    /// Busy enough that its clocks and link mean something.
    pub fn busy(&self) -> bool {
        self.util.is_some_and(|u| u >= 50)
    }

    /// Resizable BAR lets the CPU see all the card's memory at once.
    pub fn rebar_on(&self) -> Option<bool> {
        let (bar, vram) = (self.bar1_mb?, self.vram_mb?);
        (vram > 0).then_some(bar * 10 >= vram * 9)
    }
}

/// Reads the cards. NVML is optional: without it, nothing.
pub struct GpuProbe {
    nvml: Option<nvml_wrapper::Nvml>,
}

impl Default for GpuProbe {
    fn default() -> Self {
        Self::new()
    }
}

impl GpuProbe {
    pub fn new() -> Self {
        Self {
            nvml: nvml_wrapper::Nvml::init().ok(),
        }
    }

    pub fn read(&self) -> Vec<GpuHealth> {
        use nvml_wrapper::bitmasks::device::ThrottleReasons as T;
        use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor, TemperatureThreshold};
        let Some(nvml) = &self.nvml else {
            return Vec::new();
        };
        let driver = nvml.sys_driver_version().ok();
        let count = nvml.device_count().unwrap_or(0);
        let mut out = Vec::new();
        for i in 0..count {
            let Ok(d) = nvml.device_by_index(i) else {
                continue;
            };
            let reasons = d.current_throttle_reasons().unwrap_or(T::empty());
            let mut held_by = Vec::new();
            let busy = d.utilization_rates().ok().map(|u| u.gpu);
            for (flag, key) in [
                (T::SW_POWER_CAP, "power"),
                (T::SW_THERMAL_SLOWDOWN | T::HW_THERMAL_SLOWDOWN, "heat"),
                (T::HW_POWER_BRAKE_SLOWDOWN, "power_brake"),
                (T::HW_SLOWDOWN, "hw_slowdown"),
                (T::DISPLAY_CLOCK_SETTING, "display"),
                (T::APPLICATIONS_CLOCKS_SETTING, "clocks_set"),
            ] {
                if reasons.intersects(flag) && !held_by.contains(&key.to_string()) {
                    held_by.push(key.into());
                }
            }
            let fans = (0..d.num_fans().unwrap_or(0))
                .filter_map(|f| d.fan_speed(f).ok())
                .collect();
            out.push(GpuHealth {
                index: i,
                name: d.name().unwrap_or_default(),
                util: busy,
                temp_c: d.temperature(TemperatureSensor::Gpu).ok(),
                slowdown_c: d.temperature_threshold(TemperatureThreshold::Slowdown).ok(),
                gfx_mhz: d.clock_info(Clock::Graphics).ok(),
                gfx_max_mhz: d.max_clock_info(Clock::Graphics).ok(),
                mem_mhz: d.clock_info(Clock::Memory).ok(),
                mem_max_mhz: d.max_clock_info(Clock::Memory).ok(),
                power_w: d.power_usage().ok().map(|mw| f64::from(mw) / 1000.0),
                power_limit_w: d
                    .enforced_power_limit()
                    .ok()
                    .map(|mw| f64::from(mw) / 1000.0),
                power_default_w: d
                    .power_management_limit_default()
                    .ok()
                    .map(|mw| f64::from(mw) / 1000.0),
                fans,
                pcie_gen: d.current_pcie_link_gen().ok(),
                pcie_gen_max: d.max_pcie_link_gen().ok(),
                pcie_width: d.current_pcie_link_width().ok(),
                pcie_width_max: d.max_pcie_link_width().ok(),
                bar1_mb: d.bar1_memory_info().ok().map(|b| b.total / (1024 * 1024)),
                vram_mb: d.memory_info().ok().map(|m| m.total / (1024 * 1024)),
                driver: driver.clone(),
                held_by,
            });
        }
        out
    }
}

/// One day of the card, counted from readings every few seconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Day {
    /// Readings while busy.
    pub busy: u64,
    /// Busy readings held back by each reason.
    pub held: BTreeMap<String, u64>,
    pub max_temp_c: Option<u32>,
    pub max_power_w: Option<f64>,
    /// The slowest PCIe link seen while busy, and its width.
    pub busy_gen: Option<u32>,
    pub busy_width: Option<u32>,
}

/// Days kept, newest last; at most 30.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tally {
    pub days: BTreeMap<NaiveDate, Day>,
}

impl Tally {
    /// Count one reading of the first card.
    pub fn add(&mut self, day: NaiveDate, g: &GpuHealth) {
        let d = self.days.entry(day).or_default();
        d.max_temp_c = d.max_temp_c.max(g.temp_c);
        if let Some(p) = g.power_w {
            d.max_power_w = Some(d.max_power_w.map_or(p, |m| m.max(p)));
        }
        if g.busy() {
            d.busy += 1;
            for r in &g.held_by {
                *d.held.entry(r.clone()).or_default() += 1;
            }
            if let Some(gen) = g.pcie_gen {
                d.busy_gen = Some(d.busy_gen.map_or(gen, |m| m.min(gen)));
            }
            if let Some(w) = g.pcie_width {
                d.busy_width = Some(d.busy_width.map_or(w, |m| m.min(w)));
            }
        }
        while self.days.len() > 30 {
            let first = *self.days.keys().next().expect("not empty");
            self.days.remove(&first);
        }
    }

    /// The days since `from`, added up.
    pub fn since(&self, from: NaiveDate) -> Day {
        let mut out = Day::default();
        for (_, d) in self.days.range(from..) {
            out.busy += d.busy;
            for (k, v) in &d.held {
                *out.held.entry(k.clone()).or_default() += v;
            }
            out.max_temp_c = out.max_temp_c.max(d.max_temp_c);
            out.max_power_w = match (out.max_power_w, d.max_power_w) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
            out.busy_gen = match (out.busy_gen, d.busy_gen) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            out.busy_width = match (out.busy_width, d.busy_width) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        }
        out
    }
}

impl Day {
    /// The share of busy time held back by a reason, in percent.
    pub fn share(&self, reason: &str) -> f64 {
        if self.busy == 0 {
            return 0.0;
        }
        100.0 * self.held.get(reason).copied().unwrap_or(0) as f64 / self.busy as f64
    }
}

/// The plain words for a reason key.
pub fn reason_words(key: &str) -> (&'static str, &'static str) {
    REASONS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map(|(_, l, w)| (*l, *w))
        .unwrap_or(("Other", "Another limit NVML names."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn busy(held: &[&str], gen: u32) -> GpuHealth {
        GpuHealth {
            util: Some(90),
            temp_c: Some(70),
            power_w: Some(500.0),
            pcie_gen: Some(gen),
            pcie_width: Some(16),
            held_by: held.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn counts_what_held_the_card_back_while_busy() {
        let mut t = Tally::default();
        let day = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
        t.add(day, &busy(&["power"], 5));
        t.add(day, &busy(&["power", "heat"], 4));
        t.add(day, &busy(&[], 5));
        // Idle readings don't count towards busy time.
        t.add(
            day,
            &GpuHealth {
                util: Some(3),
                held_by: vec!["power".into()],
                ..Default::default()
            },
        );
        let d = t.since(day);
        assert_eq!(d.busy, 3);
        assert!((d.share("power") - 66.6).abs() < 1.0);
        assert!((d.share("heat") - 33.3).abs() < 1.0);
        assert_eq!(d.busy_gen, Some(4));
    }

    #[test]
    fn keeps_thirty_days() {
        let mut t = Tally::default();
        let start = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
        for i in 0..40 {
            t.add(start + chrono::Duration::days(i), &busy(&[], 5));
        }
        assert_eq!(t.days.len(), 30);
    }

    #[test]
    fn resizable_bar_from_bar1_size() {
        let mut g = GpuHealth {
            bar1_mb: Some(32768),
            vram_mb: Some(32607),
            ..Default::default()
        };
        assert_eq!(g.rebar_on(), Some(true));
        g.bar1_mb = Some(256);
        assert_eq!(g.rebar_on(), Some(false));
    }
}
