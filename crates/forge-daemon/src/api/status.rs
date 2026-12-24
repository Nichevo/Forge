//! `/api/status`: everything the window shows at a glance, and the agents' readings.

use super::*;

pub(super) async fn status(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
) -> ApiResult {
    let store = shared.store()?;
    let running: Vec<_> = shared
        .running
        .locked()
        .values()
        .map(|(t, _)| t.snapshot())
        .collect();
    // The sampler's latest reading; NVML is only opened once, by it.
    let reading = shared.reading();
    let gpus = match &reading {
        Some(r) => r.gpus.clone(),
        None => tokio::task::spawn_blocking(|| forge_core::Monitor::new().gpus())
            .await
            .unwrap_or_default(),
    };
    // Which project each running task and each approval belongs to, so
    // the window can show one project at a time.
    let mut task_projects = serde_json::Map::new();
    // And which epic, so an epic's page and list show what waits for you.
    let mut task_epics = serde_json::Map::new();
    let ids = running
        .iter()
        .map(|r| r.task_id)
        .chain(
            store
                .list_approvals(Some(ApprovalStatus::Pending))?
                .iter()
                .map(|a| a.task_id),
        )
        .collect::<Vec<i64>>();
    // And each one's title, for the Inbox list.
    let mut task_titles = serde_json::Map::new();
    for id in ids {
        if let Some(t) = store.get_task(id)? {
            task_titles.insert(id.to_string(), json!(t.title));
            task_projects.insert(id.to_string(), json!(t.project));
            if let Some(e) = t.epic_id {
                task_epics.insert(id.to_string(), json!(e));
            }
        }
    }
    // Every queued task, with why it has not started.
    let mut queued_list = store.tasks_with_status(TaskStatus::Queued)?;
    queued_list.extend(store.tasks_with_status(TaskStatus::HandedBack)?);
    queued_list.sort_by_key(|t| t.id);
    let all = store.list_tasks(None)?;
    let queue_why = {
        let reasons = shared.waiting_reasons.locked().clone();
        crate::gui_api::queue_reasons(&all, &reasons)
    };
    let to_read = crate::gui_api::to_read(&store, &all)?;
    let earlier = crate::gui_api::earlier(&store, &all)?;
    let queued_tasks: Vec<Value> = queued_list
        .iter()
        .map(|t| {
            json!({
                "id": t.id,
                "title": t.title,
                "project": t.project,
                "status": t.status,
                "bump": t.bump,
                "not_before": t.not_before,
                "why": queue_why.get(&t.id),
            })
        })
        .collect();
    // Each running task's command as it prints, for its card.
    let running: Vec<Value> = running
        .into_iter()
        .map(|r| {
            let mut v = json!(r);
            if let Some((id, line, waiting)) = forge_core::live::line_for_task(r.task_id) {
                v["live"] = json!({"id": id, "line": line, "waiting": waiting});
            }
            v
        })
        .collect();
    // The Terminal panel's bar.
    let terminal = json!({
        "running": forge_core::live::list().iter().filter(|i| i.ended.is_none()).count(),
        "waiting": forge_core::live::waiting_count(),
    });
    let mut out = json!({
        "running": running,
        "queued": queued_list.len(),
        "waiting": store
            .tasks_with_status(TaskStatus::Waiting)?
            .into_iter()
            .map(|t| {
                let why = forge_core::waiting::for_task(&store, &t).ok().flatten();
                let mut v = json!(t);
                // What it asks, or proposes, so Home can answer it in place.
                if why.as_ref().is_some_and(|w| w.kind == "question") {
                    v["asked"] = open_question(&store, &t).unwrap_or(Value::Null);
                }
                v["proposal"] = json!(forge_core::steps::open_proposal(&store, &t).ok().flatten());
                v["web_offer"] = json!(store
                    .list_notes(t.id)
                    .is_ok_and(|n| web_offer(&shared, &t, &n)));
                v["waiting"] = json!(why);
                v
            })
            .collect::<Vec<_>>(),
        // Models the scout tried, waiting for Keep or Remove.
        "scout_decide": crate::scout_api::to_decide(&store)?,
        // The bench and model trials at night, for the Background line.
        "background": crate::bench_api::background(&shared)?,
        // Epic plans waiting for your answers and OK.
        "epic_reviews": store
            .list_epics()?
            .into_iter()
            .filter(|e| !e.archived && e.stage == "review" && e.proposal.is_some())
            .map(|e| {
                let p = e.proposal.as_ref().map(|p| &p.plan);
                json!({
                    "id": e.id, "goal": e.goal, "project": e.project,
                    "questions": p.map_or(0, |p| p.questions.len()),
                    "steps": p.map_or(0, |p| p.tasks.len()),
                    "planner_task": e.planner_task,
                })
            })
            .collect::<Vec<_>>(),
        // Paused by you, waiting for Resume.
        "paused": store
            .tasks_with_status(TaskStatus::Paused)?
            .into_iter()
            .map(|t| json!({"id": t.id, "title": t.title, "project": t.project, "updated_at": t.updated_at}))
            .collect::<Vec<_>>(),
        "pending_approvals": store.list_approvals(Some(ApprovalStatus::Pending))?,
        "suggested": suggested_tasks(&store)?,
        "missed_schedules": *shared.missed.locked(),
        // Which project each running task and each approval belongs to,
        // so the window can show one project at a time.
        "task_projects": task_projects,
        "task_titles": task_titles,
        "to_read": to_read,
        // Work that ended in the last two weeks, epic steps included, for
        // the Inbox's folded "Done" group.
        "earlier": earlier,
        "task_epics": task_epics,
        "backends": shared.env.config.backends.iter().map(|b| json!({"name": b.name, "cloud": b.cloud})).collect::<Vec<_>>(),
        "quiet_hours": match store.get_setting("quiet_hours")? {
            Some(Value::String(h)) if !h.is_empty() => Some(h),
            _ => None,
        },
        "gpus": gpus,
        "reading": reading,
        "waiting_reasons": queue_why,
        "queued_tasks": queued_tasks,
        "limits": shared.env.config.limits,
        "cloud_ready": shared.env.config.cloud.backend.is_some(),
        "stepping_aside": *shared.stepping_aside.locked(),
        "stepping_aside_since": shared.aside.locked().open.as_ref().map(|o| o.from),
        "problems_unseen": store.unseen_problems()?,
        "noticed": crate::noticed_api::showing(&store, 5),
        "bench": forge_core::bench::headline(&store).ok().flatten(),
        "currency": forge_core::costs::effective(&store, &shared.env.config.costs)?.currency,
        "cloud_backend": shared.env.config.cloud.backend,
        "cloud_backends": shared
            .env
            .config
            .backends
            .iter()
            .filter(|b| b.cloud)
            .map(|b| b.name.clone())
            .collect::<Vec<_>>(),
        "on_hold": *shared.on_hold.locked(),
        "tray": shared.tray_running(),
        "tray_notify": crate::gui_api::tray_notify(&store)?,
        "tray_report": *shared.tray_report.locked(),
        "latest_notice": shared.notices.locked().back().map(|n| n.id),
        "agents": agents_now(&shared),
        "version": forge_core::update::CURRENT_VERSION,
        "update_available": *shared.update.locked(),
        "update_checked": *shared.update_checked.locked(),
        "update_when_quiet": *shared.update_when_quiet.locked(),
    });
    // Files on this PC can only be attached from its own window.
    out["main_pc"] = json!(device.role == "local");
    // Notes that wait for a moment, and the ones whose moment came.
    out["notes"] = crate::moments_api::showing(&store)?;
    // The last notices' ids, so the bell can count the ones not seen.
    out["notice_recent"] = json!(shared
        .notices
        .locked()
        .iter()
        .rev()
        .take(99)
        .map(|n| n.id)
        .collect::<Vec<_>>());
    out["terminal"] = terminal;
    // Pause everything, while it lasts.
    out["pause_all"] = crate::pause_all_api::status(&shared);
    // Outside tools (Claude Code, scripts) and how each said it is.
    out["outside"] = crate::outside_api::list();
    out["pc_care"] = crate::pccare_api::headline(&shared);
    // Schedules shown as Reports and their new issues, for the sidebar.
    out["reports"] =
        crate::reports_api::summary(&store, &all, &forge_core::reports::report_names(&store)?)?;
    // Moves the line-up suggests: promote a model, or move one out.
    out["lineup_decide"] = json!(crate::lineup_api::to_decide(&store)?);
    // Epics near or past their budget, waiting for Raise, Pause or Carry on.
    out["budget_decide"] = json!(forge_core::epic_budget::to_decide(
        &store,
        &shared.env.config
    )?);
    Ok(Json(out))
}

/// The other PCs' last GPU readings, asking again in the background when
/// they are over 5 seconds old. A PC that is off made every status call
/// wait out a 5-second timeout before; now only the background ask waits.
pub(super) fn agents_now(shared: &Arc<Shared>) -> Value {
    let mut cached = shared.agent_reports.locked();
    let stale = cached
        .0
        .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(5));
    if stale
        && shared
            .env
            .config
            .backends
            .iter()
            .any(|b| b.agent_url.is_some())
    {
        // Marked as asked now, so only one ask is out at a time.
        cached.0 = Some(std::time::Instant::now());
        let shared = shared.clone();
        tokio::spawn(async move {
            let fresh = agents(&shared).await;
            let mut c = shared.agent_reports.locked();
            c.0 = Some(std::time::Instant::now());
            c.1 = fresh;
        });
    }
    cached.1.clone()
}

/// GPU readings from the agents on other PCs.
pub(super) async fn agents(shared: &Shared) -> Value {
    let mut out = Vec::new();
    for b in shared
        .env
        .config
        .backends
        .iter()
        .filter(|b| b.agent_url.is_some())
    {
        let entry = match forge_core::agent::report(b, &shared.env.secrets).await {
            Ok(Some(r)) => json!({"backend": b.name, "report": r}),
            Ok(None) => continue,
            Err(e) => json!({"backend": b.name, "error": format!("{e:#}")}),
        };
        out.push(entry);
    }
    Value::Array(out)
}

/// The question a waiting task asks, with the answers it offers, if it
/// asked one with the ask_human tool.
pub(crate) fn open_question(store: &Store, task: &Task) -> anyhow::Result<Value> {
    let Some(q) = store
        .list_notes(task.id)?
        .into_iter()
        .rev()
        .find(|n| n.kind == "question")
    else {
        return Ok(Value::Null);
    };
    for r in store.list_runs(Some(task.id))?.iter().rev().take(3) {
        if let Some(e) = store.list_events(r.id)?.into_iter().rev().find(|e| {
            e.kind == "question"
                && e.data["question"].as_str().map(str::trim) == Some(q.body.trim())
        }) {
            return Ok(e.data.get("asked").cloned().unwrap_or(Value::Null));
        }
    }
    Ok(json!({"questions": [{"question": q.body.trim()}]}))
}

/// The newest checklist the model keeps for a task, if any.
pub(super) fn checklist(store: &Store, task: &Task) -> anyhow::Result<Value> {
    Ok(store
        .list_notes(task.id)?
        .into_iter()
        .rev()
        .find(|n| n.kind == "checklist")
        .and_then(|n| serde_json::from_str(&n.body).ok())
        .unwrap_or(Value::Null))
}

/// Follow-up tasks models suggested that you have not started or dropped.
pub(super) fn suggested_tasks(store: &Store) -> anyhow::Result<Vec<Value>> {
    let mut out = Vec::new();
    for n in store.notes_of_kind(forge_core::runner::SUGGESTED_NOTE, 50)? {
        if let Some(t) = store.get_task(n.task_id)? {
            if t.status == TaskStatus::Ready {
                out.push(json!({"id": t.id, "title": t.title, "project": t.project, "spec": t.spec, "why": n.body, "at": n.at}));
            }
        }
    }
    Ok(out)
}
