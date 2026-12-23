//! The suggested next ask in the window's reply box (see
//! `forge_core::next_ask`). It is written soon after an answer, or when you
//! open the task's page, by a model that is loaded already: a suggestion is
//! never worth loading one for.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::Utc;
use forge_core::chat::{ChatMessage, ChatOptions};
use forge_core::next_ask::{self, Suggestion};
use forge_core::store::{Run, Task};
use serde::Deserialize;
use serde_json::json;

use crate::api::{ApiError, ApiResult};
use crate::Shared;

/// The quiet-time loop gets one ready for an answer this fresh; an older
/// one waits until you open its page.
const FRESH_MINUTES: i64 = 15;

/// How it went.
enum Look {
    /// The run has its suggestion, or is known to have none.
    Settled(Suggestion),
    /// Not now: work is going on, or no model is loaded.
    Later,
}

fn wanted(shared: &Shared) -> anyhow::Result<bool> {
    Ok(forge_core::feedback::load(&shared.store()?)?.next_ask)
}

/// Have a loaded model on this PC suggest what follows this run's answer.
async fn look(shared: &Shared, task: &Task, run: &Run) -> anyhow::Result<Look> {
    let _one = shared.next_ask.lock().await;
    let had = next_ask::of(&shared.store()?.list_events(run.id)?);
    if let Some(s) = had {
        return Ok(Look::Settled(s));
    }
    if !crate::moments_api::quiet(shared) {
        return Ok(Look::Later);
    }
    let Some(backend) = crate::moments_api::local_backend(shared)? else {
        return Ok(Look::Later);
    };
    // A server that can't say what is loaded keeps its one model loaded.
    if let Some(loaded) = backend.loaded_models().await? {
        if !loaded.iter().any(|m| !m.name.contains("embed")) {
            return Ok(Look::Later);
        }
    }
    let Some(model) = crate::quick_api::choose(shared, &backend, None).await else {
        return Ok(Look::Later);
    };
    let (talk, ask) = {
        let store = shared.store()?;
        if !next_ask::due(&store)? {
            let none = Suggestion::default();
            next_ask::keep(&store, run.id, &none)?;
            return Ok(Look::Settled(none));
        }
        let talk = next_ask::talk(&store, task, run)?;
        let ask = next_ask::prompt(task, &talk);
        (talk, ask)
    };
    let options = ChatOptions {
        num_ctx: Some(16_384),
        temperature: Some(0.3),
        format: Some(next_ask::schema()),
        // Seconds matter more here than a thought-out answer.
        think: crate::quick_api::takes_think(shared, &backend, &model).then_some(false),
        ..Default::default()
    };
    let messages = vec![ChatMessage::system(&ask.0), ChatMessage::user(&ask.1)];
    let reply = tokio::time::timeout(
        Duration::from_secs(60),
        backend.chat(&model, &messages, &[], &options, |_| {}),
    )
    .await;
    // A model that fails at this is not asked again for the same answer.
    let text = match reply {
        Ok(Ok(r)) => next_ask::take(&r.content, &talk),
        Ok(Err(e)) => {
            forge_core::log_out!("No next ask suggested for task {}: {e:#}", task.id);
            String::new()
        }
        Err(_) => {
            forge_core::log_out!(
                "No next ask suggested for task {}: {model} took over a minute",
                task.id
            );
            String::new()
        }
    };
    let s = Suggestion { text, model };
    next_ask::keep(&shared.store()?, run.id, &s)?;
    Ok(Look::Settled(s))
}

/// Get a suggestion ready for the answer that came last, while its model is
/// still loaded. True when there was one to write.
pub(crate) async fn get_ready(shared: &Shared) -> anyhow::Result<bool> {
    let due = {
        let store = shared.store()?;
        if !wanted(shared)? {
            return Ok(false);
        }
        let since = Utc::now() - chrono::Duration::minutes(FRESH_MINUTES);
        let Some(last) = store.runs_finished_since(since, 200)?.pop() else {
            return Ok(false);
        };
        let Some(task) = store.get_task(last.task_id)? else {
            return Ok(false);
        };
        let run = next_ask::follows(&store, &task)?;
        match run {
            Some(r) if next_ask::of(&store.list_events(r.id)?).is_none() => Some((task, r)),
            _ => None,
        }
    };
    match due {
        Some((task, run)) => Ok(matches!(
            look(shared, &task, &run).await?,
            Look::Settled(s) if !s.model.is_empty()
        )),
        None => Ok(false),
    }
}

#[derive(Deserialize, Default)]
pub struct Act {
    /// `taken` (you put it in the box) or `hide` (not for this answer).
    /// Unset: what is the suggestion?
    #[serde(default)]
    act: Option<String>,
}

/// `POST /api/tasks/:id/next-ask`: the suggestion for a task's last answer,
/// and what you did with it. `later` says it may have one in a while.
pub async fn next_ask(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    b: Option<Json<Act>>,
) -> ApiResult {
    let act = b.map(|b| b.0).unwrap_or_default().act;
    let none = |later: bool| Ok(Json(json!({"text": null, "later": later})));
    let follows = {
        let store = shared.store()?;
        let task = store
            .get_task(id)?
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no task {id}")))?;
        next_ask::follows(&store, &task)?.map(|r| (task, r))
    };
    let Some((task, run)) = follows else {
        return none(false);
    };
    match act.as_deref() {
        None => {}
        Some("taken") => {
            next_ask::taken(&shared.store()?)?;
            return none(false);
        }
        Some("hide") => {
            next_ask::keep(&shared.store()?, run.id, &Suggestion::default())?;
            return none(false);
        }
        Some(other) => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                format!("unknown action '{other}'"),
            ))
        }
    }
    if !wanted(&shared)? {
        return none(false);
    }
    match look(&shared, &task, &run).await {
        Ok(Look::Settled(s)) if !s.text.is_empty() => {
            next_ask::shown(&shared.store()?, run.id)?;
            Ok(Json(
                json!({"text": s.text, "model": s.model, "run": run.id}),
            ))
        }
        Ok(Look::Settled(_)) => none(false),
        Ok(Look::Later) => none(true),
        // A model server that is down is not the reader's problem.
        Err(e) => {
            forge_core::log_out!("No next ask suggested for task {id}: {e:#}");
            none(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moments_api::tests::{finished, one_answer, shared};
    use forge_core::Locked;
    use std::sync::atomic::Ordering::SeqCst;

    async fn post(s: &Arc<Shared>, id: i64, act: Option<&str>) -> serde_json::Value {
        let b = act.map(|a| {
            Json(Act {
                act: Some(a.into()),
            })
        });
        match next_ask(State(s.clone()), Path(id), b).await {
            Ok(Json(v)) => v,
            Err(ApiError(_, e)) => panic!("{e}"),
        }
    }

    fn config(url: &str) -> String {
        format!("default_model='small'\n[[backends]]\nname='pc'\nkind='ollama'\nurl='{url}'\n")
    }

    const NEXT: &str = r#"{"next": "Do the prices on the invoices change as well?"}"#;

    #[tokio::test]
    async fn an_answer_gets_one_suggestion_and_what_you_do_with_it_counts() {
        let (url, chats) = one_answer(NEXT, true).await;
        let s = Arc::new(shared("next", &config(&url)));
        let (id, run) = finished(&s.store().unwrap(), "Prices", "Put the prices up by 5%");

        *s.on_hold.locked() = true;
        assert_eq!(post(&s, id, None).await["later"], true);
        assert_eq!(chats.load(SeqCst), 0, "not while on hold");
        *s.on_hold.locked() = false;

        // The quiet-time loop gets it ready; the page only reads it.
        assert!(get_ready(&s).await.unwrap());
        assert!(!get_ready(&s).await.unwrap());
        for _ in 0..2 {
            let v = post(&s, id, None).await;
            assert_eq!(v["text"], "Do the prices on the invoices change as well?");
            assert_eq!((&v["model"], &v["run"]), (&json!("small"), &json!(run)));
        }
        assert_eq!(chats.load(SeqCst), 1);
        let pace = |s: &Shared| next_ask::pace(&s.store().unwrap()).unwrap();
        assert_eq!(pace(&s).unused, 1);
        post(&s, id, Some("taken")).await;
        assert_eq!(pace(&s).unused, 0);
        post(&s, id, Some("hide")).await;
        assert_eq!(post(&s, id, None).await["text"], serde_json::Value::Null);
        assert_eq!(chats.load(SeqCst), 1);
    }

    #[tokio::test]
    async fn no_model_is_loaded_for_one_and_switched_off_it_asks_nothing() {
        let (url, chats) = one_answer(NEXT, false).await;
        let s = Arc::new(shared("next-cold", &config(&url)));
        let (id, _) = finished(&s.store().unwrap(), "Prices", "Put the prices up by 5%");
        assert!(!get_ready(&s).await.unwrap());
        assert_eq!(post(&s, id, None).await["later"], true);

        let (url, more) = one_answer(NEXT, true).await;
        let s = Arc::new(shared("next-off", &config(&url)));
        let store = s.store().unwrap();
        let (id, _) = finished(&store, "Prices", "Put the prices up by 5%");
        let mut f = forge_core::feedback::load(&store).unwrap();
        f.next_ask = false;
        forge_core::feedback::save(&store, &f).unwrap();
        assert!(!get_ready(&s).await.unwrap());
        let v = post(&s, id, None).await;
        assert_eq!((&v["text"], &v["later"]), (&json!(null), &json!(false)));
        assert_eq!(chats.load(SeqCst) + more.load(SeqCst), 0);

        // A model somewhere else is never asked.
        let far = "[[backends]]\nname='far'\nkind='openai'\nurl='https://models.example/v1'\ncloud=true\n";
        let s = Arc::new(shared("next-far", far));
        let (id, _) = finished(&s.store().unwrap(), "Prices", "Put the prices up by 5%");
        assert_eq!(post(&s, id, None).await["later"], true);
    }
}
