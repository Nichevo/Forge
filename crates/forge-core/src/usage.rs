//! This PC's use over time: one row a minute in the database, with the
//! average and the peak of the readings taken every two seconds, kept for
//! 30 days. This PC > Live use shows it over an hour to a month, the
//! peaks, and which hours of the day are busiest.

use std::collections::BTreeMap;

use anyhow::Result;
use chrono::{DateTime, Duration, Local, SecondsFormat, Timelike, Utc};
use rusqlite::params;
use serde::Serialize;

use crate::resources::Reading;
use crate::store::Store;

/// How long minutes are kept.
pub const KEEP_DAYS: i64 = 30;

/// One minute of use.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Minute {
    pub at: DateTime<Utc>,
    pub cpu_avg: f64,
    pub cpu_max: f64,
    pub ram_avg_mb: f64,
    pub ram_max_mb: f64,
    pub ram_total_mb: f64,
    pub vram_avg_mb: Option<f64>,
    pub vram_max_mb: Option<f64>,
    pub vram_total_mb: Option<f64>,
    pub gpu_avg: Option<f64>,
    pub gpu_max: Option<f64>,
    pub power_avg_w: Option<f64>,
    pub down_avg_kbps: f64,
    pub down_max_kbps: f64,
    pub up_avg_kbps: f64,
    pub up_max_kbps: f64,
    pub models_max_mb: f64,
    pub forge_max_mb: f64,
    /// Tasks running at the end of the minute.
    pub tasks: i64,
}

fn avg(v: &[f64]) -> f64 {
    if v.is_empty() {
        0.0
    } else {
        v.iter().sum::<f64>() / v.len() as f64
    }
}

fn max(v: &[f64]) -> f64 {
    v.iter().copied().fold(0.0, f64::max)
}

fn some_avg(v: &[f64]) -> Option<f64> {
    (!v.is_empty()).then(|| avg(v))
}

fn some_max(v: &[f64]) -> Option<f64> {
    (!v.is_empty()).then(|| max(v))
}

/// Sum up a minute of readings. The GPU is the one with the most VRAM.
pub fn summarise(readings: &[Reading], tasks: usize) -> Option<Minute> {
    let last = readings.last()?;
    let col = |f: &dyn Fn(&Reading) -> f64| readings.iter().map(f).collect::<Vec<f64>>();
    let gpu_col = |f: &dyn Fn(&crate::monitor::GpuSnapshot) -> Option<f64>| {
        readings
            .iter()
            .filter_map(|r| r.gpus.iter().max_by_key(|g| g.vram_total_mb).and_then(f))
            .collect::<Vec<f64>>()
    };
    let cpu = col(&|r| r.cpu_percent as f64);
    let ram = col(&|r| r.ram_used_mb as f64);
    let down = col(&|r| r.net_down_kbps);
    let up = col(&|r| r.net_up_kbps);
    let vram = gpu_col(&|g| Some(g.vram_used_mb as f64));
    let vram_total = gpu_col(&|g| Some(g.vram_total_mb as f64));
    let gpu = gpu_col(&|g| g.util_percent.map(|u| u as f64));
    let power = gpu_col(&|g| g.power_w);
    Some(Minute {
        at: last.at,
        cpu_avg: avg(&cpu),
        cpu_max: max(&cpu),
        ram_avg_mb: avg(&ram),
        ram_max_mb: max(&ram),
        ram_total_mb: last.ram_total_mb as f64,
        vram_avg_mb: some_avg(&vram),
        vram_max_mb: some_max(&vram),
        vram_total_mb: some_max(&vram_total),
        gpu_avg: some_avg(&gpu),
        gpu_max: some_max(&gpu),
        power_avg_w: some_avg(&power),
        down_avg_kbps: avg(&down),
        down_max_kbps: max(&down),
        up_avg_kbps: avg(&up),
        up_max_kbps: max(&up),
        models_max_mb: max(&col(&|r| r.model_server.ram_mb as f64)),
        forge_max_mb: max(&col(&|r| r.forge.ram_mb as f64)),
        tasks: tasks as i64,
    })
}

fn stamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

impl Store {
    /// Keep a minute of use, and forget minutes older than [`KEEP_DAYS`].
    pub fn add_usage_minute(&self, m: &Minute) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO usage_minutes (at, cpu_avg, cpu_max, ram_avg_mb, ram_max_mb, ram_total_mb,
               vram_avg_mb, vram_max_mb, vram_total_mb, gpu_avg, gpu_max, power_avg_w, down_avg_kbps,
               down_max_kbps, up_avg_kbps, up_max_kbps, models_max_mb, forge_max_mb, tasks)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
            params![
                stamp(m.at),
                m.cpu_avg,
                m.cpu_max,
                m.ram_avg_mb,
                m.ram_max_mb,
                m.ram_total_mb,
                m.vram_avg_mb,
                m.vram_max_mb,
                m.vram_total_mb,
                m.gpu_avg,
                m.gpu_max,
                m.power_avg_w,
                m.down_avg_kbps,
                m.down_max_kbps,
                m.up_avg_kbps,
                m.up_max_kbps,
                m.models_max_mb,
                m.forge_max_mb,
                m.tasks
            ],
        )?;
        self.conn.execute(
            "DELETE FROM usage_minutes WHERE at < ?1",
            params![stamp(m.at - Duration::days(KEEP_DAYS))],
        )?;
        Ok(())
    }

    /// The minutes kept from `since` on, oldest first.
    pub fn usage_minutes(&self, since: DateTime<Utc>) -> Result<Vec<Minute>> {
        let mut st = self.conn.prepare(
            "SELECT at, cpu_avg, cpu_max, ram_avg_mb, ram_max_mb, ram_total_mb, vram_avg_mb, vram_max_mb,
               vram_total_mb, gpu_avg, gpu_max, power_avg_w, down_avg_kbps, down_max_kbps, up_avg_kbps,
               up_max_kbps, models_max_mb, forge_max_mb, tasks
             FROM usage_minutes WHERE at >= ?1 ORDER BY at",
        )?;
        let rows = st.query_map(params![stamp(since)], |r| {
            let at: String = r.get(0)?;
            Ok(Minute {
                at: DateTime::parse_from_rfc3339(&at)
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_default(),
                cpu_avg: r.get(1)?,
                cpu_max: r.get(2)?,
                ram_avg_mb: r.get(3)?,
                ram_max_mb: r.get(4)?,
                ram_total_mb: r.get(5)?,
                vram_avg_mb: r.get(6)?,
                vram_max_mb: r.get(7)?,
                vram_total_mb: r.get(8)?,
                gpu_avg: r.get(9)?,
                gpu_max: r.get(10)?,
                power_avg_w: r.get(11)?,
                down_avg_kbps: r.get(12)?,
                down_max_kbps: r.get(13)?,
                up_avg_kbps: r.get(14)?,
                up_max_kbps: r.get(15)?,
                models_max_mb: r.get(16)?,
                forge_max_mb: r.get(17)?,
                tasks: r.get(18)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}

/// The highest a measure reached, and when.
#[derive(Debug, Clone, Serialize)]
pub struct Peak {
    pub value: f64,
    pub at: DateTime<Utc>,
}

/// One hour of the day (local time), averaged over the range.
#[derive(Debug, Clone, Serialize)]
pub struct Hour {
    pub hour: u32,
    pub cpu: f64,
    pub ram_mb: f64,
    pub gpu: Option<f64>,
    pub vram_mb: Option<f64>,
    /// Minutes recorded in this hour of the day.
    pub minutes: usize,
}

/// Use over a range: points (each the average and peak of its minutes),
/// the peaks, and the busiest hours of the day.
#[derive(Debug, Clone, Serialize)]
pub struct OverTime {
    pub since: DateTime<Utc>,
    pub until: DateTime<Utc>,
    /// Seconds each point covers.
    pub step_s: i64,
    pub points: Vec<Minute>,
    pub peaks: BTreeMap<String, Peak>,
    pub hours: Vec<Hour>,
    pub ram_total_mb: Option<f64>,
    pub vram_total_mb: Option<f64>,
    /// Minutes recorded in the range.
    pub minutes: usize,
}

/// The range names the window offers, in seconds.
pub fn range_seconds(range: &str) -> Option<i64> {
    Some(match range {
        "1h" => 3600,
        "6h" => 6 * 3600,
        "24h" => 24 * 3600,
        "7d" => 7 * 86400,
        "30d" => 30 * 86400,
        _ => return None,
    })
}

/// Use over the last `seconds`, in at most `points` points.
pub fn over_time(
    store: &Store,
    now: DateTime<Utc>,
    seconds: i64,
    points: usize,
) -> Result<OverTime> {
    let since = now - Duration::seconds(seconds);
    let minutes = store.usage_minutes(since)?;
    let points = points.max(1) as i64;
    let step_s = ((seconds + points - 1) / points).max(60);
    let mut buckets: BTreeMap<i64, Vec<&Minute>> = BTreeMap::new();
    for m in &minutes {
        buckets
            .entry((m.at - since).num_seconds() / step_s)
            .or_default()
            .push(m);
    }
    let mut out = Vec::new();
    for i in 0..((seconds + step_s - 1) / step_s) {
        let Some(ms) = buckets.get(&i) else {
            // A gap (Forge was off): left empty so the line breaks.
            continue;
        };
        let f = |g: &dyn Fn(&Minute) -> f64| ms.iter().map(|m| g(m)).collect::<Vec<f64>>();
        let o = |g: &dyn Fn(&Minute) -> Option<f64>| {
            ms.iter().filter_map(|m| g(m)).collect::<Vec<f64>>()
        };
        out.push(Minute {
            at: since + Duration::seconds(i * step_s + step_s / 2),
            cpu_avg: avg(&f(&|m| m.cpu_avg)),
            cpu_max: max(&f(&|m| m.cpu_max)),
            ram_avg_mb: avg(&f(&|m| m.ram_avg_mb)),
            ram_max_mb: max(&f(&|m| m.ram_max_mb)),
            ram_total_mb: max(&f(&|m| m.ram_total_mb)),
            vram_avg_mb: some_avg(&o(&|m| m.vram_avg_mb)),
            vram_max_mb: some_max(&o(&|m| m.vram_max_mb)),
            vram_total_mb: some_max(&o(&|m| m.vram_total_mb)),
            gpu_avg: some_avg(&o(&|m| m.gpu_avg)),
            gpu_max: some_max(&o(&|m| m.gpu_max)),
            power_avg_w: some_avg(&o(&|m| m.power_avg_w)),
            down_avg_kbps: avg(&f(&|m| m.down_avg_kbps)),
            down_max_kbps: max(&f(&|m| m.down_max_kbps)),
            up_avg_kbps: avg(&f(&|m| m.up_avg_kbps)),
            up_max_kbps: max(&f(&|m| m.up_max_kbps)),
            models_max_mb: max(&f(&|m| m.models_max_mb)),
            forge_max_mb: max(&f(&|m| m.forge_max_mb)),
            tasks: ms.iter().map(|m| m.tasks).max().unwrap_or(0),
        });
    }
    let mut peaks = BTreeMap::new();
    let mut peak = |name: &str, g: &dyn Fn(&Minute) -> Option<f64>| {
        if let Some((v, m)) = minutes
            .iter()
            .filter_map(|m| g(m).map(|v| (v, m)))
            .max_by(|a, b| a.0.total_cmp(&b.0))
        {
            peaks.insert(name.to_string(), Peak { value: v, at: m.at });
        }
    };
    peak("cpu", &|m| Some(m.cpu_max));
    peak("ram_mb", &|m| Some(m.ram_max_mb));
    peak("vram_mb", &|m| m.vram_max_mb);
    peak("gpu", &|m| m.gpu_max);
    peak("power_w", &|m| m.power_avg_w);
    peak("down_kbps", &|m| Some(m.down_max_kbps));
    peak("up_kbps", &|m| Some(m.up_max_kbps));
    let mut by_hour: BTreeMap<u32, Vec<&Minute>> = BTreeMap::new();
    for m in &minutes {
        by_hour
            .entry(m.at.with_timezone(&Local).hour())
            .or_default()
            .push(m);
    }
    let hours = (0..24)
        .map(|h| {
            let ms = by_hour.get(&h).cloned().unwrap_or_default();
            let f = |g: &dyn Fn(&Minute) -> f64| ms.iter().map(|m| g(m)).collect::<Vec<f64>>();
            let o = |g: &dyn Fn(&Minute) -> Option<f64>| {
                ms.iter().filter_map(|m| g(m)).collect::<Vec<f64>>()
            };
            Hour {
                hour: h,
                cpu: avg(&f(&|m| m.cpu_avg)),
                ram_mb: avg(&f(&|m| m.ram_avg_mb)),
                gpu: some_avg(&o(&|m| m.gpu_avg)),
                vram_mb: some_avg(&o(&|m| m.vram_avg_mb)),
                minutes: ms.len(),
            }
        })
        .collect();
    Ok(OverTime {
        since,
        until: now,
        step_s,
        ram_total_mb: minutes.last().map(|m| m.ram_total_mb),
        vram_total_mb: minutes.iter().rev().find_map(|m| m.vram_total_mb),
        minutes: minutes.len(),
        points: out,
        peaks,
        hours,
    })
}

/// How many Forge task runs were going in each slot of `step_s` seconds
/// from `since` to `until`, oldest first, for Recent use's chart. A run
/// counts in every slot it overlaps; one still going counts up to now.
pub fn runs_going(
    store: &Store,
    since: DateTime<Utc>,
    until: DateTime<Utc>,
    step_s: i64,
) -> Result<Vec<u32>> {
    let step_s = step_s.max(1);
    // Whole microseconds, as the times are stored, so a run that started
    // exactly on a slot's edge falls in that slot.
    let since = since
        .with_nanosecond(since.nanosecond() / 1000 * 1000)
        .unwrap_or(since);
    let n = ((until - since).num_seconds().max(0) + step_s - 1) / step_s;
    let mut out = vec![0u32; n.clamp(0, 10_000) as usize];
    let ts = |t: DateTime<Utc>| t.to_rfc3339_opts(SecondsFormat::Micros, true);
    let mut stmt = store.conn.prepare(
        "SELECT started_at, finished_at FROM runs
         WHERE started_at <= ?2
           AND ((finished_at IS NULL AND status = 'running') OR finished_at >= ?1)",
    )?;
    let rows = stmt.query_map(params![ts(since), ts(until)], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
    })?;
    for row in rows {
        let (start, end) = row?;
        let parse = |s: &str| {
            DateTime::parse_from_rfc3339(s)
                .ok()
                .map(|t| t.with_timezone(&Utc))
        };
        let Some(start) = parse(&start) else { continue };
        let end = end.as_deref().and_then(parse).unwrap_or(until);
        let first = ((start - since).num_seconds() / step_s).max(0);
        let last = ((end.min(until) - since).num_seconds() / step_s).min(out.len() as i64 - 1);
        for i in first..=last {
            if let Some(c) = out.get_mut(i as usize) {
                *c += 1;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_going_counts_each_minute_a_run_overlaps() {
        let store = Store::open_in_memory().unwrap();
        let task = store
            .add_task(&crate::store::NewTask {
                project: "p".into(),
                title: "t".into(),
                ..Default::default()
            })
            .unwrap()
            .id;
        let now = Utc::now();
        let ts = |t: DateTime<Utc>| t.to_rfc3339_opts(SecondsFormat::Micros, true);
        // One finished 8 to 6 minutes ago, one still going since 3 minutes ago.
        let a = store.start_run(task, "local", "m", None).unwrap();
        let b = store.start_run(task, "local", "m", None).unwrap();
        store
            .conn
            .execute(
                "UPDATE runs SET started_at = ?2, finished_at = ?3, status = 'succeeded' WHERE id = ?1",
                params![a, ts(now - Duration::minutes(8)), ts(now - Duration::minutes(6))],
            )
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE runs SET started_at = ?2 WHERE id = ?1",
                params![b, ts(now - Duration::minutes(3))],
            )
            .unwrap();
        let v = runs_going(&store, now - Duration::minutes(10), now, 60).unwrap();
        assert_eq!(v, vec![0, 0, 1, 1, 1, 0, 0, 1, 1, 1]);
    }

    fn minute(at: DateTime<Utc>, cpu: f64, gpu: Option<f64>) -> Minute {
        Minute {
            at,
            cpu_avg: cpu / 2.0,
            cpu_max: cpu,
            ram_avg_mb: 1000.0,
            ram_max_mb: 1200.0,
            ram_total_mb: 16000.0,
            gpu_avg: gpu.map(|g| g / 2.0),
            gpu_max: gpu,
            ..Default::default()
        }
    }

    #[test]
    fn minutes_are_kept_bucketed_and_peaks_found() {
        let store = Store::open_in_memory().unwrap();
        let now = Utc::now();
        for i in 0..120 {
            let cpu = if i == 30 { 97.0 } else { 20.0 };
            store
                .add_usage_minute(&minute(now - Duration::minutes(120 - i), cpu, Some(40.0)))
                .unwrap();
        }
        // Older than 30 days goes when a new minute comes.
        store
            .conn
            .execute(
                "INSERT INTO usage_minutes (at, cpu_avg, cpu_max, ram_avg_mb, ram_max_mb, ram_total_mb, down_avg_kbps, down_max_kbps, up_avg_kbps, up_max_kbps, models_max_mb, forge_max_mb) VALUES (?1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0)",
                params![stamp(now - Duration::days(40))],
            )
            .unwrap();
        store.add_usage_minute(&minute(now, 10.0, None)).unwrap();
        assert_eq!(
            store.usage_minutes(now - Duration::days(60)).unwrap().len(),
            121
        );

        let o = over_time(&store, now, 6 * 3600, 240).unwrap();
        assert_eq!(o.minutes, 121);
        assert_eq!(o.step_s, 90);
        assert!(
            o.points.len() <= 240 && o.points.len() >= 80,
            "{}",
            o.points.len()
        );
        let p = &o.peaks["cpu"];
        assert_eq!(p.value, 97.0);
        assert_eq!(
            p.at,
            store.usage_minutes(now - Duration::days(1)).unwrap()[30].at
        );
        assert_eq!(o.peaks["gpu"].value, 40.0);
        assert_eq!(o.hours.len(), 24);
        assert_eq!(o.hours.iter().map(|h| h.minutes).sum::<usize>(), 121);
        assert_eq!(range_seconds("7d"), Some(7 * 86400));
        assert_eq!(range_seconds("2y"), None);
    }
}
