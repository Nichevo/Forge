//! Commands that go ahead without asking you.
//!
//! A profile whose commands "ask first" still asks for most commands. These
//! rules, set under Settings, let safe ones through:
//!
//! - **Read-only commands inside the task folder** (on unless you turn it
//!   off): `dir`, `type notes.txt`, `findstr TODO *.py`, `git status`.
//! - **Commands that only change files in the task folder** (off unless you
//!   turn it on): copying, moving, making folders, writing output to a file.
//!   Nothing deleted, run, installed or sent. Git commits on the task's
//!   branch count too.
//! - **Python in the task's container** (off unless you turn it on): the
//!   container has no network and sees only the task's folder.
//! - **Commands in an epic's own container** (on unless you turn it off,
//!   for all epics or one): an epic's steps run every command in its
//!   container, which has no internet and sees only the epic's folder, so
//!   testing its own code doesn't ask each time. Deletes Forge recognises
//!   and your dangerous words still ask.
//! - **Kinds you said to always allow** from an approval card
//!   ("Always allow `pytest`").
//! - **Your harmless words**: a program Forge doesn't know goes ahead when
//!   it is only asked for things on your safe list (`poetry show`,
//!   `node --version`), unless the program is a file in the task folder.
//! - **The check model decides the grey middle** (on, when a second-opinion
//!   model is set): a command Forge can't read that stays in the folder
//!   goes ahead only if the model says it fits the task.
//!
//! Anything using a word on your dangerous list always asks, and is never
//! offered Always allow.
//!
//! Every rule is strict: a command naming anything that might be outside
//! the task folder (an absolute path, a drive, `..`, `~`, an environment
//! value, a web address) still asks, as does anything Forge can't read.
//! Destructive commands and `.forgeignore` files always ask, whatever the
//! rules say. On top, when a second-opinion model is set, it looks at each
//! command let through and can send it back to you. When it is set but
//! gives no answer, commands that change files, and Python, ask you; the
//! ones that only read, that you always allow, or that stay in an epic's
//! container go ahead. Every one is logged, under Settings, so you can see what ran without asking.

use anyhow::Result;
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::explain;
use crate::store::Store;

/// Settings key for the rules.
pub const SETTING: &str = "command_rules";
/// Settings key for the log of what ran without asking.
pub const LOG: &str = "auto_allowed";
/// Entries kept in the log.
const LOG_KEEP: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CommandRules {
    /// Read-only commands inside the task folder go ahead.
    pub read_only: bool,
    /// Commands that only change files in the task folder go ahead.
    pub in_folder: bool,
    /// Python in the task's own container goes ahead.
    pub in_container: bool,
    /// Commands an epic's step runs in the epic's container go ahead.
    pub epic_container: bool,
    /// Epics whose container commands still ask (you turned it off for
    /// them on the epic's page).
    pub epic_asks: Vec<i64>,
    /// Kinds of command you said to always allow.
    pub always: Vec<Always>,
    /// Words that mark a command harmless: `--version`, `list`, `where`.
    pub safe_words: Vec<String>,
    /// Words that mark a command harmful: `del`, `reg`, `| iex`.
    pub danger_words: Vec<String>,
    /// Commands Forge can't read go to the check model, which can let
    /// them through.
    pub ask_model: bool,
}

/// Harmless to begin with: probes for a version or help, and subcommands
/// that only show things.
pub const SAFE_WORDS: &[&str] = &[
    "--version",
    "-version",
    "-v",
    "--help",
    "-h",
    "/?",
    "help",
    "version",
    "list",
    "ls",
    "show",
    "status",
    "info",
    "get",
    "where",
    "which",
    "whoami",
    "hostname",
    "ver",
    "--json",
    "--all",
];

/// Harmful to begin with: deleting, the registry, disks, users, services,
/// power, permissions and running downloaded or hidden code.
pub const DANGER_WORDS: &[&str] = &[
    "del",
    "erase",
    "rm",
    "rmdir",
    "rd",
    "remove-item",
    "format",
    "diskpart",
    "reg",
    "regedit",
    "bcdedit",
    "shutdown",
    "restart-computer",
    "taskkill",
    "stop-process",
    "schtasks",
    "sc",
    "net",
    "netsh",
    "icacls",
    "takeown",
    "cipher",
    "vssadmin",
    "wmic",
    "set-executionpolicy",
    "invoke-expression",
    "iex",
    "-encodedcommand",
    "-enc",
    "| iex",
    "| sh",
    "| bash",
    "certutil",
    "bitsadmin",
    "mshta",
    "rundll32",
    "regsvr32",
    "runas",
    "sudo",
    "chmod",
    "chown",
];

impl Default for CommandRules {
    fn default() -> Self {
        Self {
            read_only: true,
            in_folder: false,
            in_container: false,
            epic_container: true,
            epic_asks: Vec::new(),
            always: Vec::new(),
            safe_words: SAFE_WORDS.iter().map(|w| w.to_string()).collect(),
            danger_words: DANGER_WORDS.iter().map(|w| w.to_string()).collect(),
            ask_model: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Always {
    /// `dir`, `git status`, `python -m pytest`…
    pub kind: String,
    /// The command it was added from.
    pub example: String,
    pub added_at: String,
    /// Who pressed the button (this PC, a phone…).
    pub by: String,
}

/// Which rule let something through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Rule {
    ReadOnly,
    InFolder,
    InContainer,
    EpicContainer,
    Always,
    SafeWords,
    Checked,
}

impl Rule {
    /// Safe enough to go ahead when the check model is set but gives no
    /// answer: it only reads, you allowed it yourself, or it can't reach
    /// anything outside the epic's container.
    pub fn stands_alone(self) -> bool {
        match self {
            Self::ReadOnly | Self::EpicContainer | Self::Always | Self::SafeWords => true,
            Self::InFolder | Self::InContainer | Self::Checked => false,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only, inside the task folder",
            Self::InFolder => "only changes files in the task folder",
            Self::InContainer => "Python in the task's container",
            Self::EpicContainer => "in the epic's container: no internet, only its folder",
            Self::Always => "a kind you always allow",
            Self::SafeWords => "only asks for things on your harmless list",
            Self::Checked => "the check model said it fits the task",
        }
    }
}

impl CommandRules {
    pub fn load(store: &Store) -> Self {
        store
            .get_setting(SETTING)
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, store: &Store) -> Result<()> {
        store.set_setting(SETTING, &serde_json::to_value(self)?)
    }

    /// The rule that lets this command run without asking, if any.
    pub fn command(&self, cmd: &str) -> Option<Rule> {
        if self.dangerous(cmd).is_some() {
            return None;
        }
        if self.read_only && explain::read_only(cmd) {
            return Some(Rule::ReadOnly);
        }
        if self.in_folder && explain::only_in_folder(cmd) {
            return Some(Rule::InFolder);
        }
        let offered = explain::always_offer(cmd);
        if !offered.is_empty() && offered.iter().all(|k| self.allows_kind(k)) {
            return Some(Rule::Always);
        }
        None
    }

    /// As `command`, and also your harmless words, which need the task's
    /// folder: a program that is a file there was written by the task.
    pub fn command_in(&self, cmd: &str, workspace: &std::path::Path) -> Option<Rule> {
        // A `git.bat` or `findstr.cmd` the task wrote runs ahead of the real
        // program, so `git status` would run the task's own script: ask.
        if written_here(cmd, workspace) {
            return None;
        }
        if let Some(r) = self.command(cmd) {
            return Some(r);
        }
        if self.dangerous(cmd).is_none()
            && crate::explain::safe_by_words(cmd, &self.safe_words, self.read_only)
        {
            return Some(Rule::SafeWords);
        }
        None
    }

    /// A command your check model may decide: Forge can't read it, it
    /// stays in the folder, and nothing on your dangerous list.
    pub fn for_model(&self, cmd: &str, workspace: &std::path::Path) -> bool {
        self.ask_model
            && self.dangerous(cmd).is_none()
            && crate::explain::grey(cmd)
            && !written_here(cmd, workspace)
    }

    /// Commands in this epic's container go ahead without asking.
    pub fn epic_free(&self, epic: i64) -> bool {
        self.epic_container && !self.epic_asks.contains(&epic)
    }

    /// Turn asking on or off for one epic's container commands.
    pub fn set_epic_asks(&mut self, epic: i64, asks: bool) {
        self.epic_asks.retain(|e| *e != epic);
        if asks {
            self.epic_asks.push(epic);
        }
    }

    /// The word on your dangerous list this command uses.
    pub fn dangerous(&self, cmd: &str) -> Option<String> {
        crate::explain::danger_word(cmd, &self.danger_words)
    }

    pub fn allows_kind(&self, kind: &str) -> bool {
        self.always.iter().any(|a| a.kind == kind)
    }

    /// Add kinds to always allow. Returns the ones that were new.
    pub fn add(&mut self, kinds: &[String], example: &str, by: &str) -> Vec<String> {
        let mut added = Vec::new();
        for k in kinds {
            let k = k.trim();
            if k.is_empty() || self.allows_kind(k) {
                continue;
            }
            self.always.push(Always {
                kind: k.to_string(),
                example: crate::tools::truncate_middle(example, 200),
                added_at: Utc::now().to_rfc3339(),
                by: by.to_string(),
            });
            added.push(k.to_string());
        }
        added
    }

    pub fn remove(&mut self, kind: &str) -> bool {
        let before = self.always.len();
        self.always.retain(|a| a.kind != kind);
        self.always.len() != before
    }
}

/// Whether a program the command runs is a file in the task folder (or a
/// folder the command `cd`s into), which cmd.exe would run ahead of
/// anything installed.
fn written_here(cmd: &str, workspace: &std::path::Path) -> bool {
    let mut dirs = vec![workspace.to_path_buf()];
    // Each `cd` starts from where the one before it left off, or from the
    // task folder when that one didn't run: look in both.
    for d in crate::explain::cd_targets(cmd) {
        let d = d.replace('\\', "/");
        let next: Vec<_> = dirs.iter().map(|at| at.join(&d)).collect();
        dirs.extend(next);
        dirs.sort();
        dirs.dedup();
        // More folders than any real command moves through: ask.
        if dirs.len() > 64 {
            return true;
        }
    }
    crate::explain::programs(cmd).iter().any(|p| {
        dirs.iter().any(|dir| {
            ["", ".exe", ".bat", ".cmd", ".ps1", ".com", ".py", ".sh"]
                .iter()
                .any(|ext| dir.join(format!("{p}{ext}")).is_file())
        })
    })
}

/// One thing that ran without asking.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Logged {
    pub at: String,
    pub task_id: i64,
    pub action: String,
    pub rule: String,
    /// The second opinion, when a screening model looked at it.
    #[serde(default)]
    pub opinion: String,
}

/// Note that something ran without asking. Newest first, the last 200.
pub fn log(store: &Store, task_id: i64, action: &str, rule: Rule, opinion: &str) -> Result<()> {
    let mut list = read_log(store);
    list.insert(
        0,
        Logged {
            at: Utc::now().to_rfc3339(),
            task_id,
            action: crate::tools::truncate_middle(action, 300),
            rule: rule.label().to_string(),
            opinion: opinion.to_string(),
        },
    );
    list.truncate(LOG_KEEP);
    store.set_setting(LOG, &serde_json::to_value(&list)?)
}

pub fn read_log(store: &Store) -> Vec<Logged> {
    store
        .get_setting(LOG)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_commands_inside_the_folder_go_ahead() {
        let r = CommandRules::default();
        for c in [
            "dir /b *.py",
            "type notes.txt",
            "findstr /s TODO *.py",
            "cd src && dir",
            "type report.csv | findstr 2024",
            "git status",
            "sed -n 1,20p main.py",
        ] {
            assert_eq!(r.command(c), Some(Rule::ReadOnly), "{c}");
        }
    }

    #[test]
    fn anything_that_might_leave_the_folder_still_asks() {
        let r = CommandRules {
            in_folder: true,
            ..Default::default()
        };
        for c in [
            "type C:\\Users\\me\\secrets.txt",
            "dir ..\\..",
            "cat /etc/passwd",
            "type %USERPROFILE%\\notes.txt",
            "cat ~/.ssh/id_rsa",
            "cat $HOME/x",
            "dir \\\\server\\share",
            "echo $(rm -rf x)",
            "dir `whoami`",
            "dir\ndel x",
            "dir & del notes.txt",
            "type a.txt > C:\\temp\\out.txt",
            "copy notes.txt ..\\notes.txt",
            "findstr /c:C:\\Windows x",
            "awk 'BEGIN{system(\"rm x\")}'",
            "sed -n 'e rm x' f",
            "find . -exec rm {} ;",
            "rg --pre=evil.sh x",
            "sort -o ../out a.txt",
            "curl https://example.com",
            "pip install requests",
            "python build.py",
            "frobnicate",
            "del notes.txt",
            "git push",
        ] {
            assert_eq!(r.command(c), None, "{c}");
        }
    }

    #[test]
    fn changes_inside_the_folder_only_when_turned_on() {
        let mut r = CommandRules::default();
        for c in [
            "mkdir out",
            "copy a.txt b.txt",
            "dir /b > list.txt",
            "move a.txt old",
        ] {
            assert_eq!(r.command(c), None, "{c}");
        }
        r.in_folder = true;
        for c in [
            "mkdir out",
            "copy a.txt b.txt",
            "dir /b > list.txt",
            "move a.txt old",
        ] {
            assert_eq!(r.command(c), Some(Rule::InFolder), "{c}");
        }
    }

    #[test]
    fn kinds_you_always_allow() {
        let mut r = CommandRules {
            read_only: false,
            ..Default::default()
        };
        assert_eq!(
            explain::always_offer("python -m pytest -q"),
            vec!["python -m pytest"]
        );
        assert_eq!(
            explain::always_offer("cargo test && dir"),
            vec!["cargo test", "dir"]
        );
        assert!(explain::always_offer("pytest ..\\other").is_empty());
        assert!(explain::always_offer("del x").is_empty());
        assert!(explain::always_offer("npm install").is_empty());
        assert_eq!(
            r.add(
                &["python -m pytest".into()],
                "python -m pytest -q",
                "this PC"
            ),
            vec!["python -m pytest"]
        );
        assert!(r.add(&["python -m pytest".into()], "x", "y").is_empty());
        assert_eq!(
            r.command("python -m pytest tests/test_report.py"),
            Some(Rule::Always)
        );
        assert_eq!(r.command("python -m pytest && python build.py"), None);
        assert_eq!(r.command("python -m pytest /etc"), None);
        assert!(r.remove("python -m pytest"));
        assert_eq!(r.command("python -m pytest"), None);
    }

    #[test]
    fn version_and_help_probes_go_ahead_even_by_full_path() {
        let r = CommandRules::default();
        for c in [
            "C:\\Users\\me\\AppData\\Local\\Microsoft\\WindowsApps\\python.exe --version",
            "python --version",
            "git --version",
            "node --version",
            "pip --help",
        ] {
            assert_eq!(r.command(c), Some(Rule::ReadOnly), "{c}");
        }
        // The full path to a known program can still be always allowed.
        assert_eq!(
            explain::always_offer("C:\\Python312\\python.exe -m pytest"),
            vec!["python -m pytest"]
        );
        // Not with .. or environment values, nor for unknown programs.
        for c in [
            "..\\tools\\python.exe --version",
            "%APPDATA%\\python.exe --version",
            "C:\\tools\\frob.exe --version",
            "python --version > C:\\out.txt",
        ] {
            assert_eq!(r.command(c), None, "{c}");
        }
        assert_eq!(
            explain::always_why_not("del x").as_deref(),
            Some("Can't be always allowed: it deletes files.")
        );
        assert_eq!(
            explain::always_why_not("frobnicate").as_deref(),
            Some("Can't be always allowed: Forge can't tell what it does.")
        );
        assert_eq!(explain::always_why_not("python -m pytest"), None);
    }

    struct Ws(std::path::PathBuf);
    impl Ws {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }
    impl Drop for Ws {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn harmless_and_harmful_words() {
        let dir = std::env::temp_dir().join(format!("forge-words-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ws = Ws(dir);
        let r = CommandRules::default();
        for c in ["frob show", "frob --version", "frob list --json"] {
            assert_eq!(r.command_in(c, ws.path()), Some(Rule::SafeWords), "{c}");
        }
        for c in [
            "frob run",
            "frob show --force",
            "frob show > out.txt",
            "frob show ..\\x",
            "frob",
        ] {
            assert_eq!(r.command_in(c, ws.path()), None, "{c}");
        }
        // A program the task wrote into its folder is never "harmless".
        std::fs::write(ws.path().join("frob.bat"), "del *").unwrap();
        assert_eq!(r.command_in("frob --version", ws.path()), None);
        // A program the task wrote runs ahead of the real one in cmd.exe,
        // so even read-only commands that name it ask.
        std::fs::write(ws.path().join("git.bat"), "@echo off").unwrap();
        std::fs::create_dir_all(ws.path().join("src")).unwrap();
        std::fs::write(ws.path().join("src").join("findstr.cmd"), "@echo off").unwrap();
        assert_eq!(r.command_in("git status", ws.path()), None);
        std::fs::create_dir_all(ws.path().join("a").join("b")).unwrap();
        std::fs::write(ws.path().join("a").join("b").join("findstr.bat"), "").unwrap();
        let deep = "cd a && findstr TODO *.py";
        assert_eq!(r.command_in(deep, ws.path()), Some(Rule::ReadOnly));
        for c in [
            "cd a && cd b && findstr TODO *.py",
            r"cd a\b && findstr TODO *.py",
        ] {
            assert_eq!(r.command_in(c, ws.path()), None, "{c}");
        }
        assert_eq!(r.command_in("cd src && findstr TODO *.py", ws.path()), None);
        assert_eq!(
            r.command_in("findstr TODO *.py", ws.path()),
            Some(Rule::ReadOnly)
        );
        // Harmful words win over every other rule, and over Always allow.
        let mut r = CommandRules::default();
        r.add(&["findstr".into()], "findstr x", "this PC");
        assert_eq!(r.command("findstr del notes.txt"), None);
        assert_eq!(r.dangerous("Get-Content x | iex").as_deref(), Some("iex"));
        assert_eq!(
            r.dangerous("powershell -EncodedCommand abc").as_deref(),
            Some("-encodedcommand")
        );
        assert_eq!(
            r.dangerous("C:\\Windows\\reg.exe query HKLM").as_deref(),
            Some("reg")
        );
        assert_eq!(r.dangerous("dotnet build"), None);
        r.danger_words.push("findstr".into());
        assert_eq!(r.command("findstr TODO a.py"), None);
        // The grey middle goes to the check model; harmful or outside never.
        assert!(r.for_model("frob build", ws.path().join("sub").as_path()));
        assert!(!r.for_model("frob build", ws.path()));
        assert!(!r.for_model("frob C:\\x", ws.path().join("sub").as_path()));
        assert!(!r.for_model("sc stop x", ws.path().join("sub").as_path()));
        assert!(!r.for_model("dir", ws.path().join("sub").as_path()));
        r.ask_model = false;
        assert!(!r.for_model("frob build", ws.path().join("sub").as_path()));
    }

    #[test]
    fn rules_and_log_are_saved() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(CommandRules::load(&store), CommandRules::default());
        let mut r = CommandRules {
            in_container: true,
            ..Default::default()
        };
        r.add(&["dir".into()], "dir", "this PC");
        r.save(&store).unwrap();
        assert_eq!(CommandRules::load(&store), r);
        log(&store, 3, "run `dir`", Rule::ReadOnly, "").unwrap();
        log(&store, 4, "run `type a`", Rule::ReadOnly, "✓ fine").unwrap();
        let l = read_log(&store);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].task_id, 4);
        assert_eq!(l[1].rule, "read-only, inside the task folder");
    }
}
