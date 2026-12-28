//! The feedback loop in the window: Settings › Feedback loop, the Look back
//! page (findings, wished-for tools, replays), the Ask Claude card on a
//! task, and the loop that runs the weekly look back while the PC is idle
//! (see `forge_core::feedback` and `forge_core::lookback`).

use forge_core::Locked;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::Utc;
use forge_core::feedback::{self, FeedbackSettings};
use forge_core::lookback;
use forge_core::store::{Store, Task, TaskStatus};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{ApiError, ApiResult};
use crate::Shared;

/// Days of tool gaps the wished-for list reads.
const WISH_DAYS: i64 = 30;

/// Everything the Look back page shows.
pub async fn overview(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let cfg = &shared.env.config;
    let settings = feedback::load(&store)?;
    let since = Utc::now() - chrono::Duration::days(WISH_DAYS);
    let gaps = store.tool_gaps_since(since)?;
    let wishes = feedback::wishes(&gaps, &lookback::dismissed_wishes(&store)?);
    let quality =
        forge_core::grading::quality(&store, cfg, Utc::now() - chrono::Duration::days(365), None)?;
    let replays: Vec<_> = quality
        .tests
        .into_iter()
        .filter(|t| t.batch.starts_with("replay-"))
        .collect();
    let replay_ready = lookback::replay_candidates(&store, cfg, lookback::REPLAY_TASKS)?.len();
    Ok(Json(json!({
        "settings": settings,
        "last": lookback::last_run(&store)?,
        "due": lookback::due(&store)?,
        "findings": lookback::findings(&store)?,
        "trials": forge_core::holdout::trials(&store)?,
        "wishes": wishes,
        "replays": replays,
        "replay_ready": replay_ready,
        "cloud": cfg.cloud.backend,
        "skills": forge_core::reputation::SKILLS,
        "flaky": forge_core::checks::rerun::list(&store)?,
    })))
}

#[derive(Deserialize)]
pub struct FlakyKey {
    project: String,
    command: String,
}

/// Take a check off the flaky list, once it is fixed.
pub async fn clear_flaky(State(shared): State<Arc<Shared>>, Json(k): Json<FlakyKey>) -> ApiResult {
    let store = shared.store()?;
    forge_core::checks::rerun::clear(&store, &k.project, &k.command)?;
    Ok(Json(
        json!({"flaky": forge_core::checks::rerun::list(&store)?}),
    ))
}

pub async fn save_settings(
    State(shared): State<Arc<Shared>>,
    Json(s): Json<FeedbackSettings>,
) -> ApiResult {
    let saved = feedback::save(&shared.store()?, &s)?;
    Ok(Json(json!({"settings": saved})))
}

/// Run the look back now, in the background. Its model calls still wait
/// while a task runs.
pub async fn run_now(State(shared): State<Arc<Shared>>) -> ApiResult {
    let sh = shared.clone();
    tokio::spawn(async move {
        let busy_sh = sh.clone();
        match lookback::run(&sh.paths.db, &sh.env.config, &sh.env.secrets, move || {
            busy(&busy_sh)
        })
        .await
        {
            Ok(r) => {
                sh.notify(
                    "Look back done",
                    &format!(
                        "Read {} recent tasks: {} finding(s), {} new.",
                        r.tasks_read, r.found, r.new
                    ),
                    "mag",
                )
                .await
            }
            Err(e) => sh.error("looking back over past tasks", &e),
        }
    });
    Ok(Json(json!({"started": true})))
}

#[derive(Deserialize)]
pub struct Apply {
    #[serde(default)]
    option: usize,
}

pub async fn apply(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<Apply>,
) -> ApiResult {
    let store = shared.store()?;
    let said = lookback::apply(&store, &shared.env.config, id, b.option)
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    shared.wake.notify_one();
    Ok(Json(json!({"message": said})))
}

pub async fn dismiss(State(shared): State<Arc<Shared>>, Path(id): Path<i64>) -> ApiResult {
    shared.store()?.decide_lookback_finding(id, "dismissed")?;
    Ok(Json(json!({"ok": true})))
}

pub async fn dismiss_wish(
    State(shared): State<Arc<Shared>>,
    Path(name): Path<String>,
) -> ApiResult {
    lookback::dismiss_wish(&shared.store()?, &name)?;
    Ok(Json(json!({"ok": true})))
}

/// Queue a replay of good past tasks.
pub async fn replay(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    let (batch, n) = lookback::queue_replay(&store, &shared.env.config, "manual")
        .map_err(|e| ApiError(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    shared.wake.notify_one();
    Ok(Json(json!({"batch": batch, "queued": n})))
}

/// For the task page: the proof of its newest finished run, what Forge
/// looked at itself, and the Ask
/// Claude suggestion that is open (or, before it first runs, one for work
/// that is hard for the local models).
///
/// Facts noticed in it are shown on this PC only (`local`), like the rest
/// of memory.
pub fn for_task(shared: &Shared, store: &Store, task: &Task, local: bool) -> anyhow::Result<Value> {
    let mut proof = Value::Null;
    let mut shown = Value::Null;
    let mut facts: Vec<Value> = Vec::new();
    let mut checked = Value::Null;
    if let Some(run) = store
        .list_runs(Some(task.id))?
        .into_iter()
        .max_by_key(|r| r.id)
    {
        let events = store.list_events(run.id)?;
        if let Some(report) = forge_core::shown::Report::of(&events) {
            shown = json!({"run": run.id, "report": report});
        }
        if let Some(e) = events
            .iter()
            .rev()
            .find(|e| local && e.kind == forge_core::fact_keeper::EVENT)
        {
            facts = facts_waiting(shared, store, &e.data)?;
        }
        checked = checks_of(&events);
        if let Some(e) = events.into_iter().rev().find(|e| e.kind == "proof") {
            proof = e.data;
        }
    }
    let open = match feedback::open_offer(store, task.id)? {
        Some(a) => Some(a),
        None if matches!(task.status, TaskStatus::Queued | TaskStatus::Ready) => {
            feedback::before_start(store, &shared.env.config, task)?
        }
        None => None,
    };
    let points = forge_core::findings::load(store, task.id)?;
    Ok(
        json!({"proof": proof, "shown": shown, "ask_claude": open, "facts": facts,
        "checked": checked, "points": points}),
    )
}

/// What the last run's check found: run again on its own (busy or
/// broken), and what the step did to its tests and check.
fn checks_of(events: &[forge_core::store::RunEvent]) -> Value {
    let check = events.iter().rev().find(|e| e.kind == "check");
    let rerun = check
        .map(|e| e.data["rerun"].clone())
        .filter(|r| !r.is_null());
    let kept = events
        .iter()
        .rev()
        .find(|e| e.kind == forge_core::checks::kept::EVENT)
        .map(|e| e.data.clone());
    if rerun.is_none() && kept.is_none() {
        return Value::Null;
    }
    let loosened = kept
        .as_ref()
        .and_then(|k| serde_json::from_value::<forge_core::checks::kept::Kept>(k.clone()).ok())
        .map(|k| (k.loosened(), k.findings()));
    json!({
        "command": check.map(|e| e.data["command"].clone()),
        "passed": check.map(|e| e.data["passed"].clone()),
        "rerun": rerun,
        "kept": kept,
        "loosened": loosened.as_ref().map(|l| l.0),
        "kept_words": loosened.map(|l| l.1),
    })
}

/// Facts noticed in a run that still wait for your answer.
fn facts_waiting(shared: &Shared, store: &Store, noticed: &Value) -> anyhow::Result<Vec<Value>> {
    let memory = shared.env.memory(store)?;
    Ok(noticed["ids"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|id| memory.get(id.as_str()?).ok())
        .filter(|f| f.status == forge_core::memory::Status::Pending)
        .map(|f| {
            let old: Vec<String> = f
                .replaced()
                .iter()
                .filter_map(|id| memory.get(id).ok())
                .map(|o| o.body)
                .collect();
            json!({"id": f.id, "body": f.body, "said": f.said, "type": f.kind,
                "project": f.project, "replaces": old})
        })
        .collect())
}

#[derive(Deserialize)]
pub struct AskChoice {
    /// `ask` (one question), `hand` (the whole task), `keep` (stay local)
    /// or `always` (this kind of work always goes to Claude).
    choice: String,
}

/// Answer the Ask Claude card.
pub async fn ask_claude(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<AskChoice>,
) -> ApiResult {
    let cfg = &shared.env.config;
    let (task, offer) = {
        let store = shared.store()?;
        let task = store
            .get_task(id)?
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
        if matches!(task.status, TaskStatus::Running | TaskStatus::Checking) {
            return Err(crate::api::conflict(
                "the task is running; wait for it to stop first",
            ));
        }
        let offer = match feedback::open_offer(&store, id)? {
            Some(a) => Some(a),
            None => feedback::before_start(&store, cfg, &task)?,
        };
        (task, offer)
    };
    match b.choice.as_str() {
        "keep" => {
            let store = shared.store()?;
            feedback::close_offer(&store, id, "keep")?;
            Ok(Json(json!({"message": "It stays on your local models."})))
        }
        "ask" => {
            let (backend, model) = {
                let store = shared.store()?;
                forge_core::cloud::escalation(cfg, &store, &task)
                    .map_err(|why| ApiError(StatusCode::BAD_REQUEST, why))?
            };
            let context = {
                let store = shared.store()?;
                let mut c = String::new();
                for n in store.list_notes(id)? {
                    if matches!(
                        n.kind.as_str(),
                        "hand-back" | "last-try" | "correction" | "message" | "answer"
                    ) {
                        c.push_str(&format!("[{} {}] {}\n", n.author, n.kind, n.body.trim()));
                    }
                }
                if let Some(r) = store.list_runs(Some(id))?.into_iter().max_by_key(|r| r.id) {
                    if !r.output.trim().is_empty() {
                        c.push_str(&format!(
                            "\nThe last answer ({}):\n{}\n",
                            r.model,
                            r.output.trim()
                        ));
                    }
                }
                c
            };
            let why = offer.map(|o| o.why).unwrap_or_default();
            let question = format!(
                "The local model is struggling with this task ({why}). What should it do differently to get it right? \
                 Give concrete steps and anything it is likely getting wrong."
            );
            let (answer, stats) = feedback::consult(
                cfg,
                &shared.env.secrets,
                &backend,
                &model,
                &task,
                &context,
                &question,
            )
            .await
            .map_err(|e| ApiError(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
            let store = shared.store()?;
            let usd = cfg.cloud.cost(&model, &stats).unwrap_or(0.0);
            store.add_spend(
                Some(id),
                None,
                &backend,
                &model,
                stats.prompt_tokens,
                stats.completion_tokens,
                usd,
            )?;
            store.add_note(
                id,
                &model,
                feedback::ADVICE_NOTE,
                &format!("Advice for the next try: {answer}"),
            )?;
            feedback::close_offer(&store, id, "ask")?;
            store.set_task_status(id, TaskStatus::Queued)?;
            shared.wake.notify_one();
            let costs = forge_core::costs::effective(&store, &cfg.costs)?;
            Ok(Json(json!({
                "message": format!(
                    "{model} answered ({} {:.2}); the next try reads its advice.",
                    costs.currency,
                    usd * costs.per_usd
                ),
            })))
        }
        "hand" | "always" => {
            let store = shared.store()?;
            if b.choice == "always" {
                let skill = forge_core::reputation::skill_for(
                    task.role.as_deref(),
                    &task.kind,
                    &task.title,
                    &task.spec,
                );
                let mut s = feedback::load(&store)?;
                if !s.always.iter().any(|a| a == skill) {
                    s.always.push(skill.to_string());
                }
                feedback::save(&store, &s)?;
            }
            let (to, model) = forge_core::cloud::escalation(cfg, &store, &task)
                .map_err(|why| ApiError(StatusCode::BAD_REQUEST, why))?;
            store.route_task(id, &to, &model)?;
            store.add_note(id, "you", "message", &format!("Sent to {model} on {to}."))?;
            feedback::close_offer(&store, id, &b.choice)?;
            store.set_task_status(id, TaskStatus::Queued)?;
            shared.wake.notify_one();
            Ok(Json(
                json!({"message": format!("Queued for {model}, within the cloud spend caps.")}),
            ))
        }
        other => Err(ApiError(
            StatusCode::BAD_REQUEST,
            format!("'{other}' is not a choice: use ask, hand, keep or always"),
        )),
    }
}

/// Something is using the PC or Forge is working: the look back's model
/// calls wait.
fn busy(shared: &Shared) -> bool {
    !shared.running.locked().is_empty()
        || shared.stepping_aside.locked().is_some()
        || *shared.on_hold.locked()
}

/// Seconds the keyboard and mouse must be still before a look back starts.
const IDLE_FOR: u64 = 10 * 60;

/// Run the weekly look back when it is due, no task is running and the PC
/// has been idle for a while.
pub(crate) async fn run_lookback(shared: Arc<Shared>) {
    tokio::time::sleep(Duration::from_secs(120)).await;
    loop {
        if let Err(e) = look_back_if_due(&shared).await {
            shared.error("looking back over past tasks", &e);
        }
        if let Err(e) = judge_trials(&shared).await {
            shared.error("judging look-back fixes on trial", &e);
        }
        tokio::time::sleep(Duration::from_secs(15 * 60)).await;
        if Arc::strong_count(&shared) == 1 {
            return;
        }
    }
}

/// Keep or take back look-back fixes whose held-back replays are in.
async fn judge_trials(shared: &Arc<Shared>) -> anyhow::Result<()> {
    let said = forge_core::holdout::judge(&shared.store()?)?;
    for line in said {
        shared.notify("Look back trial", &line, "scales").await;
    }
    Ok(())
}

async fn look_back_if_due(shared: &Arc<Shared>) -> anyhow::Result<()> {
    if !lookback::due(&shared.store()?)? || busy(shared) {
        return Ok(());
    }
    if forge_core::resources::idle_seconds().is_some_and(|s| s < IDLE_FOR) {
        return Ok(());
    }
    let sh = shared.clone();
    let report = lookback::run(
        &shared.paths.db,
        &shared.env.config,
        &shared.env.secrets,
        move || busy(&sh),
    )
    .await?;
    if report.new > 0 {
        shared
            .notify(
                "Look back",
                &format!(
                    "Forge read {} recent tasks and found {} new thing(s) worth fixing. See Look back.",
                    report.tasks_read, report.new
                ),
                "mag",
            )
            .await;
    }
    Ok(())
}
