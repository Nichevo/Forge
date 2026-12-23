//! What you do to a task: reply, stop, pause, resume, close, reopen, drop.

use super::*;

#[derive(Deserialize)]
pub(super) struct AddNote {
    #[serde(default = "message")]
    kind: String,
    body: String,
    /// Also save it to memory, so models are told it next time.
    #[serde(default)]
    remember: bool,
    /// A follow-up: run the task again with this message, carrying on from
    /// what it said before.
    #[serde(default)]
    run: bool,
}

pub(super) fn message() -> String {
    "message".into()
}

/// Your message on a task: a correction, an answer, an attachment. An
/// answer to a waiting task queues it again.
pub(super) async fn add_note(
    State(shared): State<Arc<Shared>>,
    Extension(device): Extension<Device>,
    Path(id): Path<i64>,
    Json(b): Json<AddNote>,
) -> ApiResult {
    if !matches!(
        b.kind.as_str(),
        "message" | "correction" | "answer" | "attachment"
    ) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("unknown note kind '{}'", b.kind),
        ));
    }
    if b.kind == "attachment" && device.role != "local" {
        // A remote device can share links, but not paths on this PC.
        if !(b.body.starts_with("http://") || b.body.starts_with("https://")) {
            return Err(forbidden(
                "from another device you can attach web links; attach files on the main PC",
            ));
        }
    }
    let store = shared.store()?;
    // The question this answers, for the memory fact.
    let asked = store
        .list_notes(id)?
        .into_iter()
        .rev()
        .find(|n| n.kind == "question")
        .map(|n| n.body);
    let note = store.add_note(id, "you", &b.kind, &b.body)?;
    let task = store.get_task(id)?.expect("note was added");
    let mut remembered = Value::Null;
    if b.remember && matches!(b.kind.as_str(), "answer" | "correction" | "message") {
        let body = match (&b.kind[..], asked) {
            ("answer", Some(q)) => {
                format!("Asked \"{}\", they answered: {}", q.trim(), b.body.trim())
            }
            _ => b.body.trim().to_string(),
        };
        let fact = shared.env.memory(&store).and_then(|m| {
            m.add(
                &forge_core::memory::NewFact {
                    body,
                    kind: "preference".into(),
                    source: format!("task:{id}"),
                    confidence: "high".into(),
                    tags: vec![forge_core::runner::ABOUT_YOU_TAG.into()],
                    pending: false,
                    privacy: None,
                    project: String::new(),
                    ..Default::default()
                },
                &shared.env.secrets,
            )
        });
        remembered = match fact {
            Ok(f) => json!({"id": f.id}),
            Err(e) => json!({"error": format!("{e:#}")}),
        };
    }
    let mut requeued = false;
    // A reply on a step that was yours to do: a model picks it up, takes
    // your reply as your decision (or answers your question) and finishes
    // the step, so an epic carries on instead of waiting for Mark done.
    let yours = task.backend.as_deref() == Some("you");
    if yours
        && task.status == TaskStatus::Waiting
        && matches!(b.kind.as_str(), "message" | "answer" | "correction")
    {
        store.set_task_backend(id, None)?;
        store.add_note(
            id,
            "forge",
            "message",
            "You replied, so a model takes this step from here: it goes with what you said, answers any question, and finishes the step.",
        )?;
        store.set_task_status(id, TaskStatus::Queued)?;
        shared.wake.notify_one();
        return Ok(Json(
            json!({"note": note, "requeued": true, "remembered": remembered, "handed_to_model": true}),
        ));
    }
    let finished = matches!(
        task.status,
        TaskStatus::Done
            | TaskStatus::Failed
            | TaskStatus::HandedBack
            | TaskStatus::Cancelled
            | TaskStatus::Ready
            | TaskStatus::NeedsReview
    ) && task.backend.as_deref() != Some("you");
    if b.kind != "attachment" && (task.status == TaskStatus::Waiting || (b.run && finished)) {
        store.set_task_status(id, TaskStatus::Queued)?;
        shared.wake.notify_one();
        requeued = true;
    }
    Ok(Json(
        json!({"note": note, "requeued": requeued, "remembered": remembered}),
    ))
}

pub(super) async fn stop_task(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let stopped = crate::worker::stop_task(&shared, id, "stopped by you");
    // Its child steps stop with it (a research pair's running turn).
    let children = crate::worker::end_children(&shared, id, &format!("#{id} was stopped by you"))?;
    if children == 0 {
        stopped?;
    }
    Ok(Json(json!({"stopped": id, "children": children})))
}

/// Pause a task: a running one stops where it is, a queued or waiting one
/// does not start. Nothing is lost; Resume carries on.
pub(super) async fn pause_task(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    match task.status {
        TaskStatus::Running | TaskStatus::Checking => {
            drop(store);
            crate::worker::pause_running(&shared, id)?;
        }
        TaskStatus::Queued
        | TaskStatus::Ready
        | TaskStatus::Draft
        | TaskStatus::HandedBack
        | TaskStatus::Waiting
        | TaskStatus::Blocked
        | TaskStatus::Failed => {
            store.set_task_status(id, TaskStatus::Paused)?;
            drop(store);
        }
        s => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!("task {id} is {}, so there is nothing to pause", s.as_str()),
            ))
        }
    }
    shared.set_waiting_reason(id, None);
    shared.store()?.add_note(
        id,
        "forge",
        "message",
        "Paused by you. What it has done so far is kept; Resume carries on from there.",
    )?;
    Ok(Json(json!({"paused": id})))
}

#[derive(Deserialize, Default)]
pub(super) struct Resume {
    /// "tonight", "tomorrow at 8am"…; empty for now.
    #[serde(default)]
    at: Option<String>,
}

pub(super) async fn resume_task(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    body: Option<Json<Resume>>,
) -> ApiResult {
    let b = body.map(|b| b.0).unwrap_or_default();
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if task.status != TaskStatus::Paused {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("task {id} is {}, not paused", task.status.as_str()),
        ));
    }
    let at = crate::schedule_api::parse_at(b.at.as_deref().filter(|a| !a.trim().is_empty()))?;
    store.set_not_before(id, at)?;
    store.add_note(
        id,
        "you",
        "message",
        "Carry on from where you stopped before the pause.",
    )?;
    store.set_task_status(id, TaskStatus::Queued)?;
    shared.wake.notify_one();
    Ok(Json(json!({"resumed": id, "not_before": at})))
}

/// Close a conversation: it is finished, leaves the Inbox, and a waiting
/// question or a retry is dropped. Reply, or Reopen, to carry on.
pub(super) async fn close_task(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    if matches!(task.status, TaskStatus::Running | TaskStatus::Checking) {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "it is still working: pause or cancel it first".into(),
        ));
    }
    if !task.status.is_finished() {
        for run in store.list_runs(Some(id))? {
            store.expire_approvals(Some(run.id))?;
        }
        store.set_task_status(id, TaskStatus::Done)?;
        shared.set_waiting_reason(id, None);
    }
    store.add_note(id, "forge", "closed", "Closed by you.")?;
    drop(store);
    crate::gui_api::mark_read(&shared, &[id])?;
    Ok(Json(json!({"closed": id})))
}

pub(super) async fn reopen_task(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
) -> ApiResult {
    let store = shared.store()?;
    store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    store.add_note(
        id,
        "forge",
        "message",
        "Reopened by you. Reply to carry on.",
    )?;
    Ok(Json(json!({"reopened": id})))
}

/// Closed: the last note is "Closed by you", with nothing after it.
pub(super) fn is_closed(notes: &[forge_core::store::Note]) -> bool {
    notes
        .iter()
        .max_by_key(|n| n.id)
        .is_some_and(|n| n.kind == "closed")
}

/// Cancel a task that is not running: one that has not started (such as a
/// follow-up a model suggested), or one waiting on you, handed back or
/// failed. A running task is stopped instead.
pub(super) async fn drop_task(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    let started = !matches!(
        task.status,
        TaskStatus::Ready | TaskStatus::Draft | TaskStatus::Queued
    );
    // Its child steps go with it: a research pair's turn kept running (and
    // the GPU busy) after the pair itself was cancelled.
    let children_why = format!("#{id} was cancelled by you");
    if matches!(task.status, TaskStatus::Running | TaskStatus::Checking) {
        drop(store);
        crate::worker::stop_task(&shared, id, "cancelled by you")?;
        let children = crate::worker::end_children(&shared, id, &children_why)?;
        return Ok(Json(json!({"dropped": id, "children": children})));
    }
    if matches!(task.status, TaskStatus::Done | TaskStatus::Cancelled) {
        // Cancelled before this fix with a turn still running: cancelling
        // again ends what it left behind.
        drop(store);
        let children = crate::worker::end_children(&shared, id, &children_why)?;
        if children > 0 {
            return Ok(Json(json!({"dropped": id, "children": children})));
        }
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("task {id} is already {}", task.status.as_str()),
        ));
    }
    // Its questions and approvals are no longer waiting for you.
    for run in store.list_runs(Some(id))? {
        store.expire_approvals(Some(run.id))?;
    }
    store.set_task_status(id, TaskStatus::Cancelled)?;
    shared.set_waiting_reason(id, None);
    let children = crate::worker::end_children(&shared, id, &children_why)?;
    store.add_note(
        id,
        "forge",
        "message",
        if started {
            "Cancelled by you."
        } else {
            "Dropped by you."
        },
    )?;
    Ok(Json(json!({"dropped": id, "children": children})))
}

#[derive(Deserialize)]
pub(super) struct Done {
    #[serde(default)]
    result: String,
}

/// You finished a task that was assigned to you.
pub(super) async fn done_task(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<Done>,
) -> ApiResult {
    let mut store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    let backend = task.backend.clone().unwrap_or_else(|| "you".into());
    let run = forge_core::runner::complete_by_human(&mut store, id, &backend, &b.result)?;
    Ok(Json(json!({"run_id": run})))
}

pub(super) async fn run_events(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
) -> ApiResult {
    Ok(Json(json!(shared.store()?.list_events(id)?)))
}

#[derive(Deserialize)]
pub(super) struct Branch {
    /// The ask, as you edited it.
    ask: String,
    /// A model to answer it; none: the same as the task's.
    #[serde(default)]
    model: Option<String>,
}

/// Edit and branch: a new task with your edited ask, set up like this
/// one (project, kind, permissions, container, model), so both answers
/// stay to compare. Each says where the other is.
pub(super) async fn branch_task(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<Branch>,
) -> ApiResult {
    let ask = b.ask.trim();
    if ask.is_empty() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "write the ask first".into(),
        ));
    }
    let store = shared.store()?;
    let task = store
        .get_task(id)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
    let first = ask
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(ask);
    let title = forge_core::tools::truncate_middle(first, 120);
    let model = b
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(String::from)
        .or(task.model.clone());
    let new = store.add_task(&forge_core::store::NewTask {
        project: task.project.clone(),
        title,
        spec: if ask.lines().count() > 1 || ask.len() > 120 {
            ask.to_string()
        } else {
            String::new()
        },
        kind: Some(task.kind.clone()),
        model,
        backend: task.backend.clone().filter(|b| b != "you"),
        profile: task.profile.clone(),
        reviewer: task.reviewer.clone(),
        queued: true,
        role: task.role.clone(),
        after_task: None,
        batch: None,
        epic_id: None,
        covers: Vec::new(),
        sandbox: task.sandbox.clone(),
        wait_for: Vec::new(),
        milestone: None,
    })?;
    store.add_note(
        new.id,
        "forge",
        "message",
        &format!("Branched from task #{id}, with your edited ask."),
    )?;
    store.add_note(
        id,
        "forge",
        "message",
        &format!("You edited the ask and branched it as task #{}.", new.id),
    )?;
    shared.wake.notify_one();
    Ok(Json(json!({"task": new.id})))
}
