//! Notes that wait for a moment in the window, and the quiet-time loop that
//! compares them with finished work and has the fact keeper look at it (see
//! `forge_core::moments` and `forge_core::fact_keeper`).

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{Local, Utc};
use forge_core::backend::Backend;
use forge_core::chat::{ChatMessage, ChatOptions};
use forge_core::fact_keeper;
use forge_core::moments::{self, Up, WaitingNote, When};
use forge_core::project_notes::UNSORTED;
use forge_core::{Locked, Store};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{ApiError, ApiResult};
use crate::Shared;

fn bad(e: anyhow::Error) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
}

fn row(store: &Store, n: &WaitingNote) -> Value {
    let mut v = json!(n);
    v["when_words"] = json!(moments::describe(store, n));
    v
}

/// The notes that are up and the ones still waiting, for the window.
pub(crate) fn showing(store: &Store) -> anyhow::Result<Value> {
    let rows = |state: &str| -> anyhow::Result<Vec<Value>> {
        Ok(store
            .waiting_notes(state)?
            .iter()
            .map(|n| row(store, n))
            .collect())
    };
    Ok(json!({"up": rows("up")?, "waiting": rows("waiting")?}))
}

pub async fn list(State(shared): State<Arc<Shared>>) -> ApiResult {
    Ok(Json(showing(&shared.store()?)?))
}

#[derive(Deserialize)]
pub struct NewNote {
    /// The note; or, with no moment given, the whole sentence: "when the
    /// design is done, remind me about the tests".
    text: String,
    #[serde(default)]
    when: Option<String>,
    /// Bring it up when this task, or this epic, ends.
    #[serde(default)]
    task: Option<i64>,
    #[serde(default)]
    epic: Option<i64>,
    #[serde(default)]
    project: Option<String>,
}

pub async fn add(State(shared): State<Arc<Shared>>, Json(b): Json<NewNote>) -> ApiResult {
    let store = shared.store()?;
    let mut project = b
        .project
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| UNSORTED.into());
    let (text, when) = if let Some(id) = b.task {
        let t = store
            .get_task(id)?
            .ok_or_else(|| bad(anyhow::anyhow!("there is no task {id}")))?;
        project = t.project;
        (b.text, When::Task { id })
    } else if let Some(id) = b.epic {
        let e = store
            .get_epic(id)?
            .ok_or_else(|| bad(anyhow::anyhow!("there is no epic {id}")))?;
        project = e.project;
        (b.text, When::Epic { id })
    } else {
        let (text, moment) = match b.when.filter(|w| !w.trim().is_empty()) {
            // The moment was picked; a sentence's own "remind me" goes.
            Some(w) => (
                moments::from_sentence(&b.text).map_or(b.text, |(n, _)| n),
                w,
            ),
            None => moments::from_sentence(&b.text).ok_or_else(|| {
                bad(anyhow::anyhow!(
                    "Say what and when, e.g. \"Remind me about the tests when the design is done\", or pick when below."
                ))
            })?,
        };
        let when =
            moments::understand(&store, &moment, &project, None, Local::now()).map_err(bad)?;
        (text, when)
    };
    let n = moments::add(&store, &text, &project, &when, None).map_err(bad)?;
    Ok(Json(row(&store, &n)))
}

#[derive(Deserialize)]
pub struct Change {
    /// `done` (dealt with, or not wanted), `later` (at the time in `when`),
    /// `wait` (its moment hasn't really come) or `now` (show it now).
    act: String,
    #[serde(default)]
    when: Option<String>,
}

pub async fn change(
    State(shared): State<Arc<Shared>>,
    Path(id): Path<i64>,
    Json(b): Json<Change>,
) -> ApiResult {
    let store = shared.store()?;
    let n = store.waiting_note(id).map_err(bad)?;
    match b.act.as_str() {
        "done" => store.finish_note(id)?,
        "later" => {
            let words = b.when.unwrap_or_else(|| "tomorrow at 9am".into());
            let when =
                moments::understand(&store, &words, &n.project, None, Local::now()).map_err(bad)?;
            store.wait_again(id, Some(&when))?;
        }
        "wait" => {
            if !matches!(n.when, When::Words { .. } | When::NextAsk) {
                return Err(bad(anyhow::anyhow!(
                    "that moment has passed; pick a time to be reminded again"
                )));
            }
            store.wait_again(id, None)?;
        }
        "now" => {
            store.bring_up_note(id, "you asked to see it now", None)?;
        }
        other => return Err(bad(anyhow::anyhow!("unknown action '{other}'"))),
    }
    Ok(Json(row(&store, &store.waiting_note(id)?)))
}

async fn tell(shared: &Shared, ups: &[Up]) {
    for u in ups {
        shared
            .notify(
                &format!("Reminder: {}", u.note.text),
                &format!("You asked to be reminded: {}.", u.why),
                "bell",
            )
            .await;
    }
}

/// Bring up the notes whose moment has come. Reads only the store.
pub(crate) async fn bring_up(shared: &Shared) -> anyhow::Result<()> {
    let ups = {
        let store = shared.store()?;
        let mut ups = moments::bring_up_due(&store, Utc::now())?;
        ups.extend(moments::compare_titles(&store)?.0);
        ups
    };
    tell(shared, &ups).await;
    Ok(())
}

/// Nothing runs and Forge is not holding back, so a short model call gets
/// in nobody's way.
pub(crate) fn quiet(shared: &Shared) -> bool {
    !*shared.on_hold.locked()
        && shared.running.locked().is_empty()
        && shared.stepping_aside.locked().is_none()
}

/// The model server on this PC: what these looks read never goes to the
/// cloud.
pub(crate) fn local_backend(shared: &Shared) -> anyhow::Result<Option<Backend>> {
    let cfg = &shared.env.config;
    let on_this_pc = |b: &&forge_core::backend::BackendConfig| {
        b.is_local() && !b.cloud && b.kind != forge_core::backend::BackendKind::Human
    };
    let usual = cfg.pick(None).ok().filter(on_this_pc);
    usual
        .or_else(|| cfg.backends.iter().find(on_this_pc))
        .map(|b| Backend::connect_with(b, Some(&shared.env.secrets)))
        .transpose()
}

/// Ask a model on this PC one short question. None when there is no local
/// model to ask.
async fn ask_local(
    shared: &Shared,
    system: &str,
    user: &str,
    shape: Value,
) -> anyhow::Result<Option<(String, String)>> {
    let Some(backend) = local_backend(shared)? else {
        return Ok(None);
    };
    let Some(model) = crate::quick_api::choose(shared, &backend, None).await else {
        return Ok(None);
    };
    let options = ChatOptions {
        num_ctx: Some(16_384),
        temperature: Some(0.0),
        format: Some(shape),
        ..Default::default()
    };
    let messages = vec![ChatMessage::system(system), ChatMessage::user(user)];
    let reply = tokio::time::timeout(
        Duration::from_secs(300),
        backend.chat(&model, &messages, &[], &options, |_| {}),
    )
    .await
    .map_err(|_| anyhow::anyhow!("{model} took more than 5 minutes"))?
    .map_err(|e| anyhow::anyhow!("{model}: {e:#}"))?;
    Ok(Some((model, reply.content)))
}

/// Compare the notes waiting for something in words with the work that
/// finished since. True when a model was asked.
async fn compare_words(shared: &Shared) -> anyhow::Result<bool> {
    let (left, ask) = {
        let store = shared.store()?;
        let (_, left) = moments::compare_titles(&store)?;
        if left.notes.is_empty() {
            return Ok(false);
        }
        let ask = moments::prompt(&store, &left)?;
        (left, ask)
    };
    let Some((_, reply)) = ask_local(shared, &ask.0, &ask.1, moments::schema()).await? else {
        return Ok(false);
    };
    let ups = {
        let store = shared.store()?;
        match moments::take_reply(&store, &left, &reply) {
            Ok(ups) => ups,
            Err(e) => {
                // A model that can't answer in the shape asked won't do
                // better on the same work again.
                moments::looked(&store, &left)?;
                forge_core::log_out!("Waiting notes not compared: {e:#}");
                Vec::new()
            }
        }
    };
    tell(shared, &ups).await;
    Ok(true)
}

/// Have the fact keeper look at the oldest finished run it hasn't seen.
async fn look_for_facts(shared: &Shared) -> anyhow::Result<bool> {
    let (task, run, ex, ask) = {
        let store = shared.store()?;
        if !forge_core::feedback::load(&store)?.keep_facts {
            return Ok(false);
        }
        let due = fact_keeper::due(&store, Utc::now())?;
        if due.is_empty() {
            return Ok(false);
        }
        let all = shared.env.memory(&store)?.all()?;
        if fact_keeper::waiting(&all) >= fact_keeper::MAX_WAITING {
            return Ok(false);
        }
        let mut found = None;
        for (run, task) in due {
            // Keeping out of memory is a choice of the task's freedom.
            let off = shared
                .env
                .profile_for(&task)
                .is_ok_and(|p| p.memory == forge_core::permissions::Mode::Off);
            let ex = fact_keeper::exchange(&store, &task, &run)?;
            if off || !ex.worth_a_look() {
                if let Some(at) = run.finished_at {
                    fact_keeper::set_looked(&store, at)?;
                }
                continue;
            }
            let held = fact_keeper::bearing(&ex, &task, &all, 25);
            let ask = fact_keeper::prompt(&task, &ex, &held);
            found = Some((task, run, ex, ask));
            break;
        }
        match found {
            Some(f) => f,
            None => return Ok(false),
        }
    };
    let Some((model, reply)) = ask_local(shared, &ask.0, &ask.1, fact_keeper::schema()).await?
    else {
        return Ok(false);
    };
    let store = shared.store()?;
    if let Some(at) = run.finished_at {
        fact_keeper::set_looked(&store, at)?;
    }
    let memory = shared.env.memory(&store)?;
    let facts = fact_keeper::keep(&task, &ex, fact_keeper::parse(&reply), &memory.all()?);
    let mut ids = Vec::new();
    for f in &facts {
        // One that looks like it holds a key is refused by memory itself.
        match memory.add(f, &shared.env.secrets) {
            Ok(f) => ids.push(f.id),
            Err(e) => forge_core::log_out!("A fact from task {} not suggested: {e:#}", task.id),
        }
    }
    if !ids.is_empty() {
        store.add_event(
            run.id,
            fact_keeper::EVENT,
            &json!({"ids": ids, "model": model}),
        )?;
    }
    Ok(true)
}

/// One look while the PC is quiet: suggest what to ask next while the model
/// that just answered is still loaded, compare waiting notes with finished
/// work, or look at one finished run for facts worth keeping. True when a
/// model was asked.
async fn one_look(shared: &Shared) -> anyhow::Result<bool> {
    if !quiet(shared) {
        return Ok(false);
    }
    Ok(crate::next_ask_api::get_ready(shared).await?
        || compare_words(shared).await?
        || look_for_facts(shared).await?)
}

/// Take a look every so often. A model server that fails is left alone for
/// a while, rather than asked the same thing every minute.
pub(crate) async fn run_quiet_work(shared: Arc<Shared>) {
    tokio::time::sleep(Duration::from_secs(75)).await;
    loop {
        let wait = match one_look(&shared).await {
            Ok(_) => 45,
            Err(e) => {
                forge_core::log_out!("Waiting notes and facts: {e:#}");
                15 * 60
            }
        };
        tokio::time::sleep(Duration::from_secs(wait)).await;
        if Arc::strong_count(&shared) == 1 {
            return;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use forge_core::store::{NewTask, RunResult, RunStatus, TaskStatus};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A model server with one model that gives the same answer to every
    /// chat, and counts them. The model is loaded or not, as `loaded` says.
    pub(crate) async fn one_answer(
        answer: &str,
        loaded: bool,
    ) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let chats = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (n, line) = (
            chats.clone(),
            json!({"message": {"role": "assistant", "content": answer}, "done": true}).to_string(),
        );
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 256 * 1024];
                let got = sock.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..got]);
                let body = if head.starts_with("POST /api/chat") {
                    n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    format!("{line}\n")
                } else if head.starts_with("GET /api/tags") {
                    json!({"models": [{"name": "small", "size": 1}]}).to_string()
                } else if loaded && head.starts_with("GET /api/ps") {
                    json!({"models": [{"name": "small", "size": 1, "size_vram": 1}]}).to_string()
                } else {
                    json!({"models": []}).to_string()
                };
                let _ = sock
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await;
            }
        });
        (url, chats)
    }

    pub(crate) fn shared(name: &str, backend: &str) -> Shared {
        let dir = std::env::temp_dir().join(format!("forge-moments-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = crate::Paths {
            config: dir.join("forge.toml"),
            db: dir.join("forge.db"),
            data_dir: dir,
        };
        Shared::new(paths, forge_core::ForgeConfig::parse(backend).unwrap())
    }

    pub(crate) fn finished(store: &Store, title: &str, ask: &str) -> (i64, i64) {
        let t = store
            .add_task(&NewTask {
                project: "shop".into(),
                title: title.into(),
                spec: ask.into(),
                ..Default::default()
            })
            .unwrap();
        let run = store.start_run(t.id, "pc", "m", None).unwrap();
        store
            .finish_run(run, RunStatus::Succeeded, "Done.", None, None)
            .unwrap();
        let result = RunResult {
            outcome: "done".into(),
            ..Default::default()
        };
        store.set_run_result(run, &result).unwrap();
        store.set_task_status(t.id, TaskStatus::Done).unwrap();
        (t.id, run)
    }

    const ASK: &str = "Add the prices, and always show them in New Zealand dollars";
    const FACT: &str = r#"{"facts": [{"fact": "Prices are always shown in New Zealand dollars", "kind": "preference", "said": "always show them in New Zealand dollars", "replaces": null}]}"#;

    #[tokio::test]
    async fn a_finished_task_gets_its_fact_suggested_once() {
        let (url, chats) = one_answer(FACT, false).await;
        let s = shared(
            "facts",
            &format!(
                "default_model='small'\n[[backends]]\nname='pc'\nkind='ollama'\nurl='{url}'\n"
            ),
        );
        // The first look only marks where to start from.
        assert!(!one_look(&s).await.unwrap());
        let (task, run) = finished(&s.store().unwrap(), "Prices", ASK);
        assert!(one_look(&s).await.unwrap());
        assert!(!one_look(&s).await.unwrap(), "looked at once");
        assert_eq!(chats.load(std::sync::atomic::Ordering::SeqCst), 1);

        let store = s.store().unwrap();
        let all = s.env.memory(&store).unwrap().all().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].status, forge_core::memory::Status::Pending);
        assert_eq!(all[0].source, format!("task:{task}"));
        assert!(store
            .list_events(run)
            .unwrap()
            .iter()
            .any(|e| e.kind == fact_keeper::EVENT));
        // The task's page shows it here, and not on a phone.
        let t = store.get_task(task).unwrap().unwrap();
        let page = |local| crate::feedback_api::for_task(&s, &store, &t, local).unwrap();
        assert_eq!(page(true)["facts"][0]["id"], all[0].id.as_str());
        assert_eq!(page(false)["facts"], json!([]));
    }

    #[tokio::test]
    async fn nothing_goes_to_a_cloud_model_or_when_switched_off() {
        let (url, chats) = one_answer(FACT, false).await;
        let cloud = shared(
            "cloud",
            &format!("[[backends]]\nname='far'\nkind='openai'\nurl='{url}'\ncloud=true\n"),
        );
        one_look(&cloud).await.unwrap();
        finished(&cloud.store().unwrap(), "Prices", ASK);
        assert!(!one_look(&cloud).await.unwrap());

        let off = shared(
            "off",
            &format!(
                "default_model='small'\n[[backends]]\nname='pc'\nkind='ollama'\nurl='{url}'\n"
            ),
        );
        one_look(&off).await.unwrap();
        {
            let store = off.store().unwrap();
            let mut f = forge_core::feedback::load(&store).unwrap();
            f.keep_facts = false;
            forge_core::feedback::save(&store, &f).unwrap();
            finished(&store, "Prices", ASK);
        }
        assert!(!one_look(&off).await.unwrap());
        assert_eq!(chats.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_moment_in_words_is_compared_while_it_is_quiet() {
        let (url, _) = one_answer(r#"{"come": [{"moment": 1, "work": 1}]}"#, false).await;
        let s = shared(
            "words",
            &format!(
                "default_model='small'\n[[backends]]\nname='pc'\nkind='ollama'\nurl='{url}'\n"
            ),
        );
        let when = When::Words {
            text: "when we can take money".into(),
        };
        moments::add(&s.store().unwrap(), "the bill", "shop", &when, None).unwrap();
        finished(
            &s.store().unwrap(),
            "Add card payments",
            "Add card payments",
        );
        *s.on_hold.locked() = true;
        assert!(!one_look(&s).await.unwrap(), "not while on hold");
        *s.on_hold.locked() = false;
        assert!(one_look(&s).await.unwrap());
        let up = s.store().unwrap().waiting_notes("up").unwrap();
        assert_eq!(up.len(), 1);
        assert_eq!(
            up[0].up_why.as_deref(),
            Some("#1 Add card payments finished")
        );
    }
}
