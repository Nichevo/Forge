//! The Reports page: schedules set to Report, each run as a dated issue
//! that reads like news, plus the Report / Task switch on schedules.
//! What decides it is in `forge_core::reports`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::{DateTime, Local, Utc};
use forge_core::reports;
use forge_core::store::{Schedule, Task, TaskStatus};
use forge_core::Store;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::ApiResult;
use crate::Shared;

/// Most issues listed for one report.
const MAX_ISSUES: usize = 120;

/// A task's issue is "new" when it finished in the last few days and you
/// haven't opened it since.
fn unread(t: &Task, marks: &HashMap<i64, DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    finished_ok(t)
        && t.updated_at > now - chrono::Duration::days(crate::gui_api::TO_READ_DAYS)
        && !matches!(marks.get(&t.id), Some(read) if *read >= t.updated_at)
}

fn finished_ok(t: &Task) -> bool {
    matches!(t.status, TaskStatus::Done | TaskStatus::NeedsReview)
}

/// Tasks of a schedule that are issues: not a watch schedule's cheap
/// checks, not steps of something bigger.
fn issues_of(store: &Store, s: &Schedule) -> anyhow::Result<Vec<Task>> {
    let checks: HashSet<i64> = store
        .schedule_runs(s.id, 500)?
        .into_iter()
        .filter(|r| r.stage == "check")
        .filter_map(|r| r.task_id)
        .collect();
    Ok(store
        .latest_in_batch(&format!("schedule:{}", s.name), MAX_ISSUES)?
        .into_iter()
        .filter(|t| t.parent_id.is_none() && t.epic_id.is_none() && !checks.contains(&t.id))
        .collect())
}

fn local_day(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%A %-d %B").to_string()
}

/// One issue in a list: when, whether it's new and its headline.
fn issue_row(
    store: &Store,
    t: &Task,
    marks: &HashMap<i64, DateTime<Utc>>,
    now: DateTime<Utc>,
) -> anyhow::Result<Value> {
    let (headline, nothing_new, count) = if finished_ok(t) {
        let text = forge_core::epics::result_of(store, t.id)?;
        let i = reports::parse(&text);
        let news = i.items.iter().filter(|x| x.kind == "new").count();
        (i.headline, i.nothing_new, news)
    } else {
        (String::new(), false, 0)
    };
    Ok(json!({
        "task": t.id,
        "at": t.updated_at,
        "day": local_day(t.created_at),
        "short_day": t.created_at.with_timezone(&Local).format("%a %-d %b").to_string(),
        "status": t.status,
        "unread": unread(t, marks, now),
        "headline": headline,
        "nothing_new": nothing_new,
        "news": count,
    }))
}

/// Every schedule shown as a Report, with its newest issue; and the ones
/// Forge suggests, with why.
pub async fn list(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let picks = reports::picks(&store)?;
    let marks = crate::gui_api::read_marks(&store)?;
    let now = Utc::now();
    let mut out = Vec::new();
    let mut suggested = Vec::new();
    for s in store.list_schedules()? {
        let c = reports::choice(&picks, &s);
        if !c.report {
            if let Some(why) = c.suggest {
                suggested.push(json!({"name": s.name, "title": s.template.title, "why": why}));
            }
            continue;
        }
        let issues = issues_of(&store, &s)?;
        let latest = match issues.iter().find(|t| finished_ok(t)) {
            Some(t) => Some(issue_row(&store, t, &marks, now)?),
            None => None,
        };
        out.push(json!({
            "name": s.name,
            "title": s.template.title,
            "when": s.when_words(),
            "next_run": s.next_run(now),
            "enabled": s.enabled,
            "why": c.why,
            "unread": issues.iter().filter(|t| unread(t, &marks, now)).count(),
            "issues": issues.iter().filter(|t| finished_ok(t)).count(),
            "latest": latest,
        }));
    }
    // Newest news first.
    out.sort_by(|a, b| {
        let at = |v: &Value| v["latest"]["at"].as_str().unwrap_or("").to_string();
        at(b).cmp(&at(a))
    });
    Ok(Json(json!({"reports": out, "suggested": suggested})))
}

#[derive(Deserialize)]
pub struct OneQuery {
    /// The issue to open; the newest one when missing.
    task: Option<i64>,
}

/// One report: its issues, newest first, and one issue read as news.
pub async fn one(
    State(shared): State<Arc<Shared>>,
    Path(name): Path<String>,
    Query(q): Query<OneQuery>,
) -> ApiResult {
    let store = shared.store()?;
    let s = store
        .get_schedule(&name)?
        .ok_or_else(|| anyhow::anyhow!("no schedule named '{name}'"))?;
    let picks = reports::picks(&store)?;
    let c = reports::choice(&picks, &s);
    let marks = crate::gui_api::read_marks(&store)?;
    let now = Utc::now();
    let tasks = issues_of(&store, &s)?;
    let mut issues = Vec::new();
    for t in &tasks {
        issues.push(issue_row(&store, t, &marks, now)?);
    }
    let pick = q
        .task
        .and_then(|id| tasks.iter().find(|t| t.id == id))
        .or_else(|| tasks.iter().find(|t| finished_ok(t)));
    let issue = match pick {
        Some(t) => Some(issue_json(&store, t, &tasks)?),
        None => None,
    };
    Ok(Json(json!({
        "name": s.name,
        "title": s.template.title,
        "ask": s.template.spec,
        "when": s.when_words(),
        "next_run": s.next_run(now),
        "enabled": s.enabled,
        "show_as": c,
        "issues": issues,
        "issue": issue,
    })))
}

/// One issue in full: the answer read as news, and how it was made.
fn issue_json(store: &Store, t: &Task, all: &[Task]) -> anyhow::Result<Value> {
    let text = if finished_ok(t) {
        forge_core::epics::result_of(store, t.id)?
    } else {
        String::new()
    };
    let runs = store.list_runs(Some(t.id))?;
    let run = runs
        .iter()
        .find(|r| r.outcome.as_deref() == Some("done"))
        .or(runs.first());
    let error = runs
        .iter()
        .find_map(|r| r.error.clone().filter(|e| !e.trim().is_empty()));
    // Issue number: its place among this schedule's issues, oldest = 1.
    let n = all.iter().filter(|x| x.id <= t.id).count();
    // The issue before it, to say what "new since" means.
    let before = all.iter().find(|x| x.id < t.id && finished_ok(x));
    let tokens = runs
        .iter()
        .map(|r| r.prompt_tokens.unwrap_or(0) + r.completion_tokens.unwrap_or(0))
        .sum::<u64>();
    let ms = runs.iter().filter_map(|r| r.total_ms).sum::<u64>();
    Ok(json!({
        "task": t.id,
        "n": n,
        "day": local_day(t.created_at),
        "at": t.updated_at,
        "status": t.status,
        "since": before.map(|b| local_day(b.created_at)),
        "model": run.map(|r| r.model.clone()),
        "run": run.map(|r| r.id),
        "runs": runs.len(),
        "tokens": tokens,
        "ms": ms,
        "error": error,
        "text": text,
        "read": reports::parse(&text),
    }))
}

#[derive(Deserialize)]
pub struct ShowAsBody {
    /// `report`, `task`, or `auto` to go back to the starter rule.
    #[serde(rename = "as")]
    show: String,
}

/// Show a schedule's results as a Report or as a Task.
pub async fn set_show_as(
    State(shared): State<Arc<Shared>>,
    Path(name): Path<String>,
    Json(b): Json<ShowAsBody>,
) -> ApiResult {
    let store = shared.store()?;
    let s = store
        .get_schedule(&name)?
        .ok_or_else(|| anyhow::anyhow!("no schedule named '{name}'"))?;
    let pick = match b.show.as_str() {
        "report" => Some(true),
        "task" => Some(false),
        "auto" => None,
        other => {
            return Err(anyhow::anyhow!(
                "show results as 'report' or 'task' (or 'auto'), not '{other}'"
            )
            .into())
        }
    };
    if pick == Some(true) && s.plan.kind == forge_core::schedule_plan::Kind::Rounds {
        return Err(anyhow::anyhow!(
            "a rounds schedule keeps working on one thing, so its results stay on the task page"
        )
        .into());
    }
    reports::set(&store, &name, pick)?;
    let c = reports::choice(&reports::picks(&store)?, &s);
    Ok(Json(json!({"name": name, "show_as": c})))
}

/// For the window's status: how many reports there are and how many
/// issues are new, so the sidebar shows Reports only when there are some.
pub fn summary(store: &Store, all: &[Task], names: &HashSet<String>) -> anyhow::Result<Value> {
    if names.is_empty() {
        return Ok(json!({"count": 0, "unread": 0, "names": []}));
    }
    let marks = crate::gui_api::read_marks(store)?;
    let now = Utc::now();
    let unread = all
        .iter()
        .filter(|t| {
            reports::schedule_of(t.batch.as_deref()).is_some_and(|n| names.contains(n))
                && t.parent_id.is_none()
                && t.epic_id.is_none()
                && unread(t, &marks, now)
        })
        .count();
    let mut list: Vec<&String> = names.iter().collect();
    list.sort();
    Ok(json!({"count": names.len(), "unread": unread, "names": list}))
}

/// Whether a task is an issue of a report, so it reads in Reports rather
/// than filling the Inbox's "To read". A failed run is not: it stays
/// where you'll see it.
pub fn is_issue(t: &Task, names: &HashSet<String>) -> bool {
    finished_ok(t) && reports::schedule_of(t.batch.as_deref()).is_some_and(|n| names.contains(n))
}
