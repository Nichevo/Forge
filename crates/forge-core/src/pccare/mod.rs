//! PC care: is your PC set up to run at its best, how your games run, how
//! healthy its parts are, and what changed. This PC › Overview, Games,
//! Hardware and Changes.
//!
//! Forge only looks. A fix runs only when you press its button in the
//! window, and Windows asks you to OK the ones that need administrator
//! rights.
//!
//! - [`checkup`]: settings that hold the PC back, and the "Worth fixing"
//!   list, read from one PowerShell look ([`facts`]).
//! - [`games`]: a session for each game you play, from PresentMon's frame
//!   times, and the report card across sessions.
//! - [`gpu`]: the graphics card in depth from NVML: what holds it back,
//!   clocks, fans, the PCIe link, and a daily tally.
//! - [`drives`]: each drive's health, and its wear, heat and errors once
//!   you allow the daily drive check.
//! - [`network`]: ping and which programs hold the most connections.
//! - [`changes`]: drivers, Windows updates, programs and start-up apps that
//!   changed, from snapshots, to line up against your games' speed.
//! - [`speed`]: a short test of the CPU, RAM and disk against your own
//!   past results.
//! - [`trouble`]: What's wrong? An everyday problem looked into with
//!   read-only checks, its likely cause, and fixes Forge checks before
//!   and after.
//! - [`codes`]: Windows error, update, crash and Device Manager codes in
//!   plain words.

pub mod changes;
pub mod checkup;
pub mod codes;
pub mod drives;
pub mod facts;
pub mod games;
pub mod gpu;
pub mod network;
pub mod speed;
pub mod trouble;

use serde::{Deserialize, Serialize};

/// How much a finding matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Worth fixing soon: it costs speed or risks a part.
    Fix,
    /// Worth a look: it may cost speed, or you may have a reason for it.
    Look,
    /// Forge couldn't check it. Never counted as fine.
    Unknown,
    /// Checked and fine.
    Ok,
}

/// What a finding's button does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Fix {
    /// Open a Windows Settings page or Control Panel item.
    Open { label: String, target: String },
    /// A command Forge runs when you press the button. `admin`: Windows
    /// asks you to OK it.
    Run {
        label: String,
        command: String,
        admin: bool,
        /// What it does, in plain words.
        what: String,
    },
    /// Steps you do yourself (in the BIOS, say).
    Steps { label: String, steps: Vec<String> },
    /// A page in Forge's window, or a web page.
    Link { label: String, href: String },
}

/// One thing the checkup found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    /// Stable, for Ignore.
    pub key: String,
    /// Which part of the PC: display, power, memory, gaming, graphics,
    /// drives, windows, apps, network.
    pub area: String,
    pub level: Level,
    pub title: String,
    pub words: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<Fix>,
}

impl Finding {
    pub fn new(
        key: &str,
        area: &str,
        level: Level,
        title: impl Into<String>,
        words: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            area: area.into(),
            level,
            title: title.into(),
            words: words.into(),
            fix: None,
        }
    }

    pub fn with(mut self, fix: Fix) -> Self {
        self.fix = Some(fix);
        self
    }
}

/// Open a Windows Settings page.
pub fn open(label: &str, target: &str) -> Fix {
    Fix::Open {
        label: label.into(),
        target: target.into(),
    }
}

/// The targets a finding may open: Windows Settings pages and https
/// pages. Anything else is refused.
pub fn may_open(target: &str) -> bool {
    (target.starts_with("ms-settings:") || target.starts_with("https://"))
        && !target.contains(char::is_whitespace)
        && !target.contains(['"', '&', '|', '^'])
}

/// The findings sorted for the page: worth fixing first, then worth a
/// look, then fine; those you ignored are left out of the first two.
pub fn sorted(
    mut list: Vec<Finding>,
    ignored: &[String],
) -> (Vec<Finding>, Vec<Finding>, Vec<Finding>) {
    list.sort_by(|a, b| a.level.cmp(&b.level).then(a.area.cmp(&b.area)));
    let mut todo = Vec::new();
    let mut fine = Vec::new();
    let mut hidden = Vec::new();
    for f in list {
        if f.level == Level::Ok {
            fine.push(f);
        } else if ignored.contains(&f.key) {
            hidden.push(f);
        } else {
            todo.push(f);
        }
    }
    (todo, fine, hidden)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignored_findings_drop_out_of_the_list() {
        let list = vec![
            Finding::new("a", "power", Level::Look, "A", ""),
            Finding::new("b", "display", Level::Fix, "B", ""),
            Finding::new("c", "gaming", Level::Ok, "C", ""),
            Finding::new("d", "drives", Level::Fix, "D", ""),
        ];
        let (todo, fine, hidden) = sorted(list, &["d".into()]);
        assert_eq!(
            todo.iter().map(|f| f.key.as_str()).collect::<Vec<_>>(),
            ["b", "a"]
        );
        assert_eq!(fine.len(), 1);
        assert_eq!(hidden[0].key, "d");
    }

    #[test]
    fn only_settings_and_web_pages_open() {
        assert!(may_open("ms-settings:display-advanced"));
        assert!(may_open("https://www.nvidia.com/drivers"));
        assert!(!may_open("cmd /c del C:\\"));
        assert!(!may_open("http://example.com"));
    }
}
