//! Starting one queued task: what holds it back, and which PC it goes to.

use super::*;

/// Start one queued task if nothing holds it back, on the PC it names or,
/// with automatic placement, the first worker with room.
pub(super) async fn try_start(
    shared: &Arc<Shared>,
    store: &mut forge_core::store::Store,
    task: Task,
) -> Result<()> {
    if held_back(shared, store, &task)? {
        return Ok(());
    }
    // Research pair: the rounds come first; this task writes the answer.
    match pair_step(shared, store, &task).await {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(e) => {
            store.add_note(
                task.id,
                "forge",
                "message",
                &format!("The research pair could not go on, so one model finishes it: {e:#}"),
            )?;
            match forge_core::pair::pair_of(store, task.id)? {
                Some(mut p) => {
                    p.finished = Some(format!("a turn could not be added ({e:#})"));
                    forge_core::pair::set_pair(store, task.id, &p)?;
                }
                None => store.set_task_minds(task.id, 0)?,
            }
        }
    }
    // Two minds: the two answers are made first; this task merges them.
    match split_minds(shared, store, &task).await {
        Ok(true) => return Ok(()),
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
    let task = match forge_core::feedback::route_always(store, &shared.env.config, &task) {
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
        return place_on_workers(shared, store, &task, &workers).await;
    }
    let cfg = match config.pick(pinned) {
        Ok(c) => c.clone(),
        Err(e) => {
            store.add_note(task.id, "forge", "message", &format!("{e:#}"))?;
            store.set_task_status(task.id, TaskStatus::Waiting)?;
            return Ok(());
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
        return Ok(());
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
            return Ok(());
        }
    };
    let choice = match forge_core::router::pick_model(store, &shared.env, &backend, &task).await {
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
            return Ok(());
        }
        Err(e) => {
            store.add_note(
                task.id,
                "forge",
                "message",
                &format!("choosing a model: {e:#}"),
            )?;
            store.set_task_status(task.id, TaskStatus::Waiting)?;
            return Ok(());
        }
    };
    if *shared.on_hold.locked() {
        shared.set_waiting_reason(
            task.id,
            Some("new tasks are on hold; resume them from the tray or Home".into()),
        );
        return Ok(());
    }
    if let Err(why) = check_room(shared, &backend, &choice.model).await {
        shared.set_waiting_reason(task.id, Some(why));
        return Ok(());
    }
    shared.set_waiting_reason(task.id, None);
    start(shared, task, backend, choice.model, Some(choice.why))?;
    Ok(())
}

/// Whether the task must wait: for the steps before it, its start time,
/// your being away, or quiet hours. Says why where you can see it.
pub(super) fn held_back(
    shared: &Arc<Shared>,
    store: &mut forge_core::store::Store,
    task: &Task,
) -> Result<bool> {
    // A playbook or epic step waits for the steps before it.
    let mut blocked = None;
    let mut pending = false;
    for before in task.after_task.iter().chain(task.wait_for.iter()) {
        let b = store.get_task(*before)?;
        // A research pair's turn that failed ends the rounds; the pair
        // writes the answer from what there is rather than waiting.
        if forge_core::pair::is_on(task)
            && b.as_ref().is_some_and(|b| {
                b.minds == forge_core::pair::ROUND
                    && matches!(b.status, TaskStatus::Failed | TaskStatus::Cancelled)
            })
        {
            continue;
        }
        match b.map(|t| t.status) {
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
        return Ok(true);
    }
    if pending {
        return Ok(true);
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
            return Ok(true);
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
            return Ok(true);
        }
    }
    // Quiet hours: nothing new starts in them.
    if let Some(window) = quiet_hours(store) {
        use chrono::Timelike;
        if forge_core::schedule::in_hours(window, chrono::Local::now().hour()) {
            shared.set_waiting_reason(
                task.id,
                Some(format!(
                    "quiet hours ({:02}:00 to {:02}:00); it starts after them",
                    window.0, window.1
                )),
            );
            return Ok(true);
        }
    }
    Ok(false)
}

/// Automatic placement: the first worker that is reachable, has a model
/// for the task and room for it.
pub(super) async fn place_on_workers(
    shared: &Arc<Shared>,
    store: &mut forge_core::store::Store,
    task: &Task,
    workers: &[BackendConfig],
) -> Result<()> {
    if *shared.on_hold.locked() {
        shared.set_waiting_reason(
            task.id,
            Some("new tasks are on hold; resume them from the tray or Home".into()),
        );
        return Ok(());
    }
    let mut why_not = Vec::new();
    let mut started = false;
    for cfg in workers {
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
        let choice = match forge_core::router::pick_model(store, &shared.env, &backend, task).await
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
    Ok(())
}

/// Why no model could be picked, in plain words, and whether waiting will fix it.
pub(super) enum NoModel {
    /// The model list could not be read: try again on the next pass.
    Retry(String),
    /// Nothing to pick from: only you can fix it.
    AskYou(String),
}

pub(super) fn where_ollama(cfg: &BackendConfig) -> String {
    if cfg.is_local() {
        "this PC".to_string()
    } else {
        cfg.name.clone()
    }
}

pub(super) async fn no_model_why(backend: &Backend, cfg: &BackendConfig) -> NoModel {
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
