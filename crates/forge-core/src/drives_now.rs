//! Each drive right now: free space, and how fast it is being read and
//! written. The speeds come from Windows' performance counters
//! (`\LogicalDisk(*)`), read on a thread of their own with one query that
//! stays open. Nothing here says which program uses which drive: Windows
//! tells that only to an administrator's trace.

use serde::{Deserialize, Serialize};
use sysinfo::{DiskKind, Disks};

const MB: u64 = 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Drive {
    /// `C:`, or where it is mounted on other systems.
    pub letter: String,
    pub label: String,
    /// `SSD`, `Hard disk` or empty.
    pub kind: String,
    pub removable: bool,
    pub total_mb: u64,
    pub free_mb: u64,
    /// `None` where it can't be read.
    pub read_kb_s: Option<f64>,
    pub write_kb_s: Option<f64>,
    /// How much of the time it was at work, 0 to 100.
    pub busy_percent: Option<f32>,
}

/// What a counter said about a drive.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Speed {
    pub read_kb_s: f64,
    pub write_kb_s: f64,
    pub busy_percent: f32,
}

/// Put the counters' entries (drive, value) together: bytes read and
/// written a second, and the time it had nothing to do in percent.
pub fn speeds(
    read: &[(String, f64)],
    write: &[(String, f64)],
    idle: &[(String, f64)],
) -> std::collections::HashMap<String, Speed> {
    let mut out: std::collections::HashMap<String, Speed> = Default::default();
    let mut put = |list: &[(String, f64)], f: &dyn Fn(&mut Speed, f64)| {
        for (name, v) in list {
            if name != "_Total" && v.is_finite() {
                f(out.entry(name.to_uppercase()).or_default(), v.max(0.0));
            }
        }
    };
    put(read, &|s, v| s.read_kb_s = v / 1024.0);
    put(write, &|s, v| s.write_kb_s = v / 1024.0);
    put(idle, &|s, v| s.busy_percent = (100.0 - v.min(100.0)) as f32);
    out
}

/// Every drive now. Starts the speed reader on the first call, so the
/// speeds show from the next one on.
pub fn all() -> Vec<Drive> {
    let speed = imp::latest();
    let mut out: Vec<Drive> = Vec::new();
    for d in &Disks::new_with_refreshed_list() {
        let mount = d.mount_point().to_string_lossy().to_string();
        let letter = if cfg!(windows) {
            mount.trim_end_matches('\\').to_uppercase()
        } else {
            mount
        };
        if d.total_space() == 0 || out.iter().any(|x| x.letter == letter) {
            continue;
        }
        let s = speed.as_ref().and_then(|m| m.get(&letter));
        out.push(Drive {
            label: if cfg!(windows) {
                d.name().to_string_lossy().to_string()
            } else {
                String::new()
            },
            kind: match d.kind() {
                DiskKind::SSD => "SSD",
                DiskKind::HDD => "Hard disk",
                DiskKind::Unknown(_) => "",
            }
            .into(),
            removable: d.is_removable(),
            total_mb: d.total_space() / MB,
            free_mb: d.available_space() / MB,
            read_kb_s: s.map(|s| s.read_kb_s),
            write_kb_s: s.map(|s| s.write_kb_s),
            busy_percent: s.map(|s| s.busy_percent),
            letter,
        });
    }
    out.sort_by(|a, b| a.letter.cmp(&b.letter));
    out
}

#[cfg(not(windows))]
mod imp {
    pub fn latest() -> Option<std::collections::HashMap<String, super::Speed>> {
        None
    }
}

#[cfg(windows)]
mod imp {
    use super::{speeds, Speed};
    use crate::gpu_counters::pdh::Query;
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    const EVERY: Duration = Duration::from_secs(2);
    const FRESH: Duration = Duration::from_secs(15);

    type Latest = Option<(Instant, HashMap<String, Speed>)>;

    pub fn latest() -> Option<HashMap<String, Speed>> {
        static STATE: OnceLock<&'static Mutex<Latest>> = OnceLock::new();
        let state = STATE.get_or_init(|| {
            let s: &'static Mutex<Latest> = Box::leak(Box::new(Mutex::new(None)));
            let _ = std::thread::Builder::new()
                .name("forge-drive-speeds".into())
                .spawn(move || reader(s));
            s
        });
        let s = state.lock().unwrap_or_else(|e| e.into_inner());
        let (at, map) = s.as_ref()?;
        (at.elapsed() < FRESH).then(|| map.clone())
    }

    fn reader(state: &'static Mutex<Latest>) {
        loop {
            if let Some(q) = Query::open(&[
                r"\LogicalDisk(*)\Disk Read Bytes/sec",
                r"\LogicalDisk(*)\Disk Write Bytes/sec",
                r"\LogicalDisk(*)\% Idle Time",
            ]) {
                loop {
                    std::thread::sleep(EVERY);
                    let Some(v) = q.read() else { break };
                    *state.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some((Instant::now(), speeds(&v[0], &v[1], &v[2])));
                }
            }
            // The counters are missing or broke: try again in a while.
            std::thread::sleep(Duration::from_secs(60));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drives_speeds_come_together_and_the_total_is_left_out() {
        let e = |n: &str, v: f64| (n.to_string(), v);
        let got = speeds(
            &[e("c:", 2048.0), e("_Total", 9e9)],
            &[e("C:", 1024.0)],
            &[e("C:", 75.0), e("D:", 100.5)],
        );
        assert_eq!(got.len(), 2);
        assert_eq!(
            got["C:"],
            Speed {
                read_kb_s: 2.0,
                write_kb_s: 1.0,
                busy_percent: 25.0
            }
        );
        assert_eq!(got["D:"].busy_percent, 0.0);
    }

    #[test]
    fn this_pcs_drives_are_listed() {
        for d in all() {
            assert!(d.free_mb <= d.total_mb && !d.letter.is_empty(), "{d:?}");
        }
    }
}
