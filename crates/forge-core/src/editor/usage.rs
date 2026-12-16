//! What a run on the Code page uses: RAM and CPU of its process tree on
//! this PC, and the GPU's memory and load while it runs.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use serde::Serialize;
use sysinfo::{Pid, ProcessesToUpdate, System};

use crate::resources::ProcessUse;
use crate::Locked;

/// One System kept between readings, so CPU use is measured since the
/// last one.
static SYS: Mutex<Option<System>> = Mutex::new(None);

/// RAM and CPU used now by `root` and everything it started.
pub fn tree_now(root: u32) -> ProcessUse {
    let mut guard = SYS.locked();
    let sys = guard.get_or_insert_with(System::new);
    sys.refresh_processes(ProcessesToUpdate::All, true);
    let cores = std::thread::available_parallelism()
        .map(|n| n.get() as f32)
        .unwrap_or(1.0);
    let parents: Vec<(Pid, Option<Pid>)> = sys
        .processes()
        .iter()
        .map(|(pid, p)| (*pid, p.parent()))
        .collect();
    tree_use(&parents, Pid::from_u32(root), |pid| {
        sys.process(pid)
            .map(|p| (p.memory() / (1024 * 1024), p.cpu_usage() / cores))
    })
}

/// Sum RAM and CPU over `root` and its descendants, given each process's
/// parent and a way to read one process's use.
fn tree_use(
    parents: &[(Pid, Option<Pid>)],
    root: Pid,
    read: impl Fn(Pid) -> Option<(u64, f32)>,
) -> ProcessUse {
    let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
    for (pid, parent) in parents {
        if let Some(parent) = parent {
            children.entry(*parent).or_default().push(*pid);
        }
    }
    let mut out = ProcessUse::default();
    let mut seen = HashSet::new();
    let mut todo = vec![root];
    while let Some(pid) = todo.pop() {
        if !seen.insert(pid) || seen.len() > 2000 {
            continue;
        }
        if let Some((ram, cpu)) = read(pid) {
            out.processes += 1;
            out.ram_mb += ram;
            out.cpu_percent += cpu;
        }
        if let Some(kids) = children.get(&pid) {
            todo.extend(kids.iter().copied());
        }
    }
    out.cpu_percent = out.cpu_percent.min(100.0);
    out
}

/// The most a run used, kept while the window looks at it.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Peak {
    pub ram_mb: u64,
    pub cpu_percent: f32,
    /// GPU memory in use when the run started (all programs).
    pub vram_start_mb: Option<u64>,
    /// The most GPU memory in use above that, while it ran.
    pub vram_rise_mb: u64,
    pub gpu_util_percent: u32,
}

impl Peak {
    /// Take in a reading: this run's tree, and the GPU (all programs).
    pub fn add(&mut self, now: &ProcessUse, vram_used_mb: Option<u64>, util: Option<u32>) {
        self.ram_mb = self.ram_mb.max(now.ram_mb);
        self.cpu_percent = self.cpu_percent.max(now.cpu_percent);
        if let (Some(start), Some(used)) = (self.vram_start_mb, vram_used_mb) {
            self.vram_rise_mb = self.vram_rise_mb.max(used.saturating_sub(start));
        }
        if let Some(u) = util {
            self.gpu_util_percent = self.gpu_util_percent.max(u);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_sums_its_children_only() {
        let p = Pid::from_u32;
        // 1 -> 2 -> 3, and 4 elsewhere.
        let parents = vec![
            (p(1), None),
            (p(2), Some(p(1))),
            (p(3), Some(p(2))),
            (p(4), Some(p(9))),
        ];
        let use_of = |pid: Pid| Some((pid.as_u32() as u64 * 100, 10.0));
        let u = tree_use(&parents, p(2), use_of);
        assert_eq!((u.processes, u.ram_mb), (2, 500));
        assert_eq!(u.cpu_percent, 20.0);
        let mut peak = Peak {
            vram_start_mb: Some(1000),
            ..Peak::default()
        };
        peak.add(&u, Some(3500), Some(40));
        peak.add(
            &ProcessUse {
                processes: 1,
                ram_mb: 100,
                cpu_percent: 5.0,
            },
            Some(1200),
            Some(90),
        );
        assert_eq!(
            (peak.ram_mb, peak.vram_rise_mb, peak.gpu_util_percent),
            (500, 2500, 90)
        );
        assert!(tree_now(std::process::id()).ram_mb > 0);
    }
}
