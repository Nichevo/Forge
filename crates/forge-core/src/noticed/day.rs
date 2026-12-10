//! Watch my day: once a minute, the program in front and its window title,
//! kept on this PC for a week. Every half hour a small local model reads
//! that, the files that changed in your project and watched folders, and
//! your commits, and writes a line about the half hour with one
//! suggestion at most. The next night's look turns the day into a short
//! note on the Noticed page.
//!
//! Off until you turn it on. No screenshots and no keystrokes, ever.
//! Programs on the skip list are not written down at all, and window
//! titles can be left out. It pauses for full-screen games, and you can
//! pause it or forget today's log from the Noticed page.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{Candidate, Checked, Settings};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DaySettings {
    /// Minutes between summaries.
    pub every_minutes: u32,
    /// Days the raw log is kept.
    pub keep_days: u32,
    /// Programs never written down (password managers by default).
    pub skip_apps: Vec<String>,
    /// Folders whose changes are not looked at.
    pub skip_folders: Vec<String>,
    /// Keep window titles. Off: only the program's name.
    pub titles: bool,
    /// Paused until then.
    pub paused_until: Option<DateTime<Utc>>,
    /// Small local model for the summaries. Unset: the smallest one.
    pub model: Option<String>,
}

impl Default for DaySettings {
    fn default() -> Self {
        Self {
            every_minutes: 30,
            keep_days: 7,
            skip_apps: vec![
                "KeePass.exe".into(),
                "KeePassXC.exe".into(),
                "1Password.exe".into(),
                "Bitwarden.exe".into(),
            ],
            skip_folders: Vec::new(),
            titles: true,
            paused_until: None,
            model: None,
        }
    }
}

impl DaySettings {
    pub fn paused(&self, now: DateTime<Utc>) -> bool {
        self.paused_until.is_some_and(|p| p > now)
    }

    /// True for programs on the skip list, with or without `.exe`.
    pub fn skips(&self, app: &str) -> bool {
        let base = |s: &str| s.trim().to_lowercase().trim_end_matches(".exe").to_string();
        let app = base(app);
        self.skip_apps.iter().any(|s| base(s) == app)
    }
}

/// One look at the screen's front window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub at: DateTime<Utc>,
    pub app: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// What a half hour's summary said.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub at: DateTime<Utc>,
    pub from: DateTime<Utc>,
    /// Program → minutes in front.
    pub apps: Vec<(String, u32)>,
    pub note: String,
    #[serde(default)]
    pub suggestion: Option<Suggestion>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Suggestion {
    pub title: String,
    pub fix: String,
}

fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("noticed").join("day")
}

fn file(data_dir: &Path, date: NaiveDate, what: &str) -> PathBuf {
    dir(data_dir).join(format!("{date}.{what}.jsonl"))
}

/// The program in front and its window title. Windows only.
#[cfg(windows)]
pub fn foreground() -> Option<(String, String)> {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> *mut c_void;
        fn GetWindowTextW(hwnd: *mut c_void, text: *mut u16, max: i32) -> i32;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn QueryFullProcessImageNameW(
            process: *mut c_void,
            flags: u32,
            name: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    // SAFETY: plain Win32 calls with buffers of the size passed; the
    // process handle is closed before returning.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        let title = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut name = [0u16; 1024];
        let mut size = name.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, name.as_mut_ptr(), &mut size);
        CloseHandle(process);
        if ok == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&name[..size as usize]);
        let exe = Path::new(&path)
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or(path);
        Some((exe, title))
    }
}

#[cfg(not(windows))]
pub fn foreground() -> Option<(String, String)> {
    None
}

fn append(path: &Path, line: &Value) -> Result<()> {
    std::fs::create_dir_all(path.parent().expect("has a parent"))?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(f, "{line}")?;
    Ok(())
}

fn read_lines<T: for<'a> Deserialize<'a>>(path: &Path) -> Vec<T> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// Write down what is in front now, unless it is on the skip list. Old
/// days are removed.
pub fn record(
    data_dir: &Path,
    s: &DaySettings,
    app: &str,
    title: &str,
    now: DateTime<Utc>,
    zone: Tz,
) -> Result<bool> {
    if s.paused(now) || app.trim().is_empty() || s.skips(app) {
        return Ok(false);
    }
    let sample = Sample {
        at: now,
        app: app.to_string(),
        title: (s.titles && !title.trim().is_empty())
            .then(|| title.trim().chars().take(160).collect()),
    };
    let date = now.with_timezone(&zone).date_naive();
    append(
        &file(data_dir, date, "log"),
        &serde_json::to_value(&sample)?,
    )?;
    forget_older(data_dir, date - Duration::days(i64::from(s.keep_days)));
    Ok(true)
}

fn forget_older(data_dir: &Path, oldest: NaiveDate) {
    let Ok(read) = std::fs::read_dir(dir(data_dir)) else {
        return;
    };
    for e in read.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let date = name
            .split('.')
            .next()
            .and_then(|d| d.parse::<NaiveDate>().ok());
        if date.is_some_and(|d| d < oldest) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Remove today's log and notes.
pub fn forget_today(data_dir: &Path, now: DateTime<Utc>, zone: Tz) -> Result<()> {
    let date = now.with_timezone(&zone).date_naive();
    for what in ["log", "notes"] {
        let p = file(data_dir, date, what);
        if p.exists() {
            std::fs::remove_file(p)?;
        }
    }
    Ok(())
}

pub fn samples(data_dir: &Path, date: NaiveDate) -> Vec<Sample> {
    read_lines(&file(data_dir, date, "log"))
}

pub fn notes(data_dir: &Path, date: NaiveDate) -> Vec<Note> {
    read_lines(&file(data_dir, date, "notes"))
}

/// Minutes each program was in front, most first. Each sample stands for
/// the time until the next one, up to five minutes.
pub fn minutes_by_app(samples: &[Sample]) -> Vec<(String, u32)> {
    let mut secs: BTreeMap<String, i64> = BTreeMap::new();
    for (i, s) in samples.iter().enumerate() {
        let span = samples
            .get(i + 1)
            .map(|n| (n.at - s.at).num_seconds())
            .unwrap_or(60)
            .clamp(0, 300);
        *secs.entry(s.app.clone()).or_insert(0) += span;
    }
    let mut out: Vec<(String, u32)> = secs
        .into_iter()
        .map(|(a, s)| (a, ((s + 30) / 60) as u32))
        .filter(|(_, m)| *m > 0)
        .collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

/// Times you went from one program to another.
pub fn switches(samples: &[Sample]) -> usize {
    samples.windows(2).filter(|w| w[0].app != w[1].app).count()
}

/// Files changed since `since` in these folders, a few levels down,
/// leaving out build folders and the skip list.
pub fn changed_files(folders: &[PathBuf], skip: &[String], since: DateTime<Utc>) -> Vec<String> {
    const SKIP: [&str; 8] = [
        ".git",
        "target",
        "node_modules",
        ".venv",
        "__pycache__",
        "dist",
        "build",
        ".forge",
    ];
    let skip: Vec<String> = skip.iter().map(|s| s.to_lowercase()).collect();
    let mut out = Vec::new();
    let mut stack: Vec<(PathBuf, u32)> = folders.iter().map(|f| (f.clone(), 0)).collect();
    let mut looked = 0;
    while let Some((d, depth)) = stack.pop() {
        if skip
            .iter()
            .any(|s| d.to_string_lossy().to_lowercase().starts_with(s))
        {
            continue;
        }
        let Ok(read) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in read.flatten() {
            looked += 1;
            if looked > 5000 || out.len() >= 50 {
                return out;
            }
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                if depth < 3 && !SKIP.contains(&name.as_str()) && !name.starts_with('.') {
                    stack.push((e.path(), depth + 1));
                }
            } else if m.modified().is_ok_and(|t| DateTime::<Utc>::from(t) > since) {
                out.push(e.path().display().to_string());
            }
        }
    }
    out
}

/// Your commits since `since` in these git folders.
pub fn commits(roots: &[PathBuf], since: DateTime<Utc>) -> Vec<String> {
    let mut out = Vec::new();
    for r in roots {
        if !r.join(".git").exists() {
            continue;
        }
        let since_arg = format!("--since={}", since.to_rfc3339());
        if let Some(log) = super::git(
            r,
            &["log", "--all", "--oneline", "--no-decorate", &since_arg],
        ) {
            let name = r
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            out.extend(log.lines().take(10).map(|l| format!("{name}: {l}")));
        }
    }
    out
}

/// What the model reads about a half hour.
pub fn describe(samples: &[Sample], files: &[String], commits: &[String]) -> String {
    let mut s = String::new();
    let apps = minutes_by_app(samples);
    s.push_str("Programs in front (minutes):\n");
    for (a, m) in apps.iter().take(8) {
        s.push_str(&format!("- {a}: {m}\n"));
    }
    s.push_str(&format!(
        "Switched between programs {} times.\n",
        switches(samples)
    ));
    let mut titles: Vec<&str> = samples.iter().filter_map(|x| x.title.as_deref()).collect();
    titles.dedup();
    if !titles.is_empty() {
        s.push_str("Window titles, in order:\n");
        for t in titles.iter().take(25) {
            s.push_str(&format!("- {t}\n"));
        }
    }
    if !files.is_empty() {
        s.push_str("Files changed:\n");
        for f in files.iter().take(20) {
            s.push_str(&format!("- {f}\n"));
        }
    }
    if !commits.is_empty() {
        s.push_str("Commits:\n");
        for c in commits.iter().take(10) {
            s.push_str(&format!("- {c}\n"));
        }
    }
    s
}

/// Ask a small local model for a line about the half hour and one thing
/// Forge could take off your hands, if there is one.
pub async fn advise(
    backend: &crate::backend::Backend,
    model: &str,
    about: &str,
) -> Result<(String, Option<Suggestion>)> {
    let prompt = format!(
        "This is what a person did on their PC in the last half hour.\n\n{about}\nForge is an assistant on their PC that runs tasks with local AI models: research, writing, code changes on a branch, sorting files, summaries, schedules.\n\nWrite one short, friendly sentence about the half hour. Then, only if there is clearly something repetitive, stuck or tedious Forge could do for them, suggest one task. Most half hours need no task.\n\nReply with JSON only: {{\"note\": \"...\", \"task\": null}} or {{\"note\": \"...\", \"task\": {{\"title\": \"short title\", \"spec\": \"what the task should do\"}}}}"
    );
    let reply = backend
        .chat(
            model,
            &[
                crate::chat::ChatMessage::system(
                    "You help a person get more done. Be brief. Reply with JSON only.".to_string(),
                ),
                crate::chat::ChatMessage::user(prompt),
            ],
            &[],
            &crate::chat::ChatOptions {
                num_ctx: Some(4096),
                temperature: Some(0.2),
                ..Default::default()
            },
            |_| {},
        )
        .await?;
    let v = super::json_in(&reply.content)?;
    let note = v
        .get("note")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .chars()
        .take(300)
        .collect();
    let task = v.get("task").and_then(|t| {
        let title = t.get("title")?.as_str()?.trim();
        let spec = t.get("spec")?.as_str()?.trim();
        (!title.is_empty() && !spec.is_empty()).then(|| Suggestion {
            title: title.chars().take(120).collect(),
            fix: spec.to_string(),
        })
    });
    Ok((note, task))
}

/// Keep a half hour's note.
pub fn save_note(data_dir: &Path, note: &Note, zone: Tz) -> Result<()> {
    let date = note.at.with_timezone(&zone).date_naive();
    append(&file(data_dir, date, "notes"), &serde_json::to_value(note)?)
}

/// When the last half-hour note was written today.
pub fn last_note_at(data_dir: &Path, now: DateTime<Utc>, zone: Tz) -> Option<DateTime<Utc>> {
    notes(data_dir, now.with_timezone(&zone).date_naive())
        .last()
        .map(|n| n.at)
}

/// Yesterday in a few lines, for the night's look.
pub fn note_for_yesterday(
    data_dir: &Path,
    _s: &Settings,
    now: DateTime<Utc>,
    zone: Tz,
) -> Result<(Vec<Candidate>, Checked)> {
    let mut checked = Checked::new("day");
    let yesterday = now.with_timezone(&zone).date_naive() - Duration::days(1);
    let list = samples(data_dir, yesterday);
    let halves = notes(data_dir, yesterday);
    checked.looked_at.push(format!(
        "{} minute samples and {} half-hour notes from {}",
        list.len(),
        halves.len(),
        yesterday.format("%a %-d %b")
    ));
    if list.len() < 30 {
        return Ok((Vec::new(), checked));
    }
    let apps = minutes_by_app(&list);
    let total: u32 = apps.iter().map(|a| a.1).sum();
    let top: Vec<String> = apps
        .iter()
        .take(4)
        .map(|(a, m)| format!("{} {}", a.trim_end_matches(".exe"), hours(*m)))
        .collect();
    let mut detail = format!("{} at the PC: {}.", hours(total), top.join(", "));
    let lines = distinct_notes(halves.iter().map(|n| n.note.as_str()), 3);
    if !lines.is_empty() {
        detail.push('\n');
        detail.push_str(&lines.join("\n"));
    }
    let out = vec![Candidate {
        key: format!("day:note:{yesterday}"),
        source: "day".into(),
        kind: "day-note".into(),
        title: format!("Your day, {}", yesterday.format("%A")),
        detail,
        link: Some("#/noticed".into()),
        weight: 0.5,
        evidence: vec![super::Evidence::new(format!(
            "{} minute samples and {} half-hour notes from {}, kept on this PC",
            list.len(),
            halves.len(),
            yesterday.format("%a %-d %b")
        ))],
        outcome: "Nothing to run: a summary of yesterday from what was in front of you. Got it puts it away; the next day's summary replaces it.".into(),
        ..Default::default()
    }];
    checked.found = 1;
    Ok((out, checked))
}

/// The latest few half-hour notes that say something different. A long
/// stretch in one program gives near-identical notes ("a solid half hour
/// focused in Claude" three times over), so a note that mostly repeats one
/// already picked is left out. Oldest first.
fn distinct_notes<'a>(
    notes: impl DoubleEndedIterator<Item = &'a str>,
    most: usize,
) -> Vec<&'a str> {
    fn words(s: &str) -> std::collections::HashSet<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 3)
            .map(str::to_lowercase)
            .collect()
    }
    // Checked against every newer note, left out ones included, so a run
    // of slowly drifting notes counts as one.
    let mut seen: Vec<std::collections::HashSet<String>> = Vec::new();
    let mut kept: Vec<&str> = Vec::new();
    for n in notes.rev().map(str::trim).filter(|n| !n.is_empty()) {
        if kept.len() >= most {
            break;
        }
        let w = words(n);
        let repeats = seen.iter().any(|k| {
            let shared = w.intersection(k).count();
            let smaller = w.len().min(k.len()).max(1);
            shared * 2 >= smaller
        });
        if !repeats {
            kept.push(n);
        }
        seen.push(w);
    }
    kept.reverse();
    kept
}

fn hours(minutes: u32) -> String {
    if minutes < 60 {
        format!("{minutes} min")
    } else {
        format!("{} h {} min", minutes / 60, minutes % 60)
    }
}

/// Today so far, for the Noticed page.
pub fn today(data_dir: &Path, s: &DaySettings, now: DateTime<Utc>, zone: Tz) -> Value {
    let date = now.with_timezone(&zone).date_naive();
    let list = samples(data_dir, date);
    let apps: Vec<Value> = minutes_by_app(&list)
        .into_iter()
        .take(6)
        .map(|(a, m)| json!({"app": a, "minutes": m}))
        .collect();
    let notes: Vec<Value> = notes(data_dir, date)
        .into_iter()
        .rev()
        .take(6)
        .map(|n| json!({"at": n.at, "note": n.note, "suggestion": n.suggestion}))
        .collect();
    json!({
        "samples": list.len(),
        "apps": apps,
        "notes": notes,
        "paused_until": s.paused_until.filter(|p| *p > now),
        "supported": cfg!(windows),
    })
}

/// A suggestion from a half hour, as something to show.
pub fn candidate(s: &Suggestion, at: DateTime<Utc>) -> Candidate {
    Candidate {
        key: format!("day:tip:{}", super::short_key(&s.title.to_lowercase())),
        source: "day".into(),
        kind: "day-tip".into(),
        title: s.title.clone(),
        detail: format!("From watching your day, {}.", at.format("%H:%M UTC")),
        fix: s.fix.clone(),
        weight: 0.5,
        evidence: vec![super::Evidence::new(
            "A small local model's suggestion from the half hour of programs and window titles before it",
        )
        .at(at)],
        outcome: if s.fix.trim().is_empty() {
            String::new()
        } else {
            "Starts a task that does what the title suggests. Edit first shows its exact instructions and lets you change them.".into()
        },
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(at: DateTime<Utc>, app: &str, title: &str) -> Sample {
        Sample {
            at,
            app: app.into(),
            title: Some(title.into()),
        }
    }

    #[test]
    fn day_summary_leaves_out_repeated_notes() {
        let notes = [
            "Mostly reading mail and sorting files in Explorer.",
            "Spent a solid half hour focused in Claude \u{2014} looks like a good stretch of deep work or conversation.",
            "You spent the whole half hour focused in Claude, no switching around \u{2014} looks like a solid stretch of work or conversation.",
            "",
            "Spent the whole half hour focused in Claude, likely working through a conversation or project \u{2014} nice steady focus.",
        ];
        let kept = distinct_notes(notes.iter().copied(), 3);
        assert_eq!(kept.len(), 2, "{kept:?}");
        assert!(kept[0].starts_with("Mostly reading"));
        assert!(kept[1].contains("nice steady focus"));
    }

    #[test]
    fn minutes_and_switches_add_up() {
        let t0 = Utc::now();
        let m = |n: i64| t0 + Duration::minutes(n);
        let list = vec![
            sample(m(0), "Code.exe", "main.rs"),
            sample(m(1), "Code.exe", "main.rs"),
            sample(m(2), "chrome.exe", "Docs"),
            sample(m(3), "Code.exe", "lib.rs"),
            // A gap while away counts as five minutes at most.
            sample(m(30), "chrome.exe", "Mail"),
        ];
        assert_eq!(switches(&list), 3);
        let by = minutes_by_app(&list);
        assert_eq!(by[0], ("Code.exe".to_string(), 7));
        assert_eq!(by[1], ("chrome.exe".to_string(), 2));
        let text = describe(
            &list,
            &["D:\\Code\\a.rs".into()],
            &["forge: abc Fix".into()],
        );
        assert!(text.contains("Code.exe: 7"));
        assert!(text.contains("Switched between programs 3 times"));
        assert!(text.contains("a.rs") && text.contains("abc Fix"));
    }

    #[test]
    fn skipped_programs_and_titles_are_never_written() {
        let dir = std::env::temp_dir().join(format!("forge-day-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = DaySettings::default();
        let now = Utc::now();
        assert!(!record(&dir, &s, "keepass", "Passwords", now, Tz::UTC).unwrap());
        assert!(record(&dir, &s, "Code.exe", "secret plan.md", now, Tz::UTC).unwrap());
        s.titles = false;
        assert!(record(&dir, &s, "Code.exe", "secret plan.md", now, Tz::UTC).unwrap());
        s.paused_until = Some(now + Duration::hours(1));
        assert!(!record(&dir, &s, "Code.exe", "x", now, Tz::UTC).unwrap());
        let list = samples(&dir, now.date_naive());
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].title.as_deref(), Some("secret plan.md"));
        assert_eq!(list[1].title, None);
        assert!(
            !std::fs::read_to_string(file(&dir, now.date_naive(), "log"))
                .unwrap()
                .contains("Passwords")
        );
        // A week-old log goes when a new sample is written.
        let old = file(&dir, now.date_naive() - Duration::days(9), "log");
        std::fs::write(&old, "{}\n").unwrap();
        s.paused_until = None;
        record(&dir, &s, "Code.exe", "", now, Tz::UTC).unwrap();
        assert!(!old.exists());
        forget_today(&dir, now, Tz::UTC).unwrap();
        assert!(samples(&dir, now.date_naive()).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn yesterday_becomes_a_short_note() {
        let dir = std::env::temp_dir().join(format!("forge-day-note-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = Settings::default();
        let now = Utc::now();
        let y = now - Duration::days(1);
        let start = y.date_naive().and_hms_opt(9, 0, 0).unwrap().and_utc();
        for n in 0..90 {
            let app = if n < 60 { "Code.exe" } else { "chrome.exe" };
            let sm = sample(start + Duration::minutes(n), app, "x");
            append(
                &file(&dir, y.date_naive(), "log"),
                &serde_json::to_value(&sm).unwrap(),
            )
            .unwrap();
        }
        save_note(
            &dir,
            &Note {
                at: start + Duration::minutes(30),
                from: start,
                apps: vec![],
                note: "Deep in the budget tool's tests.".into(),
                suggestion: None,
            },
            Tz::UTC,
        )
        .unwrap();
        let (found, _) = note_for_yesterday(&dir, &s, now, Tz::UTC).unwrap();
        assert_eq!(found.len(), 1);
        assert!(
            found[0]
                .detail
                .starts_with("1 h 30 min at the PC: Code 1 h 0 min"),
            "{}",
            found[0].detail
        );
        assert!(found[0].detail.contains("budget tool"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn changed_files_skip_build_folders() {
        let dir = std::env::temp_dir().join(format!("forge-day-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(dir.join("src").join("a.rs"), "x").unwrap();
        std::fs::write(dir.join("target").join("b.o"), "x").unwrap();
        let files = changed_files(
            std::slice::from_ref(&dir),
            &[],
            Utc::now() - Duration::minutes(5),
        );
        assert_eq!(files.len(), 1);
        assert!(files[0].ends_with("a.rs"));
        let none = changed_files(
            std::slice::from_ref(&dir),
            &[dir.display().to_string()],
            Utc::now() - Duration::minutes(5),
        );
        assert!(none.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
