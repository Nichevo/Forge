//! Programs that come back: Ollama, Open WebUI, a helper script, anything
//! you tick on This PC › Programs. When one that was running stops (a
//! crash, or you closed it), or isn't running when Forge starts (after a
//! reboot), Forge starts it again. A program that won't stay up is tried
//! [`MAX_TRIES`] times in [`TRY_WINDOW_MIN`] minutes, then left alone with
//! its last output kept, until you press Try again.
//!
//! A program is either one on this PC, found by its process name and
//! started with a command line, or a Docker container, found and started
//! by its name.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::store::Store;

/// The settings key the list is kept under.
pub const KEY: &str = "bring_back";
/// Starts in [`TRY_WINDOW_MIN`] minutes before Forge gives up.
pub const MAX_TRIES: usize = 3;
pub const TRY_WINDOW_MIN: i64 = 10;
/// How long a start gets to show up as running before it counts as failed.
pub const START_GRACE_SECS: i64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A program on this PC.
    #[default]
    Program,
    /// A Docker container.
    Container,
}

/// One program Forge looks after.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Program {
    pub name: String,
    #[serde(default)]
    pub kind: Kind,
    /// The process name to look for (`ollama`, `python`), or the
    /// container's name.
    pub watch: String,
    /// For a program: the command line that starts it.
    #[serde(default)]
    pub start: String,
    /// For a program: the folder it starts in (empty: your user folder).
    #[serde(default)]
    pub folder: String,
    /// Start it again when it stops while Forge runs.
    #[serde(default = "yes")]
    pub after_crash: bool,
    /// Start it when Forge starts and it isn't running (after a reboot).
    #[serde(default = "yes")]
    pub after_reboot: bool,
    #[serde(default = "yes")]
    pub on: bool,
}

fn yes() -> bool {
    true
}

impl Program {
    /// What's wrong with it, in words for the window.
    pub fn check(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            bail!("give it a name");
        }
        if self.watch.trim().is_empty() {
            bail!(
                "say what to look for: its process name (as in Task Manager) or the container's name"
            );
        }
        match self.kind {
            Kind::Program if self.start.trim().is_empty() => {
                bail!("say how to start {}: the command you'd type", self.name)
            }
            Kind::Container => {
                crate::containers::check_name(self.watch.trim())?;
            }
            Kind::Program => {}
        }
        if !self.folder.trim().is_empty() && !Path::new(self.folder.trim()).is_dir() {
            bail!("{} is not a folder on this PC", self.folder.trim());
        }
        Ok(())
    }
}

/// The list, as saved.
pub fn load(store: &Store) -> Result<Vec<Program>> {
    Ok(store
        .get_setting(KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save(store: &Store, list: &[Program]) -> Result<()> {
    for p in list {
        p.check()?;
    }
    store.set_setting(KEY, &serde_json::to_value(list)?)
}

/// What Forge has seen of one program since it started.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Watch {
    /// Seen running since its last start (so a stop now is a crash).
    pub seen: bool,
    /// Forge started it and waits to see it running.
    pub pending: bool,
    /// When Forge started it lately.
    pub starts: Vec<DateTime<Utc>>,
    /// Tried too often: left alone until you press Try again.
    pub gave_up: bool,
    /// What happened last, in words, and when.
    pub note: String,
    pub at: Option<DateTime<Utc>>,
    /// Its last output, kept when Forge gave up.
    pub last_output: String,
}

/// What to do about one program now. `first` is Forge's first look since
/// it started. Returns true to start it (and records the start).
pub fn decide(p: &Program, running: bool, first: bool, now: DateTime<Utc>, w: &mut Watch) -> bool {
    if !p.on {
        w.pending = false;
        return false;
    }
    if running {
        if w.pending {
            w.note = "Started again".into();
            w.at = Some(now);
        }
        w.seen = true;
        w.pending = false;
        w.gave_up = false;
        return false;
    }
    if w.gave_up {
        return false;
    }
    let wants = (first && p.after_reboot) || (w.seen && p.after_crash) || w.pending;
    if !wants {
        return false;
    }
    if w.starts
        .last()
        .is_some_and(|t| now - *t < Duration::seconds(START_GRACE_SECS))
    {
        // Give the last start time to show up.
        return false;
    }
    w.starts
        .retain(|t| now - *t < Duration::minutes(TRY_WINDOW_MIN));
    if w.starts.len() >= MAX_TRIES {
        w.gave_up = true;
        w.pending = false;
        w.note = format!(
            "It stopped {MAX_TRIES} times in {TRY_WINDOW_MIN} minutes, so Forge stopped trying"
        );
        w.at = Some(now);
        return false;
    }
    w.note = if w.seen {
        "It stopped; Forge is starting it again".into()
    } else if first {
        "It wasn't running when Forge started; starting it".into()
    } else {
        "Starting it again".into()
    };
    w.seen = false;
    w.pending = true;
    w.starts.push(now);
    w.at = Some(now);
    true
}

/// Whether a process with this name runs on this PC (`ollama` matches
/// `ollama.exe` and `ollama app.exe` doesn't).
pub fn process_running(names: &[String], watch: &str) -> bool {
    let want = watch.trim().to_lowercase();
    let want = want.strip_suffix(".exe").unwrap_or(&want).to_string();
    names.iter().any(|n| {
        let n = n.to_lowercase();
        n.strip_suffix(".exe").unwrap_or(&n) == want
    })
}

/// Every process name on this PC right now.
pub fn process_names() -> Vec<String> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let mut sys = System::new();
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::new());
    sys.processes()
        .values()
        .map(|p| p.name().to_string_lossy().into_owned())
        .collect()
}

/// Where a program's output goes when Forge starts it.
pub fn log_path(data_dir: &Path, name: &str) -> PathBuf {
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(60)
        .collect();
    data_dir.join("programs").join(format!("{safe}.log"))
}

/// How long after Windows starts Forge leaves programs to start by
/// themselves (from your sign-in items) before it starts them. Without
/// this, Forge can win the race against the Ollama app at sign-in and run
/// a bare `ollama serve` without the app's settings.
pub const BOOT_GRACE_SECS: u64 = 180;

/// True in the first minutes after this PC started.
pub fn just_booted() -> bool {
    sysinfo::System::uptime() < BOOT_GRACE_SECS
}

/// On Windows, Ollama is started through its own app when it is
/// installed, not with a bare `ollama serve`: the app passes on its
/// settings (where the models are kept, who may connect, the context
/// length), and a bare server without them can come up seeing few or none
/// of your models, or unreachable by other apps.
pub fn ollama_app(p: &Program) -> Option<PathBuf> {
    if !cfg!(windows) || p.kind != Kind::Program {
        return None;
    }
    let start = p.start.trim().to_lowercase();
    if start != "ollama serve" && start != "ollama.exe serve" {
        return None;
    }
    let local = std::env::var("LOCALAPPDATA").ok()?;
    let app = PathBuf::from(local).join(r"Programs\Ollama\ollama app.exe");
    app.exists().then_some(app)
}

/// Start a program on this PC with its command line, detached and with no
/// window, its output going to `log` (started afresh).
pub fn start_program(p: &Program, log: &Path) -> Result<()> {
    let folder = if p.folder.trim().is_empty() {
        directories::UserDirs::new()
            .map(|u| u.home_dir().to_path_buf())
            .unwrap_or_else(std::env::temp_dir)
    } else {
        PathBuf::from(p.folder.trim())
    };
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let out = std::fs::File::create(log).with_context(|| format!("opening {}", log.display()))?;
    let mut cmd = if let Some(app) = ollama_app(p) {
        std::process::Command::new(app)
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("cmd.exe");
        c.args(["/C", p.start.trim()]);
        c
    } else {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", p.start.trim()]);
        c
    };
    cmd.current_dir(&folder)
        .stdin(std::process::Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("starting {}", p.name))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// The last lines of a program's log, for when it won't stay up.
pub fn last_lines(log: &Path, n: usize) -> String {
    let text = std::fs::read(log)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// Ready-made entries for programs Forge often sees on an AI PC.
pub fn suggestions() -> Vec<Program> {
    let p = |name: &str, kind: Kind, watch: &str, start: &str| Program {
        name: name.into(),
        kind,
        watch: watch.into(),
        start: start.into(),
        folder: String::new(),
        after_crash: true,
        after_reboot: true,
        on: true,
    };
    vec![
        p("Ollama", Kind::Program, "ollama", "ollama serve"),
        p("Open WebUI", Kind::Container, "open-webui", ""),
        p("InvokeAI", Kind::Container, "invokeai", ""),
        p("ComfyUI", Kind::Container, "comfyui", ""),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prog() -> Program {
        suggestions().remove(0)
    }

    #[test]
    fn starts_after_a_reboot_and_after_a_crash() {
        let p = prog();
        let t0 = Utc::now();
        let mut w = Watch::default();
        // Not running when Forge starts: start it.
        assert!(decide(&p, false, true, t0, &mut w));
        // It came up.
        assert!(!decide(&p, true, false, t0 + Duration::seconds(5), &mut w));
        assert_eq!(w.note, "Started again");
        // Later it stops: start it again.
        assert!(decide(&p, false, false, t0 + Duration::minutes(30), &mut w));
        assert!(w.note.contains("stopped"));
    }

    #[test]
    fn never_seen_and_not_after_reboot_is_left_alone() {
        let mut p = prog();
        p.after_reboot = false;
        let mut w = Watch::default();
        assert!(!decide(&p, false, true, Utc::now(), &mut w));
        assert!(!decide(&p, false, false, Utc::now(), &mut w));
        p.on = false;
        w.seen = true;
        assert!(!decide(&p, false, false, Utc::now(), &mut w));
    }

    #[test]
    fn gives_up_after_three_tries_until_it_runs() {
        let p = prog();
        let t0 = Utc::now();
        let mut w = Watch::default();
        assert!(decide(&p, false, true, t0, &mut w));
        // Waits for the start to show up.
        assert!(!decide(
            &p,
            false,
            false,
            t0 + Duration::seconds(30),
            &mut w
        ));
        assert!(decide(&p, false, false, t0 + Duration::seconds(61), &mut w));
        assert!(decide(
            &p,
            false,
            false,
            t0 + Duration::seconds(122),
            &mut w
        ));
        assert!(!decide(
            &p,
            false,
            false,
            t0 + Duration::seconds(183),
            &mut w
        ));
        assert!(w.gave_up);
        assert!(!decide(
            &p,
            false,
            false,
            t0 + Duration::minutes(30),
            &mut w
        ));
        // You started it yourself: Forge looks after it again.
        assert!(!decide(&p, true, false, t0 + Duration::minutes(31), &mut w));
        assert!(!w.gave_up);
    }

    #[test]
    fn process_names_match_with_or_without_exe() {
        let names = vec!["Ollama.exe".to_string(), "ollama app.exe".to_string()];
        assert!(process_running(&names, "ollama"));
        assert!(process_running(&names, "OLLAMA.EXE"));
        assert!(!process_running(&names, "llama"));
    }

    #[test]
    fn entries_are_checked() {
        let mut p = prog();
        assert!(p.check().is_ok());
        p.start = String::new();
        assert!(p.check().is_err());
        let mut c = suggestions().remove(1);
        assert!(c.check().is_ok());
        c.watch = "bad name; rm".into();
        assert!(c.check().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_started_program_writes_its_log() {
        let mut p = prog();
        p.start = "echo hello-from-forge".into();
        let log = std::env::temp_dir().join(format!("forge-bb-{}.log", std::process::id()));
        start_program(&p, &log).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !last_lines(&log, 5).contains("hello-from-forge") && std::time::Instant::now() < until
        {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(last_lines(&log, 5).contains("hello-from-forge"));
        std::fs::remove_file(log).ok();
    }
}
