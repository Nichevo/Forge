//! The live looks: who is connected to Ollama, InvokeAI's queue, Docker's
//! containers, new lines in Ollama's log and new events in the Windows
//! event log. Each fails quietly (a missing program is not a problem) and
//! says so in its [`Source`] line.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::Value;
use sysinfo::{Pid, ProcessesToUpdate, System};

use super::sources::{self, Container, InvokeItem, LogFinding, WinEvent};
use crate::quiet::NoWindow;

/// One place Forge looks, and how it went.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Source {
    pub name: String,
    pub ok: bool,
    pub note: String,
}

async fn output(program: &str, args: &[&str]) -> Result<String> {
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        tokio::process::Command::new(program)
            .args(args)
            .no_window()
            .kill_on_drop(true)
            .output(),
    )
    .await
    .with_context(|| format!("{program} took too long"))?
    .with_context(|| format!("could not run {program}"))?;
    if !out.status.success() {
        bail!(
            "{program}: {}",
            String::from_utf8_lossy(&out.stderr)
                .trim()
                .chars()
                .take(200)
                .collect::<String>()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// An app connected to Ollama now.
#[derive(Debug, Clone, PartialEq)]
pub struct Caller {
    pub key: String,
    pub port: u16,
    /// The command line or address, as a hint.
    pub hint: String,
}

/// Looks at who is connected to the model server's port, by program.
pub struct Connections {
    sys: System,
}

impl Default for Connections {
    fn default() -> Self {
        Self::new()
    }
}

impl Connections {
    pub fn new() -> Self {
        Self { sys: System::new() }
    }

    /// Apps connected to `port` now, leaving out Forge itself. Docker's
    /// relay becomes `docker`, resolved by the caller to a container.
    /// Only on Windows (it reads `netstat -ano`, one program start a look); elsewhere, none.
    /// `known`: process ids apps gave in their gpu-state.json, with the
    /// app's name; a caller that is one of them, or started by one, takes
    /// that name (`app:<name>`) instead of its program's ("python.exe").
    pub async fn callers(&mut self, port: u16, known: &[(u32, String)]) -> Result<Vec<Caller>> {
        if !cfg!(windows) {
            return Ok(Vec::new());
        }
        // One look covers IPv4 and IPv6 (UDP lines are skipped).
        let text = output("netstat", &["-ano"]).await?;
        let conns = sources::parse_netstat(&text, port);
        let me = std::process::id();
        let pids: Vec<Pid> = conns
            .iter()
            .filter(|c| !c.server_side)
            .map(|c| Pid::from_u32(c.pid))
            .collect();
        self.sys
            .refresh_processes(ProcessesToUpdate::Some(&pids), true);
        let mut out = Vec::new();
        let client_ports: Vec<u16> = conns
            .iter()
            .filter(|c| !c.server_side)
            .map(|c| c.client_port)
            .collect();
        for c in &conns {
            if c.server_side {
                // Callers from other machines or containers show only here.
                if sources::is_loopback(&c.client_ip) || client_ports.contains(&c.client_port) {
                    continue;
                }
                let key = if sources::is_docker_range(&c.client_ip) {
                    "docker".to_string()
                } else {
                    format!("addr:{}", c.client_ip)
                };
                out.push(Caller {
                    key,
                    port: c.client_port,
                    hint: c.client_ip.clone(),
                });
                continue;
            }
            if c.pid == me || c.pid == 0 {
                continue;
            }
            let Some(p) = self.sys.process(Pid::from_u32(c.pid)) else {
                continue;
            };
            let exe = p.name().to_string_lossy().to_string();
            let low = exe.to_ascii_lowercase();
            if low.starts_with("forge") {
                continue;
            }
            let args: Vec<String> = p
                .cmd()
                .iter()
                .map(|a| a.to_string_lossy().to_string())
                .collect();
            let owner = known_owner(&self.sys, c.pid, known);
            let key = if let Some(name) = owner {
                format!("app:{name}")
            } else if sources::is_docker_relay(&exe) {
                "docker".to_string()
            } else {
                format!("proc:{}", sources::program_key(&exe, &args))
            };
            let hint = p.exe().map(|e| e.display().to_string()).unwrap_or(exe);
            out.push(Caller {
                key,
                port: c.client_port,
                hint,
            });
        }
        Ok(out)
    }
}

/// The app a process belongs to: its own id, or a parent's up to four
/// levels up, among the ids apps gave.
fn known_owner(sys: &System, pid: u32, known: &[(u32, String)]) -> Option<String> {
    let mut at = Some(Pid::from_u32(pid));
    for _ in 0..5 {
        let p = at?;
        if let Some((_, name)) = known.iter().find(|(k, _)| *k == p.as_u32()) {
            return Some(name.clone());
        }
        at = sys.process(p).and_then(|x| x.parent());
    }
    None
}

/// Docker's containers, or an error when Docker isn't there.
pub async fn containers() -> Result<Vec<Container>> {
    let ids = output("docker", &["ps", "-aq"]).await?;
    let ids: Vec<&str> = ids.split_whitespace().take(60).collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec!["inspect"];
    args.extend(ids);
    let text = output("docker", &args).await?;
    let v: Value =
        serde_json::from_str(&text).context("docker inspect said something Forge couldn't read")?;
    Ok(sources::parse_docker_inspect(&v))
}

/// Which container a `docker` caller of Ollama is: the ones whose settings
/// point at Ollama, by name.
pub fn docker_caller(containers: &[Container]) -> String {
    let mut names: Vec<&str> = containers
        .iter()
        .filter(|c| c.calls_ollama && c.status == "running")
        .map(|c| c.name.as_str())
        .collect();
    names.sort_unstable();
    match names.len() {
        0 => "docker".into(),
        _ => format!("docker:{}", names.join("+")),
    }
}

/// InvokeAI's recent queue items.
pub async fn invoke_queue(http: &reqwest::Client, base: &str) -> Result<Vec<InvokeItem>> {
    let base = base.trim_end_matches('/');
    for path in [
        "/api/v1/queue/default/list_all",
        "/api/v1/queue/default/list?limit=100",
    ] {
        let r = http
            .get(format!("{base}{path}"))
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await?;
        if r.status().is_success() {
            let v: Value = r.json().await?;
            return Ok(sources::parse_invoke_queue(&v));
        }
    }
    bail!("InvokeAI answered, but not with its queue")
}

/// One queue item in full, for its model.
pub async fn invoke_item(http: &reqwest::Client, base: &str, id: i64) -> Option<InvokeItem> {
    let base = base.trim_end_matches('/');
    let r = http
        .get(format!("{base}/api/v1/queue/default/i/{id}"))
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
        .ok()?;
    let v: Value = r.json().await.ok()?;
    sources::parse_invoke_item(&v)
}

/// Where Ollama keeps its log.
pub fn ollama_log_path(configured: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = configured {
        return Some(PathBuf::from(p));
    }
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Ollama").join("server.log"))
    } else {
        std::env::var_os("HOME").map(|h| {
            PathBuf::from(h)
                .join(".ollama")
                .join("logs")
                .join("server.log")
        })
    }
}

/// Reads what was added to a log since the last look.
#[derive(Debug, Default)]
pub struct LogTail {
    offsets: HashMap<PathBuf, u64>,
    /// The last time a line of each log carried, for lines without one.
    last_time: HashMap<PathBuf, chrono::DateTime<chrono::Utc>>,
}

impl LogTail {
    /// Problems in lines added since the last look. The first look reads
    /// the last 2 MB, so recent trouble shows straight away.
    pub fn findings(&mut self, path: &std::path::Path) -> Result<Vec<LogFinding>> {
        let mut f =
            std::fs::File::open(path).with_context(|| format!("no log at {}", path.display()))?;
        let len = f.metadata()?.len();
        let first = !self.offsets.contains_key(path);
        let from = match self.offsets.get(path) {
            Some(&o) if o <= len => o,
            Some(_) => 0, // started afresh
            None => len.saturating_sub(2 * 1024 * 1024),
        };
        f.seek(SeekFrom::Start(from))?;
        let mut buf = Vec::new();
        f.take(8 * 1024 * 1024).read_to_end(&mut buf)?;
        // Stop at the last full line.
        let end = buf
            .iter()
            .rposition(|b| *b == b'\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        self.offsets.insert(path.to_path_buf(), from + end as u64);
        let text = String::from_utf8_lossy(&buf[..end]);
        let (found, last) = sources::ollama_log_findings(&text, self.last_time.get(path).copied());
        if let Some(t) = last {
            self.last_time.insert(path.to_path_buf(), t);
        }
        // A line with no time before it at all is dropped on the first
        // look (it is old, and would get a new time each start).
        Ok(found
            .into_iter()
            .filter(|f| f.at.is_some() || !first)
            .collect())
    }
}

const SYSTEM_QUERY: &str = "*[System[(Provider[@Name='nvlddmkm'] or Provider[@Name='Display'] or Provider[@Name='Microsoft-Windows-WHEA-Logger'] or Provider[@Name='Microsoft-Windows-Resource-Exhaustion-Detector'] or (Provider[@Name='Microsoft-Windows-Kernel-Power'] and EventID=41) or Provider[@Name='BugCheck'] or Provider[@Name='Microsoft-Windows-WER-SystemErrorReporting']) and TimeCreated[timediff(@SystemTime) <= 2592000000]]]";
const APP_QUERY: &str = "*[System[(Provider[@Name='Application Error'] or Provider[@Name='Application Hang']) and TimeCreated[timediff(@SystemTime) <= 2592000000]]]";

/// Driver resets, crashes and the like from the last 30 days, newest first,
/// with the log each came from. Windows only.
pub async fn windows_events() -> Result<Vec<(&'static str, WinEvent)>> {
    if !cfg!(windows) {
        bail!("only on Windows");
    }
    let mut out = Vec::new();
    for (log, q) in [("System", SYSTEM_QUERY), ("Application", APP_QUERY)] {
        let q = format!("/q:{q}");
        let text = output(
            "wevtutil",
            &["qe", log, &q, "/f:RenderedXml", "/rd:true", "/c:300"],
        )
        .await?;
        out.extend(
            sources::parse_events_xml(&text)
                .into_iter()
                .map(|e| (log, e)),
        );
    }
    Ok(out)
}

/// The latest few of each source's lines, by name, for the window.
pub fn sources_list(list: &BTreeMap<String, Source>) -> Vec<Source> {
    list.values().cloned().collect()
}
