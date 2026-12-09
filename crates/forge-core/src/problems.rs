//! The failure log: every task failure and every error inside the service,
//! with its cause, the full chain of errors behind it, and what was going on
//! at the time (task, model, backend, how busy the PC was). Crashes of the
//! service leave a file in `crashes/` that is added to the log on the next
//! start.
//!
//! `diagnostics()` gathers all of it into one text you can paste into an
//! issue or a chat, with secrets, your user name and your home folder taken
//! out.

use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::{json, Value};

use crate::secrets::Secrets;
use crate::store::{RunStatus, Store};

/// How bad a problem is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Error,
    Warning,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warning => "warning",
        }
    }

    pub fn parse(s: &str) -> Self {
        if s == "warning" {
            Level::Warning
        } else {
            Level::Error
        }
    }
}

/// A problem to record.
#[derive(Debug, Clone)]
pub struct NewProblem {
    pub level: Level,
    /// Where it happened: "task", "queue", "schedules", "crash", "service"…
    pub source: String,
    pub task_id: Option<i64>,
    pub run_id: Option<i64>,
    /// One line: what went wrong.
    pub summary: String,
    /// The chain of causes, one per line, outermost first.
    pub detail: String,
    /// What was going on: model, backend, the PC's reading, and so on.
    pub context: Value,
}

impl NewProblem {
    pub fn new(level: Level, source: &str, summary: impl Into<String>) -> Self {
        Self {
            level,
            source: source.into(),
            task_id: None,
            run_id: None,
            summary: summary.into(),
            detail: String::new(),
            context: json!({}),
        }
    }

    /// A problem from an error, keeping every cause in its chain.
    pub fn from_error(source: &str, e: &anyhow::Error) -> Self {
        let mut p = Self::new(Level::Error, source, e.to_string());
        p.detail = chain(e);
        p
    }

    pub fn task(mut self, task_id: i64, run_id: Option<i64>) -> Self {
        self.task_id = Some(task_id);
        self.run_id = run_id;
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    pub fn context(mut self, context: Value) -> Self {
        self.context = context;
        self
    }
}

/// An error's chain of causes, numbered, outermost first.
pub fn chain(e: &anyhow::Error) -> String {
    e.chain()
        .enumerate()
        .map(|(i, c)| {
            if i == 0 {
                format!("{c}")
            } else {
                format!("  caused by: {c}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A recorded problem.
#[derive(Debug, Clone, Serialize)]
pub struct Problem {
    pub id: i64,
    pub first_at: DateTime<Utc>,
    pub last_at: DateTime<Utc>,
    /// How many times it happened; repeats within an hour are counted, not
    /// listed again.
    pub count: i64,
    pub level: Level,
    pub source: String,
    pub task_id: Option<i64>,
    pub run_id: Option<i64>,
    pub summary: String,
    pub detail: String,
    pub context: Value,
    pub seen: bool,
}

/// Record a problem. Secrets are taken out before it is stored, and the
/// same problem again within the hour only raises its count.
pub fn record(store: &Store, secrets: &Secrets, mut p: NewProblem) -> Result<i64> {
    p.summary = secrets.redact(&p.summary);
    p.summary = crate::tools::truncate_middle(p.summary.trim(), 500);
    p.detail = secrets.redact(&p.detail);
    p.detail = crate::tools::truncate_middle(&p.detail, 20_000);
    p.context =
        serde_json::from_str(&secrets.redact(&p.context.to_string())).unwrap_or_else(|_| json!({}));
    store.add_problem(&p)
}

/// Record a problem, and print it to the service's log, ignoring any error
/// doing so: logging a failure must never cause another.
pub fn log(store: Option<&Store>, secrets: &Secrets, p: NewProblem) {
    crate::log_err!(
        "{} [{}] {}{}",
        p.level.as_str(),
        p.source,
        secrets.redact(&p.summary),
        if p.detail.is_empty() || p.detail == p.summary {
            String::new()
        } else {
            format!("\n{}", secrets.redact(&p.detail))
        }
    );
    if let Some(store) = store {
        if let Err(e) = record(store, secrets, p) {
            crate::log_err!("could not record the problem: {e:#}");
        }
    }
}

// ---------------------------------------------------------------------------
// Crashes

const CRASH_PREFIX: &str = "crash-";
const RECORDED: &str = ".recorded.txt";

pub fn crash_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("crashes")
}

/// Write a file to `crashes/` whenever a part of the service panics, with
/// what happened, where, and the backtrace. The service keeps running if the
/// panic was in one task; the file is added to the failure log on the next
/// start, or straight away by `import_crashes`.
pub fn install_panic_hook(data_dir: &Path) {
    let dir = crash_dir(data_dir);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let at = Utc::now();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "a panic with no message".into());
        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_default();
        let thread = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string();
        let text = format!(
            "Forge {} crashed at {}\n\
             What: {message}\n\
             Where: {location}\n\
             Thread: {thread}\n\
             System: {} {}\n\n\
             Backtrace:\n{}\n",
            crate::update::CURRENT_VERSION,
            at.to_rfc3339(),
            std::env::consts::OS,
            std::env::consts::ARCH,
            std::backtrace::Backtrace::force_capture()
        );
        let _ = std::fs::create_dir_all(&dir);
        let name = format!(
            "{CRASH_PREFIX}{}-{}.txt",
            at.format("%Y%m%d-%H%M%S%.3f"),
            std::process::id()
        );
        let _ = std::fs::write(dir.join(&name), &text);
        crate::log_err!("Forge crashed: {message} at {location} (saved as {name})");
        previous(info);
    }));
}

/// Add crash files not yet in the failure log, and mark them recorded.
/// Returns how many were added.
pub fn import_crashes(store: &Store, secrets: &Secrets, data_dir: &Path) -> Result<usize> {
    let dir = crash_dir(data_dir);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(0);
    };
    let mut added = 0;
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        if !name.starts_with(CRASH_PREFIX) || name.ends_with(RECORDED) {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let what = text
            .lines()
            .find_map(|l| l.strip_prefix("What: "))
            .unwrap_or("unknown");
        let p = NewProblem::new(
            Level::Error,
            "crash",
            format!("The service crashed: {what}"),
        )
        .detail(text.clone())
        .context(json!({"file": name}));
        record(store, secrets, p)?;
        let done = dir.join(name.trim_end_matches(".txt").to_string() + RECORDED);
        let _ = std::fs::rename(&path, done);
        added += 1;
    }
    // Keep the last 50 crash files.
    let mut kept: Vec<PathBuf> = std::fs::read_dir(&dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(RECORDED))
        })
        .collect();
    kept.sort();
    while kept.len() > 50 {
        let _ = std::fs::remove_file(kept.remove(0));
    }
    Ok(added)
}

/// The marker the service leaves while it runs. Finding it at start means
/// the last run ended without shutting down: it was killed, crashed hard, or
/// the PC lost power. It holds the service's process id on its first line,
/// and `stopping` on a later line once a planned stop (an update, Quit, or
/// Ctrl+C) has begun.
pub fn running_marker(data_dir: &Path) -> PathBuf {
    data_dir.join("forged.running")
}

const STOPPING: &str = "stopping";

/// What the marker says: whose it is, and whether a planned stop began.
fn read_marker(data_dir: &Path) -> Option<(Option<u32>, bool)> {
    let text = std::fs::read_to_string(running_marker(data_dir)).ok()?;
    let mut lines = text.lines();
    let pid = lines.next().and_then(|l| l.trim().parse().ok());
    let stopping = lines.any(|l| l.trim() == STOPPING);
    Some((pid, stopping))
}

/// Note the service has started. Returns true if the last run did not shut
/// down cleanly. A run that was asked to stop counts as clean even if this
/// start came before it had quite finished (as during an update).
pub fn mark_started(data_dir: &Path) -> bool {
    let unclean = matches!(read_marker(data_dir), Some((_, false)));
    let _ = std::fs::write(
        running_marker(data_dir),
        format!("{}\n{}\n", std::process::id(), Utc::now().to_rfc3339()),
    );
    unclean
}

/// True if the PC started after the running marker was written: Windows
/// restarted, shut down or lost power while the service ran. Call it
/// before [`mark_started`], which writes a fresh marker.
pub fn pc_restarted_since_marker(data_dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(running_marker(data_dir)) else {
        return false;
    };
    let Some(written) = text
        .lines()
        .find_map(|l| chrono::DateTime::parse_from_rfc3339(l.trim()).ok())
    else {
        return false;
    };
    let boot = sysinfo::System::boot_time() as i64;
    boot > 0 && written.timestamp() < boot
}

/// Note that a planned stop has begun, so the next start does not report it
/// as a crash even if this process is slow to finish.
pub fn mark_stopping(data_dir: &Path) {
    if !is_ours(data_dir) {
        return;
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .append(true)
        .open(running_marker(data_dir))
    {
        let _ = writeln!(f, "{STOPPING}");
    }
}

/// Remove the marker, unless a newer service has already taken it over.
pub fn mark_stopped(data_dir: &Path) {
    if is_ours(data_dir) {
        let _ = std::fs::remove_file(running_marker(data_dir));
    }
}

fn is_ours(data_dir: &Path) -> bool {
    match read_marker(data_dir) {
        Some((Some(pid), _)) => pid == std::process::id(),
        // An old-style marker (just a time) or none: treat it as ours.
        _ => true,
    }
}

/// The service process named in the running marker, if it is still alive:
/// its id, when its marker names one and a `forged` program has that id.
pub fn marked_service_alive(data_dir: &Path) -> Option<u32> {
    use sysinfo::{Pid, ProcessesToUpdate, System};
    let (Some(pid), _) = read_marker(data_dir)? else {
        return None;
    };
    let mut sys = System::new();
    let p = Pid::from_u32(pid);
    sys.refresh_processes(ProcessesToUpdate::Some(&[p]), true);
    let proc = sys.process(p)?;
    proc.name()
        .to_string_lossy()
        .to_ascii_lowercase()
        .starts_with("forged")
        .then_some(pid)
}

/// End a service that is running but no longer answers, so a fresh one can
/// take its port, and say so in its log. True if it was ended.
pub fn end_stuck_service(data_dir: &Path, pid: u32, why: &str) -> bool {
    use sysinfo::{Pid, ProcessesToUpdate, System};
    let mut sys = System::new();
    let p = Pid::from_u32(pid);
    sys.refresh_processes(ProcessesToUpdate::Some(&[p]), true);
    let Some(proc) = sys.process(p) else {
        return true;
    };
    if !proc.kill() {
        return false;
    }
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        sys.refresh_processes(ProcessesToUpdate::Some(&[p]), true);
        if sys.process(p).is_none() {
            break;
        }
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join("forged.log"))
    {
        let _ = writeln!(
            f,
            "{} error: the background service (process {pid}) {why}; Forge ended it and started a new one",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S %:z")
        );
    }
    sys.process(p).is_none()
}

/// True once the service has finished stopping: its marker is gone.
pub fn service_stopped(data_dir: &Path) -> bool {
    !running_marker(data_dir).exists()
}

// ---------------------------------------------------------------------------
// Diagnostics

/// Take out what identifies you: secrets and key-shaped text, your home
/// folder and user name, and email addresses.
pub fn redact(text: &str, secrets: &Secrets) -> String {
    let mut out = secrets.redact(text);
    for home in home_dirs() {
        out = replace_ignore_case(&out, &home, "~");
    }
    if let Some(user) = user_name() {
        if user.len() >= 3 {
            out = replace_word_ignore_case(&out, &user, "[user]");
        }
    }
    email_re().replace_all(&out, "[email]").into_owned()
}

fn email_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}").expect("email regex")
    })
}

/// Your home folder, written with either kind of slash.
fn home_dirs() -> Vec<String> {
    let mut out = Vec::new();
    for var in ["USERPROFILE", "HOME"] {
        if let Ok(h) = std::env::var(var) {
            let h = h.trim_end_matches(['/', '\\']).to_string();
            if h.len() > 3 {
                out.push(h.replace('/', "\\"));
                out.push(h.replace('\\', "/"));
                // As it appears inside JSON.
                out.push(h.replace('\\', "\\\\"));
            }
        }
    }
    out.sort_by_key(|h| std::cmp::Reverse(h.len()));
    out.dedup();
    out
}

fn user_name() -> Option<String> {
    ["USERNAME", "USER"]
        .iter()
        .find_map(|v| std::env::var(v).ok())
        .filter(|u| !u.is_empty() && u != "root")
}

fn replace_ignore_case(text: &str, find: &str, with: &str) -> String {
    let re = regex::RegexBuilder::new(&regex::escape(find))
        .case_insensitive(true)
        .build();
    match re {
        Ok(re) => re.replace_all(text, with).into_owned(),
        Err(_) => text.to_string(),
    }
}

fn replace_word_ignore_case(text: &str, find: &str, with: &str) -> String {
    let re = regex::RegexBuilder::new(&format!(r"\b{}\b", regex::escape(find)))
        .case_insensitive(true)
        .build();
    match re {
        Ok(re) => re.replace_all(text, with).into_owned(),
        Err(_) => text.to_string(),
    }
}

/// The last `lines` lines of a text file.
fn tail(path: &Path, lines: usize) -> Option<String> {
    let text = std::fs::read(path).ok()?;
    // Only the end of a large log is needed.
    let start = text.len().saturating_sub(lines * 400);
    let text = String::from_utf8_lossy(&text[start..]);
    let all: Vec<&str> = text.lines().collect();
    Some(all[all.len().saturating_sub(lines)..].join("\n"))
}

/// Everything useful for working out a problem, as one Markdown text with
/// secrets, your user name, your home folder and email addresses taken out.
/// `live` is what the service knows right now (running tasks, the latest
/// reading), or null from the command line.
pub fn diagnostics(store: &Store, env: &crate::runner::Env, live: Value) -> Result<String> {
    let mut out = String::new();
    let push = |out: &mut String, s: String| {
        out.push_str(&s);
        out.push('\n');
    };
    push(
        &mut out,
        format!(
            "# Forge diagnostics\n\nForge {} on {} {}, made {}.\n",
            crate::update::CURRENT_VERSION,
            std::env::consts::OS,
            std::env::consts::ARCH,
            Utc::now().to_rfc3339()
        ),
    );

    push(&mut out, "## Problems (newest first)\n".into());
    let problems = store.list_problems(50, true)?;
    if problems.is_empty() {
        push(&mut out, "None recorded.\n".into());
    }
    for p in &problems {
        push(
            &mut out,
            format!(
                "### #{} {} [{}] {}\n\n{}{}{}",
                p.id,
                p.level.as_str(),
                p.source,
                p.summary,
                if p.count > 1 {
                    format!(
                        "{} times, first {}, last {}\n",
                        p.count,
                        p.first_at.to_rfc3339(),
                        p.last_at.to_rfc3339()
                    )
                } else {
                    format!("At {}\n", p.last_at.to_rfc3339())
                },
                match (p.task_id, p.run_id) {
                    (Some(t), Some(r)) => format!("Task {t}, run {r}\n"),
                    (Some(t), None) => format!("Task {t}\n"),
                    _ => String::new(),
                },
                if p.detail.is_empty() {
                    String::new()
                } else {
                    format!("\n```\n{}\n```\n", p.detail)
                },
            ),
        );
        if p.context != json!({}) {
            push(
                &mut out,
                format!(
                    "Context:\n```json\n{}\n```\n",
                    serde_json::to_string_pretty(&p.context)?
                ),
            );
        }
    }

    push(&mut out, "## Recent runs\n".into());
    for r in store.list_runs(None)?.into_iter().take(20) {
        push(
            &mut out,
            format!(
                "- run {} task {} {} on {} {:?}{}",
                r.id,
                r.task_id,
                r.model,
                r.backend.as_deref().unwrap_or("-"),
                r.status,
                match (&r.error, r.status) {
                    (Some(e), RunStatus::Failed) =>
                        format!(": {}", crate::tools::truncate_middle(e, 300)),
                    _ => String::new(),
                }
            ),
        );
    }

    push(&mut out, "\n## Settings\n".into());
    push(
        &mut out,
        format!(
            "Backends:\n```json\n{}\n```\nLimits:\n```json\n{}\n```\nCloud:\n```json\n{}\n```\n",
            serde_json::to_string_pretty(&env.config.backends)?,
            serde_json::to_string_pretty(&env.config.limits)?,
            serde_json::to_string_pretty(&env.config.cloud)?,
        ),
    );

    if !live.is_null() {
        push(
            &mut out,
            format!(
                "## Now\n\n```json\n{}\n```\n",
                serde_json::to_string_pretty(&live)?
            ),
        );
    }

    let log = env.data_dir.join("forged.log");
    if let Some(t) = tail(&log, 200) {
        push(
            &mut out,
            format!("## Service log (last 200 lines)\n\n```\n{t}\n```"),
        );
    }
    Ok(redact(&out, &env.secrets))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;

    #[test]
    fn only_a_live_forged_counts_as_the_running_service() {
        let dir = std::env::temp_dir().join(format!("forge-marker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // No marker: nothing running.
        assert_eq!(marked_service_alive(&dir), None);
        // A marker naming this test program: alive, but not a forged.
        mark_started(&dir);
        assert_eq!(marked_service_alive(&dir), None);
        // A marker naming a process that is gone.
        std::fs::write(running_marker(&dir), "4294967000\n2026-12-09T00:00:00Z\n").unwrap();
        assert_eq!(marked_service_alive(&dir), None);
        // Ending a process that is gone is done already.
        assert!(end_stuck_service(&dir, 4_294_967_000, "test"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn problems_keep_their_cause_and_repeats_are_counted() {
        let store = Store::open_in_memory().unwrap();
        let secrets = Secrets::fixed(&[("anthropic", "sk-ant-api03-verysecretvalue")]);
        let e = Err::<(), _>(anyhow::anyhow!(
            "connection refused with key sk-ant-api03-verysecretvalue"
        ))
        .context("could not reach the model server")
        .unwrap_err();
        let p = NewProblem::from_error("task", &e)
            .task(4, Some(9))
            .context(json!({"model": "qwen3", "backend": "local"}));
        let id = record(&store, &secrets, p.clone()).unwrap();
        assert_eq!(record(&store, &secrets, p).unwrap(), id);
        let list = store.list_problems(10, true).unwrap();
        assert_eq!(list.len(), 1);
        let got = &list[0];
        assert_eq!(got.count, 2);
        assert_eq!(got.summary, "could not reach the model server");
        assert!(got.detail.contains("caused by: connection refused"));
        assert!(!got.detail.contains("verysecretvalue"), "{}", got.detail);
        assert_eq!(got.context["model"], "qwen3");
        assert_eq!(got.task_id, Some(4));

        assert_eq!(store.unseen_problems().unwrap(), 1);
        store.mark_problems_seen().unwrap();
        assert_eq!(store.unseen_problems().unwrap(), 0);
        // Once seen, the same problem is listed afresh.
        let again = NewProblem::new(Level::Error, "task", "could not reach the model server");
        assert_ne!(
            record(&store, &secrets, again.task(4, Some(9))).unwrap(),
            id
        );
    }

    #[test]
    fn crash_files_are_added_once() {
        let dir = std::env::temp_dir().join(format!("forge-crash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(crash_dir(&dir)).unwrap();
        std::fs::write(
            crash_dir(&dir).join("crash-20261130-010203.000-1.txt"),
            "Forge 0.4.0 crashed\nWhat: index out of bounds\nWhere: x.rs:1\n",
        )
        .unwrap();
        let store = Store::open_in_memory().unwrap();
        let secrets = Secrets::fixed(&[]);
        assert_eq!(import_crashes(&store, &secrets, &dir).unwrap(), 1);
        assert_eq!(import_crashes(&store, &secrets, &dir).unwrap(), 0);
        let p = &store.list_problems(10, true).unwrap()[0];
        assert_eq!(p.source, "crash");
        assert!(p.summary.contains("index out of bounds"));

        assert!(!mark_started(&dir));
        assert!(
            mark_started(&dir),
            "a second start without a stop is unclean"
        );
        mark_stopped(&dir);
        assert!(!mark_started(&dir));

        // A planned stop that has not finished yet (an update starting the
        // new service early) is not a crash.
        mark_stopping(&dir);
        assert!(!mark_started(&dir), "a planned stop is clean");
        assert!(mark_started(&dir), "but the new run's own marker is not");

        // A slow old service finishing late leaves the new run's marker.
        std::fs::write(running_marker(&dir), "4294967000\nstarted\n").unwrap();
        mark_stopped(&dir);
        mark_stopping(&dir);
        assert!(running_marker(&dir).exists());
        assert!(mark_started(&dir), "the other run's marker was left alone");
        // A marker from before the PC started: Windows restarted under it.
        assert!(!pc_restarted_since_marker(&dir), "this run's marker is new");
        std::fs::write(
            running_marker(&dir),
            "4294967000\n2001-01-01T00:00:00+00:00\n",
        )
        .unwrap();
        assert!(pc_restarted_since_marker(&dir));
        mark_started(&dir);
        mark_stopped(&dir);
        assert!(service_stopped(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn diagnostics_leave_out_secrets_names_and_home_folders() {
        let store = Store::open_in_memory().unwrap();
        let secrets = Secrets::fixed(&[("gemini", "AIzaSyD-very-secret-value-1234567890")]);
        let mut env = crate::runner::Env::ephemeral();
        env.secrets = std::sync::Arc::new(secrets);
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_default();
        let p = NewProblem::new(Level::Warning, "queue", "could not open a file")
            .detail(format!(
                "{home}/projects/x.txt not found; mail someone@example.com; key AIzaSyD-very-secret-value-1234567890"
            ));
        // Stored without the secret, before diagnostics redact again.
        record(&store, &env.secrets, p).unwrap();
        let d = diagnostics(&store, &env, json!({"running": []})).unwrap();
        assert!(d.contains("could not open a file"), "{d}");
        assert!(!d.contains("very-secret"), "{d}");
        assert!(!d.contains("someone@example.com"), "{d}");
        if home.len() > 3 {
            assert!(!d.contains(&home), "{d}");
            assert!(d.contains("~/projects/x.txt"), "{d}");
        }
    }
}
