//! The queue worker and the scheduler.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use chrono::Utc;
use forge_core::backend::{Backend, BackendKind};
use forge_core::runner::{run_task, Answer, Outcome, RunHooks, RunOptions};
use forge_core::store::{NewTask, RunStatus, Task, TaskStatus};
use forge_core::Monitor;
use serde_json::Value;
use tokio::sync::oneshot;

use crate::{AvailableUpdate, Missed, RunningTask, Shared};

/// How a running task reports back to the service.
struct DaemonHooks {
    shared: Arc<Shared>,
    task_id: i64,
    title: String,
}

impl RunHooks for DaemonHooks {
    fn token(&mut self, text: &str) {
        if let Some((t, _)) = self.shared.running.lock().unwrap().get_mut(&self.task_id) {
            t.live.push_str(text);
            let len = t.live.chars().count();
            if len > 4000 {
                t.live = t.live.chars().skip(len - 4000).collect();
            }
        }
    }

    fn event(&mut self, kind: &str, data: &Value) {
        if kind == "tool-call" {
            if let Some((t, _)) = self.shared.running.lock().unwrap().get_mut(&self.task_id) {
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
    ) -> impl std::future::Future<Output = Answer> + Send {
        let (tx, rx) = oneshot::channel();
        self.shared.approvals.lock().unwrap().insert(id, tx);
        let shared = self.shared.clone();
        let hours = shared.env.config.daemon.approval_timeout_hours.max(1) as u64;
        let title = format!("Approve? Task {}: {}", self.task_id, self.title);
        let body = format!("{action}\nWhy it asks: {reason}\nApproval #{id}");
        async move {
            shared.notify(&title, &body, "question").await;
            let answer = match tokio::time::timeout(Duration::from_secs(hours * 3600), rx).await {
                Ok(Ok(a)) => a,
                _ => Answer::Later,
            };
            shared.approvals.lock().unwrap().remove(&id);
            answer
        }
    }
}

/// True if this task may start on `backend` now: a free slot, and for a
/// GPU on this PC, room in VRAM for the model (or the model already loaded).
async fn has_room(shared: &Shared, backend: &Backend, model: &str) -> bool {
    let busy = shared
        .running
        .lock()
        .unwrap()
        .values()
        .filter(|(t, _)| t.backend == backend.name())
        .count();
    let limit = backend.config().max_parallel.unwrap_or(1).max(1) as usize;
    if busy >= limit {
        return false;
    }
    let cfg = backend.config();
    let measured = cfg.is_local() || cfg.agent_url.is_some();
    if busy == 0 || !measured || cfg.kind != BackendKind::Ollama {
        return true;
    }
    // Another task is already using this GPU: only start if the model is
    // loaded or fits in what is free, so tasks do not push each other out.
    if let Ok(Some(loaded)) = backend.loaded_models().await {
        if loaded.iter().any(|m| m.name == model) {
            return true;
        }
    }
    let size_mb = backend
        .list_models()
        .await
        .ok()
        .and_then(|ms| ms.into_iter().find(|m| m.name == model))
        .and_then(|m| m.size_bytes)
        .map(|b| b / 1_048_576);
    let free_mb = if cfg.is_local() {
        tokio::task::spawn_blocking(|| {
            Monitor::new()
                .gpus()
                .iter()
                .map(|g| g.vram_total_mb.saturating_sub(g.vram_used_mb))
                .max()
        })
        .await
        .ok()
        .flatten()
    } else {
        // Another PC: ask its agent.
        forge_core::agent::report(cfg, &shared.env.secrets)
            .await
            .ok()
            .flatten()
            .and_then(|r| r.free_vram_mb())
    };
    fits(size_mb, free_mb)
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
        if let Err(e) = start_ready(&shared).await {
            eprintln!("queue: {e:#}");
        }
        tokio::select! {
            _ = shared.wake.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
        }
    }
}

async fn start_ready(shared: &Arc<Shared>) -> Result<()> {
    // `&mut` so the store can be held across awaits in a spawned task.
    let mut store = shared.store()?;
    let mut candidates = store.tasks_with_status(TaskStatus::Queued)?;
    candidates.extend(store.tasks_with_status(TaskStatus::HandedBack)?);
    for task in candidates {
        if shared.running.lock().unwrap().contains_key(&task.id) {
            continue;
        }
        // A playbook step waits for the step before it.
        if let Some(before) = task.after_task {
            match store.get_task(before)?.map(|t| t.status) {
                Some(TaskStatus::Done) => {}
                Some(TaskStatus::Failed) | Some(TaskStatus::Cancelled) | None => {
                    store.add_note(
                        task.id,
                        "forge",
                        "message",
                        &format!("Task {before}, the step before this one, did not finish, so this one waits for you."),
                    )?;
                    store.set_task_status(task.id, TaskStatus::Waiting)?;
                    continue;
                }
                Some(_) => continue,
            }
        }
        let role_backend = shared
            .env
            .role_for(&task)
            .ok()
            .flatten()
            .and_then(|r| r.backend);
        let cfg = match shared
            .env
            .config
            .pick(task.backend.as_deref().or(role_backend.as_deref()))
        {
            Ok(c) => c.clone(),
            Err(e) => {
                store.add_note(task.id, "forge", "message", &format!("{e:#}"))?;
                store.set_task_status(task.id, TaskStatus::Waiting)?;
                continue;
            }
        };
        if cfg.kind == BackendKind::Human {
            store.add_note(task.id, "forge", "message", "This task is assigned to you.")?;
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
        let choice = match forge_core::router::pick_model(&mut store, &shared.env, &backend, &task)
            .await
        {
            Ok(Some(c)) => c,
            Ok(None) => {
                store.add_note(task.id, "forge", "message", &format!("No model could be chosen: {} lists no models and none is set. Set one with `forge task add --model`, or default_model in forge.toml.", cfg.name))?;
                store.set_task_status(task.id, TaskStatus::Waiting)?;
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
        if !has_room(shared, &backend, &choice.model).await {
            continue;
        }
        start(shared, task, backend, choice.model, Some(choice.why))?;
    }
    Ok(())
}

fn start(
    shared: &Arc<Shared>,
    task: Task,
    backend: Backend,
    model: String,
    why: Option<String>,
) -> Result<()> {
    let mut opts = RunOptions::new(&model);
    opts.why_model = why;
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
    };
    let sh = shared.clone();
    let task_id = task.id;
    // Hold the lock while spawning so the job cannot finish before it is listed.
    let mut running = shared.running.lock().unwrap();
    let handle = tokio::spawn(async move {
        let result = run_job(sh.clone(), task, backend, opts).await;
        sh.running.lock().unwrap().remove(&task_id);
        if let Err(e) = result {
            eprintln!("task {task_id}: {e:#}");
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
        Outcome::HandedBack(_) => {}
    }
    Ok(())
}

/// Stop a running task now.
pub(crate) fn stop_task(shared: &Shared, task_id: i64, why: &str) -> Result<()> {
    let entry = shared.running.lock().unwrap().remove(&task_id);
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
    store.set_task_status(task_id, TaskStatus::Cancelled)?;
    store.add_note(task_id, "forge", "message", &format!("Stopped: {why}"))?;
    Ok(())
}

/// Fire due schedules every half minute, catching up missed ones.
pub(crate) async fn run_schedules(shared: Arc<Shared>) {
    let started = Utc::now();
    loop {
        if let Err(e) = fire_due(&shared).await {
            eprintln!("schedules: {e:#}");
        }
        if let Err(e) = tidy_memory_if_due(&shared, started).await {
            eprintln!("memory tidy: {e:#}");
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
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
    if forge_core::schedule::due_between(&cron, since, Utc::now()).is_none() {
        return Ok(());
    }
    let backend = Backend::connect_with(cfg.pick(None)?, Some(&shared.env.secrets))?;
    let notes = forge_core::memory::tidy(&memory, &backend, &model, &shared.env.secrets).await?;
    let waiting = memory
        .all()?
        .iter()
        .filter(|f| f.status == forge_core::memory::Status::Pending)
        .count();
    shared
        .notify(
            "Memory tidied",
            &format!(
                "{}\n{waiting} fact(s) wait for you: forge memory list --pending",
                notes.join("\n")
            ),
            "brain",
        )
        .await;
    Ok(())
}

pub(crate) async fn fire_due(shared: &Arc<Shared>) -> Result<Vec<i64>> {
    let store = shared.store()?;
    let now = Utc::now();
    let mut created = Vec::new();
    for s in store.list_schedules()? {
        if !s.enabled {
            continue;
        }
        let cron = forge_core::schedule::parse_cron(&s.cron)?;
        let since = s.last_fired_at.unwrap_or(s.created_at);
        let Some(due) = forge_core::schedule::due_between(&cron, since, now) else {
            continue;
        };
        let t = &s.template;
        let task = store.add_task(&NewTask {
            project: t.project.clone(),
            title: t.title.clone(),
            spec: t.spec.clone(),
            kind: t.kind.clone(),
            model: t.model.clone(),
            backend: t.backend.clone(),
            profile: t.profile.clone(),
            reviewer: None,
            queued: true,
            ..Default::default()
        })?;
        store.add_note(
            task.id,
            "forge",
            "message",
            &format!("Created by schedule '{}' ({}).", s.name, s.cron),
        )?;
        if due.missed() > 0 {
            let msg = format!(
                "Caught up: schedule '{}' missed {} run(s) between {} and {} (the PC was off or asleep). One task covers them.",
                s.name,
                due.missed(),
                due.first.with_timezone(&chrono::Local).format("%a %d %b %H:%M"),
                due.last.with_timezone(&chrono::Local).format("%a %d %b %H:%M"),
            );
            store.add_note(task.id, "forge", "message", &msg)?;
            shared.missed.lock().unwrap().push(Missed {
                schedule: s.name.clone(),
                missed: due.missed(),
                first: due.first,
                last: due.last,
                caught_up_as_task: task.id,
            });
        }
        store.set_schedule_fired(s.id, now)?;
        created.push(task.id);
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
    let Some(repo) = cfg.source().filter(|_| cfg.check) else {
        return;
    };
    let Ok(updater) = forge_core::update::Updater::new(&repo) else {
        return;
    };
    tokio::time::sleep(Duration::from_secs(60)).await;
    let mut told = None;
    loop {
        if let Ok(r) = updater.latest().await {
            if forge_core::update::is_newer(&r.version, forge_core::update::CURRENT_VERSION) {
                *shared.update.lock().unwrap() = Some(AvailableUpdate {
                    version: r.version.clone(),
                    page: r.page.clone(),
                    notes: r.notes.clone(),
                });
                if told.as_deref() != Some(r.version.as_str()) {
                    shared
                        .notify(
                            &format!("Forge {} is available", r.version),
                            "Run `forge update` on the main PC to install it.",
                            "arrow_up",
                        )
                        .await;
                    told = Some(r.version);
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
    }
}

/// Put running tasks back in the queue (used when Forge stops to update).
pub(crate) fn requeue_running(shared: &Shared, why: &str) -> Result<usize> {
    let ids: Vec<i64> = shared.running.lock().unwrap().keys().copied().collect();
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
