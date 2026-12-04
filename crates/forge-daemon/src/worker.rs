//! The queue worker and the scheduler.

use forge_core::Locked;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use chrono::Utc;
use forge_core::backend::{Backend, BackendConfig, BackendKind};
use forge_core::runner::{run_task, Answer, Outcome, RunHooks, RunOptions};
use forge_core::store::{RunStatus, Task, TaskStatus};
use serde_json::Value;
use tokio::sync::oneshot;

use crate::{AvailableUpdate, Missed, RunningTask, Shared, UpdateCheck};

/// How a running task reports back to the service.
struct DaemonHooks {
    shared: Arc<Shared>,
    task_id: i64,
    title: String,
}

impl RunHooks for DaemonHooks {
    fn token(&mut self, text: &str) {
        if let Some((t, _)) = self.shared.running.locked().get_mut(&self.task_id) {
            t.live.push_str(text);
            let len = t.live.chars().count();
            if len > 4000 {
                t.live = t.live.chars().skip(len - 4000).collect();
            }
        }
    }

    fn paused(&mut self, why: Option<&str>) {
        if let Some((t, _)) = self.shared.running.locked().get_mut(&self.task_id) {
            t.paused = why.map(str::to_string);
            // Time spent stepping aside does not count towards the run time limit.
            match why {
                Some(_) => t.clock.pause(),
                None => t.clock.resume(),
            }
        }
    }

    fn event(&mut self, kind: &str, data: &Value) {
        if kind == "context" {
            if let Some((t, _)) = self.shared.running.locked().get_mut(&self.task_id) {
                t.context = data["used"].as_u64().zip(data["window"].as_u64());
            }
        }
        if kind == "decision" {
            if let Some((t, _)) = self.shared.running.locked().get_mut(&self.task_id) {
                let action = data["action"].as_str().unwrap_or("").trim();
                if !action.is_empty() {
                    t.step = Some(forge_core::tools::truncate_middle(action, 160));
                }
            }
        }
        if kind == "tool-call" {
            if let Some((t, _)) = self.shared.running.locked().get_mut(&self.task_id) {
                t.steps += 1;
                t.live.push_str(&format!(
                    "\n[tool] {}\n",
                    data["name"].as_str().unwrap_or("")
                ));
            }
        }
    }

    fn approve(
        &mut self,
        id: i64,
        action: &str,
        reason: &str,
        details: &forge_core::explain::Details,
    ) -> impl std::future::Future<Output = Answer> + Send {
        let (tx, rx) = oneshot::channel();
        self.shared.approvals.locked().insert(id, tx);
        let clock = self
            .shared
            .running
            .locked()
            .get(&self.task_id)
            .map(|(t, _)| t.clock.clone());
        let shared = self.shared.clone();
        let hours = shared.env.config.daemon.approval_timeout_hours.max(1) as u64;
        let title = format!("Approve? Task {}: {}", self.task_id, self.title);
        let explained = details.lines();
        let body = if explained.is_empty() {
            format!("{action}\nWhy it asks: {reason}\nApproval #{id}")
        } else {
            format!("{action}\n{explained}\nAsking because {reason}\nApproval #{id}")
        };
        async move {
            // Waiting for you does not count towards the run time limit.
            if let Some(c) = &clock {
                c.pause();
            }
            shared.notify(&title, &body, "question").await;
            let answer = match tokio::time::timeout(Duration::from_secs(hours * 3600), rx).await {
                Ok(Ok(a)) => a,
                _ => Answer::Later,
            };
            shared.approvals.locked().remove(&id);
            if let Some(c) = &clock {
                c.resume();
            }
            answer
        }
    }
}

/// May this task start on `backend` now? Checks the per-backend slots,
/// the overall `[limits]` and, for a GPU on this PC, whether the model fits
/// in VRAM without spilling into system RAM. `Err` says why it waits.
async fn check_room(shared: &Shared, backend: &Backend, model: &str) -> Result<(), String> {
    let config = &shared.env.config;
    let (busy, total) = {
        let running = shared.running.locked();
        let busy = running
            .values()
            .filter(|(t, _)| t.backend == backend.name())
            .count();
        // With automatic placement each PC has its own GPU: tasks on another
        // PC do not count against this PC's max_running, and a task for
        // another PC is limited by that PC's max_parallel and free VRAM.
        let total = if !config.placement.auto {
            running.len()
        } else if backend.config().is_local() {
            running
                .values()
                .filter(|(t, _)| config.find(&t.backend).is_none_or(|b| b.is_local()))
                .count()
        } else {
            0
        };
        (busy, total)
    };
    // What is running now, so a wait names what it waits for.
    let running_now = {
        let running = shared.running.locked();
        let mut list: Vec<String> = running
            .values()
            .map(|(t, _)| {
                format!(
                    "#{} \"{}\" with {} on {}",
                    t.task_id, t.title, t.model, t.backend
                )
            })
            .collect();
        list.sort();
        list
    };
    let frees = |why: String| -> String {
        if running_now.is_empty() {
            why
        } else {
            format!(
                "{why}. Running now: {}; it can start when that finishes",
                running_now.join(", ")
            )
        }
    };
    let limit = backend.config().max_parallel.unwrap_or(1).max(1) as usize;
    if busy >= limit {
        return Err(frees(format!(
            "waits for {model}: {} is busy ({busy} of {limit} at a time; max_parallel in forge.toml)",
            backend.name()
        )));
    }
    let cfg = backend.config();
    let local_gpu = cfg.is_local() && cfg.kind == BackendKind::Ollama;
    let mut need = forge_core::resources::Need {
        local_gpu,
        ..Default::default()
    };
    if cfg.kind == BackendKind::Ollama {
        if let Ok(Some(loaded)) = backend.loaded_models().await {
            let in_use: Vec<String> = shared
                .running
                .locked()
                .values()
                .filter(|(t, _)| t.backend == backend.name())
                .map(|(t, _)| t.model.clone())
                .collect();
            need.loaded = loaded.iter().any(|m| m.name == model);
            need.idle_models_mb = loaded
                .iter()
                .filter(|m| !in_use.contains(&m.name))
                .map(|m| m.size_vram / 1_048_576)
                .sum();
        }
        need.model_mb = backend
            .list_models()
            .await
            .ok()
            .and_then(|ms| ms.into_iter().find(|m| m.name == model))
            .and_then(|m| m.size_bytes)
            .map(|b| b / 1_048_576);
    }
    let reading = shared.reading();
    if let Some(r) = &reading {
        forge_core::resources::may_start(r, &shared.env.config.limits, total, &need)
            .map_err(|why| frees(format!("waits for {model} on {}: {why}", backend.name())))?;
    } else if total >= shared.env.config.limits.max_running.max(1) {
        return Err(frees(format!(
            "waits for {model} on {}: another task is running",
            backend.name()
        )));
    }
    // A GPU on another PC: ask its agent whether the model fits.
    if !cfg.is_local() && cfg.agent_url.is_some() && cfg.kind == BackendKind::Ollama && !need.loaded
    {
        let free_mb = forge_core::agent::report(cfg, &shared.env.secrets)
            .await
            .ok()
            .flatten()
            .and_then(|r| r.free_vram_mb());
        if busy > 0 && !fits(need.model_mb, free_mb) {
            return Err(format!(
                "the model does not fit in {}'s free VRAM",
                cfg.name
            ));
        }
    }
    Ok(())
}

/// A model fits if its size plus a fifth for context fits in free VRAM.
/// Unknown sizes do not start alongside another task.
pub(crate) fn fits(model_mb: Option<u64>, free_mb: Option<u64>) -> bool {
    match (model_mb, free_mb) {
        (Some(m), Some(f)) => m + m / 5 <= f,
        _ => false,
    }
}

/// Start every queued task that has room, then wait to be woken.
pub(crate) async fn run_queue(shared: Arc<Shared>) {
    loop {
        if let Err(e) = supervise_epics(&shared).await {
            shared.error("epics", &e);
        }
        if let Err(e) = start_ready(&shared).await {
            shared.error("queue", &e);
        }
        tokio::select! {
            _ = shared.wake.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
        }
    }
}

/// Keep each epic going (retries, re-plans, the final check) and send a
/// notice for each milestone, plan to approve, finish or snag.
async fn supervise_epics(shared: &Arc<Shared>) -> Result<()> {
    let notices = {
        let store = shared.store()?;
        for e in store.list_epics()? {
            if matches!(e.stage.as_str(), "planning" | "running" | "checking") {
                forge_core::epics::supervise(&store, &shared.env.config.roles, e.id)?;
            }
        }
        let mut seen = shared.epic_log_seen.locked();
        let from = match *seen {
            Some(id) => id,
            // Nothing from before the service started.
            None => store.epic_log_after(0)?.last().map(|l| l.0).unwrap_or(0),
        };
        let new = store.epic_log_after(from)?;
        *seen = Some(new.last().map(|l| l.0).unwrap_or(from));
        let mut out = Vec::new();
        for (_, epic_id, kind, text) in new {
            if matches!(kind.as_str(), "milestone" | "review" | "done" | "stuck") {
                let goal = store.get_epic(epic_id)?.map(|e| e.goal).unwrap_or_default();
                out.push((format!("Epic #{epic_id}: {goal}"), text, kind));
            }
        }
        out
    };
    for (title, body, kind) in notices {
        let tag = match kind.as_str() {
            "done" => "white_check_mark",
            "stuck" => "warning",
            "review" => "question",
            _ => "triangular_flag_on_post",
        };
        shared.notify(&title, &body, tag).await;
    }
    Ok(())
}

async fn start_ready(shared: &Arc<Shared>) -> Result<()> {
    // `&mut` so the store can be held across awaits in a spawned task.
    let mut store = shared.store()?;
    let mut candidates = store.tasks_with_status(TaskStatus::Queued)?;
    candidates.extend(store.tasks_with_status(TaskStatus::HandedBack)?);
    // Bumped tasks first, then project priority, taking turns.
    let priority: std::collections::HashMap<String, i64> = store
        .list_projects()?
        .into_iter()
        .map(|p| (p.name, p.priority))
        .collect();
    let last_start = shared.last_start.locked().clone();
    let candidates = forge_core::queue::order(candidates, &priority, &last_start, Utc::now());
    for task in candidates {
        if shared.running.locked().contains_key(&task.id) {
            continue;
        }
        // A playbook or epic step waits for the steps before it.
        let mut blocked = None;
        let mut pending = false;
        for before in task.after_task.iter().chain(task.wait_for.iter()) {
            match store.get_task(*before)?.map(|t| t.status) {
                Some(TaskStatus::Done) => {}
                Some(TaskStatus::Failed) | Some(TaskStatus::Cancelled) | None => {
                    blocked = Some(*before);
                    break;
                }
                Some(_) => pending = true,
            }
        }
        if let Some(before) = blocked {
            // An epic's supervisor retries or re-plans; a playbook asks you.
            if task.epic_id.is_none() {
                store.add_note(
                    task.id,
                    "forge",
                    "message",
                    &format!("Task {before}, the step before this one, did not finish, so this one waits for you."),
                )?;
                store.set_task_status(task.id, TaskStatus::Waiting)?;
            }
            continue;
        }
        if pending {
            continue;
        }
        // "Run later": a task with a start time waits until then.
        if let Some(at) = task.not_before {
            if at > Utc::now() {
                shared.set_waiting_reason(
                    task.id,
                    Some(format!(
                        "waits until {}, as asked",
                        at.with_timezone(&chrono::Local).format("%a %d %b %H:%M")
                    )),
                );
                continue;
            }
        }
        // "When I'm away": waits until the keyboard and mouse are still.
        if task.away {
            let why = forge_core::resources::away_wait(
                &shared.env.config.limits,
                forge_core::resources::idle_seconds(),
            );
            if why.is_some() {
                shared.set_waiting_reason(task.id, why);
                continue;
            }
        }
        // Quiet hours: nothing new starts in them.
        if let Some(window) = quiet_hours(&store) {
            use chrono::Timelike;
            if forge_core::schedule::in_hours(window, chrono::Local::now().hour()) {
                shared.set_waiting_reason(
                    task.id,
                    Some(format!(
                        "quiet hours ({:02}:00 to {:02}:00); it starts after them",
                        window.0, window.1
                    )),
                );
                continue;
            }
        }
        // Two minds: the two answers are made first; this task merges them.
        match split_minds(shared, &mut store, &task).await {
            Ok(true) => continue,
            Ok(false) => {}
            Err(e) => {
                store.add_note(
                    task.id,
                    "forge",
                    "message",
                    &format!("Two minds could not start, so one model does it: {e:#}"),
                )?;
                store.set_task_minds(task.id, 0)?;
            }
        }
        // Kinds of work you send to Claude: routed there before the first run.
        let task = match forge_core::feedback::route_always(&store, &shared.env.config, &task) {
            Ok(Some(t)) => t,
            _ => task,
        };
        let role_backend = shared
            .env
            .role_for(&task)
            .ok()
            .flatten()
            .and_then(|r| r.backend);
        let pinned = task.backend.as_deref().or(role_backend.as_deref());
        // With automatic placement, a task that names no PC goes to
        // whichever worker has room and a model for it.
        let config = &shared.env.config;
        let workers: Vec<BackendConfig> = if config.placement.auto && pinned.is_none() {
            config.workers().into_iter().cloned().collect()
        } else {
            Vec::new()
        };
        if workers.len() > 1 {
            if *shared.on_hold.locked() {
                shared.set_waiting_reason(
                    task.id,
                    Some("new tasks are on hold; resume them from the tray or Home".into()),
                );
                continue;
            }
            let mut why_not = Vec::new();
            let mut started = false;
            for cfg in &workers {
                let backend = match Backend::connect_with(cfg, Some(&shared.env.secrets)) {
                    Ok(b) => b,
                    Err(e) => {
                        why_not.push(format!("{}: {e:#}", cfg.name));
                        continue;
                    }
                };
                // A PC that is off is skipped, not waited for.
                if !cfg.is_local() {
                    if let Err(e) = backend.list_models().await {
                        why_not.push(format!("{} can't be reached ({e:#})", cfg.name));
                        continue;
                    }
                }
                let choice =
                    match forge_core::router::pick_model(&mut store, &shared.env, &backend, &task)
                        .await
                    {
                        Ok(Some(c)) => c,
                        Ok(None) => {
                            why_not.push(match no_model_why(&backend, cfg).await {
                                NoModel::Retry(why) | NoModel::AskYou(why) => why,
                            });
                            continue;
                        }
                        Err(e) => {
                            why_not.push(format!("{}: {e:#}", cfg.name));
                            continue;
                        }
                    };
                if let Err(why) = check_room(shared, &backend, &choice.model).await {
                    why_not.push(format!("{}: {why}", cfg.name));
                    continue;
                }
                shared.set_waiting_reason(task.id, None);
                let why = format!(
                    "{} (placed on {}, the first PC with room)",
                    choice.why, cfg.name
                );
                start(shared, task.clone(), backend, choice.model, Some(why))?;
                started = true;
                break;
            }
            if !started {
                shared.set_waiting_reason(task.id, Some(why_not.join("; ")));
            }
            continue;
        }
        let cfg = match config.pick(pinned) {
            Ok(c) => c.clone(),
            Err(e) => {
                store.add_note(task.id, "forge", "message", &format!("{e:#}"))?;
                store.set_task_status(task.id, TaskStatus::Waiting)?;
                continue;
            }
        };
        if cfg.kind == BackendKind::Human {
            const YOURS: &str = "This task is assigned to you.";
            let said = store
                .list_notes(task.id)?
                .iter()
                .any(|n| n.author == "forge" && n.body == YOURS);
            if !said {
                store.add_note(task.id, "forge", "message", YOURS)?;
            }
            store.set_task_status(task.id, TaskStatus::Waiting)?;
            shared
                .notify(
                    &format!("For you: task {}", task.id),
                    &task.title,
                    "raising_hand",
                )
                .await;
            continue;
        }
        let backend = match Backend::connect_with(&cfg, Some(&shared.env.secrets)) {
            Ok(b) => b,
            Err(e) => {
                store.add_note(
                    task.id,
                    "forge",
                    "message",
                    &format!("could not connect to {}: {e:#}", cfg.name),
                )?;
                store.set_task_status(task.id, TaskStatus::Waiting)?;
                continue;
            }
        };
        let choice =
            match forge_core::router::pick_model(&mut store, &shared.env, &backend, &task).await {
                Ok(Some(c)) => c,
                Ok(None) => {
                    match no_model_why(&backend, &cfg).await {
                        // Ollama is starting, busy or off: stay queued and try
                        // again on the next pass instead of stopping for you.
                        NoModel::Retry(why) => shared.set_waiting_reason(task.id, Some(why)),
                        NoModel::AskYou(why) => {
                            store.add_note(task.id, "forge", "message", &why)?;
                            store.set_task_status(task.id, TaskStatus::Waiting)?;
                        }
                    }
                    continue;
                }
                Err(e) => {
                    store.add_note(
                        task.id,
                        "forge",
                        "message",
                        &format!("choosing a model: {e:#}"),
                    )?;
                    store.set_task_status(task.id, TaskStatus::Waiting)?;
                    continue;
                }
            };
        if *shared.on_hold.locked() {
            shared.set_waiting_reason(
                task.id,
                Some("new tasks are on hold; resume them from the tray or Home".into()),
            );
            continue;
        }
        if let Err(why) = check_room(shared, &backend, &choice.model).await {
            shared.set_waiting_reason(task.id, Some(why));
            continue;
        }
        shared.set_waiting_reason(task.id, None);
        start(shared, task, backend, choice.model, Some(choice.why))?;
    }
    Ok(())
}

/// Two minds: pick the best model and a partner far from it on the
/// variety map, and make their two answers as child steps. True when it
/// did (the task then waits for them).
async fn split_minds(
    shared: &Arc<Shared>,
    store: &mut forge_core::store::Store,
    task: &Task,
) -> Result<bool> {
    if !forge_core::minds::needs_split(store, task)? {
        return Ok(false);
    }
    let role_backend = shared
        .env
        .role_for(task)
        .ok()
        .flatten()
        .and_then(|r| r.backend);
    let pinned = task.backend.as_deref().or(role_backend.as_deref());
    let cfg = shared.env.config.pick(pinned)?.clone();
    if cfg.kind == BackendKind::Human {
        return Ok(false);
    }
    let backend = Backend::connect_with(&cfg, Some(&shared.env.secrets))?;
    let Some(choice) = forge_core::router::pick_model(store, &shared.env, &backend, task).await?
    else {
        return Ok(false);
    };
    let mut candidates: Vec<String> = choice
        .ranking
        .iter()
        .filter(|c| c.excluded.is_none())
        .map(|c| c.model.clone())
        .collect();
    if candidates.is_empty() {
        candidates = backend
            .list_models()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|m| m.name)
            .filter(|m| !m.to_ascii_lowercase().contains("embed"))
            .collect();
    }
    let lock = forge_core::variety::lock_for(store, task)?;
    candidates.retain(|m| lock.allows(m));
    let skill = if choice.skill.is_empty() {
        forge_core::reputation::skill_for(task.role.as_deref(), &task.kind, &task.title, &task.spec)
            .to_string()
    } else {
        choice.skill.clone()
    };
    let (partner, why) = forge_core::variety::partner(store, &choice.model, &candidates, &skill)?;
    forge_core::minds::split(store, task, &choice.model, partner.as_deref(), &why)?;
    shared.wake.notify_one();
    Ok(true)
}

/// The quiet hours set in the window, such as 18 to 23, if any.
pub(crate) fn quiet_hours(store: &forge_core::store::Store) -> Option<(u32, u32)> {
    match store.get_setting("quiet_hours").ok()?? {
        serde_json::Value::String(s) => forge_core::schedule::parse_hours(&s),
        _ => None,
    }
}

fn start(
    shared: &Arc<Shared>,
    task: Task,
    backend: Backend,
    model: String,
    why: Option<String>,
) -> Result<()> {
    shared
        .last_start
        .locked()
        .insert(task.project.clone(), Utc::now());
    if task.bump {
        shared.store()?.set_task_bump(task.id, false)?;
    }
    let mut opts = RunOptions::new(&model);
    opts.why_model = why;
    let net_bytes = Arc::new(std::sync::atomic::AtomicU64::new(0));
    opts.net_bytes = Some(net_bytes.clone());
    opts.step_aside = Some(shared.stepping_aside.clone());
    if let Some(run) = task.resume_run {
        opts.resume_from = Some((run, None));
    }
    let info = RunningTask {
        task_id: task.id,
        title: task.title.clone(),
        backend: backend.name().to_string(),
        model,
        started_at: Utc::now(),
        live: String::new(),
        context: None,
        step: None,
        steps: 0,
        net_bytes,
        web_mb: 0.0,
        clock: Arc::new(crate::RunClock::default()),
        paused: None,
    };
    let clock = info.clock.clone();
    let sh = shared.clone();
    let task_id = task.id;
    // Hold the lock while spawning so the job cannot finish before it is listed.
    let mut running = shared.running.locked();
    let minutes = sh.env.config.limits.max_task_minutes.max(1);
    let handle = tokio::spawn(async move {
        // A run that works too long is stopped, so a stuck model or a
        // loop cannot hold the GPU for hours. Time spent waiting for an
        // approval does not count.
        let limit = Duration::from_secs(minutes * 60);
        let watchdog = async {
            loop {
                let left = limit.saturating_sub(clock.active());
                if left.is_zero() {
                    break;
                }
                tokio::time::sleep(left.min(Duration::from_secs(15))).await;
            }
        };
        // A bug that panics fails this task only, not the service.
        let job = futures_util::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(run_job(
            sh.clone(),
            task,
            backend,
            opts,
        )));
        let result = tokio::select! {
            r = job => r.unwrap_or_else(|_| crashed(&sh, task_id)),
            _ = watchdog => timed_out(&sh, task_id, minutes),
        };
        let info = sh.running.locked().remove(&task_id).map(|(t, _)| t);
        if let Err(e) = result {
            let mut p =
                forge_core::problems::NewProblem::from_error("task", &e).task(task_id, None);
            p.context = task_context(&sh, info.as_ref());
            sh.problem(p);
        }
        sh.wake.notify_one();
    });
    running.insert(task_id, (info, handle.abort_handle()));
    Ok(())
}

async fn run_job(
    shared: Arc<Shared>,
    task: Task,
    backend: Backend,
    opts: RunOptions,
) -> Result<()> {
    let mut store = shared.store()?;
    store.set_task_resume(task.id, None)?;
    let mut hooks = DaemonHooks {
        shared: shared.clone(),
        task_id: task.id,
        title: task.title.clone(),
    };
    let report = match run_task(
        &mut store,
        &shared.env,
        &backend,
        task.id,
        &opts,
        &mut hooks,
    )
    .await
    {
        Ok(r) => r,
        Err(e) => {
            shared
                .notify(
                    &format!("Task {} could not run", task.id),
                    &format!("{e:#}"),
                    "warning",
                )
                .await;
            return Err(e);
        }
    };
    let title = &task.title;
    // check_back_later: back in the queue for the time the task asked.
    if report.outcome == Outcome::Done {
        let asked = store
            .list_events(report.run_id)?
            .into_iter()
            .rev()
            .find(|e| e.kind == "check-back");
        if let Some(e) = asked {
            let at = e
                .data
                .get("at")
                .and_then(Value::as_str)
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .map(|t| t.with_timezone(&Utc));
            if let Some(at) = at {
                let note = e.data.get("note").and_then(Value::as_str).unwrap_or("");
                store.set_not_before(task.id, Some(at))?;
                store.set_task_status(task.id, TaskStatus::Queued)?;
                store.add_note(
                    task.id,
                    "forge",
                    "message",
                    &format!(
                        "Picked up again at {}, as this task asked: {note}",
                        at.with_timezone(&chrono::Local).format("%H:%M")
                    ),
                )?;
                shared.wake.notify_one();
                return Ok(());
            }
        }
    }
    // A new model's overnight trial: one notice when the whole trial ends,
    // not one per task.
    let trial = task
        .batch
        .as_deref()
        .filter(|b| b.starts_with("trial-"))
        .map(str::to_string);
    if let (Some(batch), Outcome::Done | Outcome::Failed(_)) = (&trial, &report.outcome) {
        trial_finished(&shared, batch, task.model.as_deref().unwrap_or("the model")).await;
        return Ok(());
    }
    match &report.outcome {
        Outcome::Done => {
            shared
                .notify(
                    &format!("Done: task {}", task.id),
                    &format!("{title}\n{}", report.git.as_deref().unwrap_or("")),
                    "white_check_mark",
                )
                .await
        }
        Outcome::Failed(e) => {
            let info = shared
                .running
                .locked()
                .get(&task.id)
                .map(|(t, _)| t.clone());
            let mut p = forge_core::problems::NewProblem::new(
                forge_core::problems::Level::Error,
                "task",
                format!("Task {} failed: {}", task.id, first_line(e)),
            )
            .task(task.id, Some(report.run_id))
            .detail(e.clone());
            p.context = task_context(&shared, info.as_ref());
            shared.problem(p);
            shared
                .notify(
                    &format!("Failed: task {}", task.id),
                    &format!("{title}\n{e}"),
                    "x",
                )
                .await
        }
        Outcome::Waiting(why) => {
            // Continue from this run once someone answers.
            store.set_task_resume(task.id, Some(report.run_id))?;
            shared
                .notify(
                    &format!("Waiting for you: task {}", task.id),
                    &format!("{title}\n{why}"),
                    "hourglass",
                )
                .await
        }
        Outcome::HandedBack(_) | Outcome::Split(_) => {}
    }
    Ok(())
}

fn first_line(s: &str) -> &str {
    s.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim()
}

/// What a task was doing when it failed, and what the PC was doing.
fn task_context(shared: &Shared, info: Option<&RunningTask>) -> Value {
    serde_json::json!({
        "title": info.map(|t| t.title.clone()),
        "backend": info.map(|t| t.backend.clone()),
        "model": info.map(|t| t.model.clone()),
        "minutes": info.map(|t| t.clock.active().as_secs() / 60),
        "pc": shared.pc_now(),
    })
}

/// Record a task whose run hit a bug in Forge (a panic). The panic itself
/// is in a crash file.
fn crashed(shared: &Shared, task_id: i64) -> Result<()> {
    let store = shared.store()?;
    let why = "Forge hit a bug while running this task; the details are on the Problems page";
    for run in store.list_runs(Some(task_id))? {
        if run.status == RunStatus::Running {
            store.finish_run(run.id, RunStatus::Failed, "", Some(why), None)?;
            store.expire_approvals(Some(run.id))?;
        }
    }
    store.set_task_status(task_id, TaskStatus::Failed)?;
    store.add_note(task_id, "forge", "message", &format!("Stopped: {why}."))?;
    Err(anyhow!(
        "task {task_id} stopped: Forge hit a bug (see the crash record)"
    ))
}

/// Record a run stopped for taking longer than `[limits] max_task_minutes`.
fn timed_out(shared: &Shared, task_id: i64, minutes: u64) -> Result<()> {
    let store = shared.store()?;
    let why = format!(
        "stopped after {minutes} minutes, the most a run may take ([limits] max_task_minutes)"
    );
    for run in store.list_runs(Some(task_id))? {
        if run.status == RunStatus::Running {
            store.finish_run(run.id, RunStatus::Failed, "", Some(&why), None)?;
            store.expire_approvals(Some(run.id))?;
        }
    }
    store.set_task_status(task_id, TaskStatus::Failed)?;
    store.add_note(task_id, "forge", "message", &format!("Stopped: {why}."))?;
    Err(anyhow!("task {task_id} {why}"))
}

/// While Forge steps aside: tell you once, and when every running task has
/// paused, unload Forge's models so their VRAM is free for you.
pub(crate) async fn watch_stepping_aside(shared: Arc<Shared>) {
    let mut told = false;
    let mut unloaded = false;
    loop {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let why = shared.stepping_aside.locked().clone();
        let Some(why) = why else {
            if told {
                shared.wake.notify_one();
            }
            told = false;
            unloaded = false;
            continue;
        };
        if !told {
            told = true;
            eprintln!("stepping aside: {why}");
        }
        let all_paused = shared
            .running
            .locked()
            .values()
            .all(|(t, _)| t.paused.is_some());
        if !unloaded && all_paused && shared.env.config.limits.unload_when_stepping_aside {
            unloaded = true;
            for b in shared
                .env
                .config
                .backends
                .iter()
                .filter(|b| b.is_local() && b.kind == BackendKind::Ollama)
            {
                if let Ok(backend) = Backend::connect(b) {
                    match backend.unload_all().await {
                        Ok(n) if n > 0 => {
                            eprintln!("unloaded {n} model(s) from {} to step aside", b.name)
                        }
                        Ok(_) => {}
                        Err(e) => eprintln!("could not unload models from {}: {e:#}", b.name),
                    }
                }
            }
        }
    }
}

/// Take a reading of this PC every two seconds, for the limits and the
/// window. Runs on its own thread: GPU and process readings block.
pub(crate) fn start_sampler(shared: Arc<Shared>) {
    let data_dir = shared.paths.data_dir.clone();
    let _ = std::thread::Builder::new()
        .name("forge-sampler".into())
        .spawn(move || {
            let mut sampler = forge_core::resources::Sampler::new(&data_dir);
            // Hits and clear readings in a row, so Forge neither jumps at a
            // moment's spike nor carries on the moment it dips.
            let (mut hits, mut clear) = (0u32, 0u32);
            // Readings since the last minute was kept (This PC > Over time).
            let mut minute: Vec<forge_core::resources::Reading> = Vec::new();
            loop {
                let limits = &shared.env.config.limits;
                let mut list = limits.step_aside_for.clone();
                list.extend(shared.step_aside_list.locked().iter().cloned());
                let r = sampler.read(&list, limits.lower_model_priority);
                let generating = shared
                    .running
                    .locked()
                    .values()
                    .any(|(t, _)| t.paused.is_none());
                let why = r.step_aside(limits, generating);
                {
                    let mut now = shared.stepping_aside.locked();
                    match why {
                        Some(why) => {
                            clear = 0;
                            hits += 1;
                            if hits >= 2 || now.is_some() {
                                *now = Some(why);
                            }
                        }
                        None => {
                            hits = 0;
                            clear += 1;
                            if clear >= 15 {
                                *now = None;
                            }
                        }
                    }
                }
                minute.push(r.clone());
                if minute.len() >= 30 {
                    let tasks = shared.running.locked().len();
                    if let Some(m) = forge_core::usage::summarise(&minute, tasks) {
                        if let Err(e) = shared.store().and_then(|s| s.add_usage_minute(&m)) {
                            eprintln!("could not keep a minute of use: {e:#}");
                        }
                    }
                    minute.clear();
                }
                {
                    let mut readings = shared.readings.locked();
                    readings.push_back(r);
                    while readings.len() > crate::READINGS_KEPT {
                        readings.pop_front();
                    }
                }
                std::thread::sleep(Duration::from_secs(2));
                if Arc::strong_count(&shared) == 1 {
                    return; // the service has gone
                }
            }
        });
}

/// Stop a running task now.
pub(crate) fn stop_task(shared: &Shared, task_id: i64, why: &str) -> Result<()> {
    end_run(shared, task_id, why, TaskStatus::Cancelled)?;
    shared
        .store()?
        .add_note(task_id, "forge", "message", &format!("Stopped: {why}"))?;
    Ok(())
}

/// Pause a running task: its run stops, and what it did so far is kept for
/// when you resume it.
pub(crate) fn pause_running(shared: &Shared, task_id: i64) -> Result<()> {
    end_run(shared, task_id, "paused by you", TaskStatus::Paused)
}

fn end_run(shared: &Shared, task_id: i64, why: &str, then: TaskStatus) -> Result<()> {
    let entry = shared.running.locked().remove(&task_id);
    let Some((_, handle)) = entry else {
        return Err(anyhow!("task {task_id} is not running"));
    };
    handle.abort();
    let store = shared.store()?;
    for run in store.list_runs(Some(task_id))? {
        if run.status == RunStatus::Running {
            store.finish_run(run.id, RunStatus::Cancelled, "", Some(why), None)?;
            store.expire_approvals(Some(run.id))?;
        }
    }
    store.set_task_status(task_id, then)?;
    Ok(())
}

/// Fire due schedules every half minute, catching up missed ones.
pub(crate) async fn run_schedules(shared: Arc<Shared>) {
    let started = Utc::now();
    let mut worktrees_tidied: Option<std::time::Instant> = None;
    let mut trials_checked: Option<std::time::Instant> = None;
    loop {
        if let Err(e) = fire_due(&shared).await {
            shared.error("schedules", &e);
        }
        if let Err(e) = tidy_memory_if_due(&shared, started).await {
            shared.error("memory tidy", &e);
        }
        if let Err(e) = write_report_if_due(&shared, started).await {
            shared.error("morning report", &e);
        }
        if let Err(e) = backup_if_due(&shared, started) {
            shared.error("backup", &e);
        }
        if worktrees_tidied.is_none_or(|t| t.elapsed() > Duration::from_secs(3600)) {
            worktrees_tidied = Some(std::time::Instant::now());
            if let Err(e) = tidy_worktrees(&shared).await {
                shared.error("worktree tidy", &e);
            }
        }
        if trials_checked.is_none_or(|t| t.elapsed() > Duration::from_secs(15 * 60)) {
            trials_checked = Some(std::time::Instant::now());
            if let Err(e) = trials_if_due(&shared).await {
                shared.error("model trials", &e);
            }
        }
        // Forge noticed: the nightly look, once you are away.
        if let Err(e) = crate::noticed_api::look_if_due(&shared).await {
            shared.error("noticed", &e);
        }
        // Stop idle shared containers and remove finished tasks' own ones.
        if let Err(e) = tidy_containers(&shared).await {
            shared.error("containers", &e);
        }
        // A panic inside one task leaves a crash file; log it now.
        if let Ok(store) = shared.store() {
            if let Err(e) = forge_core::problems::import_crashes(
                &store,
                &shared.env.secrets,
                &shared.paths.data_dir,
            ) {
                shared.error("crash files", &e);
            }
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}

/// Tell you once a model's trial has no tasks left to run.
async fn trial_finished(shared: &Shared, batch: &str, model: &str) {
    let Ok(store) = shared.store() else { return };
    let Ok(all) = forge_core::models::trials(&store) else {
        return;
    };
    let Some(t) = all.get(batch) else { return };
    if t.waiting > 0 {
        return;
    }
    shared
        .notify(
            &format!("Tried {model}"),
            &format!(
                "{} of {} past tasks done. See how it compares on the Models page.",
                t.done, t.tasks
            ),
            "white_check_mark",
        )
        .await;
}

/// Start a new model's overnight trial when one is due (see `[models]`).
async fn trials_if_due(shared: &Shared) -> Result<()> {
    if *shared.on_hold.locked() {
        return Ok(());
    }
    let queued = forge_core::models::queue_due_trials(&shared.paths.db, &shared.env.config).await?;
    if !queued.is_empty() {
        shared.wake.notify_one();
    }
    Ok(())
}

async fn tidy_containers(shared: &Shared) -> Result<()> {
    let store = shared.store()?;
    let (cfg, _) = forge_core::sandbox::effective(&store, &shared.env.config.sandbox)?;
    let running: Vec<i64> = shared.running.locked().keys().copied().collect();
    // An epic's container stays while the epic can still run steps.
    let live: Vec<i64> = store
        .list_epics()?
        .into_iter()
        .filter(|e| !matches!(e.stage.as_str(), "done" | "stopped" | "failed"))
        .map(|e| e.id)
        .collect();
    drop(store);
    for done in forge_core::sandbox::tidy(&cfg, &shared.paths.data_dir, &running, &live).await? {
        println!("containers: {done}");
    }
    Ok(())
}

/// When the last morning report was written.
pub(crate) fn last_report(data_dir: &std::path::Path) -> Option<chrono::DateTime<Utc>> {
    std::fs::read_to_string(data_dir.join("reports").join(".last"))
        .ok()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s.trim()).ok())
        .map(|d| d.with_timezone(&Utc))
}

/// Write the morning report when `[report] cron` says so: a Markdown file
/// in `reports/`, and a notification with the headline.
async fn write_report_if_due(shared: &Arc<Shared>, started: chrono::DateTime<Utc>) -> Result<()> {
    let cron = shared.env.config.report.cron.trim();
    if cron.is_empty() {
        return Ok(());
    }
    let dir = shared.paths.data_dir.join("reports");
    let last = last_report(&shared.paths.data_dir);
    let schedule = forge_core::schedule::parse_cron(cron)?;
    if forge_core::schedule::due_between(&schedule, last.unwrap_or(started), Utc::now()).is_none() {
        return Ok(());
    }
    let since = last.unwrap_or_else(|| Utc::now() - chrono::Duration::hours(24));
    let report = {
        let store = shared.store()?;
        forge_core::report::gather(&store, &shared.env.config, since)?
    };
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(format!("{}.md", chrono::Local::now().format("%Y-%m-%d")));
    std::fs::write(&file, report.markdown())?;
    std::fs::write(dir.join(".last"), Utc::now().to_rfc3339())?;
    shared
        .notify("Forge morning report", &report.headline(), "sunrise")
        .await;
    Ok(())
}

/// Back up the database, settings and memory when `[backup] cron` says so.
fn backup_if_due(shared: &Arc<Shared>, started: chrono::DateTime<Utc>) -> Result<()> {
    let cfg = &shared.env.config.backup;
    if cfg.cron.trim().is_empty() {
        return Ok(());
    }
    let data = &shared.paths.data_dir;
    let last = forge_core::backup::last_made(cfg, data);
    let schedule = forge_core::schedule::parse_cron(&cfg.cron)?;
    if forge_core::schedule::due_between(&schedule, last.unwrap_or(started), Utc::now()).is_none() {
        return Ok(());
    }
    crate::gui_api::make_backup(shared)?;
    Ok(())
}

/// Remove worktree folders of tasks that finished more than
/// `keep_worktrees_days` ago, so they do not fill the disk. Branches stay.
pub(crate) async fn tidy_worktrees(shared: &Arc<Shared>) -> Result<usize> {
    let days = shared.env.config.limits.keep_worktrees_days;
    if days == 0 {
        return Ok(0);
    }
    let cutoff = Utc::now() - chrono::Duration::days(days as i64);
    let old: Vec<std::path::PathBuf> = {
        let store = shared.store()?;
        let mut old = Vec::new();
        for (id, path) in forge_core::workspace::task_worktrees(&shared.paths.data_dir) {
            let finished = match store.get_task(id)? {
                Some(t) => {
                    matches!(
                        t.status,
                        TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled
                    ) && t.updated_at < cutoff
                }
                // The task was deleted.
                None => true,
            };
            if finished {
                old.push(path);
            }
        }
        old
    };
    let mut removed = 0;
    for path in old {
        match forge_core::workspace::remove_worktree(&path).await {
            Ok(()) => removed += 1,
            Err(e) => eprintln!("could not remove {}: {e:#}", path.display()),
        }
    }
    Ok(removed)
}

/// Have a local model tidy the memory when `[memory] tidy_cron` says so.
/// Its proposals wait for approval; you get a notification.
async fn tidy_memory_if_due(shared: &Arc<Shared>, started: chrono::DateTime<Utc>) -> Result<()> {
    let cfg = &shared.env.config;
    if cfg.memory.tidy_cron.trim().is_empty() {
        return Ok(());
    }
    let Some(model) = cfg
        .memory
        .tidy_model
        .clone()
        .or_else(|| cfg.default_model.clone())
    else {
        return Ok(());
    };
    let memory = {
        let store = shared.store()?;
        shared.env.memory(&store)?
    };
    let cron = forge_core::schedule::parse_cron(&cfg.memory.tidy_cron)?;
    let since = memory.last_tidy().unwrap_or(started);
    let on_schedule = forge_core::schedule::due_between(&cron, since, Utc::now()).is_some();
    // Also after a burst of new facts, but not more than once an hour.
    let grown = cfg.memory.tidy_after_new > 0
        && memory.added_since_tidy() >= cfg.memory.tidy_after_new
        && Utc::now() - since > chrono::Duration::hours(1);
    if !on_schedule && !grown {
        return Ok(());
    }
    // Tidying uses a model too: only while no task runs and the PC has room.
    if !shared.running.locked().is_empty() {
        return Ok(());
    }
    if let Some(r) = shared.reading() {
        let need = forge_core::resources::Need::default();
        if forge_core::resources::may_start(&r, &cfg.limits, 0, &need).is_err() {
            return Ok(());
        }
    }
    let backend = Backend::connect_with(cfg.pick(None)?, Some(&shared.env.secrets))?;
    let notes = forge_core::memory::tidy(&memory, &backend, &model, &shared.env.secrets).await?;
    let waiting = memory
        .all()?
        .iter()
        .filter(|f| f.status == forge_core::memory::Status::Pending)
        .count();
    let clashes = memory.conflicts().len();
    let models: Vec<String> = shared
        .store()?
        .list_models(None)?
        .into_iter()
        .map(|m| m.name)
        .collect();
    let stale = memory.stale(&models)?.len();
    let mut look = vec![format!("{waiting} fact(s) wait for your approval")];
    if clashes > 0 {
        look.push(format!("{clashes} clash(es) to settle"));
    }
    if stale > 0 {
        look.push(format!("{stale} fact(s) may be out of date"));
    }
    shared
        .notify(
            if grown && !on_schedule {
                "Memory tidied after new facts"
            } else {
                "Memory tidied"
            },
            &format!(
                "{}\n{}. See Memory in the Forge window.",
                notes.join("\n"),
                look.join(", ")
            ),
            "brain",
        )
        .await;
    Ok(())
}

pub(crate) async fn fire_due(shared: &Arc<Shared>) -> Result<Vec<i64>> {
    let mut notices = Vec::new();
    let mut created = Vec::new();
    {
        let store = shared.store()?;
        let now = Utc::now();
        let min_gap =
            chrono::Duration::minutes(shared.env.config.limits.min_schedule_minutes as i64);
        for mut s in store.list_schedules()? {
            // A run that ended: judge it and move the schedule on.
            match forge_core::schedule_plan::settle(&store, &mut s, now) {
                Ok(Some(n)) => notices.push(n),
                Ok(None) => {}
                Err(e) => shared.error(&format!("settling schedule '{}'", s.name), &e),
            }
            let fired = match forge_core::schedule_plan::fire(&store, &mut s, now, min_gap) {
                Ok(f) => f,
                Err(e) => {
                    shared.error(&format!("starting schedule '{}'", s.name), &e);
                    continue;
                }
            };
            let Some(f) = fired else { continue };
            if let Some(due) = f.missed {
                let msg = format!(
                    "Caught up: schedule '{}' missed {} run(s) between {} and {} (the PC was off or asleep). One task covers them.",
                    s.name,
                    due.missed(),
                    due.first.with_timezone(&chrono::Local).format("%a %d %b %H:%M"),
                    due.last.with_timezone(&chrono::Local).format("%a %d %b %H:%M"),
                );
                store.add_note(f.task.id, "forge", "message", &msg)?;
                shared.missed.locked().push(Missed {
                    schedule: s.name.clone(),
                    missed: due.missed(),
                    first: due.first,
                    last: due.last,
                    caught_up_as_task: f.task.id,
                });
            }
            created.push(f.task.id);
        }
    }
    for n in notices {
        let tag = if n.needs_you {
            "warning"
        } else {
            "white_check_mark"
        };
        shared.notify(&n.title, &n.body, tag).await;
    }
    if !created.is_empty() {
        shared.wake.notify_one();
    }
    Ok(created)
}

/// Look for a new release a minute after starting, then once a day, and
/// tell the user once per new version. Nothing is installed automatically.
pub(crate) async fn check_updates(shared: Arc<Shared>) {
    let cfg = &shared.env.config.update;
    if !cfg.check || cfg.source().is_none() {
        return;
    }
    tokio::time::sleep(Duration::from_secs(60)).await;
    loop {
        let wait = match check_for_update(&shared).await {
            // Just published: look again once its downloads are built.
            Ok(forge_core::update::Found::StillBuilding) => Duration::from_secs(30 * 60),
            _ => Duration::from_secs(24 * 3600),
        };
        tokio::time::sleep(wait).await;
    }
}

/// Look for a new release now: remember what was found, and tell the user
/// once per new version.
pub(crate) async fn check_for_update(shared: &Shared) -> Result<forge_core::update::Found> {
    use forge_core::update::Found;
    let found = async {
        let release = shared.env.config.update.updater()?.latest().await?;
        Ok::<_, anyhow::Error>((release.found(), release))
    }
    .await;
    let at = chrono::Utc::now();
    let (found, release) = match found {
        Ok(f) => f,
        Err(e) => {
            *shared.update_checked.locked() = Some(UpdateCheck {
                at,
                error: Some(format!("{e:#}")),
                building: None,
            });
            return Err(e);
        }
    };
    *shared.update_checked.locked() = Some(UpdateCheck {
        at,
        error: None,
        building: (found == Found::StillBuilding).then(|| release.version.clone()),
    });
    if found != Found::Available {
        if found == Found::UpToDate {
            *shared.update.locked() = None;
        }
        return Ok(found);
    }
    let already_told = {
        let mut current = shared.update.locked();
        let told = current
            .as_ref()
            .is_some_and(|u| u.version == release.version);
        *current = Some(AvailableUpdate {
            version: release.version.clone(),
            page: release.page.clone(),
            notes: release.notes.clone(),
        });
        told
    };
    if !already_told {
        shared
            .notify(
                &format!("Forge {} is available", release.version),
                "Open Forge and choose Update now. It restarts itself and the window reconnects.",
                "arrow_up",
            )
            .await;
    }
    Ok(found)
}

/// Put running tasks back in the queue (used when Forge stops to update).
pub(crate) fn requeue_running(shared: &Shared, why: &str) -> Result<usize> {
    let ids: Vec<i64> = shared.running.locked().keys().copied().collect();
    for &id in &ids {
        stop_task(shared, id, why)?;
        let store = shared.store()?;
        store.set_task_status(id, TaskStatus::Queued)?;
        store.add_note(
            id,
            "forge",
            "message",
            "It will run again when Forge is back.",
        )?;
    }
    Ok(ids.len())
}

/// Why no model could be picked, in plain words, and whether waiting will fix it.
enum NoModel {
    /// The model list could not be read: try again on the next pass.
    Retry(String),
    /// Nothing to pick from: only you can fix it.
    AskYou(String),
}

fn where_ollama(cfg: &BackendConfig) -> String {
    if cfg.is_local() {
        "this PC".to_string()
    } else {
        cfg.name.clone()
    }
}

async fn no_model_why(backend: &Backend, cfg: &BackendConfig) -> NoModel {
    match backend.list_models().await {
        Err(_) => NoModel::Retry(format!(
            "Ollama on {} isn't answering (it may be starting or busy); trying again shortly",
            where_ollama(cfg)
        )),
        Ok(list) if list.is_empty() => NoModel::AskYou(format!(
            "Ollama on {} has no models yet. Download one in Models, then press Run.",
            where_ollama(cfg)
        )),
        Ok(_) => NoModel::AskYou(
            "Forge couldn't pick a model for this task. Choose one in the Model menu above, then press Run."
                .to_string(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_fit_with_room_for_context() {
        assert!(fits(Some(10_000), Some(12_000)));
        assert!(!fits(Some(10_000), Some(11_000)));
        assert!(!fits(None, Some(30_000)));
        assert!(!fits(Some(1_000), None));
    }
}
