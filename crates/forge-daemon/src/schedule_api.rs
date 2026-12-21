//! Schedules in the window: list them with their kind, status, next run
//! and last runs; add one of any kind (once, timetable, retry, watch,
//! rounds); pause for a while, resume, skip the next run, run now, edit or
//! delete one; its history; the runs coming up. Also "run later" for one
//! task, and quiet hours.

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::{Extension, Json};
use chrono::Local;
use forge_core::schedule;
use forge_core::schedule_plan::{self, Kind};
use forge_core::store::{Device, Schedule, ScheduleRun, TaskStatus, TaskTemplate};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{require_local, ApiResult};
use crate::Shared;

/// Every schedule, with its kind, its rules in words, its status, its
/// next run and its last runs.
pub async fn list(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let now = chrono::Utc::now();
    let quiet = crate::worker::quiet_hours(&store);
    let picks = forge_core::reports::picks(&store)?;
    let mut out = Vec::new();
    for s in store.list_schedules()? {
        let runs = store.schedule_runs(s.id, 7)?;
        let mut v = schedule_json(&s, &runs, quiet, now);
        // Report or Task, why, and Forge's suggestion.
        v["show_as"] = json!(forge_core::reports::choice(&picks, &s));
        v["web"] = web_of(&shared, &s);
        v["works"] = works_of(&shared, &store, &s);
        out.push(v);
    }
    Ok(Json(json!(out)))
}

/// The permission profile each run of the schedule gets, and why: the one
/// set on it, its role's, Forge's guess from its words, or the usual one.
fn run_profile(shared: &Shared, s: &Schedule) -> (String, String) {
    let cfg = &shared.env.config;
    let t = &s.template;
    if let Some(p) = t.profile.as_deref() {
        return (p.to_string(), "set on this schedule".to_string());
    }
    if let Some(r) = t
        .role
        .as_deref()
        .and_then(|r| forge_core::roles::find_role(&cfg.roles, r).ok())
    {
        return (
            r.profile.clone(),
            format!("from its role, {}, as in the task that made it", r.name),
        );
    }
    match forge_core::permissions::web_profile_for(
        &t.title,
        &t.spec,
        None,
        t.kind.as_deref(),
        cfg.default_profile.as_deref(),
    ) {
        Some((p, why)) => (p.to_string(), format!("Forge's guess: {why}")),
        None => (
            cfg.default_profile.clone().unwrap_or_else(|| "chat".into()),
            "the usual permissions".to_string(),
        ),
    }
}

/// Whether the schedule's runs may search and read the web, and why: the
/// permission profile it was given, or the one its words get.
fn web_of(shared: &Shared, s: &Schedule) -> Value {
    let (name, why) = run_profile(shared, s);
    let on = forge_core::permissions::find_profile(&shared.env.config.profiles, &name)
        .map(|p| forge_core::permissions::reaches_web(&p))
        .unwrap_or(false);
    json!({"on": on, "profile": name, "why": why})
}

/// Where the schedule's runs work and whether they may run commands: the
/// folder kept on it, else its project's, else a new folder each run.
fn works_of(shared: &Shared, store: &forge_core::store::Store, s: &Schedule) -> Value {
    use forge_core::permissions::Mode;
    let t = &s.template;
    let project_folder = store
        .get_project(&t.project)
        .ok()
        .flatten()
        .and_then(|p| p.root);
    let (folder, from) = match (&t.folder, &project_folder) {
        (Some(f), _) => (Some(f.clone()), "kept on this schedule"),
        (None, Some(f)) => (Some(f.clone()), "the project's folder"),
        (None, None) => (None, "a new folder of its own each run"),
    };
    let there = folder.as_deref().map(|f| std::path::Path::new(f).is_dir());
    let (profile, _) = run_profile(shared, s);
    let commands =
        match forge_core::permissions::find_profile(&shared.env.config.profiles, &profile)
            .map(|p| p.shell)
        {
            Ok(Mode::Allow) => "allow",
            Ok(Mode::Ask) => "ask",
            _ => "off",
        };
    json!({
        "folder": folder, "from": from, "there": there,
        "own": t.folder, "role": t.role, "profile": profile, "commands": commands,
    })
}

#[derive(serde::Deserialize)]
pub struct FolderPick {
    /// A folder on this PC, or empty to clear it.
    #[serde(default)]
    pub folder: Option<String>,
}

/// The folder each run of the schedule works in, or none (the project's
/// folder, else a new one each run).
pub async fn set_folder(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<FolderPick>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let mut s = found(&store, &name)?;
    let folder = b
        .folder
        .as_deref()
        .map(str::trim)
        .map(|f| f.trim_matches('"'))
        .filter(|f| !f.is_empty());
    if let Some(f) = folder {
        let p = std::path::Path::new(f);
        if !p.is_absolute() {
            return Err(crate::api::ApiError(
                axum::http::StatusCode::BAD_REQUEST,
                "give the folder's full path, e.g. D:\\HDSpaceReview".into(),
            ));
        }
        if !p.is_dir() {
            return Err(crate::api::ApiError(
                axum::http::StatusCode::BAD_REQUEST,
                format!("there is no folder {f} on this PC"),
            ));
        }
    }
    s.template.folder = folder.map(str::to_string);
    store.set_schedule_template(s.id, &s.template)?;
    Ok(Json(json!({"works": works_of(&shared, &store, &s)})))
}

#[derive(serde::Deserialize)]
pub struct WebSwitch {
    pub on: bool,
}

/// The Web switch on a schedule: its runs get the research permissions
/// (search and read the web, notes in their own folder), or chat (no web).
pub async fn set_web(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<WebSwitch>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let s = found(&store, &name)?;
    store.set_schedule_profile(&s.name, Some(if b.on { "research" } else { "chat" }))?;
    let s = found(&store, &name)?;
    Ok(Json(json!({"web": web_of(&shared, &s)})))
}

fn local(t: chrono::DateTime<chrono::Utc>) -> String {
    t.with_timezone(&Local).format("%a %d %b %H:%M").to_string()
}

fn in_quiet(quiet: Option<(u32, u32)>, t: chrono::DateTime<chrono::Utc>) -> bool {
    use chrono::Timelike;
    quiet.is_some_and(|w| schedule::in_hours(w, t.with_timezone(&Local).hour()))
}

/// What the window shows for one schedule.
fn schedule_json(
    s: &Schedule,
    runs: &[ScheduleRun],
    quiet: Option<(u32, u32)>,
    now: chrono::DateTime<chrono::Utc>,
) -> Value {
    let next = s.next_run(now);
    let open = runs.iter().find(|r| r.outcome == "running");
    let (key, label) = if s.state.paused_why.is_some() {
        ("needs-you", "Needs you")
    } else if s.state.finished.is_some() {
        ("finished", "Finished")
    } else if !s.enabled {
        ("paused", "Paused")
    } else if open.is_some() {
        (
            "running",
            match s.plan.kind {
                Kind::Rounds => "Round running",
                Kind::Watch if s.state.then_stage => "Doing the work",
                Kind::Watch => "Checking",
                _ => "Running",
            },
        )
    } else if s.state.next_at.is_some() && s.state.tries > 0
        || (s.plan.kind == Kind::Retry && s.state.runs > 0)
    {
        ("retrying", "Retrying")
    } else if s.plan.kind == Kind::Watch {
        ("watching", "Watching")
    } else if next.is_some_and(|n| in_quiet(quiet, n)) {
        ("waiting", "Waits for quiet hours")
    } else if s.state.fail_streak > 0 {
        ("failing", "Last run failed")
    } else {
        ("ok", "OK")
    };
    // What is going on now, in a line.
    let now_line = if let Some(why) = &s.state.paused_why {
        format!("Paused itself: {why}")
    } else if let Some(why) = &s.state.finished {
        format!("Finished: {why}.")
    } else if let Some(t) = s.state.paused_until.filter(|_| !s.enabled) {
        format!("Paused until {}.", local(t))
    } else if let Some(r) = open {
        format!(
            "{} {} is running as task #{}.",
            stage_word(&r.stage),
            r.n,
            r.task_id.unwrap_or_default()
        )
    } else if let Some(r) = runs.iter().find(|r| r.outcome != "skipped") {
        format!(
            "{} {} {}{}",
            stage_word(&r.stage),
            r.n,
            outcome_words(&r.outcome),
            if r.note.trim().is_empty() || r.note == "finished" {
                ".".to_string()
            } else {
                format!(": {}", forge_core::tools::truncate_middle(&r.note, 160))
            }
        )
    } else {
        "Has not run yet.".into()
    };
    let quiet_note = next.filter(|n| in_quiet(quiet, *n)).map(|_| {
        "Its next run falls in quiet hours, so it starts when they end. Run now ignores them."
    });
    let mut v = json!(s);
    v["when"] = json!(s.when_words());
    v["kind"] = json!(s.plan.kind.as_str());
    v["kind_label"] = json!(s.plan.kind.label());
    v["summary"] = json!(s.summary());
    v["status"] = json!({"key": key, "label": label});
    v["now_line"] = json!(now_line);
    v["quiet_note"] = json!(quiet_note);
    v["probe_line"] = json!(s.plan.probe.as_ref().map(|p| {
        let mut line = format!("Forge checks {} first", p.words());
        if s.state.probe_checks > 0 {
            line.push_str(&format!(
                ": {} {}, {} model {} saved",
                s.state.probe_checks,
                if s.state.probe_checks == 1 {
                    "look"
                } else {
                    "looks"
                },
                s.state.probe_skipped,
                if s.state.probe_skipped == 1 {
                    "run"
                } else {
                    "runs"
                }
            ));
            if let Some(t) = s.state.probe_changed_at {
                line.push_str(&format!(", last change {}", local(t)));
            }
        }
        line.push('.');
        if !s.state.probe_error.is_empty() {
            line.push_str(&format!(" The last look failed: {}", s.state.probe_error));
        }
        line
    }));
    v["next"] = json!(next);
    v["next_local"] = json!(next.map(local));
    v["recent"] = json!(runs
        .iter()
        .rev()
        .map(|r| json!({
            "outcome": r.outcome, "n": r.n, "stage": r.stage, "task": r.task_id,
            "at": r.started_at, "note": r.note,
        }))
        .collect::<Vec<_>>());
    v
}

fn stage_word(stage: &str) -> &'static str {
    match stage {
        "round" => "Round",
        "check" => "Check",
        "try" => "Try",
        "retry" => "Retry",
        "then" => "The full task",
        _ => "Run",
    }
}

fn outcome_words(o: &str) -> &'static str {
    match o {
        "done" => "worked",
        "not_yet" => "not yet",
        "failed" => "failed",
        "stuck" => "got stuck",
        "skipped" => "was skipped",
        _ => "is running",
    }
}

/// What a schedule's words and options turn into, without saving it: the
/// window shows this so you can confirm.
pub async fn preview(Json(b): Json<Value>) -> ApiResult {
    let now = chrono::Utc::now();
    let mut b = b;
    // The old form sent only "when": a timetable.
    if b.get("kind").is_none() {
        b["kind"] = json!("timetable");
    }
    if b.get("ask").is_none() {
        b["ask"] = json!("x");
    }
    let (plan, cron) = schedule_plan::plan_from_args(&b, now)?;
    let when = cron.as_deref().map(schedule::describe);
    let c = cron.as_deref().map(schedule::parse_cron).transpose()?;
    let next = schedule_plan::next_run(&plan, &Default::default(), c.as_ref(), now);
    Ok(Json(json!({
        "cron": cron,
        "when": when,
        "kind": plan.kind.as_str(),
        "kind_label": plan.kind.label(),
        "summary": plan.describe(when.as_deref()),
        "next_local": next.map(local),
    })))
}

/// Add a schedule from the window. The body is the same as create_schedule's
/// arguments: kind, when, ask, done_when, then, check, min_score,
/// if_fails, stop; plus project, profile and an optional name.
pub async fn add(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<Value>,
) -> ApiResult {
    require_local(&device)?;
    let text = |k: &str| {
        b.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let profile = Some(text("profile")).filter(|p| !p.is_empty());
    if let Some(p) = &profile {
        forge_core::permissions::find_profile(&shared.env.config.profiles, p)?;
    }
    let ask = text("ask");
    if ask.is_empty() {
        return Err(anyhow::anyhow!("say what Forge should do each time").into());
    }
    let (mut plan, cron) = schedule_plan::plan_from_args(&b, chrono::Utc::now())?;
    plan.probe = schedule_plan::probe_from_args(&b)?;
    let name = if text("name").is_empty() {
        schedule::name_for(&ask)
    } else {
        text("name")
    };
    let title: String = ask
        .lines()
        .next()
        .unwrap_or(&ask)
        .chars()
        .take(80)
        .collect();
    let project = Some(text("project"))
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "inbox".into());
    let store = shared.store()?;
    let id = store.add_schedule_with(
        &name,
        cron.as_deref().unwrap_or(""),
        &TaskTemplate {
            project,
            title,
            spec: ask.clone(),
            profile,
            ..Default::default()
        },
        &plan,
    )?;
    shared.wake.notify_one();
    let when = cron.as_deref().map(schedule::describe);
    Ok(Json(json!({
        "id": id,
        "name": name,
        "cron": cron,
        "when": when.clone().unwrap_or_else(|| plan.kind.label().to_lowercase()),
        "summary": plan.describe(when.as_deref()),
    })))
}

/// Change a schedule from the window: its time, what it asks and its rules.
/// Its kind stays; what it has done so far is kept.
pub async fn edit(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(mut b): Json<Value>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let s = found(&store, &name)?;
    b["kind"] = json!(s.plan.kind.as_str());
    if b.get("when")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .is_empty()
        && s.plan.kind.uses_cron()
    {
        b["when"] = json!(s.cron);
    }
    let (mut plan, cron) = schedule_plan::plan_from_args(&b, chrono::Utc::now())?;
    if plan.start_at.is_none() && !s.plan.kind.uses_cron() {
        plan.start_at = s.plan.start_at;
    }
    plan.made_by_task = s.plan.made_by_task;
    plan.made_by_model = s.plan.made_by_model.clone();
    // Forge's own check: as the form says, or kept when it says nothing.
    plan.probe = if b.get("probe").is_some() {
        schedule_plan::probe_from_args(&b)?
    } else {
        s.plan.probe.clone()
    };
    if plan.probe != s.plan.probe {
        // A new check starts from a fresh first look.
        let mut st = s.state.clone();
        st.probe_hash.clear();
        st.probe_value.clear();
        st.probe_change.clear();
        st.probe_error.clear();
        store.set_schedule_state(s.id, &st)?;
    }
    store.set_schedule_plan(s.id, &plan)?;
    let ask = b
        .get("ask")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|a| !a.is_empty());
    let change = schedule::Change {
        cron: cron.filter(|c| *c != s.cron),
        ask: ask.filter(|a| *a != s.template.spec).map(str::to_string),
        ..Default::default()
    };
    if change != schedule::Change::default() {
        store.update_schedule(&name, &change)?;
    }
    shared.wake.notify_one();
    let s = found(&store, &name)?;
    Ok(Json(json!({"name": name, "summary": s.summary()})))
}

fn found(store: &forge_core::store::Store, name: &str) -> anyhow::Result<Schedule> {
    store
        .get_schedule(name)?
        .ok_or_else(|| anyhow::anyhow!("there is no schedule called '{name}'"))
}

#[derive(Deserialize)]
pub struct On {
    on: bool,
    /// When pausing: until when, in words ("tomorrow at 7am", "in 2 days").
    #[serde(default)]
    until: Option<String>,
}

/// Pause (for a while, or until resumed) or resume a schedule.
pub async fn set_enabled(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<On>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let mut s = found(&store, &name)?;
    let now = chrono::Utc::now();
    if b.on {
        schedule_plan::resume(&mut s.plan, &mut s.state, now);
        store.set_schedule_plan(s.id, &s.plan)?;
    } else {
        s.state.paused_until = match b.until.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
            Some(u) => Some(schedule::start_time(u, Local::now())?),
            None => None,
        };
    }
    store.set_schedule_state(s.id, &s.state)?;
    store.set_schedule_enabled(&name, b.on)?;
    shared.wake.notify_one();
    Ok(Json(
        json!({"name": name, "enabled": b.on, "until": s.state.paused_until.map(local)}),
    ))
}

#[derive(Deserialize)]
pub struct Skip {
    #[serde(default = "yes")]
    skip: bool,
}

fn yes() -> bool {
    true
}

/// Skip a timetable's next run, or stop skipping it.
pub async fn skip_next(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
    Json(b): Json<Skip>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let s = found(&store, &name)?;
    if !s.plan.kind.uses_cron() && b.skip {
        return Err(anyhow::anyhow!(
            "only schedules on a timetable can skip a run; pause this one instead"
        )
        .into());
    }
    store.update_schedule(
        &name,
        &schedule::Change {
            skip_next: Some(b.skip),
            ..Default::default()
        },
    )?;
    let next = s.next_run(chrono::Utc::now());
    Ok(Json(
        json!({"name": name, "skip": b.skip, "next_local": next.map(local)}),
    ))
}

/// A schedule's history, newest first, with the tasks behind each run.
pub async fn runs(State(shared): State<Arc<Shared>>, Path(name): Path<String>) -> ApiResult {
    let store = shared.store()?;
    let s = found(&store, &name)?;
    let quiet = crate::worker::quiet_hours(&store);
    let runs = store.schedule_runs(s.id, 200)?;
    let now = chrono::Utc::now();
    let mut v = schedule_json(&s, &runs[..runs.len().min(7)], quiet, now);
    v["show_as"] = json!(forge_core::reports::choice(
        &forge_core::reports::picks(&store)?,
        &s
    ));
    v["web"] = web_of(&shared, &s);
    v["works"] = works_of(&shared, &store, &s);
    // The brief its next run gets, for drilling in.
    v["next_brief"] = json!(schedule_plan::brief(
        &s.name,
        &s.plan,
        &s.state,
        s.state.runs + 1
    ));
    v["runs"] = json!(runs
        .iter()
        .map(|r| {
            let task = r.task_id.and_then(|id| store.get_task(id).ok().flatten());
            json!({
                "id": r.id, "n": r.n, "stage": stage_word(&r.stage), "outcome": r.outcome,
                "outcome_words": outcome_words(&r.outcome), "note": r.note, "score": r.score,
                "model": r.model, "task": r.task_id, "task_status": task.map(|t| t.status.as_str()),
                "started": r.started_at, "started_local": local(r.started_at),
                "minutes": r.ended_at.map(|e| (e - r.started_at).num_minutes()),
            })
        })
        .collect::<Vec<_>>());
    Ok(Json(v))
}

#[derive(Deserialize)]
pub struct Upcoming {
    #[serde(default)]
    days: Option<i64>,
}

/// Runs coming up in the next day or week, with quiet hours, for the
/// next-24-hours strip and the week view. Tasks set to run later are
/// included.
pub async fn upcoming(State(shared): State<Arc<Shared>>, Query(q): Query<Upcoming>) -> ApiResult {
    let days = q.days.unwrap_or(1).clamp(1, 14);
    let store = shared.store()?;
    let now = chrono::Utc::now();
    let until = now + chrono::Duration::days(days);
    let quiet = crate::worker::quiet_hours(&store);
    let mut items = Vec::new();
    for s in store.list_schedules()? {
        if !s.enabled {
            continue;
        }
        let runs = store.schedule_runs(s.id, 30)?;
        // How long its runs usually take, for the week view's blocks.
        let took: Vec<i64> = runs
            .iter()
            .filter_map(|r| r.ended_at.map(|e| (e - r.started_at).num_minutes()))
            .collect();
        let minutes = if took.is_empty() {
            10
        } else {
            (took.iter().sum::<i64>() / took.len() as i64).clamp(2, 240)
        };
        let c = s.cron_schedule();
        for (i, at) in schedule_plan::upcoming(&s.plan, &s.state, c.as_ref(), now, until)
            .into_iter()
            .enumerate()
        {
            let skipped = i == 0 && s.state.skip_next && s.state.next_at.is_none();
            items.push(json!({
                "name": s.name, "title": s.template.title, "kind": s.plan.kind.as_str(),
                "project": s.template.project,
                "at": at, "at_local": local(at), "minutes": minutes,
                "quiet": in_quiet(quiet, at), "skipped": skipped,
            }));
        }
    }
    for t in store.list_tasks(None)? {
        if t.status != TaskStatus::Queued {
            continue;
        }
        if let Some(at) = t.not_before.filter(|a| *a > now && *a <= until) {
            items.push(json!({
                "name": null, "task": t.id, "title": t.title, "kind": "later",
                "project": t.project,
                "at": at, "at_local": local(at), "minutes": 10,
                "quiet": in_quiet(quiet, at), "skipped": false,
            }));
        }
    }
    items.sort_by(|a, b| a["at"].as_str().cmp(&b["at"].as_str()));
    Ok(Json(json!({
        "from": now, "until": until, "days": days,
        "quiet_hours": quiet.map(|(a, b)| json!([a, b])),
        "items": items,
    })))
}

/// Hours the day timeline shows on each side of now.
const DAY_HOURS: i64 = 12;

/// The day timeline on Schedules: every run in the last 12 hours with the
/// place it ran, what it cost, and the cost hour by hour. What comes next
/// is in `upcoming`.
pub async fn day(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let now = chrono::Utc::now();
    let from = now - chrono::Duration::hours(DAY_HOURS);
    let cfg = &shared.env.config;
    let costs: std::collections::HashMap<i64, f64> =
        forge_core::costs::runs(&store, cfg, from, None)?
            .into_iter()
            .filter_map(|c| c.cost.map(|v| (c.run_id, v)))
            .collect();
    let tasks: std::collections::HashMap<i64, forge_core::store::Task> = store
        .list_tasks(None)?
        .into_iter()
        .map(|t| (t.id, t))
        .collect();
    let mut hours = vec![0.0_f64; DAY_HOURS as usize];
    let mut runs = Vec::new();
    for r in store.list_runs(None)? {
        if r.finished_at.is_some_and(|f| f < from) || r.started_at > now {
            continue;
        }
        let cost = costs.get(&r.id).copied();
        if let (Some(c), Some(f)) = (cost, r.finished_at) {
            let slot = (f - from).num_minutes() / 60;
            if let Some(h) = hours.get_mut(slot.clamp(0, DAY_HOURS - 1) as usize) {
                *h += c;
            }
        }
        let task = tasks.get(&r.task_id);
        runs.push(json!({
            "run_id": r.id, "task_id": r.task_id,
            "title": task.map(|t| t.title.as_str()).unwrap_or(""),
            "project": task.map(|t| t.project.as_str()),
            "backend": r.backend, "model": r.model, "status": r.status,
            "started_at": r.started_at, "finished_at": r.finished_at, "cost": cost,
        }));
    }
    let lanes: Vec<Value> = cfg
        .backends
        .iter()
        .filter(|b| b.kind != forge_core::backend::BackendKind::Human)
        .map(|b| json!({"name": b.name, "cloud": b.cloud, "local": b.is_local()}))
        .collect();
    Ok(Json(json!({
        "from": from, "now": now, "until": now + chrono::Duration::hours(DAY_HOURS),
        "lanes": lanes, "runs": runs,
        "hours": hours, "total": hours.iter().sum::<f64>(),
        "currency": forge_core::costs::effective(&store, &cfg.costs)?.currency,
    })))
}

pub async fn delete(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    shared.store()?.delete_schedule(&name)?;
    Ok(Json(json!({"deleted": name})))
}

/// Run a schedule now, without waiting for its time: its next run starts
/// straight away, as part of its history. A finished schedule starts again.
/// A timetable's next regular run stays as it was.
pub async fn run_now(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(name): Path<String>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let mut s = found(&store, &name)?;
    let batch = format!("schedule:{}", s.name);
    if let Some(t) = store.tasks_in_batch(&batch)?.into_iter().find(|t| {
        matches!(
            t.status,
            TaskStatus::Queued | TaskStatus::Running | TaskStatus::Checking
        )
    }) {
        return Err(crate::api::conflict(&format!(
            "its last run (task #{}) has not finished yet; open that task instead",
            t.id
        )));
    }
    let now = chrono::Utc::now();
    // Judge a run that just ended first, so the new one hears about it.
    let _ = schedule_plan::settle(&store, &mut s, now)?;
    // Run now skips Forge's own check, so no old change is passed on.
    s.state.probe_change.clear();
    let fired_before = s.last_fired_at;
    schedule_plan::run_now(&s.plan, &mut s.state, now);
    if !s.enabled {
        schedule_plan::resume(&mut s.plan, &mut s.state, now);
        s.state.next_at = Some(now);
        store.set_schedule_enabled(&s.name, true)?;
        s.enabled = true;
    }
    store.set_schedule_plan(s.id, &s.plan)?;
    store.set_schedule_state(s.id, &s.state)?;
    let fired = schedule_plan::fire(
        &store,
        &mut s,
        now,
        chrono::Duration::zero(),
        shared.env.config.default_profile.as_deref(),
        &shared.env.data_dir,
    )?
    .ok_or_else(|| anyhow::anyhow!("the schedule could not start; look at its history"))?;
    // A timetable keeps its regular time: this run was extra.
    if s.plan.kind.uses_cron() {
        if let Some(f) = fired_before {
            store.set_schedule_fired(s.id, f)?;
        }
    }
    store.add_note(
        fired.task.id,
        "forge",
        "message",
        &format!("You ran schedule '{}' now, outside its time.", s.name),
    )?;
    shared.wake.notify_one();
    Ok(Json(json!({"schedule": s.name, "task": fired.task.id})))
}

#[derive(Deserialize)]
pub struct Later {
    /// Words such as "tonight" or "in 2 hours"; empty or missing = now.
    #[serde(default)]
    at: Option<String>,
}

/// Start a task later, or (with no time) as soon as there is room.
pub async fn run_later(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<Later>,
) -> ApiResult {
    let at = parse_at(b.at.as_deref())?;
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| anyhow::anyhow!("no task {id}"))?;
    if matches!(task.status, TaskStatus::Running | TaskStatus::Checking) {
        return Err(crate::api::conflict("the task is already running"));
    }
    store.set_not_before(id, at)?;
    if matches!(task.status, TaskStatus::Waiting | TaskStatus::Draft) {
        store.set_task_status(id, TaskStatus::Queued)?;
    }
    shared.set_waiting_reason(id, None);
    shared.wake.notify_one();
    Ok(Json(json!({"task": id, "not_before": at})))
}

/// A start time from words, or None for "now".
pub(crate) fn parse_at(
    text: Option<&str>,
) -> anyhow::Result<Option<chrono::DateTime<chrono::Utc>>> {
    match text.map(str::trim) {
        None | Some("") | Some("now") => Ok(None),
        Some(t) => Ok(Some(schedule::start_time(t, Local::now())?)),
    }
}

/// Quiet hours: nothing new starts in them. "18-23", or empty to clear.
pub async fn set_quiet_hours(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<Value>,
) -> ApiResult {
    require_local(&device)?;
    let spec = b["hours"].as_str().unwrap_or_default().trim().to_string();
    if !spec.is_empty() && schedule::parse_hours(&spec).is_none() {
        return Err(anyhow::anyhow!(
            "give quiet hours as two hours, such as 18-23, or 22-6 over midnight"
        )
        .into());
    }
    shared
        .store()?
        .set_setting("quiet_hours", &Value::String(spec.clone()))?;
    shared.wake.notify_one();
    Ok(Json(json!({"quiet_hours": spec})))
}

/// A ready-made schedule from "Ideas to try". Their names start with
/// `starter-`, so they can be removed together.
struct Starter {
    name: &'static str,
    title: &'static str,
    when: &'static str,
    profile: &'static str,
    ask: &'static str,
}

const STARTER_PREFIX: &str = "starter-";

const STARTERS: &[Starter] = &[
    Starter {
        name: "starter-local-ai-news",
        title: "Local AI news",
        when: "every day at 7am",
        profile: "research",
        ask: "Find what is new for running AI models at home since yesterday: new releases of Ollama, llama.cpp and Open WebUI, and notable new open models that fit a 32 GB graphics card. At most 5 short points, each with its link. Say \"Nothing new\" if nothing is.",
    },
    Starter {
        name: "starter-forge-repo-check",
        title: "Forge repo check",
        when: "every day at 8am",
        profile: "research",
        ask: "Check the GitHub repository {repo}: did the latest checks on main pass, are there new issues or pull requests since yesterday, and is there a new security advisory for any of its Rust dependencies? Reply in 3 to 6 short lines with links. Say \"All quiet\" if nothing changed.",
    },
    Starter {
        name: "starter-power-vs-cloud",
        title: "Power vs cloud",
        when: "every monday at 8am",
        profile: "chat",
        ask: "Use forge_activity for the last 7 days. Say what running models on this PC cost in electricity, what the same work would have cost on the cloud models Forge compares with, and which model did the most work. 4 short lines, with money in my currency.",
    },
    Starter {
        name: "starter-disk-check",
        title: "Disk check",
        when: "every sunday at 6pm",
        profile: "chat",
        ask: "Use system_info. For each drive, say how much is free, and warn if one has less than 15% free. If one is low, say what usually takes room on a PC that runs local models (model downloads, Docker images, old installers) and how to tidy it safely. Do not delete anything.",
    },
    Starter {
        name: "starter-what-i-asked",
        title: "What I asked this week",
        when: "every friday at 4pm",
        profile: "chat",
        ask: "Use forge_activity for the last 7 days. Recap what I asked Forge this week in a few lines, then suggest 3 things I seem to do by hand that a Forge schedule could do for me, each with the words to set it up.",
    },
    Starter {
        name: "starter-watch-ollama",
        title: "Watch the Ollama releases page",
        when: "0 9-17 * * MON-FRI",
        profile: "research",
        ask: "Open https://github.com/ollama/ollama/releases with web_fetch. Use recall to find the newest Ollama release you saw last time, and remember the newest one you see now. If there is a newer release, say what it is and its 3 most useful changes, with the link. If nothing changed, reply only \"No change\".",
    },
    Starter {
        name: "starter-nz-tech-news",
        title: "NZ tech news",
        when: "every day at 6pm",
        profile: "research",
        ask: "Find today's notable technology news from New Zealand: startups, government technology, internet and power infrastructure. At most 5 items, one line each, with links.",
    },
    Starter {
        name: "starter-week-wrap-up",
        title: "Week wrap-up",
        when: "every friday at 5pm",
        profile: "chat",
        ask: "Use forge_activity for the last 7 days and list_schedules. Write a short wrap-up of the week: what finished, what failed or is waiting for me, which schedules ran and how they went, and one thing to look at on Monday.",
    },
];

/// The starter ideas, with whether each is already added.
pub async fn starters(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let have: Vec<String> = store
        .list_schedules()?
        .into_iter()
        .map(|s| s.name)
        .collect();
    let repo = shared.env.config.update.source();
    let list: Vec<Value> = STARTERS
        .iter()
        .filter(|s| repo.is_some() || !s.ask.contains("{repo}"))
        .map(|s| {
            let cron = schedule::from_words(s.when).unwrap_or_default();
            // describe() has no words for an hour range.
            let when = if cron
                .split_whitespace()
                .nth(1)
                .is_some_and(|h| h.contains('-'))
            {
                "every hour, 9:00 to 17:00 on weekdays".to_string()
            } else {
                schedule::describe(&cron)
            };
            json!({
                "name": s.name,
                "title": s.title,
                "when": when,
                "web": s.profile == "research",
                "ask": s.ask.replace("{repo}", repo.as_deref().unwrap_or("")),
                "added": have.iter().any(|h| h == s.name),
            })
        })
        .collect();
    Ok(Json(json!({
        "starters": list,
        "added": have.iter().filter(|h| h.starts_with(STARTER_PREFIX)).count(),
    })))
}

#[derive(Deserialize)]
pub struct StarterPick {
    /// Which to add; empty adds them all.
    #[serde(default)]
    pub names: Vec<String>,
}

/// Add starter schedules: the ones named, or all of them. Ones already
/// added are left as they are.
pub async fn add_starters(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Json(b): Json<StarterPick>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let have: Vec<String> = store
        .list_schedules()?
        .into_iter()
        .map(|s| s.name)
        .collect();
    let repo = shared.env.config.update.source();
    let mut added = Vec::new();
    for s in STARTERS {
        if !b.names.is_empty() && !b.names.iter().any(|n| n == s.name) {
            continue;
        }
        if have.iter().any(|h| h == s.name) {
            continue;
        }
        let ask = match (&repo, s.ask.contains("{repo}")) {
            (None, true) => continue,
            (r, _) => s.ask.replace("{repo}", r.as_deref().unwrap_or("")),
        };
        let args = json!({"kind": "timetable", "when": s.when, "ask": ask});
        let (plan, cron) = schedule_plan::plan_from_args(&args, chrono::Utc::now())?;
        store.add_schedule_with(
            s.name,
            cron.as_deref().unwrap_or(""),
            &TaskTemplate {
                project: "inbox".into(),
                title: s.title.into(),
                spec: ask,
                profile: Some(s.profile.into()),
                ..Default::default()
            },
            &plan,
        )?;
        added.push(s.name);
    }
    shared.wake.notify_one();
    Ok(Json(json!({"added": added})))
}

/// Remove every starter schedule in one go. Their past runs stay as tasks.
pub async fn remove_starters(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    require_local(&device)?;
    let store = shared.store()?;
    let mut removed = Vec::new();
    for s in store.list_schedules()? {
        if s.name.starts_with(STARTER_PREFIX) {
            store.delete_schedule(&s.name)?;
            removed.push(s.name);
        }
    }
    Ok(Json(json!({"removed": removed})))
}
