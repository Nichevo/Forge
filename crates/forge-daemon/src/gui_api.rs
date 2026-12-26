//! The parts of the API the Forge window needs beyond the CLI's: scores,
//! models, roles and playbooks, walkthroughs, ratings, memory and updates.
//! Memory and updates are for this PC only; memory stays private.

use forge_core::Locked;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::{Extension, Json};
use forge_core::memory::{NewFact, Status};
use forge_core::roles::{all_playbooks, all_roles, find_playbook, start_playbook, PlaybookStart};
use forge_core::store::Device;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiError, ApiResult};
use crate::Shared;

mod activity;
mod ai_use;
mod gpu_sharing;
mod inbox;
mod memory;
mod pause_apps;
pub(crate) use pause_apps::pause_section;
mod resources;
mod rules;
mod upkeep;
mod window;
pub use activity::*;
pub use ai_use::*;
pub use gpu_sharing::*;
pub use inbox::*;
pub use memory::*;
pub use pause_apps::*;
pub use resources::*;
pub use rules::*;
pub use upkeep::*;
pub use window::*;

pub async fn scores(State(shared): State<Arc<Shared>>) -> ApiResult {
    let scores: Vec<Value> = shared
        .store()?
        .scorecards(None)?
        .into_iter()
        .map(|s| {
            let value = s.value();
            let mut v = json!(s);
            v["score"] = json!(value);
            v
        })
        .collect();
    Ok(Json(json!(scores)))
}

pub async fn models(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!(shared.store()?.list_models(None)?)))
}

pub async fn roles(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!(all_roles(&shared.env.config.roles))))
}

pub async fn playbooks(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(json!(all_playbooks(
        &forge_core::holdout::custom_playbooks(&shared.store()?, &shared.env.config)
    ))))
}

#[derive(Deserialize)]
pub struct StartPlaybook {
    goal: String,
    #[serde(default = "inbox")]
    project: String,
    #[serde(default)]
    spec: String,
    on: Option<String>,
}

fn inbox() -> String {
    "inbox".into()
}

pub async fn run_playbook(
    State(shared): State<Arc<Shared>>,
    Path(name): Path<String>,
    Json(b): Json<StartPlaybook>,
) -> ApiResult {
    let cfg = &shared.env.config;
    if let Some(on) = &b.on {
        cfg.pick(Some(on))?;
    }
    let pb = find_playbook(
        &forge_core::holdout::custom_playbooks(&shared.store()?, cfg),
        &name,
    )?;
    let store = shared.store()?;
    let (batch, tasks) = start_playbook(
        &store,
        &cfg.roles,
        &pb,
        &PlaybookStart {
            project: b.project,
            goal: b.goal,
            spec: b.spec,
            backend: b.on,
            queued: true,
        },
    )?;
    shared.wake.notify_one();
    Ok(Json(json!({"batch": batch, "tasks": tasks})))
}

/// The walkthrough page of a run, and the pictures next to it.
pub async fn walkthrough(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    let run = store
        .get_run(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no run {id}")))?;
    let path = forge_core::walkthrough::path_for(&shared.paths.data_dir, run.task_id, id);
    let markdown = std::fs::read_to_string(&path).map_err(|_| {
        ApiError(
            StatusCode::NOT_FOUND,
            format!("run {id} has no walkthrough yet; one is written when the run finishes"),
        )
    })?;
    Ok(Json(json!({"run": run, "markdown": markdown})))
}

/// A picture from a run's walkthrough folder.
pub async fn run_file(
    State(shared): State<Arc<Shared>>,
    Path((id, name)): Path<(i64, String)>,
) -> Result<Response, ApiError> {
    // Only pictures this run made, by plain file name.
    let prefix = format!("{id}-");
    let plain = !name.is_empty()
        && !name.contains(['/', '\\'])
        && !name.contains("..")
        && name.starts_with(&prefix);
    let mime = match name
        .rsplit('.')
        .next()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        _ => "",
    };
    if !plain || mime.is_empty() {
        return Err(ApiError(StatusCode::NOT_FOUND, "no such picture".into()));
    }
    let run = shared
        .store()?
        .get_run(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no run {id}")))?;
    let dir = forge_core::walkthrough::path_for(&shared.paths.data_dir, run.task_id, id);
    let file = dir.parent().map(|d| d.join(&name));
    let bytes = file
        .and_then(|f| std::fs::read(f).ok())
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no such picture".into()))?;
    Ok(Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .body(Body::from(bytes))
        .expect("valid response"))
}

#[derive(Deserialize)]
pub struct Rate {
    up: bool,
    note: Option<String>,
}

pub async fn rate(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<Rate>,
) -> ApiResult {
    shared.store()?.rate_run(id, b.up, b.note.as_deref())?;
    Ok(Json(json!({"rated": id, "up": b.up})))
}

/// CHANGELOG.md, for Settings › Updates: this version's notes and the
/// ones before it, each with the day it came out.
const CHANGELOG: &str = include_str!("../../../CHANGELOG.md");

/// One version's section of the changelog. A heading reads
/// `## 0.91.2 (2026-12-19)`; the date may be left off.
#[derive(Debug, PartialEq)]
pub struct ChangelogEntry {
    pub version: String,
    pub date: Option<String>,
    pub notes: String,
}

pub fn changelog_entries(text: &str) -> Vec<ChangelogEntry> {
    let mut out: Vec<ChangelogEntry> = Vec::new();
    let mut lines: Vec<&str> = Vec::new();
    let flush = |out: &mut Vec<ChangelogEntry>, lines: &mut Vec<&str>| {
        if let Some(last) = out.last_mut() {
            last.notes = lines.join("\n").trim().to_string();
        }
        lines.clear();
    };
    for line in text.lines() {
        if let Some(head) = line.strip_prefix("## ") {
            flush(&mut out, &mut lines);
            let mut words = head.split_whitespace();
            let version = words.next().unwrap_or("").to_string();
            let date = words
                .next()
                .map(|d| d.trim_matches(|c| c == '(' || c == ')').to_string())
                .filter(|d| d.len() == 10 && d.as_bytes()[4] == b'-');
            out.push(ChangelogEntry {
                version,
                date,
                notes: String::new(),
            });
        } else if !out.is_empty() {
            lines.push(line);
        }
    }
    flush(&mut out, &mut lines);
    out
}

pub async fn changelog() -> ApiResult {
    let v = forge_core::update::CURRENT_VERSION;
    let entries = changelog_entries(CHANGELOG);
    let mine = entries.iter().find(|e| e.version == v);
    // Versions newer than this one can't be in its own changelog, so
    // everything listed after this version is what came before it.
    let earlier: Vec<_> = entries
        .iter()
        .skip_while(|e| e.version != v)
        .skip(1)
        .map(|e| json!({"version": e.version, "date": e.date, "notes": e.notes}))
        .collect();
    Ok(Json(json!({
        "version": v,
        "date": mine.and_then(|e| e.date.clone()),
        "notes": mine.map(|e| e.notes.clone()).unwrap_or_default(),
        "earlier": earlier,
    })))
}

#[cfg(test)]
mod changelog_tests {
    use super::*;

    #[test]
    fn headings_with_and_without_dates() {
        let e = changelog_entries(
            "# Changelog\n\nintro\n\n## 0.2.0 (2026-12-19)\n\n- new\n\n## 0.1.0\n- old\n",
        );
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].version, "0.2.0");
        assert_eq!(e[0].date.as_deref(), Some("2026-12-19"));
        assert_eq!(e[0].notes, "- new");
        assert_eq!(e[1].date, None);
        assert_eq!(e[1].notes, "- old");
    }

    #[test]
    fn every_released_version_has_a_date() {
        for e in changelog_entries(CHANGELOG) {
            assert!(
                e.date.is_some(),
                "## {} needs its date, like ## {} (2026-12-19)",
                e.version,
                e.version
            );
        }
    }
}
