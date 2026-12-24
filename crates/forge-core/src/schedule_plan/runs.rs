//! Running a schedule: resume, run now, settling outcomes, firing and tool tracking.

use super::*;

/// Resume a paused schedule. One that paused itself starts afresh: its
/// failure and no-gain counts are cleared, a loop that used up its runs
/// gets a few more, and a loop runs again straight away.
pub fn resume(plan: &mut Plan, state: &mut State, now: DateTime<Utc>) {
    let paused_itself = state.paused_why.take().is_some();
    state.paused_until = None;
    if !paused_itself {
        return;
    }
    state.fail_streak = 0;
    state.no_gain = 0;
    state.tries = 0;
    match plan.kind {
        Kind::Retry | Kind::Rounds => {
            if let Some(max) = plan.max_runs.filter(|m| state.runs >= *m) {
                plan.max_runs = Some(state.runs + (max / 2).max(2));
            }
            if plan.kind == Kind::Retry {
                state.started_at = Some(now);
            }
            state.next_at = Some(now);
        }
        Kind::Watch if state.then_stage => state.next_at = Some(now),
        _ => {}
    }
}

/// Run a schedule now: its next run is due straight away. A finished one
/// is started again; a one-off gets its retries back.
pub fn run_now(plan: &Plan, state: &mut State, now: DateTime<Utc>) {
    if state.finished.take().is_some() {
        state.tries = 0;
        state.fail_streak = 0;
        state.no_gain = 0;
        if plan.kind == Kind::Watch {
            state.then_stage = false;
        }
        if plan.kind == Kind::Retry {
            state.started_at = Some(now);
        }
    }
    state.skip_next = false;
    state.next_at = Some(now);
}

/// Something about a schedule the person should hear: a title and a body.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    /// It paused itself and needs the person.
    pub needs_you: bool,
}

/// How long a run waits for its review score before Forge judges it
/// without one.
pub(super) const WAIT_FOR_SCORE_MINUTES: i64 = 15;

/// If the schedule's open run has ended, judge it, record it, score how
/// the model used the schedule tools, and move the schedule on. Returns a
/// notice when the schedule finished or needs you.
pub fn settle(
    store: &crate::store::Store,
    s: &mut crate::store::Schedule,
    now: DateTime<Utc>,
) -> Result<Option<Notice>> {
    use crate::store::TaskStatus;
    let Some(run) = store
        .schedule_runs(s.id, 5)?
        .into_iter()
        .find(|r| r.outcome == Outcome::Running.as_str())
    else {
        return Ok(None);
    };
    let task = match run.task_id {
        Some(id) => store.get_task(id)?,
        None => None,
    };
    let mut ended = Ended::default();
    let mut model = String::new();
    let mut task_id = None;
    match &task {
        None => ended.error = "its task was deleted".into(),
        Some(t) => {
            task_id = Some(t.id);
            match t.status {
                TaskStatus::Done | TaskStatus::NeedsReview => ended.worked = true,
                TaskStatus::Failed | TaskStatus::Cancelled => {}
                // Still going, or waiting for the person.
                _ => return Ok(None),
            }
            let runs = store.list_runs(Some(t.id))?;
            if let Some(last) = runs.iter().max_by_key(|r| r.id) {
                model = last.model.clone();
                if !ended.worked {
                    ended.error = last
                        .error
                        .clone()
                        .unwrap_or_else(|| format!("the task was {}", t.status.as_str()));
                }
                ended.check_passed = store
                    .list_events(last.id)?
                    .iter()
                    .rev()
                    .find(|e| e.kind == "check")
                    .and_then(|e| e.data.get("passed").and_then(Value::as_bool));
            }
            ended.reported = store
                .list_notes(t.id)?
                .into_iter()
                .rev()
                .find(|n| n.kind == "outcome" && n.at >= run.started_at)
                .and_then(|n| serde_json::from_str(&n.body).ok());
            ended.score = store
                .grades_for_task(t.id)?
                .into_iter()
                .rev()
                .find_map(|g| g.score);
            // A round judged by its score waits a little for the score.
            if ended.worked
                && s.plan.kind == Kind::Rounds
                && s.plan.min_score.is_some()
                && ended.score.is_none()
                && now - t.updated_at < Duration::minutes(WAIT_FOR_SCORE_MINUTES)
            {
                return Ok(None);
            }
        }
    }
    let (outcome, note, honest) = judge(&s.plan, &s.state, &ended);
    store.finish_schedule_run(run.id, outcome, &note, ended.score, &model)?;
    // How well the model used the schedule tools.
    if s.plan.kind.loops() && ended.worked && !model.is_empty() {
        store.add_tool_score(
            &model,
            "outcome",
            ended.reported.is_some(),
            task_id,
            "task",
            s.plan.kind.as_str(),
        )?;
        if let Some(h) = honest {
            store.add_tool_score(&model, "honest", h, task_id, "task", &note)?;
        }
    }
    let step = advance(&s.plan, &mut s.state, outcome, &note, ended.score, now);
    let title = s.template.title.clone();
    let notice = match step {
        Step::Continue => None,
        Step::Finished(why) => {
            s.state.finished = Some(why.clone());
            s.state.next_at = None;
            (s.plan.kind != Kind::Timetable).then(|| Notice {
                title: format!("Schedule finished: {title}"),
                body: why,
                needs_you: false,
            })
        }
        Step::NeedsYou(why) => {
            store.set_schedule_enabled(&s.name, false)?;
            s.enabled = false;
            s.state.paused_why = Some(why.clone());
            s.state.next_at = None;
            Some(Notice {
                title: format!("Schedule needs you: {title}"),
                body: format!("It paused itself: {why}. Look on the Schedules page, then resume, edit or delete it."),
                needs_you: true,
            })
        }
    };
    store.set_schedule_state(s.id, &s.state)?;
    Ok(notice)
}

/// A run a schedule started.
#[derive(Debug, Clone)]
pub struct Fired {
    pub task: crate::store::Task,
    /// Cron runs missed while the PC was off: how many, first and last.
    pub missed: Option<crate::schedule::Due>,
}

/// A folder of the person's own for a schedule's runs to work in: one
/// that is there and is not one Forge made in its data folder (scratch,
/// task folders, worktrees). Only for a project with no folder, since a
/// project's folder already says where its tasks work.
pub fn own_folder(
    store: &crate::store::Store,
    project: &str,
    path: &std::path::Path,
    data_dir: &std::path::Path,
) -> Option<String> {
    let has_root = store
        .get_project(project)
        .ok()
        .flatten()
        .is_some_and(|p| p.root.is_some());
    (!has_root && path.is_absolute() && path.is_dir() && !path.starts_with(data_dir))
        .then(|| path.to_string_lossy().to_string())
}

/// Schedules made before 0.95.2 kept only the ask: each run lost the
/// role (so its commands) and the folder of the task that made it. Take
/// them from that task, once, and keep them on the schedule. True when
/// the schedule changed.
pub fn fill_from_maker(
    store: &crate::store::Store,
    s: &mut crate::store::Schedule,
    data_dir: &std::path::Path,
) -> Result<bool> {
    let t = &s.template;
    if t.role.is_some() || t.folder.is_some() || t.profile.is_some() {
        return Ok(false);
    }
    let Some(maker) = s
        .plan
        .made_by_task
        .and_then(|id| store.get_task(id).ok().flatten())
    else {
        return Ok(false);
    };
    if maker.project != t.project {
        return Ok(false);
    }
    let folder = maker
        .workspace
        .as_deref()
        .and_then(|w| own_folder(store, &t.project, std::path::Path::new(w), data_dir));
    if maker.role.is_none() && folder.is_none() {
        return Ok(false);
    }
    s.template.role = maker.role.clone();
    s.template.folder = folder;
    store.set_schedule_template(s.id, &s.template)?;
    Ok(true)
}

/// Start the schedule's next run if it is due: make its task with the
/// brief for where it is up to, and a row of history. A skipped run is
/// recorded and not started. `min_gap` keeps timetables from firing too
/// often. A template with no profile whose words need the web (news,
/// look-ups) runs with the research profile, unless `default_profile` is
/// set. Each run gets the template's role, and works in its folder.
pub fn fire(
    store: &crate::store::Store,
    s: &mut crate::store::Schedule,
    now: DateTime<Utc>,
    min_gap: Duration,
    default_profile: Option<&str>,
    data_dir: &std::path::Path,
) -> Result<Option<Fired>> {
    use crate::store::TaskStatus;
    // Paused until a time: it resumes by itself.
    if !s.enabled {
        match s.state.paused_until {
            Some(t) if now >= t => {
                store.set_schedule_enabled(&s.name, true)?;
                s.enabled = true;
                s.state.paused_until = None;
                s.state.paused_why = None;
                store.set_schedule_state(s.id, &s.state)?;
            }
            _ => return Ok(None),
        }
    }
    if s.state.finished.is_some() {
        return Ok(None);
    }
    // Not while the task from its last firing is still queued or running.
    let batch = format!("schedule:{}", s.name);
    let unfinished = store.tasks_in_batch(&batch)?.into_iter().any(|t| {
        matches!(
            t.status,
            TaskStatus::Queued
                | TaskStatus::Running
                | TaskStatus::Checking
                | TaskStatus::HandedBack
        )
    });
    if unfinished {
        return Ok(None);
    }
    let since = s.last_fired_at.unwrap_or(s.created_at);
    let cron_due = match (s.plan.kind.uses_cron(), s.cron_schedule()) {
        (true, Some(c)) => {
            if s.last_fired_at.is_some_and(|l| now - l < min_gap) && s.state.next_at.is_none() {
                None
            } else {
                crate::schedule::due_between(&c, since, now)
            }
        }
        _ => None,
    };
    if !due_now(&s.plan, &s.state, cron_due.is_some(), now) {
        return Ok(None);
    }
    if s.state.skip_next && s.state.next_at.is_none() && cron_due.is_some() {
        s.state.skip_next = false;
        store.add_schedule_run(
            s.id,
            None,
            s.state.runs + 1,
            "run",
            Outcome::Skipped,
            "skipped, as you asked",
        )?;
        store.set_schedule_state(s.id, &s.state)?;
        store.set_schedule_fired(s.id, now)?;
        return Ok(None);
    }
    s.state.runs += 1;
    s.state.started_at.get_or_insert(now);
    let n = s.state.runs;
    let stage = match s.plan.kind {
        Kind::Watch if s.state.then_stage => "then",
        Kind::Watch => "check",
        Kind::Rounds => "round",
        Kind::Retry => "try",
        _ if s.state.tries > 0 => "retry",
        _ => "run",
    };
    fill_from_maker(store, s, data_dir)?;
    let t = &s.template;
    let mut spec = run_spec(&s.plan, &s.state, &t.spec);
    if let Some(b) = brief(&s.name, &s.plan, &s.state, n) {
        spec = format!("{spec}\n\n---\nFrom the schedule:\n{b}");
    }
    let task = store.add_task(&crate::store::NewTask {
        project: t.project.clone(),
        title: run_title(&s.plan, &s.state, &t.title),
        spec,
        kind: t.kind.clone(),
        model: t.model.clone(),
        backend: t.backend.clone(),
        profile: t.profile.clone().or_else(|| {
            crate::permissions::web_profile_for(
                &t.title,
                &t.spec,
                t.role.as_deref(),
                t.kind.as_deref(),
                default_profile,
            )
            .map(|(p, _)| p.to_string())
        }),
        role: t.role.clone(),
        reviewer: None,
        queued: true,
        batch: Some(batch),
        ..Default::default()
    })?;
    if let Some(f) = t.folder.as_deref() {
        if std::path::Path::new(f).is_dir() {
            store.set_task_workspace(task.id, f, None)?;
        } else {
            store.add_note(
                task.id,
                "forge",
                "message",
                &format!(
                    "This schedule works in {f}, which is not there now, so this run has a folder of its own."
                ),
            )?;
        }
    }
    let task = store.get_task(task.id)?.unwrap_or(task);
    store.add_note(
        task.id,
        "forge",
        "message",
        &format!(
            "Created by schedule '{}' ({}, {stage} {n}).",
            s.name,
            s.plan.kind.label().to_lowercase()
        ),
    )?;
    store.add_schedule_run(s.id, Some(task.id), n, stage, Outcome::Running, "")?;
    s.state.next_at = None;
    store.set_schedule_state(s.id, &s.state)?;
    store.set_schedule_fired(s.id, now)?;
    Ok(Some(Fired {
        task,
        missed: cron_due.filter(|d| d.missed() > 0),
    }))
}

/// How well each model uses the schedule tools, from tool scores: the
/// tiles, a weekly series and a row per model, for Look back.
pub fn tracking(scores: &[crate::store::ToolScore], now: DateTime<Utc>, weeks: i64) -> Value {
    use serde_json::json;
    use std::collections::BTreeMap;
    let share = |ok: usize, all: usize| (all > 0).then_some(ok as f64 / all as f64);
    let tally = |list: &[&crate::store::ToolScore], metric: &str| {
        let m: Vec<_> = list.iter().filter(|s| s.metric == metric).collect();
        (m.iter().filter(|s| s.ok).count(), m.len())
    };
    let since = now - Duration::days(30);
    let before = now - Duration::days(60);
    let real: Vec<&crate::store::ToolScore> =
        scores.iter().filter(|s| s.source == "task").collect();
    let recent: Vec<_> = real.iter().copied().filter(|s| s.at >= since).collect();
    let older: Vec<_> = real
        .iter()
        .copied()
        .filter(|s| s.at < since && s.at >= before)
        .collect();
    let (k_ok, k_all) = tally(&recent, "kind");
    let (o_ok, o_all) = tally(&recent, "outcome");
    let (w_ok, w_all) = tally(&recent, "wait");
    let (ko_ok, ko_all) = tally(&older, "kind");
    let (oo_ok, oo_all) = tally(&older, "outcome");
    let waited_before = older.iter().filter(|s| s.metric == "wait" && !s.ok).count();
    let tiles = json!({
        "calls": recent.iter().filter(|s| s.metric != "honest").count(),
        "kind": share(k_ok, k_all), "kind_n": k_all, "kind_before": share(ko_ok, ko_all),
        "outcome": share(o_ok, o_all), "outcome_n": o_all, "outcome_before": share(oo_ok, oo_all),
        "waited": w_all - w_ok, "checked_back": w_ok, "waited_before": waited_before,
    });
    // Weekly, oldest first, ending now.
    let mut series = Vec::new();
    for w in (0..weeks).rev() {
        let end = now - Duration::days(7 * w);
        let start = end - Duration::days(7);
        let wk: Vec<&crate::store::ToolScore> = scores
            .iter()
            .filter(|s| s.at >= start && s.at < end)
            .collect();
        let real: Vec<_> = wk.iter().copied().filter(|s| s.source == "task").collect();
        let (a, b) = tally(&real, "kind");
        let (c, d) = tally(&real, "outcome");
        let (e, f) = tally(&wk, "practice");
        series.push(json!({
            "week_ending": end, "label": end.with_timezone(&Local).format("%d %b").to_string(),
            "kind": share(a, b), "kind_n": b, "outcome": share(c, d), "outcome_n": d,
            "practice": share(e, f), "practice_n": f,
        }));
    }
    // Per model, last 30 days; practice from its latest set.
    let mut by: BTreeMap<String, Vec<&crate::store::ToolScore>> = BTreeMap::new();
    for s in scores
        .iter()
        .filter(|s| s.at >= since && !s.model.is_empty())
    {
        by.entry(s.model.clone()).or_default().push(s);
    }
    let models: Vec<Value> = by
        .into_iter()
        .map(|(model, list)| {
            let real: Vec<_> = list
                .iter()
                .copied()
                .filter(|s| s.source == "task")
                .collect();
            let (a, b) = tally(&real, "kind");
            let (c, d) = tally(&real, "outcome");
            let (e, f) = tally(&real, "honest");
            let waited = real.iter().filter(|s| s.metric == "wait" && !s.ok).count();
            // The newest answer to each practice question.
            let mut latest: BTreeMap<&str, (DateTime<Utc>, bool)> = BTreeMap::new();
            for p in list.iter().filter(|s| s.metric == "practice") {
                let e = latest.entry(p.detail.as_str()).or_insert((p.at, p.ok));
                if p.at >= e.0 {
                    *e = (p.at, p.ok);
                }
            }
            let missed: Vec<&str> = latest
                .iter()
                .filter(|(_, v)| !v.1)
                .map(|(k, _)| *k)
                .collect();
            json!({
                "model": model,
                "calls": real.iter().filter(|s| s.metric != "honest").count(),
                "kind": share(a, b), "kind_n": b,
                "outcome": share(c, d), "outcome_n": d,
                "honest": share(e, f), "honest_n": f,
                "waited": waited,
                "practice_ok": latest.values().filter(|v| v.1).count(), "practice_n": latest.len(),
                "practice_missed": missed,
            })
        })
        .collect();
    json!({"tiles": tiles, "weeks": series, "models": models})
}
