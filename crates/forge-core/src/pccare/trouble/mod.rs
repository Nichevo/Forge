//! What's wrong? Looking into an everyday Windows problem: you say what's
//! wrong ("no sound", "printer offline") or click a part of the PC, Forge
//! runs the read-only checks for it, names the likely cause with the
//! evidence, and offers a fix where it has one. This PC › What's wrong,
//! and the `pc_check` tool tasks use.
//!
//! - [`probes`]: the checks: fixed PowerShell scripts, bounded in time
//!   and output. One that fails gives "Couldn't check", never "fine".
//! - [`read`]: what each check's answer means.
//! - [`problems`]: the problems Forge knows and matching your words.
//! - [`repairs`]: the fixes, built from what a fresh check found.

pub mod killer;
pub mod probes;
pub mod problems;
pub mod read;
pub mod repairs;
pub mod tool;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::pccare::codes;
pub use problems::{matching, problem, Problem, PROBLEMS};

/// What one piece of evidence says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Something wrong: a likely cause.
    Problem,
    /// Worth a look, or may be on purpose.
    Look,
    /// Forge couldn't tell. Never counted as fine.
    Unknown,
    /// Checked and fine.
    Ok,
}

/// A link a piece of evidence offers: a Windows Settings page or a page of
/// Forge's window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub label: String,
    pub href: String,
}

/// One thing a check found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    /// Stable: the same thing found again has the same key.
    pub key: String,
    pub state: State,
    pub title: String,
    pub words: String,
    /// Names behind it (the devices, the jobs), for the details.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<String>,
    /// A number to compare after a fix (free GB, bytes, percent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    /// The fix Forge can run for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair: Option<String>,
    /// What the fix acts on: a service, a device id, a printer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<Link>,
    /// Error codes in it, explained.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codes: Vec<codes::Explained>,
}

impl Evidence {
    pub fn new(
        key: &str,
        state: State,
        title: impl Into<String>,
        words: impl Into<String>,
    ) -> Self {
        Self {
            key: key.into(),
            state,
            title: title.into(),
            words: words.into(),
            lines: Vec::new(),
            value: None,
            repair: None,
            target: None,
            link: None,
            codes: Vec::new(),
        }
    }
    pub fn fix(mut self, repair: &str, target: &str) -> Self {
        self.repair = Some(repair.into());
        self.target = (!target.is_empty()).then(|| target.to_string());
        self
    }
    pub fn link(mut self, l: Option<Link>) -> Self {
        self.link = l;
        self
    }
    pub fn lines(mut self, l: Vec<String>) -> Self {
        self.lines = l;
        self
    }
    pub fn value(mut self, v: f64) -> Self {
        self.value = Some(v);
        self
    }
    pub fn codes(mut self, c: Vec<codes::Explained>) -> Self {
        self.codes = c;
        self
    }
}

/// One check's run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckRun {
    pub check: String,
    pub title: String,
    /// What it reads.
    pub reads: String,
    /// The worst of its evidence; Unknown when it couldn't run.
    pub state: State,
    pub evidence: Vec<Evidence>,
    /// Why it couldn't check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub couldnt: Option<String>,
    /// The start of what it printed (Raw output).
    #[serde(default)]
    pub raw: String,
    pub ms: u64,
}

/// Run one check and read what it found. `focus` keeps only the shared
/// checks' evidence that bears on a problem.
pub fn run_check(id: &str, focus: &[&str], now: DateTime<Utc>) -> Option<CheckRun> {
    let c = probes::check(id)?;
    let raw = probes::run(c);
    let (mut evidence, couldnt) = match (&raw.json, &raw.problem) {
        (Some(v), None) => (read::read(id, v, now), None),
        (_, p) => (
            Vec::new(),
            Some(p.clone().unwrap_or_else(|| "It gave no answer.".into())),
        ),
    };
    let shared = matches!(id, "services" | "devices");
    if shared && !focus.is_empty() {
        evidence.retain(|e| focus.iter().any(|f| e.key.starts_with(f)));
    }
    if couldnt.is_none() && evidence.is_empty() {
        evidence.push(Evidence::new(
            &format!("{id}:clear"),
            State::Ok,
            "Nothing wrong found here",
            "",
        ));
    }
    let state = if couldnt.is_some() {
        State::Unknown
    } else {
        evidence.iter().map(|e| e.state).min().unwrap_or(State::Ok)
    };
    Some(CheckRun {
        check: id.into(),
        title: c.title.into(),
        reads: c.reads.into(),
        state,
        evidence,
        couldnt,
        raw: raw.text,
        ms: raw.ms,
    })
}

/// A problem looked into.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Diagnosis {
    pub problem: String,
    pub title: String,
    pub at: DateTime<Utc>,
    /// How the problem was picked: your words, a model, the picture, or a
    /// task.
    #[serde(default)]
    pub picked_by: String,
    #[serde(default)]
    pub asked: String,
    pub checks: Vec<CheckRun>,
    /// The likely cause: the first problem found, in plain words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// What Forge couldn't check.
    #[serde(default)]
    pub unknown: Vec<String>,
    /// What else to try.
    #[serde(default)]
    pub more: Vec<String>,
}

impl Diagnosis {
    /// The worst state found.
    pub fn state(&self) -> State {
        self.checks
            .iter()
            .map(|c| c.state)
            .min()
            .unwrap_or(State::Ok)
    }
    /// Evidence by key, from any check.
    pub fn find(&self, key: &str) -> Option<(&CheckRun, &Evidence)> {
        self.checks
            .iter()
            .find_map(|c| c.evidence.iter().find(|e| e.key == key).map(|e| (c, e)))
    }
}

/// Look into a problem: its checks side by side (each bounded), then the
/// likely cause and what Forge couldn't check.
pub fn diagnose(p: &Problem, picked_by: &str, asked: &str) -> Diagnosis {
    let now = Utc::now();
    let checks: Vec<CheckRun> = std::thread::scope(|s| {
        let handles: Vec<_> = p
            .checks
            .iter()
            .map(|id| s.spawn(move || run_check(id, p.focus, now)))
            .collect();
        handles
            .into_iter()
            .filter_map(|h| h.join().ok().flatten())
            .collect()
    });
    finish(p, checks, now, picked_by, asked)
}

/// The cause, the unknowns and the advice from the checks' runs.
pub fn finish(
    p: &Problem,
    checks: Vec<CheckRun>,
    now: DateTime<Utc>,
    picked_by: &str,
    asked: &str,
) -> Diagnosis {
    let cause = checks
        .iter()
        .flat_map(|c| c.evidence.iter())
        .find(|e| e.state == State::Problem)
        .or_else(|| {
            checks
                .iter()
                .flat_map(|c| c.evidence.iter())
                .find(|e| e.state == State::Look)
        })
        .map(|e| e.title.clone());
    let mut unknown: Vec<String> = checks
        .iter()
        .filter_map(|c| c.couldnt.as_ref().map(|w| format!("{}: {w}", c.title)))
        .collect();
    unknown.extend(
        checks
            .iter()
            .flat_map(|c| c.evidence.iter())
            .filter(|e| e.state == State::Unknown)
            .map(|e| e.title.clone()),
    );
    Diagnosis {
        problem: p.id.into(),
        title: p.title.into(),
        at: now,
        picked_by: picked_by.into(),
        asked: asked.chars().take(300).collect(),
        checks,
        cause,
        unknown,
        more: p.more.iter().map(|m| m.to_string()).collect(),
    }
}

fn mark(s: State) -> &'static str {
    match s {
        State::Problem => "PROBLEM",
        State::Look => "worth a look",
        State::Unknown => "couldn't check",
        State::Ok => "fine",
    }
}

/// A diagnosis as plain text, for a model (the `pc_check` tool).
pub fn as_text(d: &Diagnosis) -> String {
    let mut out = format!(
        "Looked into: {} (checked {}).\n",
        d.title,
        d.at.format("%Y-%m-%d %H:%M UTC")
    );
    match &d.cause {
        Some(c) => out.push_str(&format!("Likely cause: {c}\n")),
        None => out.push_str("No cause found: every check read fine.\n"),
    }
    for c in &d.checks {
        out.push_str(&format!("\n[{}] {}\n", mark(c.state), c.title));
        if let Some(w) = &c.couldnt {
            out.push_str(&format!("  Couldn't check: {w} (not counted as fine)\n"));
        }
        for e in &c.evidence {
            out.push_str(&format!("  - {} ({})", e.title, mark(e.state)));
            if !e.words.is_empty() {
                out.push_str(&format!(": {}", e.words));
            }
            if let Some(r) = e.repair.as_deref().and_then(repairs::repair) {
                out.push_str(&format!(
                    " [Forge can fix this: \"{}\". The person presses it on This PC › What's wrong; Forge checks before and after.]",
                    r.label
                ));
            }
            out.push('\n');
        }
    }
    if !d.unknown.is_empty() {
        out.push_str(&format!(
            "\nNot checked (unknown, not fine): {}\n",
            d.unknown.join("; ")
        ));
    }
    if !d.more.is_empty() {
        out.push_str(&format!("\nAlso worth trying: {}\n", d.more.join(" ")));
    }
    out
}

/// The parts of the PC picture on This PC › What's wrong: (part, label,
/// problem it checks).
pub const PARTS: &[(&str, &str, &str)] = &[
    ("screen", "Screen and graphics", "gpu"),
    ("tower", "The PC itself", "slow_pc"),
    ("drive", "Drives", "disk_full"),
    ("speakers", "Sound", "no_sound"),
    ("mic", "Microphone", "mic"),
    ("camera", "Camera", "camera"),
    ("network", "Network", "no_internet"),
    ("printer", "Printer", "printer"),
    ("usb", "Keyboard, mouse and USB", "usb"),
    ("bluetooth", "Bluetooth", "bluetooth"),
    ("windows", "Windows Update", "update"),
    ("apps", "Programs", "crashes"),
];

/// Replace names that identify you (your user folder, your sign-in name)
/// before a report leaves the PC.
pub fn redact(text: &str, names: &[(String, String)]) -> String {
    let mut out = text.to_string();
    for (from, to) in names {
        if from.len() >= 3 {
            out = out.replace(from.as_str(), to);
            out = out.replace(&from.to_lowercase(), to);
        }
    }
    out
}

/// What [`report`] puts in besides a diagnosis.
pub struct ReportParts<'a> {
    pub version: &'a str,
    pub diagnosis: Option<&'a Diagnosis>,
    /// Checkup findings still open: (state words, title, words).
    pub checkup: &'a [(String, String, String)],
    /// Parts of the checkup Forge couldn't read.
    pub checkup_unknown: &'a [String],
    /// Fixes run recently: (when, label, outcome words, note).
    pub fixes: &'a [(DateTime<Utc>, String, String, String)],
}

/// A PC report as Markdown: what was checked, what was found and the
/// evidence, what Forge did and how it turned out, and what it couldn't
/// check. Ready to paste into a chat or a forum post.
pub fn report(r: &ReportParts) -> String {
    let mut out = format!(
        "# PC report\n\nMade by Forge {} on {}. Forge only read the PC for this; fixes listed below ran only when pressed.\n",
        r.version,
        Utc::now().format("%Y-%m-%d %H:%M UTC")
    );
    if let Some(d) = r.diagnosis {
        out.push_str(&format!("\n## {}\n\n", d.title));
        if !d.asked.is_empty() {
            out.push_str(&format!("Asked: \"{}\"\n\n", d.asked));
        }
        out.push_str(&format!(
            "Checked {}. Likely cause: {}.\n",
            d.at.format("%Y-%m-%d %H:%M UTC"),
            d.cause.as_deref().unwrap_or("none found")
        ));
        for c in &d.checks {
            out.push_str(&format!(
                "\n### {} ({})\n\n_{}_\n\n",
                c.title,
                mark(c.state),
                c.reads
            ));
            if let Some(w) = &c.couldnt {
                out.push_str(&format!("- Couldn't check: {w}\n"));
            }
            for e in &c.evidence {
                out.push_str(&format!("- **{}** ({})", e.title, mark(e.state)));
                if !e.words.is_empty() {
                    out.push_str(&format!(": {}", e.words));
                }
                out.push('\n');
                for l in e.lines.iter().take(10) {
                    out.push_str(&format!("  - {l}\n"));
                }
            }
        }
        if !d.unknown.is_empty() {
            out.push_str("\n### Couldn't check\n\n");
            for u in &d.unknown {
                out.push_str(&format!("- {u}\n"));
            }
        }
    }
    if !r.checkup.is_empty() || !r.checkup_unknown.is_empty() {
        out.push_str("\n## PC checkup\n\n");
        for (state, title, words) in r.checkup {
            out.push_str(&format!(
                "- **{title}** ({state}){}\n",
                if words.is_empty() {
                    String::new()
                } else {
                    format!(": {words}")
                }
            ));
        }
        for u in r.checkup_unknown {
            out.push_str(&format!("- Couldn't check: {u}\n"));
        }
    }
    if !r.fixes.is_empty() {
        out.push_str("\n## Fixes Forge ran\n\n");
        for (at, label, outcome, note) in r.fixes {
            out.push_str(&format!(
                "- {} · {label}: **{outcome}**{}\n",
                at.format("%Y-%m-%d %H:%M"),
                if note.is_empty() {
                    String::new()
                } else {
                    format!(". {note}")
                }
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(check: &str, evidence: Vec<Evidence>, couldnt: Option<&str>) -> CheckRun {
        CheckRun {
            check: check.into(),
            title: check.into(),
            reads: String::new(),
            state: if couldnt.is_some() {
                State::Unknown
            } else {
                evidence.iter().map(|e| e.state).min().unwrap_or(State::Ok)
            },
            evidence,
            couldnt: couldnt.map(String::from),
            raw: String::new(),
            ms: 0,
        }
    }

    #[test]
    fn the_first_problem_is_the_cause_and_unknowns_are_listed() {
        let p = problem("no_sound").unwrap();
        let d = finish(
            p,
            vec![
                run(
                    "services",
                    vec![Evidence::new(
                        "service:Audiosrv",
                        State::Problem,
                        "Windows Audio isn't running",
                        "",
                    )
                    .fix("start_service", "Audiosrv")],
                    None,
                ),
                run(
                    "devices",
                    vec![],
                    Some("It didn't finish in 30 seconds, so Forge stopped it."),
                ),
            ],
            Utc::now(),
            "your words",
            "no sound",
        );
        assert_eq!(d.cause.as_deref(), Some("Windows Audio isn't running"));
        assert_eq!(d.state(), State::Problem);
        assert_eq!(d.unknown.len(), 1);
        let t = as_text(&d);
        assert!(t.contains("Likely cause: Windows Audio"));
        assert!(t.contains("not counted as fine"));
        assert!(t.contains("Forge can fix this"));
        assert!(d.find("service:Audiosrv").is_some());
    }

    #[test]
    fn a_check_that_couldnt_run_is_never_fine() {
        let d = finish(
            problem("printer").unwrap(),
            vec![run("printers", vec![], Some("It failed."))],
            Utc::now(),
            "",
            "",
        );
        assert_eq!(d.state(), State::Unknown);
        assert!(d.cause.is_none());
    }

    #[test]
    fn every_picture_part_checks_a_real_problem() {
        for (_, _, p) in PARTS {
            assert!(problem(p).is_some(), "{p}");
        }
    }

    #[test]
    fn the_report_hides_who_you_are() {
        let d = finish(
            problem("disk_full").unwrap(),
            vec![run(
                "disk_space",
                vec![Evidence::new(
                    "disk:C:",
                    State::Problem,
                    "C: is full",
                    "Big folder C:\\Users\\Sam\\Downloads",
                )],
                None,
            )],
            Utc::now(),
            "",
            "",
        );
        let text = report(&ReportParts {
            version: "1.12.0",
            diagnosis: Some(&d),
            checkup: &[],
            checkup_unknown: &["TRIM: Access is denied.".into()],
            fixes: &[],
        });
        let text = redact(&text, &[("C:\\Users\\Sam".into(), "%USERPROFILE%".into())]);
        assert!(text.contains("%USERPROFILE%\\Downloads"));
        assert!(!text.contains("Sam"));
        assert!(text.contains("Couldn't check: TRIM"));
    }
}
