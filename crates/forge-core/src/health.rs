//! The health report: a few plain numbers about how Forge is doing, this
//! week against last week and release against release, worked out from
//! what Forge already records (see `store/health.rs`). Also which tools and
//! pages get used, and a likely reason for the ones that don't.
//!
//! Every number here comes from the same counts, so the Health tab, the
//! `forge_health` MCP tool and "Copy for Claude" always agree.

use std::collections::BTreeMap;

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;

use crate::store::{RawHealth, RunFilter, Store, ToolCount};

/// One number on the report.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Number {
    pub key: &'static str,
    pub label: &'static str,
    pub value: Option<f64>,
    /// `%`, `min`, `h`, `$` or empty.
    pub unit: &'static str,
    /// Whether a rise is good news.
    pub higher_is_better: bool,
    /// What it is out of, in words ("of 23 checked").
    pub of: String,
}

/// The numbers for one span of time or one release.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Snapshot {
    pub label: String,
    pub runs: i64,
    pub numbers: Vec<Number>,
}

fn pct(a: i64, b: i64) -> Option<f64> {
    (b > 0).then(|| (a as f64 * 1000.0 / b as f64).round() / 10.0)
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

fn median(v: &[f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    let mut v = v.to_vec();
    v.sort_by(|a, b| a.total_cmp(b));
    let m = v.len() / 2;
    Some(if v.len() & 1 == 0 {
        (v[m - 1] + v[m]) / 2.0
    } else {
        v[m]
    })
}

/// The numbers from the raw counts.
pub fn numbers(r: &RawHealth) -> Vec<Number> {
    let n = |key, label, value, unit, higher_is_better, of: String| Number {
        key,
        label,
        value,
        unit,
        higher_is_better,
        of,
    };
    vec![
        n(
            "done",
            "Runs that finished the work",
            pct(r.done, r.runs),
            "%",
            true,
            format!("of {} runs", r.runs),
        ),
        n(
            "checked_pass",
            "Checked pass rate",
            pct(r.check_passed, r.checked),
            "%",
            true,
            format!("of {} checked", r.checked),
        ),
        n(
            "checked_share",
            "Runs with a check",
            pct(r.checked, r.runs),
            "%",
            true,
            format!("of {} runs", r.runs),
        ),
        n(
            "grade",
            "Average review score",
            r.avg_grade.map(round1),
            "",
            true,
            format!("{} scored", r.graded),
        ),
        n(
            "handed_back",
            "Handed back",
            pct(r.handed_back, r.runs),
            "%",
            false,
            format!("{} runs", r.handed_back),
        ),
        n(
            "failed",
            "Failed",
            pct(r.failed, r.runs),
            "%",
            false,
            format!("{} runs", r.failed),
        ),
        n(
            "wait_median",
            "Typical wait before a task starts",
            median(&r.queue_waits_min).map(round1),
            "min",
            false,
            format!("{} tasks", r.queue_waits_min.len()),
        ),
        n(
            "wait_longest",
            "Longest wait before a task started",
            r.queue_waits_min
                .iter()
                .copied()
                .reduce(f64::max)
                .map(round1),
            "min",
            false,
            String::new(),
        ),
        n(
            "approvals_yes",
            "Asks you said yes to",
            pct(r.approvals_yes, r.approvals_decided),
            "%",
            true,
            format!("of {} answered", r.approvals_decided),
        ),
        n(
            "tool_errors",
            "Tool calls that failed",
            pct(r.tool_errors, r.tool_calls),
            "%",
            false,
            format!("of {} calls", r.tool_calls),
        ),
        n(
            "nudges",
            "Nudges per run",
            (r.runs > 0).then(|| (r.nudges as f64 * 100.0 / r.runs as f64).round() / 100.0),
            "",
            false,
            format!("{} in all", r.nudges),
        ),
        n(
            "questions",
            "Questions asked",
            Some(r.questions as f64),
            "",
            false,
            String::new(),
        ),
        n(
            "model_hours",
            "Model hours",
            Some(round1(r.model_hours)),
            "h",
            false,
            String::new(),
        ),
        n(
            "cloud",
            "Cloud spend",
            Some((r.cloud_usd * 100.0).round() / 100.0),
            "$",
            false,
            String::new(),
        ),
        n(
            "problems",
            "Problems logged by runs",
            Some(r.problems as f64),
            "",
            false,
            String::new(),
        ),
    ]
}

pub fn snapshot(store: &Store, label: &str, f: &RunFilter) -> Result<Snapshot> {
    let raw = store.raw_health(f)?;
    Ok(Snapshot {
        label: label.to_string(),
        runs: raw.runs,
        numbers: numbers(&raw),
    })
}

/// How a notification topic is doing.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct NoticeUse {
    pub topic: String,
    pub sent: i64,
    pub popped: i64,
    pub not_needed: i64,
    pub unclear: i64,
}

/// Why a tool or page is not used, as far as Forge can tell.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Used,
    /// It needs something you have not set up (docs, a browser, …).
    NotSetUp,
    /// No task was given it: lean tools keep it hidden unless needed.
    NeverOffered,
    /// Tasks had it, and the models chose something else.
    OfferedButSkipped,
    /// It was used, but most calls went wrong.
    Failing,
}

/// One tool's use over the last 30 days, with a likely reason and what to do.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FeatureUse {
    pub name: String,
    pub calls: i64,
    pub errors: i64,
    pub offered: i64,
    pub reason: Reason,
    pub why: String,
    pub suggest: String,
    /// Where to go to act on it.
    pub link: Option<String>,
}

/// Tools that need something set up first: what, and where.
pub fn needs_setup(tool: &str) -> Option<(&'static str, &'static str)> {
    Some(match tool {
        "search_docs" | "read_doc" => ("a doc pack in Library › Docs", "#/docs"),
        "delegate" => (
            "a coding agent (Aider or opencode) in Settings › Tools inside tasks",
            "#/settings",
        ),
        "use_browser" | "screenshot_page" => ("a browser for Forge to drive", "#/settings"),
        "read_connection" | "change_connection" => ("a connection in Connections", "#/connections"),
        "generate_image" => ("ComfyUI or cloud pictures under [images]", "#/settings"),
        "use_specialist" => (
            "a model in the Specialist group of Models › Line-up",
            "#/models",
        ),
        _ => return None,
    })
}

/// Forge's own task tools, so ones never offered still show.
pub const KNOWN_TOOLS: &[&str] = &[
    "ask_for_space",
    "ask_human",
    "change_connection",
    "check_back_later",
    "create_schedule",
    "delegate",
    "forge_activity",
    "generate_image",
    "get_repo",
    "git",
    "hand_back",
    "hand_to_you",
    "http_request",
    "list_dir",
    "list_schedules",
    "look_at",
    "make_epic",
    "more_tools",
    "queue_task",
    "read_connection",
    "read_doc",
    "read_document",
    "read_file",
    "recall",
    "recall_steps",
    "remember",
    "replace_in_file",
    "report_outcome",
    "request_tool",
    "run_check",
    "run_command",
    "run_python",
    "run_saved",
    "run_script",
    "screenshot_page",
    "search_docs",
    "search_files",
    "split_task",
    "update_checklist",
    "update_schedule",
    "use_browser",
    "use_specialist",
    "web_fetch",
    "web_search",
    "write_file",
];

/// Each tool's use with a likely reason. `set_up` says whether a tool that
/// needs setting up has been.
pub fn feature_use(counts: &[ToolCount], set_up: impl Fn(&str) -> bool) -> Vec<FeatureUse> {
    let mut all: BTreeMap<String, ToolCount> = KNOWN_TOOLS
        .iter()
        .map(|t| {
            (
                t.to_string(),
                ToolCount {
                    name: t.to_string(),
                    ..Default::default()
                },
            )
        })
        .collect();
    for c in counts {
        all.insert(c.name.clone(), c.clone());
    }
    let mut out: Vec<FeatureUse> = all
        .into_values()
        .map(|c| {
            let setup = needs_setup(&c.name);
            let (reason, why, suggest, link) = if c.calls > 0 && c.errors * 2 > c.calls {
                (
                    Reason::Failing,
                    format!("{} of {} calls came back with an error", c.errors, c.calls),
                    "Look at its errors in a task that used it; the tool or its description may need a fix".to_string(),
                    None,
                )
            } else if c.calls > 0 {
                (Reason::Used, String::new(), String::new(), None)
            } else if let Some((what, at)) = setup.filter(|_| !set_up(&c.name)) {
                (
                    Reason::NotSetUp,
                    format!("It needs {what}"),
                    "Set it up if you want tasks to use it".to_string(),
                    Some(at.to_string()),
                )
            } else if c.offered == 0 {
                (
                    Reason::NeverOffered,
                    "No task was given it: lean tools keep it hidden until a task looks like it needs it".to_string(),
                    "Nothing to do unless you expected tasks to need it".to_string(),
                    None,
                )
            } else {
                (
                    Reason::OfferedButSkipped,
                    format!("{} runs had it and chose something else", c.offered),
                    "Its description may not say clearly when it helps, or another tool does the job".to_string(),
                    None,
                )
            };
            FeatureUse {
                name: c.name,
                calls: c.calls,
                errors: c.errors,
                offered: c.offered,
                reason,
                why,
                suggest,
                link,
            }
        })
        .collect();
    out.sort_by(|a, b| b.calls.cmp(&a.calls).then(a.name.cmp(&b.name)));
    out
}

/// The whole report.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub at: DateTime<Utc>,
    pub version: String,
    pub this_week: Snapshot,
    pub last_week: Snapshot,
    /// The newest releases that made runs, newest first (at most 3).
    pub releases: Vec<Snapshot>,
    pub notices: Vec<NoticeUse>,
    pub tools: Vec<FeatureUse>,
    /// Pages of the window and how often they were opened (30 days).
    pub pages: Vec<(String, i64)>,
    /// The last bench round: passed, judged.
    pub bench: Option<(usize, usize)>,
}

pub fn report(store: &Store, now: DateTime<Utc>, set_up: impl Fn(&str) -> bool) -> Result<Report> {
    let week = Duration::days(7);
    let this_week = snapshot(
        store,
        "Last 7 days",
        &RunFilter::Between(now - week, now + Duration::minutes(1)),
    )?;
    let last_week = snapshot(
        store,
        "The 7 days before",
        &RunFilter::Between(now - week - week, now - week),
    )?;
    let mut releases = Vec::new();
    for (v, _) in store.run_versions()?.into_iter().take(3) {
        releases.push(snapshot(store, &v, &RunFilter::Version(v.clone()))?);
    }
    let month = now - Duration::days(30);
    let notices = store
        .notice_counts(month)?
        .into_iter()
        .map(|(topic, sent, popped, not_needed, unclear)| NoticeUse {
            topic,
            sent,
            popped,
            not_needed,
            unclear,
        })
        .collect();
    let tools = feature_use(&store.tool_counts(month)?, set_up);
    let bench = crate::bench::rounds(store)?
        .into_iter()
        .find(|r| r.done() && r.judged() > 0)
        .map(|r| (r.passed(), r.judged()));
    Ok(Report {
        at: now,
        version: env!("CARGO_PKG_VERSION").to_string(),
        this_week,
        last_week,
        releases,
        notices,
        tools,
        pages: store.page_use_since(month)?,
        bench,
    })
}

fn show(n: &Number) -> String {
    match n.value {
        None => "–".into(),
        Some(v) => match n.unit {
            "%" => format!("{v}%"),
            "$" => format!("${v:.2}"),
            "" => format!("{v}"),
            u => format!("{v} {u}"),
        },
    }
}

/// The report as Markdown, to paste into a chat with Claude.
pub fn markdown(r: &Report) -> String {
    let mut s = format!(
        "# Forge health report\n\nForge {} on {}. Bench runs are left out; numbers are from Forge's own records.\n\n",
        r.version,
        r.at.format("%Y-%m-%d %H:%M UTC")
    );
    s.push_str(&format!(
        "| Number | {} | {} |",
        r.this_week.label, r.last_week.label
    ));
    for rel in &r.releases {
        s.push_str(&format!(" {} |", rel.label));
    }
    s.push_str("\n|---|---|---|");
    for _ in &r.releases {
        s.push_str("---|");
    }
    s.push('\n');
    for (i, n) in r.this_week.numbers.iter().enumerate() {
        s.push_str(&format!(
            "| {} | {} | {} |",
            n.label,
            show(n),
            show(&r.last_week.numbers[i])
        ));
        for rel in &r.releases {
            s.push_str(&format!(" {} |", show(&rel.numbers[i])));
        }
        s.push('\n');
    }
    s.push_str(&format!(
        "\nRuns: {} this week, {} the week before.\n",
        r.this_week.runs, r.last_week.runs
    ));
    if let Some((p, j)) = r.bench {
        s.push_str(&format!("Last bench round: {p} of {j} passed.\n"));
    }
    if !r.notices.is_empty() {
        s.push_str("\n## Notifications (30 days)\n\n| Kind | Sent | Popped up | Not needed | Unclear |\n|---|---|---|---|---|\n");
        for n in &r.notices {
            s.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                n.topic, n.sent, n.popped, n.not_needed, n.unclear
            ));
        }
    }
    s.push_str("\n## Tools (30 days)\n\n| Tool | Calls | Errors | Runs offered it | Why not more |\n|---|---|---|---|---|\n");
    for t in &r.tools {
        s.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            t.name,
            t.calls,
            t.errors,
            t.offered,
            if t.why.is_empty() { "–" } else { &t.why }
        ));
    }
    if !r.pages.is_empty() {
        s.push_str("\n## Pages opened (30 days)\n\n");
        for (p, n) in &r.pages {
            s.push_str(&format!("- {p}: {n}\n"));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewTask;

    #[test]
    fn the_report_counts_runs_and_reasons() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "t".into(),
                ..Default::default()
            })
            .unwrap();
        let run = store.start_run(t.id, "local", "m", None).unwrap();
        store
            .add_event(
                run,
                "offered",
                &serde_json::json!({"tools": ["read_file", "git"]}),
            )
            .unwrap();
        store
            .add_event(
                run,
                "message",
                &serde_json::json!({"role": "assistant", "content": "",
                    "tool_calls": [{"id": "1", "name": "read_file", "arguments": {}}]}),
            )
            .unwrap();
        store
            .add_event(
                run,
                "message",
                &serde_json::json!({"role": "tool", "content": "Error: no such file", "tool_name": "read_file"}),
            )
            .unwrap();
        let r = report(&store, Utc::now(), |_| false).unwrap();
        assert_eq!(r.this_week.runs, 1);
        assert_eq!(r.releases[0].label, env!("CARGO_PKG_VERSION"));
        let get = |k: &str| {
            r.this_week
                .numbers
                .iter()
                .find(|n| n.key == k)
                .unwrap()
                .clone()
        };
        assert_eq!(get("tool_errors").value, Some(100.0));
        let tool = |n: &str| r.tools.iter().find(|t| t.name == n).unwrap().clone();
        assert_eq!(tool("read_file").reason, Reason::Failing);
        assert_eq!(tool("git").reason, Reason::OfferedButSkipped);
        assert_eq!(tool("search_docs").reason, Reason::NotSetUp);
        assert_eq!(tool("split_task").reason, Reason::NeverOffered);
        let md = markdown(&r);
        assert!(md.contains("| Tool calls that failed | 100%"), "{md}");
    }

    #[test]
    fn medians_and_percents() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[1.0, 2.0]), Some(1.5));
        assert_eq!(pct(1, 3), Some(33.3));
        assert_eq!(pct(1, 0), None);
    }
}
