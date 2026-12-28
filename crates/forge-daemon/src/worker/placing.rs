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
    let choice =
        match forge_core::router::pick_model_explained(store, &shared.env, &backend, &task).await {
            Ok(Ok(c)) => {
                no_pick_cleared(task.id);
                c
            }
            Ok(Err(none)) => match no_pick(store, &task, &cfg, none, std::time::Instant::now())? {
                NoModel::Retry(why) => {
                    // Ollama is starting, busy or off, or no model fits just
                    // now: stay queued and try again on the next pass
                    // instead of stopping for you.
                    shared.set_waiting_reason(task.id, Some(why));
                    return Ok(());
                }
                NoModel::AskYou(why) => {
                    no_pick_cleared(task.id);
                    store.add_note(task.id, "forge", "message", &why)?;
                    store.set_task_status(task.id, TaskStatus::Waiting)?;
                    return Ok(());
                }
                NoModel::Fallback(c) => {
                    no_pick_cleared(task.id);
                    c
                }
            },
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
        shared.set_waiting_reason(task.id, Some(hold_reason(shared)));
        return Ok(());
    }
    // A block-out time keeps Forge's tasks off this PC's graphics card.
    if cfg.is_local() {
        if let Some(why) = crate::blockout_api::start_held(shared) {
            shared.set_waiting_reason(task.id, Some(why));
            return Ok(());
        }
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
    // You paused its epic: nothing starts until you resume it, also when
    // you answer a step's question or press Run on it.
    if let Some(epic) = task.epic_id {
        if store.get_epic(epic)?.is_some_and(|e| e.stage == "paused") {
            shared.set_waiting_reason(
                task.id,
                Some("its epic is paused; it runs when you resume the epic".into()),
            );
            return Ok(true);
        }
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
        shared.set_waiting_reason(task.id, Some(hold_reason(shared)));
        return Ok(());
    }
    let mut why_not = Vec::new();
    let mut started = false;
    let blocked = crate::blockout_api::start_held(shared);
    for cfg in workers {
        if let Some(why) = blocked.as_ref().filter(|_| cfg.is_local()) {
            why_not.push(format!("{}: {why}", cfg.name));
            continue;
        }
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
                why_not.push(no_model_why(&backend, cfg).await);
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

/// What to do when no model could be picked.
pub(super) enum NoModel {
    /// Wait and try again on the next pass, saying why.
    Retry(String),
    /// Nothing waiting will fix: only you can.
    AskYou(String),
    /// Go ahead with this model instead.
    Fallback(forge_core::router::Choice),
}

/// How long a task keeps trying when models are installed but none can
/// take it, before it uses the model that did its last run or asks you.
/// Long enough for Ollama, the GPU and the rest of the PC to settle after
/// a restart; short enough that a scheduled task isn't hours late.
pub(super) const NO_PICK_RETRY: Duration = Duration::from_secs(20 * 60);

/// When each queued task first found no model, so it retries for a while
/// instead of stopping at once.
static NO_PICK_SINCE: std::sync::Mutex<Option<std::collections::HashMap<i64, std::time::Instant>>> =
    std::sync::Mutex::new(None);

pub(super) fn no_pick_cleared(task_id: i64) {
    if let Some(m) = NO_PICK_SINCE.locked().as_mut() {
        m.remove(&task_id);
    }
}

/// When the task first found no model (now, if this is the first time),
/// and whether this is the first time.
fn no_pick_since(task_id: i64, now: std::time::Instant) -> (std::time::Instant, bool) {
    let mut guard = NO_PICK_SINCE.locked();
    let map = guard.get_or_insert_with(Default::default);
    let mut first = false;
    let at = *map.entry(task_id).or_insert_with(|| {
        first = true;
        now
    });
    (at, first)
}

/// Decide what a task does when the router picked no model.
pub(super) fn no_pick(
    store: &forge_core::store::Store,
    task: &Task,
    cfg: &BackendConfig,
    none: forge_core::router::NoPick,
    now: std::time::Instant,
) -> Result<NoModel> {
    use forge_core::router::NoPick;
    let at = where_ollama(cfg);
    Ok(match none {
        NoPick::NoList(e) => {
            let (_, first) = no_pick_since(task.id, now);
            if first {
                forge_core::log_out!(
                    "task {}: Ollama on {at} isn't answering ({e}); trying again shortly",
                    task.id
                );
            }
            NoModel::Retry(format!(
                "Ollama on {at} isn't answering (it may be starting or busy); trying again shortly"
            ))
        }
        NoPick::NoModels => NoModel::AskYou(format!(
            "Ollama on {at} has no models yet. Download one in Models, then press Run."
        )),
        NoPick::NothingSet => NoModel::AskYou(
            "Forge couldn't pick a model for this task: the router is off and no model is set. \
             Choose one in the Model menu above, then press Run."
                .to_string(),
        ),
        NoPick::ModelsMissing(why) => {
            let (since, first) = no_pick_since(task.id, now);
            if first {
                forge_core::log_err!("task {}: {why}", task.id);
            }
            if now.duration_since(since) < NO_PICK_RETRY {
                NoModel::Retry(format!(
                    "{why}. Forge tries again for up to {} minutes",
                    NO_PICK_RETRY.as_secs() / 60
                ))
            } else {
                NoModel::AskYou(format!("{why}, then press Run."))
            }
        }
        NoPick::NoneUsable(why) => {
            let (since, first) = no_pick_since(task.id, now);
            if first {
                forge_core::log_out!("task {}: no model could take it yet: {why}", task.id);
            }
            if now.duration_since(since) < NO_PICK_RETRY {
                return Ok(NoModel::Retry(format!(
                    "no model on {at} can take it right now ({why}); trying again for up to {} minutes",
                    NO_PICK_RETRY.as_secs() / 60
                )));
            }
            match last_good_model(store, task)? {
                Some(m) => {
                    forge_core::log_out!(
                        "task {}: still no model after {} minutes, so it uses {m}, which did its last run",
                        task.id,
                        NO_PICK_RETRY.as_secs() / 60
                    );
                    NoModel::Fallback(forge_core::router::Choice {
                        why: format!(
                            "{m} did this work's last run; the router found none that could take it ({why})"
                        ),
                        model: m,
                        skill: String::new(),
                        trying: false,
                        ranking: Vec::new(),
                    })
                }
                None => NoModel::AskYou(format!(
                    "Forge couldn't pick a model for this task ({why}). Choose one in the Model menu \
                     above, then press Run."
                )),
            }
        }
    })
}

/// The model that last finished work like this task: an earlier run of
/// the same schedule or batch, or of the task itself.
fn last_good_model(store: &forge_core::store::Store, task: &Task) -> Result<Option<String>> {
    let mut tasks = match task.batch.as_deref() {
        Some(b) => store.tasks_in_batch(b)?,
        None => Vec::new(),
    };
    tasks.retain(|t| t.id != task.id);
    tasks.sort_by_key(|t| std::cmp::Reverse(t.id));
    for t in std::iter::once(task).chain(tasks.iter()).take(10) {
        let runs = store.list_runs(Some(t.id))?;
        if let Some(r) = runs
            .iter()
            .filter(|r| r.status == RunStatus::Succeeded && !r.model.is_empty())
            .max_by_key(|r| r.id)
        {
            return Ok(Some(r.model.clone()));
        }
    }
    Ok(None)
}

pub(super) fn where_ollama(cfg: &BackendConfig) -> String {
    if cfg.is_local() {
        "this PC".to_string()
    } else {
        cfg.name.clone()
    }
}

/// Why a worker had no model for a task, in plain words.
pub(super) async fn no_model_why(backend: &Backend, cfg: &BackendConfig) -> String {
    match backend.list_models().await {
        Err(_) => format!(
            "Ollama on {} isn't answering (it may be starting or busy); trying again shortly",
            where_ollama(cfg)
        ),
        Ok(list) if list.is_empty() => format!(
            "Ollama on {} has no models yet. Download one in Models, then press Run.",
            where_ollama(cfg)
        ),
        Ok(_) => "no model there could take it".to_string(),
    }
}

/// Why a queued task waits while new tasks are held.
fn hold_reason(shared: &Shared) -> String {
    match crate::pause_all_api::active(shared) {
        Some(p) => format!(
            "waiting because {}; it starts when the pause ends, or press Carry on now on Home or in the tray",
            p.why()
        ),
        None => "new tasks are on hold; resume them from the tray or Home".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_core::router::NoPick;
    use forge_core::store::{NewTask, Store};

    fn local() -> BackendConfig {
        serde_json::from_value(serde_json::json!({
            "name": "local", "kind": "ollama", "url": "http://127.0.0.1:11434"
        }))
        .unwrap()
    }

    #[test]
    fn no_usable_model_retries_then_uses_the_last_runs_model() {
        let store = Store::open_in_memory().unwrap();
        let batch = Some("schedule:news".to_string());
        let earlier = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "news".into(),
                batch: batch.clone(),
                ..Default::default()
            })
            .unwrap();
        let run = store
            .start_run(earlier.id, "local", "qwen3.8:27b", None)
            .unwrap();
        store
            .finish_run(run, RunStatus::Succeeded, "done", None, None)
            .unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "news".into(),
                batch,
                ..Default::default()
            })
            .unwrap();
        let none = || NoPick::NoneUsable("gemma4:31b: cannot use tools".into());
        let start = std::time::Instant::now();
        assert!(matches!(
            no_pick(&store, &t, &local(), none(), start).unwrap(),
            NoModel::Retry(_)
        ));
        match no_pick(&store, &t, &local(), none(), start + NO_PICK_RETRY).unwrap() {
            NoModel::Fallback(c) => assert_eq!(c.model, "qwen3.8:27b"),
            _ => panic!("expected the last run's model"),
        }
        no_pick_cleared(t.id);

        // Nothing to fall back on: it asks you, with the reasons.
        let lone = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "lone".into(),
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            no_pick(&store, &lone, &local(), none(), start).unwrap(),
            NoModel::Retry(_)
        ));
        match no_pick(&store, &lone, &local(), none(), start + NO_PICK_RETRY).unwrap() {
            NoModel::AskYou(why) => assert!(why.contains("cannot use tools"), "{why}"),
            _ => panic!("expected to ask"),
        }
        // Ollama not answering never asks you.
        assert!(matches!(
            no_pick(
                &store,
                &lone,
                &local(),
                NoPick::NoList("refused".into()),
                start + NO_PICK_RETRY * 9
            )
            .unwrap(),
            NoModel::Retry(_)
        ));
    }
}
