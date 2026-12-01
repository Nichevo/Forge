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
//! - **Kinds you said to always allow** from an approval card
//!   ("Always allow `pytest`").
//!
//! Every rule is strict: a command naming anything that might be outside
//! the task folder (an absolute path, a drive, `..`, `~`, an environment
//! value, a web address) still asks, as does anything Forge can't read.
//! Destructive commands and `.forgeignore` files always ask, whatever the
//! rules say. On top, when a second-opinion model is set, it looks at each
//! command let through and can send it back to you; and every one is
//! logged, under Settings, so you can see what ran without asking.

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
    /// Kinds of command you said to always allow.
    pub always: Vec<Always>,
}

impl Default for CommandRules {
    fn default() -> Self {
        Self {
            read_only: true,
            in_folder: false,
            in_container: false,
            always: Vec::new(),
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
    Always,
}

impl Rule {
    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only, inside the task folder",
            Self::InFolder => "only changes files in the task folder",
            Self::InContainer => "Python in the task's container",
            Self::Always => "a kind you always allow",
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
