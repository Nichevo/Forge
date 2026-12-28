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

mod ai_watch;
mod history;
mod housekeeping;
mod pause_apps;
mod placing;
mod room;
mod slowdowns;
mod updates;
mod watch;
pub(crate) use ai_watch::*;
pub(crate) use history::*;
pub(crate) use housekeeping::*;
pub(crate) use pause_apps::*;
use placing::*;
pub(crate) use room::*;
pub(crate) use slowdowns::*;
pub(crate) use updates::*;
pub(crate) use watch::*;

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
        if kind == "checklist" {
            if let Some((t, _)) = self.shared.running.locked().get_mut(&self.task_id) {
                t.saw_checklist(data);
            }
        }
        if kind == "progress" {
            if let Some((t, _)) = self.shared.running.locked().get_mut(&self.task_id) {
                if let Some(p) = data["percent"].as_f64() {
                    t.percent =
                        Some(((p / 100.0).clamp(0.0, 0.99), t.clock.active().as_secs_f64()));
                }
                if let Some(doing) = data["doing"]
                    .as_str()
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                {
                    t.step = Some(forge_core::tools::truncate_middle(doing, 160));
                }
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
        // The plain ask first: a notification shows only its first lines,
        // so the raw command goes last.
        let headline = details.headline.trim();
        let what = details.what.trim();
        let mut body = String::new();
        if !headline.is_empty() {
            body.push_str(&format!("Wants to {headline}.\n"));
        }
        if !what.is_empty() {
            body.push_str(&format!("{what}\n"));
        }
        let why = if details.why.trim().is_empty() {
            reason
        } else {
            details.why.trim()
        };
        body.push_str(&format!("Why: {why}\n"));
        if headline.is_empty() && what.is_empty() {
            body.push_str(&format!("{action}\n"));
        } else {
            body.push_str(&format!(
                "Command: {}\n",
                forge_core::tools::truncate_middle(action, 160)
            ));
        }
        body.push_str(&format!("Approval #{id}"));
        let task_id = self.task_id;
        async move {
            // Waiting for you does not count towards the run time limit,
            // and gives up the task's place so queued work can start.
            if let Some(c) = &clock {
                c.pause();
            }
            set_waiting(&shared, task_id, true);
            shared.wake.notify_one();
            shared.notify(&title, &body, "question").await;
            let answer = match tokio::time::timeout(Duration::from_secs(hours * 3600), rx).await {
                Ok(Ok(a)) => a,
                _ => Answer::Later,
            };
            shared.approvals.locked().remove(&id);
            // Answered: carry on once there is a turn free again.
            if !matches!(answer, Answer::Later) {
                take_turn_back(&shared, task_id).await;
            } else {
                set_waiting(&shared, task_id, false);
            }
            if let Some(c) = &clock {
                c.resume();
            }
            answer
        }
    }
}

fn set_waiting(shared: &Shared, task_id: i64, on: bool) {
    if let Some((t, _)) = shared.running.locked().get_mut(&task_id) {
        t.waiting = on;
    }
}

/// After you answer an approval, the task takes its place back when the
/// limits allow, so a task that started while it waited is not joined by
/// a second one over `max_running`. Checked and claimed under one lock.
async fn take_turn_back(shared: &Arc<Shared>, task_id: i64) {
    let mut said = false;
    loop {
        {
            let mut running = shared.running.locked();
            let Some(backend) = running.get(&task_id).map(|(t, _)| t.backend.clone()) else {
                return;
            };
            if turn_free(shared, &running, &backend, task_id) {
                if let Some((t, _)) = running.get_mut(&task_id) {
                    t.waiting = false;
                    if said {
                        t.paused = None;
                    }
                }
                return;
            }
            if !said {
                if let Some((t, _)) = running.get_mut(&task_id) {
                    t.paused = Some(
                        "you answered; it carries on when the task using its place finishes".into(),
                    );
                }
                said = true;
            }
        }
        tokio::select! {
            _ = shared.wake.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
        }
    }
}

/// Is there a free turn for a task on `backend`, not counting `me` or
/// tasks waiting for you?
fn turn_free(
    shared: &Shared,
    running: &std::collections::HashMap<i64, (RunningTask, tokio::task::AbortHandle)>,
    backend: &str,
    me: i64,
) -> bool {
    let config = &shared.env.config;
    let active = || {
        running
            .iter()
            .filter(move |(id, (t, _))| **id != me && !t.waiting)
            .map(|(_, (t, _))| t)
    };
    let limit = config
        .find(backend)
        .and_then(|b| b.max_parallel)
        .unwrap_or(1)
        .max(1) as usize;
    if active().filter(|t| t.backend == backend).count() >= limit {
        return false;
    }
    let local = config.find(backend).is_none_or(|b| b.is_local());
    if config.placement.auto && !local {
        return true;
    }
    let total = active()
        .filter(|t| !config.placement.auto || config.find(&t.backend).is_none_or(|b| b.is_local()))
        .count();
    total < config.limits.max_running.max(1)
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
    check_budgets(shared).await
}

/// Once a minute, hold each running epic to its budget: a card at 80%, a
/// pause at 100%.
async fn check_budgets(shared: &Arc<Shared>) -> Result<()> {
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    {
        let mut last = LAST.locked();
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
            return Ok(());
        }
        *last = Some(std::time::Instant::now());
    }
    use forge_core::epic_budget::{self, Event};
    let mut events = Vec::new();
    {
        let store = shared.store()?;
        for e in store.list_epics()? {
            if !matches!(e.stage.as_str(), "planning" | "running" | "checking") {
                continue;
            }
            if let Some(ev) = epic_budget::check(&store, &shared.env.config, e.id)? {
                events.push((e.id, e.goal.clone(), ev));
            }
        }
    }
    for (id, goal, ev) in events {
        match ev {
            Event::Warn { share, by } => {
                let body = format!(
                    "It has used {:.0}% of its {by} budget. In the Inbox: raise the budget, pause the epic, or carry on.",
                    share * 100.0
                );
                shared
                    .notify(&format!("Epic #{id}: {goal}"), &body, "moneybag")
                    .await;
            }
            // The epic log's "stuck" line sends the notice.
            Event::Paused { running, .. } => {
                for t in running {
                    if pause_running(shared, t).is_ok() {
                        shared.set_waiting_reason(t, None);
                    }
                }
            }
        }
    }
    Ok(())
}

async fn start_ready(shared: &Arc<Shared>) -> Result<()> {
    // Updating once things are quiet: nothing new starts.
    if shared.update_when_quiet.locked().is_some() {
        return Ok(());
    }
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
        try_start(shared, &mut store, task).await?;
    }
    Ok(())
}

/// The best model for a task and a partner far from it on the variety map
/// that scores about as well (for Two minds and the research pair), with
/// why. `None` when the task goes to a person.
async fn best_and_partner(
    shared: &Arc<Shared>,
    store: &mut forge_core::store::Store,
    task: &Task,
) -> Result<Option<(String, Option<String>, String)>> {
    let role_backend = shared
        .env
        .role_for(task)
        .ok()
        .flatten()
        .and_then(|r| r.backend);
    let pinned = task.backend.as_deref().or(role_backend.as_deref());
    let cfg = shared.env.config.pick(pinned)?.clone();
    if cfg.kind == BackendKind::Human {
        return Ok(None);
    }
    let backend = Backend::connect_with(&cfg, Some(&shared.env.secrets))?;
    let Some(choice) = forge_core::router::pick_model(store, &shared.env, &backend, task).await?
    else {
        return Ok(None);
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
    Ok(Some((choice.model, partner, why)))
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
    let Some((best, partner, why)) = best_and_partner(shared, store, task).await? else {
        return Ok(false);
    };
    forge_core::minds::split(store, task, &best, partner.as_deref(), &why)?;
    shared.wake.notify_one();
    Ok(true)
}

/// Research pair: add the next turn (a draft, a review or a revision) as
/// a child step, or, when the rounds are over, let the task run as the
/// finish. True when it added a turn or one is still going.
async fn pair_step(
    shared: &Arc<Shared>,
    store: &mut forge_core::store::Store,
    task: &Task,
) -> Result<bool> {
    use forge_core::pair;
    if !pair::is_on(task) || !pair::allowed(task) {
        return Ok(false);
    }
    let mut p = match pair::pair_of(store, task.id)? {
        Some(p) => p,
        None => {
            let Some((best, partner, why)) = best_and_partner(shared, store, task).await? else {
                return Ok(false);
            };
            // No partner close enough: the best model reviews its own
            // draft in a fresh run, which still catches a good deal.
            let reviewer = partner.unwrap_or_else(|| best.clone());
            // The drafter or reviewer you picked wins over Forge's.
            let (best, reviewer, picked) = pair::starting_models(store, task.id, &best, &reviewer)?;
            let why = if picked { "your pick".to_string() } else { why };
            pair::start(store, task, &best, &reviewer, &why)?;
            shared.wake.notify_one();
            return Ok(true);
        }
    };
    if p.finished.is_some() {
        return Ok(false);
    }
    let turns = pair::turns(store, task)?;
    let settings = pair::effective(store, task.id)?;
    let next = pair::decide_from(&turns, &settings, p.more_from);
    // A sub-question the two must settle first: its side debate goes
    // before the main debate's next turn.
    match forge_core::pair_sub::step(store, task, &p, &settings, &turns, &next)? {
        forge_core::pair_sub::Step::Wait => return Ok(true),
        forge_core::pair_sub::Step::Added => {
            shared.wake.notify_one();
            return Ok(true);
        }
        forge_core::pair_sub::Step::Carry => {}
    }
    match next {
        pair::Next::Wait => Ok(true),
        pair::Next::Turn(who, round) => {
            pair::add_turn(store, task, &p, who, round)?;
            shared.wake.notify_one();
            Ok(true)
        }
        pair::Next::Finish(why) => {
            store.add_note(
                task.id,
                "forge",
                "message",
                &format!(
                    "Research pair: the rounds stopped because {why}. Writing the final answer now.{}",
                    if why.contains("did not finish") {
                        " If it falls short, Go more rounds on the Research pair card above tries the rounds again."
                    } else if why.contains("drifted apart") {
                        " They did not agree: the answer ends with what they still disagree on. To try again, \
                         Go more rounds on the Research pair card above, or pick a different drafter or reviewer there first."
                    } else if !why.starts_with("both rate") {
                        " They did not agree: Go more rounds on the Research pair card above carries on from here."
                    } else {
                        ""
                    }
                ),
            )?;
            p.finished = Some(why);
            pair::set_pair(store, task.id, &p)?;
            Ok(false)
        }
    }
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
    // How long tasks like it took before, for its time-left guess.
    let typical_secs = shared
        .store()
        .ok()
        .and_then(|s| forge_core::eta::typical(&s, &task.kind, &model));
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
        waiting: false,
        typical_secs,
        plan: None,
        percent: None,
        eta: None,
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
    // One turn of a research pair: no notice of its own when it ends. The
    // pair's task notifies you once, when the final answer is written.
    let quiet_turn = forge_core::pair::is_turn(&task);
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
            // A research pair's turn: the pair's own task says how it went.
            shared
                .notify_as(
                    &format!("Task {} could not run", task.id),
                    &format!("{e:#}"),
                    "warning",
                    quiet_turn.then_some(false),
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
    if quiet_turn && matches!(report.outcome, Outcome::Done) {
        // The pair's task decides the next turn straight away.
        shared.wake.notify_one();
        return Ok(());
    }
    match &report.outcome {
        Outcome::Done => {
            // Your own tasks pop up when done; an epic's steps and
            // scheduled runs go to the history (the epic and the schedule
            // say when they are done).
            let background = task.epic_id.is_some()
                || store
                    .schedule_run_for_task(task.id)
                    .ok()
                    .flatten()
                    .is_some();
            let pair = pair_summary(&store, &task);
            // An important result always pops up and pings the phone.
            let important = crate::gui_api::Important::read(&store)
                .map(|i| i.is(&task))
                .unwrap_or(false);
            shared
                .notify_as(
                    &format!(
                        "Done: task {}{}",
                        task.id,
                        if important { " (important)" } else { "" }
                    ),
                    &format!(
                        "{title}\n{}{}",
                        pair.map(|p| p + "\n").unwrap_or_default(),
                        report.git.as_deref().unwrap_or("")
                    ),
                    "white_check_mark",
                    Some(important || !background),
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
            // A failed turn ends the rounds, and the pair still writes its
            // answer from what there is: that is the notice you get.
            shared
                .notify_as(
                    &format!("Failed: task {}", task.id),
                    &format!("{title}\n{e}"),
                    "x",
                    quiet_turn.then_some(false),
                )
                .await;
            if quiet_turn {
                shared.wake.notify_one();
            }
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

/// For a research pair's final notice: how many rounds, and why they
/// stopped.
fn pair_summary(store: &forge_core::store::Store, task: &Task) -> Option<String> {
    use forge_core::pair;
    if !pair::is_on(task) {
        return None;
    }
    let reviews = pair::reviews(&pair::turns(store, task).ok()?);
    let why = pair::pair_of(store, task.id).ok()??.finished?;
    Some(format!(
        "Research pair: {reviews} review{}; the rounds stopped because {why}.",
        if reviews == 1 { "" } else { "s" }
    ))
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

/// Stop a running task now. Its request to the model is dropped, and its
/// model is unloaded when nothing else uses it, so the GPU is free at once
/// rather than when Ollama's keep-alive runs out.
pub(crate) fn stop_task(shared: &Shared, task_id: i64, why: &str) -> Result<()> {
    stop_task_inner(shared, task_id, why, true)
}

fn stop_task_inner(shared: &Shared, task_id: i64, why: &str, free: bool) -> Result<()> {
    let model = shared
        .running
        .locked()
        .get(&task_id)
        .map(|(t, _)| (t.backend.clone(), t.model.clone()));
    end_run(shared, task_id, why, TaskStatus::Cancelled)?;
    shared
        .store()?
        .add_note(task_id, "forge", "message", &format!("Stopped: {why}"))?;
    if let Some((backend, model)) = model.filter(|_| free) {
        free_model(shared, &backend, &model);
    }
    Ok(())
}

/// Unload `model` from a local Ollama when no running Forge task and no
/// other app on this PC is using it. Ollama only lets a model go once its
/// requests end, which they do now that the task's request was dropped.
fn free_model(shared: &Shared, backend: &str, model: &str) {
    let in_use = shared
        .running
        .locked()
        .values()
        .any(|(t, _)| t.backend == backend && t.model == model);
    if in_use || models_others_use(shared).iter().any(|m| m == model) {
        return;
    }
    let Some(cfg) = shared
        .env
        .config
        .find(backend)
        .filter(|b| b.is_local() && b.kind == BackendKind::Ollama)
        .cloned()
    else {
        return;
    };
    let Ok(rt) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let model = model.to_string();
    rt.spawn(async move {
        // A moment for the dropped request to reach Ollama.
        tokio::time::sleep(Duration::from_millis(500)).await;
        if let Ok(b) = Backend::connect(&cfg) {
            if let Err(e) = b.unload(&model).await {
                forge_core::log_err!("could not unload {model} after stopping a task: {e:#}");
            }
        }
    });
}

/// End a task's unfinished child steps (a research pair's turns, the
/// parts it was split into), and theirs in turn: a running one is stopped,
/// which also drops its request to the model, and one not started yet is
/// cancelled. Called when you stop or cancel the task, so its children
/// don't carry on using the GPU unseen. Returns how many it ended.
pub(crate) fn end_children(shared: &Shared, parent: i64, why: &str) -> Result<usize> {
    fn walk(shared: &Shared, parent: i64, why: &str, depth: u32) -> Result<usize> {
        if depth > 6 {
            return Ok(0);
        }
        let children = shared.store()?.children_of(parent)?;
        let mut n = 0;
        for c in children {
            if !matches!(
                c.status,
                TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled
            ) {
                if shared.running.locked().contains_key(&c.id) {
                    stop_task(shared, c.id, why)?;
                } else {
                    let store = shared.store()?;
                    for run in store.list_runs(Some(c.id))? {
                        if run.status == RunStatus::Running {
                            store.finish_run(run.id, RunStatus::Cancelled, "", Some(why), None)?;
                        }
                        store.expire_approvals(Some(run.id))?;
                    }
                    store.set_task_status(c.id, TaskStatus::Cancelled)?;
                    store.add_note(c.id, "forge", "message", &format!("Stopped: {why}"))?;
                    shared.set_waiting_reason(c.id, None);
                }
                n += 1;
            }
            n += walk(shared, c.id, why, depth + 1)?;
        }
        Ok(n)
    }
    walk(shared, parent, why, 0)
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

/// Put running tasks back in the queue (used when Forge stops to update).
pub(crate) fn requeue_running(shared: &Shared, why: &str) -> Result<usize> {
    let ids: Vec<i64> = shared.running.locked().keys().copied().collect();
    for &id in &ids {
        // Its model stays loaded: the task carries on once Forge is back.
        stop_task_inner(shared, id, why, false)?;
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
