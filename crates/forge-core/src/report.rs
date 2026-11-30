//! The morning report: what happened overnight, what is waiting for you,
//! how far each epic has got, and what the cloud cost. The service writes
//! one each morning to `reports/` in the data folder and sends a short
//! version to your phone if ntfy is set up.

use std::collections::BTreeMap;

use anyhow::Result;
use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};

use crate::store::{ApprovalStatus, RunStatus, Store, TaskStatus};

/// `[report]` in `forge.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ReportConfig {
    /// When to write the morning report, as a cron line in local time.
    /// Empty turns it off.
    pub cron: String,
}

impl Default for ReportConfig {
    fn default() -> Self {
        Self {
            cron: "0 7 * * *".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Line {
    pub task_id: i64,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct EpicLine {
    pub id: i64,
    pub goal: String,
    pub status: String,
    pub done: usize,
    pub total: usize,
    pub requirements_met: usize,
    pub requirements: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub since: DateTime<Utc>,
    pub until: DateTime<Utc>,
    pub done: Vec<Line>,
    pub failed: Vec<Line>,
    pub waiting: Vec<Line>,
    pub approvals: usize,
    pub epics: Vec<EpicLine>,
    pub runs: usize,
    pub tokens: u64,
    /// Runs per model.
    pub models: BTreeMap<String, usize>,
    pub cloud: crate::cloud::SpendSummary,
    pub cloud_since_usd: f64,
}

fn first_line(s: &str, max: usize) -> String {
    let line = s
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    crate::tools::truncate_middle(line, max)
}

/// Gather the report for everything since `since`.
pub fn gather(
    store: &Store,
    cfg: &crate::backend::ForgeConfig,
    since: DateTime<Utc>,
) -> Result<Report> {
    let until = Utc::now();
    let tasks = store.list_tasks(None)?;
    let runs: Vec<_> = store
        .list_runs(None)?
        .into_iter()
        .filter(|r| r.finished_at.is_some_and(|f| f >= since))
        .collect();
    let last_run = |task_id: i64| runs.iter().find(|r| r.task_id == task_id);
    let mut done = Vec::new();
    let mut failed = Vec::new();
    let mut waiting = Vec::new();
    for t in &tasks {
        let line = |detail: String| Line {
            task_id: t.id,
            title: t.title.clone(),
            detail,
        };
        match t.status {
            TaskStatus::Done if t.updated_at >= since => done.push(line(
                last_run(t.id)
                    .map(|r| format!("{} · {}", r.model, first_line(&r.output, 160)))
                    .unwrap_or_default(),
            )),
            TaskStatus::Failed if t.updated_at >= since => failed.push(line(
                last_run(t.id)
                    .and_then(|r| r.error.clone())
                    .map(|e| first_line(&e, 200))
                    .unwrap_or_default(),
            )),
            TaskStatus::Waiting => {
                let why = store
                    .list_notes(t.id)?
                    .into_iter()
                    .rev()
                    .find(|n| n.author != "you")
                    .map(|n| first_line(&n.body, 200))
                    .unwrap_or_default();
                waiting.push(line(why));
            }
            _ => {}
        }
    }
    let approvals = store.list_approvals(Some(ApprovalStatus::Pending))?.len();
    let mut epics = Vec::new();
    for e in store.list_epics()? {
        let c = crate::planner::coverage(store, e.id)?;
        let fresh = c.tasks.iter().any(|t| t.updated_at >= since);
        if c.status != "done" || fresh {
            epics.push(EpicLine {
                id: e.id,
                goal: e.goal.clone(),
                status: c.status.clone(),
                done: c.done,
                total: c.total,
                requirements_met: c.requirements.iter().filter(|r| r.met).count(),
                requirements: c.requirements.len(),
            });
        }
    }
    let mut models = BTreeMap::new();
    let mut tokens = 0;
    for r in runs.iter().filter(|r| r.status != RunStatus::Running) {
        *models.entry(r.model.clone()).or_insert(0) += 1;
        tokens += r.prompt_tokens.unwrap_or(0) + r.completion_tokens.unwrap_or(0);
    }
    Ok(Report {
        since,
        until,
        done,
        failed,
        waiting,
        approvals,
        epics,
        runs: runs.len(),
        tokens,
        models,
        cloud: crate::cloud::summary(store, &cfg.cloud)?,
        cloud_since_usd: store.spend_since(since)?,
    })
}

impl Report {
    /// One line for a phone notification.
    pub fn headline(&self) -> String {
        let mut parts = vec![
            format!("{} done", self.done.len()),
            format!("{} failed", self.failed.len()),
        ];
        let waiting = self.waiting.len() + self.approvals;
        parts.push(format!("{waiting} waiting for you"));
        if self.cloud_since_usd > 0.0 {
            parts.push(format!("cloud ${:.2}", self.cloud_since_usd));
        }
        parts.join(", ")
    }

    pub fn markdown(&self) -> String {
        let local = |t: DateTime<Utc>| t.with_timezone(&Local).format("%a %e %b %H:%M").to_string();
        let mut out = format!(
            "# Forge morning report\n\n{} to {}. {}.\n",
            local(self.since),
            local(self.until),
            self.headline()
        );
        let list = |out: &mut String, heading: &str, lines: &[Line], empty: &str| {
            out.push_str(&format!("\n## {heading}\n\n"));
            if lines.is_empty() {
                out.push_str(empty);
                out.push('\n');
            }
            for l in lines {
                out.push_str(&format!("- #{} {}", l.task_id, l.title));
                if !l.detail.is_empty() {
                    out.push_str(&format!(": {}", l.detail));
                }
                out.push('\n');
            }
        };
        let mut waiting = self.waiting.clone();
        if self.approvals > 0 {
            waiting.insert(
                0,
                Line {
                    task_id: 0,
                    title: format!("{} approval(s) to answer", self.approvals),
                    detail: "see Home in the Forge window".into(),
                },
            );
        }
        list(&mut out, "Waiting for you", &waiting, "Nothing.");
        if !self.epics.is_empty() {
            out.push_str("\n## Epics\n\n");
            for e in &self.epics {
                out.push_str(&format!(
                    "- #{} {}: {}, {} of {} tasks done, {} of {} requirements met\n",
                    e.id, e.goal, e.status, e.done, e.total, e.requirements_met, e.requirements
                ));
            }
        }
        list(&mut out, "Done", &self.done, "Nothing finished.");
        list(&mut out, "Failed", &self.failed, "Nothing failed.");
        out.push_str(&format!(
            "\n## Use\n\n{} runs, {} tokens.",
            self.runs, self.tokens
        ));
        if !self.models.is_empty() {
            let m: Vec<String> = self
                .models
                .iter()
                .map(|(k, v)| format!("{k} ×{v}"))
                .collect();
            out.push_str(&format!(" Models: {}.", m.join(", ")));
        }
        out.push_str(&format!(
            "\nCloud: ${:.2} since the last report, ${:.2} of ${:.2} this month.\n",
            self.cloud_since_usd, self.cloud.month_usd, self.cloud.monthly_cap_usd
        ));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewTask;

    #[test]
    fn the_report_lists_what_happened_and_what_waits() {
        let store = Store::open_in_memory().unwrap();
        let cfg = crate::backend::ForgeConfig::parse("").unwrap();
        let since = Utc::now() - chrono::Duration::hours(10);
        let add = |title: &str| {
            store
                .add_task(&NewTask {
                    project: "p".into(),
                    title: title.into(),
                    ..Default::default()
                })
                .unwrap()
        };
        let a = add("Write the docs");
        let run = store.start_run(a.id, "local", "qwen3", None).unwrap();
        store
            .finish_run(run, RunStatus::Succeeded, "Docs written.", None, None)
            .unwrap();
        store.set_task_status(a.id, TaskStatus::Done).unwrap();
        let b = add("Pick a colour");
        store
            .add_note(b.id, "qwen3", "question", "Blue or green?")
            .unwrap();
        store.set_task_status(b.id, TaskStatus::Waiting).unwrap();
        let (epic, _) =
            crate::planner::start(&store, &[], "p", "A new page", "", None, None, true, false)
                .unwrap();
        store
            .add_spend(None, None, "claude", "claude-opus-5-5", 10, 10, 0.25)
            .unwrap();

        let r = gather(&store, &cfg, since).unwrap();
        assert_eq!(r.done[0].task_id, a.id);
        assert!(r.done[0].detail.contains("Docs written."));
        assert_eq!(r.waiting[0].detail, "Blue or green?");
        assert_eq!(r.epics[0].id, epic.id);
        assert_eq!(r.models["qwen3"], 1);
        let md = r.markdown();
        assert!(
            md.contains("1 done, 0 failed, 1 waiting for you, cloud $0.25"),
            "{md}"
        );
        assert!(md.contains("## Epics"));
    }
}
