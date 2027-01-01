//! Every program running on this PC, for This PC › Live use and the quick
//! window ("What's going on"): what each one uses, what started it, ending
//! it (`end.rs`), its usual range and marks (`usual.rs`), and its network
//! use from Windows' own records (`network.rs`).
//!
//! RAM is counted the way Task Manager's Processes tab does: only memory a
//! process shares with nobody (its private working set). Adding up whole
//! working sets, as Forge did before 1.13, counts shared memory once for
//! every process, so a browser with 40 of them read far too high.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sysinfo::{ProcessesToUpdate, System};

use crate::gpu_counters::PidUse;
use crate::resources::{is_forge, is_model_server};

pub mod end;
pub mod network;
pub mod usual;
#[cfg(windows)]
mod win;

const MB: u64 = 1024 * 1024;
/// How far up the line of parents to look.
const MAX_PARENTS: usize = 12;

/// Whose work a process is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    /// Forge itself, or something one of its tasks started.
    Forge,
    /// Ollama or llama.cpp.
    ModelServer,
    #[default]
    Other,
}

/// One running process.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Proc {
    pub pid: u32,
    pub parent: Option<u32>,
    /// When it started, in seconds since 1970: a process id is used again
    /// later, so the two together say which process this is.
    pub started: u64,
    /// The program file's name without `.exe`.
    pub name: String,
    pub path: String,
    pub owner: Owner,
    /// Share of the whole CPU, 0 to 100.
    pub cpu_percent: f32,
    pub ram_mb: u64,
    pub disk_kb_s: f64,
    /// `None` where Windows doesn't say.
    pub gpu_percent: Option<f32>,
    pub vram_mb: Option<u64>,
    /// Open handles (files, windows, connections…); 0 when not known.
    pub handles: u32,
}

/// What Windows says about a process that `sysinfo` doesn't.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Extra {
    /// Memory it shares with nobody, in bytes.
    pub private: u64,
    pub handles: u32,
}

/// [`Extra`] for every process, by id. Empty when it can't be read, and on
/// other systems.
pub fn extras() -> HashMap<u32, Extra> {
    #[cfg(windows)]
    {
        win::extras().unwrap_or_default()
    }
    #[cfg(not(windows))]
    HashMap::new()
}

/// Windows that belong to programs: which processes have one you can see,
/// and which have one that has stopped answering.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Windows {
    pub shown: std::collections::HashSet<u32>,
    pub hung: std::collections::HashSet<u32>,
}

pub fn windows() -> Windows {
    #[cfg(windows)]
    {
        win::windows()
    }
    #[cfg(not(windows))]
    Windows::default()
}

/// The name its maker gave a program ("Google Chrome"), from its file.
/// Asked once per file and kept.
pub fn maker_name(path: &str) -> Option<String> {
    use std::sync::Mutex;
    static KNOWN: Mutex<Option<HashMap<String, Option<String>>>> = Mutex::new(None);
    if path.is_empty() {
        return None;
    }
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    known
        .get_or_insert_with(HashMap::new)
        .entry(path.to_string())
        .or_insert_with(|| {
            #[cfg(windows)]
            {
                win::file_description(path)
            }
            #[cfg(not(windows))]
            None
        })
        .clone()
}

/// Whose work a process is: its own name, or the nearest parent's that
/// says. Commands a task runs count as Forge's work.
fn owner(pid: u32, line: &HashMap<u32, (Option<u32>, String)>) -> Owner {
    let mut at = Some(pid);
    for _ in 0..MAX_PARENTS {
        let Some((parent, name)) = at.and_then(|p| line.get(&p)) else {
            break;
        };
        if is_forge(name) {
            return Owner::Forge;
        }
        if is_model_server(name) {
            return Owner::ModelServer;
        }
        at = *parent;
    }
    Owner::Other
}

/// Every process from a refreshed [`System`]. `secs` is how long ago the
/// one before was taken, `cores` how many processors the PC has.
pub fn collect(
    sys: &System,
    extras: &HashMap<u32, Extra>,
    gpu: Option<&HashMap<u32, PidUse>>,
    secs: f64,
    cores: f32,
) -> Vec<Proc> {
    let line: HashMap<u32, (Option<u32>, String)> = sys
        .processes()
        .iter()
        .map(|(pid, p)| {
            (
                pid.as_u32(),
                (
                    p.parent().map(|x| x.as_u32()),
                    p.name().to_string_lossy().to_ascii_lowercase(),
                ),
            )
        })
        .collect();
    sys.processes()
        .iter()
        // On Linux sysinfo lists threads too; they share their process's
        // memory and would count it again.
        .filter(|(_, p)| p.thread_kind().is_none())
        .map(|(pid, p)| {
            let pid = pid.as_u32();
            let owner = owner(pid, &line);
            let du = p.disk_usage();
            let name = p.name().to_string_lossy().to_string();
            Proc {
                pid,
                parent: p.parent().map(|x| x.as_u32()),
                started: p.start_time(),
                name: trim_exe(&name).to_string(),
                path: p
                    .exe()
                    .map(|e| e.to_string_lossy().to_string())
                    .unwrap_or_default(),
                owner,
                cpu_percent: p.cpu_usage() / cores.max(1.0),
                ram_mb: ram(owner, p.memory(), extras.get(&pid)) / MB,
                disk_kb_s: (du.read_bytes + du.written_bytes) as f64 / 1024.0 / secs.max(0.1),
                gpu_percent: gpu.map(|g| g.get(&pid).map_or(0.0, |u| u.gpu_percent)),
                vram_mb: gpu.map(|g| g.get(&pid).map_or(0, |u| u.vram_mb)),
                handles: extras.get(&pid).map_or(0, |e| e.handles),
            }
        })
        .collect()
}

/// A process's RAM in bytes: what only it holds, where Windows says. A
/// model server maps its model files into memory, which Windows counts as
/// shared, so for one of those the whole working set is the honest number.
pub fn ram(owner: Owner, working_set: u64, extra: Option<&Extra>) -> u64 {
    match extra {
        Some(e) if owner != Owner::ModelServer && e.private > 0 => e.private.min(working_set),
        _ => working_set,
    }
}

fn trim_exe(name: &str) -> &str {
    let n = name.len();
    if n > 4 && name.is_char_boundary(n - 4) && name[n - 4..].eq_ignore_ascii_case(".exe") {
        &name[..n - 4]
    } else {
        name
    }
}

/// How many processors this PC has, for shares of the whole.
pub fn cores() -> f32 {
    std::thread::available_parallelism()
        .map(|n| n.get() as f32)
        .unwrap_or(1.0)
}

/// Lists the programs on its own, apart from the background service: the
/// quick window uses it, so it works while the service is slow or stopped.
pub struct Lister {
    sys: System,
    last: std::time::Instant,
}

impl Default for Lister {
    fn default() -> Self {
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::All, true);
        Self {
            sys,
            last: std::time::Instant::now(),
        }
    }
}

impl Lister {
    /// Everything running now. CPU and disk use are since the last call.
    pub fn read(&mut self) -> Vec<Proc> {
        self.sys.refresh_processes(ProcessesToUpdate::All, true);
        let secs = self.last.elapsed().as_secs_f64();
        self.last = std::time::Instant::now();
        collect(&self.sys, &extras(), None, secs, cores())
    }

    /// The whole PC: CPU (0 to 100), RAM used and RAM there is, in MB.
    pub fn pc(&mut self) -> (f32, u64, u64) {
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        let mb = |b: u64| b / (1024 * 1024);
        (
            self.sys.global_cpu_usage(),
            mb(self.sys.used_memory()),
            mb(self.sys.total_memory()),
        )
    }
}

/// A program: its processes added up.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct App {
    /// What its history is kept under: the file's name in small letters,
    /// or `forge` / `model server` for those two.
    pub key: String,
    /// The file's name, as the step-aside lists use it.
    pub name: String,
    /// The name its maker gave it, when that says more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub owner: Owner,
    pub processes: usize,
    pub cpu_percent: f32,
    pub ram_mb: u64,
    pub disk_kb_s: f64,
    pub gpu_percent: Option<f32>,
    pub vram_mb: Option<u64>,
    pub handles: u64,
    /// One of its windows can be seen.
    pub window: bool,
    /// What started it, in words.
    pub started_by: String,
    /// When its oldest process started, in seconds since 1970.
    pub started: u64,
    /// Why Forge won't end it; `None` when it may be ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep: Option<String>,
}

pub const FORGE_KEY: &str = "forge";
pub const MODEL_KEY: &str = "model server";

/// What a process is listed under.
pub fn key_of(p: &Proc) -> String {
    match p.owner {
        Owner::Forge => FORGE_KEY.into(),
        Owner::ModelServer => MODEL_KEY.into(),
        Owner::Other => p.name.to_lowercase(),
    }
}

/// Put processes together by program, busiest first.
pub fn apps(procs: &[Proc], windows: &Windows) -> Vec<App> {
    let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut groups: HashMap<String, Vec<&Proc>> = HashMap::new();
    for p in procs.iter().filter(|p| p.pid != 0) {
        groups.entry(key_of(p)).or_default().push(p);
    }
    let mut out: Vec<App> = groups
        .into_iter()
        .map(|(key, mut ps)| {
            ps.sort_by_key(|p| (p.started, p.pid));
            // The oldest is the one the others usually come from.
            let first = ps[0];
            let sum_f = |f: &dyn Fn(&Proc) -> Option<f32>| {
                ps.iter()
                    .filter_map(|p| f(p))
                    .fold(None, |a: Option<f32>, v| Some(a.unwrap_or(0.0) + v))
                    .map(|v| v.min(100.0))
            };
            let name = match first.owner {
                Owner::Forge => "Forge".to_string(),
                Owner::ModelServer => "Model server".to_string(),
                Owner::Other => first.name.clone(),
            };
            let title = (first.owner == Owner::Other)
                .then(|| maker_name(&first.path))
                .flatten()
                .filter(|t| !t.eq_ignore_ascii_case(&name));
            App {
                name,
                title,
                owner: first.owner,
                processes: ps.len(),
                cpu_percent: ps.iter().map(|p| p.cpu_percent).sum(),
                ram_mb: ps.iter().map(|p| p.ram_mb).sum(),
                disk_kb_s: ps.iter().map(|p| p.disk_kb_s).sum(),
                gpu_percent: sum_f(&|p| p.gpu_percent),
                vram_mb: ps
                    .iter()
                    .filter_map(|p| p.vram_mb)
                    .fold(None, |a: Option<u64>, v| Some(a.unwrap_or(0) + v)),
                handles: ps.iter().map(|p| u64::from(p.handles)).sum(),
                window: ps.iter().any(|p| windows.shown.contains(&p.pid)),
                started_by: started_by(first, &by_pid),
                started: first.started,
                keep: end::keep(first),
                key,
            }
        })
        .collect();
    out.sort_by(|a, b| score(b).total_cmp(&score(a)).then(a.key.cmp(&b.key)));
    out
}

/// How much a program is asking of the PC, for putting the busiest first.
pub fn score(a: &App) -> f64 {
    f64::from(a.cpu_percent) * 100.0
        + f64::from(a.gpu_percent.unwrap_or(0.0)) * 50.0
        + a.disk_kb_s / 100.0
        + a.vram_mb.unwrap_or(0) as f64 / 10.0
        + a.ram_mb as f64 / 100.0
}

/// A process's parents, nearest first. One that started after its child is
/// another process using the id again, so the line ends there.
pub fn parents<'a>(p: &Proc, by_pid: &HashMap<u32, &'a Proc>) -> Vec<&'a Proc> {
    let mut out: Vec<&Proc> = Vec::new();
    let (mut at, mut started) = (p.parent, p.started);
    while let Some(q) = at.and_then(|x| by_pid.get(&x)).copied() {
        if q.pid == 0
            || q.pid == p.pid
            || q.started > started
            || out.len() >= MAX_PARENTS
            || out.iter().any(|x| x.pid == q.pid)
        {
            break;
        }
        out.push(q);
        (at, started) = (q.parent, q.started);
    }
    out
}

/// What started a program, in words.
pub fn started_by(p: &Proc, by_pid: &HashMap<u32, &Proc>) -> String {
    let line = parents(p, by_pid);
    // Its own helpers don't say anything: the first other program does.
    let Some(q) = line.iter().find(|q| !q.name.eq_ignore_ascii_case(&p.name)) else {
        return if p.parent.is_some_and(|x| x > 4) {
            "a program that has since closed".into()
        } else {
            "Windows".into()
        };
    };
    match q.name.to_lowercase().as_str() {
        "explorer" => "you, or Windows at sign-in".into(),
        "services" => "Windows, as a service".into(),
        "svchost" => "Windows (a service or a scheduled task)".into(),
        "userinit" | "winlogon" | "wininit" | "smss" | "system" | "systemd" | "init" => {
            "Windows".into()
        }
        _ => maker_name(&q.path).unwrap_or_else(|| q.name.clone()),
    }
}

/// A process and everything it started, and what those started.
pub fn family(roots: &[u32], procs: &[Proc]) -> Vec<Proc> {
    let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    procs
        .iter()
        .filter(|p| {
            roots.contains(&p.pid) || parents(p, &by_pid).iter().any(|q| roots.contains(&q.pid))
        })
        .cloned()
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn proc(pid: u32, parent: u32, started: u64, name: &str) -> Proc {
        Proc {
            pid,
            parent: Some(parent),
            started,
            name: name.into(),
            ram_mb: 100,
            cpu_percent: 1.0,
            ..Default::default()
        }
    }

    #[test]
    fn a_programs_processes_are_added_up_and_say_what_started_them() {
        let all = vec![
            proc(10, 1, 5, "explorer"),
            proc(20, 10, 50, "Chrome"),
            proc(21, 20, 51, "chrome"),
            proc(30, 20, 60, "helper"),
            Proc {
                owner: Owner::Forge,
                ..proc(40, 1, 9, "python")
            },
        ];
        let mut w = Windows::default();
        w.shown.insert(21);
        let got = apps(&all, &w);
        let chrome = got.iter().find(|a| a.key == "chrome").unwrap();
        assert_eq!((chrome.processes, chrome.ram_mb), (2, 200));
        assert_eq!(chrome.started_by, "you, or Windows at sign-in");
        assert!(chrome.window && chrome.keep.is_none());
        let helper = got.iter().find(|a| a.key == "helper").unwrap();
        assert_eq!(helper.started_by, "Chrome");
        let forge = got.iter().find(|a| a.key == FORGE_KEY).unwrap();
        assert_eq!(forge.name, "Forge");
        assert!(forge.keep.is_some());
    }

    #[test]
    fn a_parent_that_started_later_is_another_process() {
        let all = [proc(10, 1, 500, "other"), proc(20, 10, 50, "app")];
        let by: HashMap<u32, &Proc> = all.iter().map(|p| (p.pid, p)).collect();
        assert!(parents(&all[1], &by).is_empty());
        assert_eq!(started_by(&all[1], &by), "a program that has since closed");
    }

    #[test]
    fn a_loop_of_parents_ends() {
        let all = [proc(10, 20, 5, "a"), proc(20, 10, 5, "b")];
        let by: HashMap<u32, &Proc> = all.iter().map(|p| (p.pid, p)).collect();
        assert_eq!(parents(&all[0], &by).len(), 1);
    }

    #[test]
    fn a_family_is_a_program_and_all_it_started() {
        let all = vec![
            proc(10, 1, 5, "explorer"),
            proc(20, 10, 50, "app"),
            proc(21, 20, 51, "child"),
            proc(22, 21, 52, "grandchild"),
            proc(30, 10, 53, "other"),
        ];
        let mut got: Vec<u32> = family(&[20], &all).iter().map(|p| p.pid).collect();
        got.sort_unstable();
        assert_eq!(got, [20, 21, 22]);
    }

    #[test]
    fn shared_memory_is_not_counted_except_for_a_model_server() {
        let e = Extra {
            private: 50 * MB,
            handles: 1,
        };
        assert_eq!(ram(Owner::Other, 300 * MB, Some(&e)), 50 * MB);
        assert_eq!(ram(Owner::ModelServer, 300 * MB, Some(&e)), 300 * MB);
        assert_eq!(ram(Owner::Other, 300 * MB, None), 300 * MB);
        assert_eq!(trim_exe("Chrome.EXE"), "Chrome");
        assert_eq!(trim_exe("exe"), "exe");
    }

    #[test]
    fn this_pcs_own_programs_are_listed() {
        let mut l = Lister::default();
        let all = l.read();
        let me = all.iter().find(|p| p.pid == std::process::id()).unwrap();
        assert!(me.ram_mb > 0, "{me:?}");
        #[cfg(windows)]
        assert!(me.handles > 0, "{me:?}");
    }
}
