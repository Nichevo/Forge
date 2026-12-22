//! A short speed test of the CPU, RAM and disk, run when the PC is quiet
//! (about once a month, or when you press Run now), to compare against the
//! PC's own earlier results. A drop with nothing changed points at heat,
//! dust, a failing part or something new running in the background.
//!
//! The numbers are Forge's own and only mean something next to each other:
//! they are not comparable with other benchmark programs.

use std::io::Write;
use std::path::Path;
use std::time::Instant;

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// How often a test runs by itself.
pub const EVERY_DAYS: i64 = 30;

/// One test's results.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SpeedResult {
    #[serde(default)]
    pub id: i64,
    pub at: DateTime<Utc>,
    /// Work units a second on one core, and on all of them.
    pub cpu_one: f64,
    pub cpu_all: f64,
    /// Memory copied, GB a second.
    pub ram_gbs: f64,
    /// Written to disk and flushed, MB a second.
    pub disk_mbs: f64,
    /// Which drive the disk test used.
    #[serde(default)]
    pub disk: String,
    /// Run by you, or by itself.
    #[serde(default)]
    pub by_hand: bool,
}

/// The CPU work: a mixing loop the compiler can't skip. Units a second.
fn cpu_units(seconds: f64) -> f64 {
    let start = Instant::now();
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut units = 0u64;
    while start.elapsed().as_secs_f64() < seconds {
        for _ in 0..100_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        }
        units += 1;
    }
    std::hint::black_box(x);
    units as f64 / start.elapsed().as_secs_f64()
}

fn cpu_all(seconds: f64) -> f64 {
    let n = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let handles: Vec<_> = (0..n)
        .map(|_| std::thread::spawn(move || cpu_units(seconds)))
        .collect();
    handles.into_iter().filter_map(|h| h.join().ok()).sum()
}

/// Copy a 256 MB buffer a few times: GB a second.
fn ram_gbs() -> f64 {
    const SIZE: usize = 256 * 1024 * 1024;
    let src = vec![7u8; SIZE];
    let mut dst = vec![0u8; SIZE];
    // Touch both first so page faults don't count.
    dst.copy_from_slice(&src);
    let start = Instant::now();
    let rounds = 6;
    for i in 0..rounds {
        dst.copy_from_slice(&src);
        std::hint::black_box(&dst[i]);
    }
    (SIZE * rounds) as f64 / start.elapsed().as_secs_f64() / 1e9
}

/// Write 512 MB to a file in `dir` and flush it: MB a second. The file is
/// removed afterwards.
fn disk_mbs(dir: &Path) -> Result<f64> {
    const BLOCK: usize = 4 * 1024 * 1024;
    let path = dir.join(format!("forge-speed-test-{}.tmp", std::process::id()));
    let block: Vec<u8> = (0..BLOCK).map(|i| (i * 31 % 251) as u8).collect();
    let start = Instant::now();
    let res = (|| -> Result<()> {
        let mut f = std::fs::File::create(&path)?;
        for _ in 0..128 {
            f.write_all(&block)?;
        }
        f.sync_all()?;
        Ok(())
    })();
    let secs = start.elapsed().as_secs_f64();
    let _ = std::fs::remove_file(&path);
    res?;
    Ok((BLOCK * 128) as f64 / secs / 1e6)
}

/// Run the test (about 15 seconds). `dir` is where the disk test writes.
pub fn run(dir: &Path, by_hand: bool) -> Result<SpeedResult> {
    let one = cpu_units(3.0);
    let all = cpu_all(3.0);
    let ram = ram_gbs();
    let disk = disk_mbs(dir)?;
    Ok(SpeedResult {
        id: 0,
        at: Utc::now(),
        cpu_one: one,
        cpu_all: all,
        ram_gbs: ram,
        disk_mbs: disk,
        disk: dir
            .ancestors()
            .last()
            .map(|r| r.display().to_string())
            .unwrap_or_default(),
        by_hand,
    })
}

/// How the newest result compares with the ones before (their median):
/// each measure's change in percent, when there are earlier ones.
pub fn compare(list: &[SpeedResult]) -> Vec<(&'static str, f64)> {
    let Some((last, before)) = list.split_last() else {
        return Vec::new();
    };
    if before.is_empty() {
        return Vec::new();
    }
    let med = |f: fn(&SpeedResult) -> f64| {
        let mut v: Vec<f64> = before.iter().map(f).collect();
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let mut out = Vec::new();
    for (name, f) in [
        (
            "CPU, one core",
            (|r: &SpeedResult| r.cpu_one) as fn(&SpeedResult) -> f64,
        ),
        ("CPU, all cores", |r| r.cpu_all),
        ("RAM", |r| r.ram_gbs),
        ("Disk", |r| r.disk_mbs),
    ] {
        let b = med(f);
        if b > 0.0 {
            out.push((name, 100.0 * (f(last) - b) / b));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_the_newest_with_the_median_before() {
        let r = |cpu: f64| SpeedResult {
            cpu_one: cpu,
            cpu_all: cpu * 8.0,
            ram_gbs: 20.0,
            disk_mbs: 2000.0,
            ..Default::default()
        };
        let list = vec![r(100.0), r(104.0), r(80.0), r(85.0)];
        let c = compare(&list);
        assert_eq!(c[0].0, "CPU, one core");
        assert!((c[0].1 + 15.0).abs() < 0.1, "85 against a median of 100");
        assert!(c[2].1.abs() < 0.01);
        assert!(compare(&list[..1]).is_empty());
    }

    #[test]
    fn the_disk_test_cleans_up() {
        let dir = std::env::temp_dir().join(format!("forge-speed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mbs = disk_mbs(&dir).unwrap();
        assert!(mbs > 0.0);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir(&dir);
    }
}
