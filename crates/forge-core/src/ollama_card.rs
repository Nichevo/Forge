//! Is Ollama on this PC using the graphics card?
//!
//! Each time Ollama's server starts it looks for a graphics card once,
//! writes what it found to the top of `server.log` ("inference compute"),
//! and keeps that for as long as it runs. If it starts at a bad moment, for
//! example while its own installer is still updating it after a restart,
//! it can find no card and run every model on the CPU until it is started
//! again: thirty to forty times slower, with the CPU flat out.
//!
//! This module reads those lines (from `server.log` and the older
//! `server-1.log`… Ollama keeps), says which stretches of time Ollama ran
//! with and without the card, spots its installer, and restarts the Ollama
//! app. The service's loop (`ollama_card_api` in the daemon) decides when.

use std::io::Read;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::ai_use::sources::logfmt;

/// What one start of Ollama's server found to run models on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "on", content = "card")]
pub enum Compute {
    /// A graphics card, by Ollama's description of it.
    Card(String),
    /// No graphics card: every model runs on the CPU.
    CpuOnly,
    /// The CPU because Ollama was told to (`CUDA_VISIBLE_DEVICES=-1`,
    /// `OLLAMA_LLM_LIBRARY=cpu`): left alone.
    CpuByChoice,
    /// It hasn't finished looking yet.
    Unknown,
}

impl Compute {
    /// What runs on it are marked as (`runs.placement`).
    pub fn placement(&self) -> Option<&'static str> {
        match self {
            Compute::Card(_) => Some("gpu"),
            Compute::CpuOnly | Compute::CpuByChoice => Some("cpu"),
            Compute::Unknown => None,
        }
    }
}

/// One start of Ollama's server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ServerStart {
    pub at: DateTime<Utc>,
    pub compute: Compute,
}

fn line_time(line: &str) -> Option<DateTime<Utc>> {
    logfmt(line, "time")
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&Utc))
}

/// Every server start in a stretch of Ollama's log, oldest first.
pub fn starts(text: &str) -> Vec<ServerStart> {
    let mut out: Vec<ServerStart> = Vec::new();
    let mut by_choice = false;
    for line in text.lines() {
        let Some(msg) = logfmt(line, "msg") else {
            continue;
        };
        if msg == "server config" {
            let Some(at) = line_time(line) else { continue };
            let env = line.to_ascii_lowercase();
            by_choice = env.contains("cuda_visible_devices:-1")
                || env.contains("ollama_llm_library:cpu")
                || env.contains("ollama_num_gpu:0");
            out.push(ServerStart {
                at,
                compute: Compute::Unknown,
            });
        } else if msg == "inference compute" {
            let Some(last) = out.last_mut() else { continue };
            let library = logfmt(line, "library").unwrap_or("");
            if library.eq_ignore_ascii_case("cpu") {
                if last.compute == Compute::Unknown {
                    last.compute = if by_choice {
                        Compute::CpuByChoice
                    } else {
                        Compute::CpuOnly
                    };
                }
            } else {
                let what = logfmt(line, "description")
                    .filter(|d| !d.is_empty())
                    .or_else(|| logfmt(line, "name"))
                    .unwrap_or(library);
                last.compute = Compute::Card(what.to_string());
            }
        }
    }
    out
}

/// How much of the top of each log is read: a start's lines come first.
const HEAD_BYTES: u64 = 256 * 1024;

/// The current log and the older ones Ollama keeps beside it.
pub fn log_files(current: &Path) -> Vec<PathBuf> {
    let mut out = vec![current.to_path_buf()];
    if let (Some(dir), Some(stem), Some(ext)) = (
        current.parent(),
        current.file_stem().and_then(|s| s.to_str()),
        current.extension().and_then(|s| s.to_str()),
    ) {
        for n in 1..=9 {
            let p = dir.join(format!("{stem}-{n}.{ext}"));
            if p.exists() {
                out.push(p);
            }
        }
    }
    out
}

/// Every start Forge can still see in Ollama's logs, oldest first.
pub fn read_starts(current: &Path) -> Vec<ServerStart> {
    let mut all = Vec::new();
    for p in log_files(current) {
        let Ok(f) = std::fs::File::open(&p) else {
            continue;
        };
        let mut buf = Vec::new();
        if f.take(HEAD_BYTES).read_to_end(&mut buf).is_err() {
            continue;
        }
        all.extend(starts(&String::from_utf8_lossy(&buf)));
    }
    all.sort_by_key(|s| s.at);
    all.dedup_by_key(|s| s.at);
    all
}

/// A stretch of time Ollama ran one way: from a start to the next one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stretch {
    pub from: DateTime<Utc>,
    /// None: still running.
    pub to: Option<DateTime<Utc>>,
    pub compute: Compute,
}

pub fn stretches(starts: &[ServerStart]) -> Vec<Stretch> {
    starts
        .iter()
        .enumerate()
        .map(|(i, s)| Stretch {
            from: s.at,
            to: starts.get(i + 1).map(|n| n.at),
            compute: s.compute.clone(),
        })
        .collect()
}

/// The installer of the program watched as `watch`, if one runs now:
/// Ollama's is `OllamaSetup.exe`, then `OllamaSetup.tmp` while it copies.
/// While it runs, the program is being replaced and must not be started.
pub fn installer_running(names: &[String], watch: &str) -> Option<String> {
    let stem = watch.trim().to_ascii_lowercase();
    let stem = stem.strip_suffix(".exe").unwrap_or(&stem).to_string();
    if stem.is_empty() {
        return None;
    }
    names
        .iter()
        .find(|n| {
            let n = n.to_ascii_lowercase();
            let n = n
                .strip_suffix(".exe")
                .or_else(|| n.strip_suffix(".tmp"))
                .unwrap_or(&n);
            n.starts_with(&stem)
                && n.len() > stem.len()
                && ["setup", "install", "upgrade", "updater"]
                    .iter()
                    .any(|w| n[stem.len()..].contains(w))
        })
        .cloned()
}

/// What to do about the server running now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Nothing,
    /// Start it again: it should see the card next time.
    Restart,
    /// Forge restarted it already and it still sees no card: tell you.
    Tell,
}

/// `latest` is the server running now, `has_card` whether this PC has a
/// graphics card Forge can see, and `restarted` when Forge last restarted
/// Ollama for this.
pub fn decide(latest: &ServerStart, has_card: bool, restarted: Option<DateTime<Utc>>) -> Act {
    if latest.compute != Compute::CpuOnly || !has_card {
        return Act::Nothing;
    }
    // Forge's own restart came up without the card too: one try only.
    if restarted.is_some_and(|r| latest.at >= r && latest.at - r < chrono::Duration::minutes(10)) {
        return Act::Tell;
    }
    Act::Restart
}

/// Stop Ollama (its app and server) and start the app again. Windows
/// only: elsewhere Ollama runs as a service Forge doesn't own.
pub fn restart(data_dir: &Path) -> anyhow::Result<()> {
    if !cfg!(windows) {
        anyhow::bail!("Forge restarts Ollama only on Windows; restart it yourself");
    }
    let p = crate::bringback::Program {
        name: "Ollama".into(),
        kind: crate::bringback::Kind::Program,
        watch: "ollama".into(),
        start: "ollama serve".into(),
        folder: String::new(),
        after_crash: true,
        after_reboot: true,
        on: true,
    };
    if crate::bringback::ollama_app(&p).is_none() {
        anyhow::bail!(
            "the Ollama app isn't installed where Forge looks for it; restart Ollama yourself"
        );
    }
    for exe in ["ollama app.exe", "ollama.exe"] {
        use crate::quiet::NoWindow;
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/IM", exe])
            .no_window()
            .output();
    }
    std::thread::sleep(std::time::Duration::from_secs(3));
    crate::bringback::start_program(&p, &crate::bringback::log_path(data_dir, &p.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GPU: &str = r#"time=2026-12-24T11:21:55.100+13:00 level=INFO source=routes.go:2533 msg="server config" env="map[CUDA_VISIBLE_DEVICES: OLLAMA_HOST:]"
time=2026-12-24T11:21:55.200+13:00 level=INFO source=runner.go:60 msg="discovering available GPUs..."
time=2026-12-24T11:21:56.000+13:00 level=INFO source=runner.go:405 msg="dropping integrated GPU; to enable, set OLLAMA_IGPU_ENABLE=1" id=1 library=Vulkan
time=2026-12-24T11:21:57.521+13:00 level=INFO source=types.go:32 msg="inference compute" id=0 filter_id=0 library=CUDA compute=12.0 name=CUDA0 description="NVIDIA GeForce RTX 5090" total="31.8 GiB"
"#;
    const CPU: &str = r#"time=2026-12-23T16:15:10.484+13:00 level=INFO source=routes.go:2533 msg="server config" env="map[CUDA_VISIBLE_DEVICES: OLLAMA_HOST:]"
time=2026-12-23T16:15:10.499+13:00 level=INFO source=runner.go:60 msg="discovering available GPUs..."
time=2026-12-23T16:15:10.506+13:00 level=WARN source=amd.go:485 msg="AMD driver is too old. Update your AMD driver to enable GPU inference."
time=2026-12-23T16:15:12.289+13:00 level=INFO source=types.go:50 msg="inference compute" id=cpu library=cpu compute="" name=cpu description=cpu total="93.6 GiB"
time=2026-12-23T16:15:12.289+13:00 level=INFO source=routes.go:2649 msg="vram-based default context" total_vram="0 B" default_num_ctx=4096
"#;

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn reads_what_each_start_found() {
        let s = starts(&format!("{CPU}{GPU}"));
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].compute, Compute::CpuOnly);
        assert_eq!(s[0].at, t("2026-12-23T16:15:10.484+13:00"));
        assert_eq!(
            s[1].compute,
            Compute::Card("NVIDIA GeForce RTX 5090".into())
        );
        let st = stretches(&s);
        assert_eq!(st[0].to, Some(s[1].at));
        assert_eq!(st[1].to, None);
        assert_eq!(st[0].compute.placement(), Some("cpu"));
        assert_eq!(st[1].compute.placement(), Some("gpu"));
    }

    #[test]
    fn a_start_still_looking_is_unknown_and_cpu_by_choice_is_left_alone() {
        let head: String = GPU.lines().take(2).map(|l| format!("{l}\n")).collect();
        assert_eq!(starts(&head)[0].compute, Compute::Unknown);
        let chosen = CPU.replace("CUDA_VISIBLE_DEVICES: ", "CUDA_VISIBLE_DEVICES:-1 ");
        let s = starts(&chosen);
        assert_eq!(s[0].compute, Compute::CpuByChoice);
        assert_eq!(decide(&s[0], true, None), Act::Nothing);
    }

    #[test]
    fn restarts_once_then_tells() {
        let cpu = &starts(CPU)[0];
        assert_eq!(decide(cpu, true, None), Act::Restart);
        // No card on this PC: nothing to restart for.
        assert_eq!(decide(cpu, false, None), Act::Nothing);
        // Forge restarted it a minute before this start: still no card.
        let before = cpu.at - chrono::Duration::minutes(1);
        assert_eq!(decide(cpu, true, Some(before)), Act::Tell);
        // A restart long ago doesn't count against a new bad start.
        let long_ago = cpu.at - chrono::Duration::hours(5);
        assert_eq!(decide(cpu, true, Some(long_ago)), Act::Restart);
        let gpu = &starts(GPU)[0];
        assert_eq!(decide(gpu, true, None), Act::Nothing);
    }

    #[test]
    fn spots_installers() {
        let names: Vec<String> = ["explorer.exe", "ollama app.exe", "OllamaSetup.tmp"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            installer_running(&names, "ollama").as_deref(),
            Some("OllamaSetup.tmp")
        );
        let names: Vec<String> = ["ollama.exe", "ollama app.exe"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(installer_running(&names, "ollama"), None);
        assert_eq!(
            installer_running(&["OllamaSetup.exe".into()], "ollama.exe").as_deref(),
            Some("OllamaSetup.exe")
        );
        assert_eq!(installer_running(&["setup.exe".into()], ""), None);
    }

    #[test]
    fn reads_the_older_logs_too() {
        let dir = std::env::temp_dir().join(format!("forge-card-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("server.log"), GPU).unwrap();
        std::fs::write(dir.join("server-1.log"), CPU).unwrap();
        let s = read_starts(&dir.join("server.log"));
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].compute, Compute::CpuOnly);
        assert!(matches!(s[1].compute, Compute::Card(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
