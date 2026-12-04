//! The brief a task gets before it starts (memory and past tasks, cited by
//! number), recall of steps folded away in a long task, and the record of
//! what the model saw.

use std::sync::{Arc, Mutex};

use axum::routing::{get, post};
use axum::{Json, Router};
use forge_core::backend::{Backend, BackendConfig, BackendKind};
use forge_core::memory::NewFact;
use forge_core::runner::{run_task, Env, Outcome, RunOptions, Unattended};
use forge_core::store::{NewTask, Store};
use serde_json::{json, Value};

async fn scripted(replies: Vec<Value>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let replies = Arc::new(Mutex::new(replies.into_iter()));
    let app = Router::new()
        .route("/api/tags", get(|| async { Json(json!({"models": []})) }))
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let log = log.clone();
                let replies = replies.clone();
                async move {
                    log.lock().unwrap().push(body);
                    let msg = replies
                        .lock()
                        .unwrap()
                        .next()
                        .unwrap_or(json!({"role":"assistant","content":"done"}));
                    format!(
                        "{}\n{}\n",
                        json!({"message": msg, "done": false}),
                        json!({"message": {"role":"assistant","content":""}, "done": true, "eval_count": 1, "eval_duration": 1000000})
                    )
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, seen)
}

fn backend(url: String) -> Backend {
    Backend::connect(&BackendConfig {
        name: "main".into(),
        kind: BackendKind::Ollama,
        url,
        api_key_env: None,
        api_key: None,
        max_parallel: None,
        vram_gb: None,
        ram_gb: None,
        cloud: false,
        note: None,
        agent_url: None,
        agent_token: None,
        effort: None,
    })
    .unwrap()
}

fn env(name: &str) -> Env {
    let mut env = Env::ephemeral();
    env.data_dir = std::env::temp_dir().join(format!("forge-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&env.data_dir);
    env
}

fn events(store: &Store, task_id: i64, kind: &str) -> Vec<Value> {
    let runs = store.list_runs(Some(task_id)).unwrap();
    let run = runs.last().unwrap();
    store
        .list_events(run.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == kind)
        .map(|e| e.data)
        .collect()
}

#[tokio::test]
async fn a_task_starts_with_a_numbered_brief_and_records_its_sources() {
    let (url, seen) = scripted(vec![
        json!({"role":"assistant","content":"The pump in the garage draws 450 watts."}),
        json!({"role":"assistant","content":"done"}),
        json!({"role":"assistant","content":"About 11 kWh a day [1][2]."}),
    ])
    .await;
    let backend = backend(url);
    let env = env("brief-it");
    let mut store = Store::open_in_memory().unwrap();
    let memory = env.memory(&store).unwrap();
    memory
        .add(
            &NewFact {
                body: "The garage pump runs all day in summer".into(),
                kind: "fact".into(),
                source: "you".into(),
                ..Default::default()
            },
            &env.secrets,
        )
        .unwrap();

    // An earlier task in the same project, done, with its answer.
    let first = store
        .add_task(&NewTask {
            project: "home".into(),
            title: "How many watts does the garage pump draw?".into(),
            ..Default::default()
        })
        .unwrap();
    let r = run_task(
        &mut store,
        &env,
        &backend,
        first.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(r.outcome, Outcome::Done, "{:?}", r.error);

    let t = store
        .add_task(&NewTask {
            project: "home".into(),
            title: "How much power does the garage pump use in a summer day?".into(),
            ..Default::default()
        })
        .unwrap();
    let before = seen.lock().unwrap().len();
    let r = run_task(
        &mut store,
        &env,
        &backend,
        t.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(r.outcome, Outcome::Done, "{:?}", r.error);

    let ask = seen.lock().unwrap()[before].clone();
    let user = ask["messages"][1]["content"].as_str().unwrap();
    assert!(user.contains("Brief from Forge before you start"), "{user}");
    assert!(user.contains("[1] Memory"), "{user}");
    assert!(user.contains("runs all day in summer"), "{user}");
    assert!(
        user.contains("Past task, ") && user.contains("450 watts"),
        "the earlier task and its answer are in the brief: {user}"
    );
    assert!(user.contains("say so"), "{user}");

    let sources = events(&store, t.id, "source");
    let kinds: Vec<&str> = sources
        .iter()
        .map(|s| s["source"]["kind"].as_str().unwrap())
        .collect();
    assert!(
        kinds.contains(&"memory") && kinds.contains(&"task"),
        "{sources:?}"
    );
    let task_src = sources
        .iter()
        .find(|s| s["source"]["kind"] == "task")
        .unwrap();
    assert_eq!(task_src["from"], "brief");
    assert_eq!(task_src["source"]["link"], format!("#/tasks/{}", first.id));

    let seen_ev = events(&store, t.id, "seen");
    assert_eq!(seen_ev.len(), 1);
    assert_eq!(seen_ev[0]["brief"], sources.len());
    assert!(seen_ev[0]["total"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn folded_steps_can_be_recalled_in_full() {
    let filler = |w: &str| format!("{w} ").repeat(400);
    let call = |content: String| {
        json!({"role":"assistant","content": content,
               "tool_calls":[{"function":{"name":"current_time","arguments":{}}}]})
    };
    let (url, seen) = scripted(vec![
        call(format!(
            "Found it: the importer's max_size is 104857600 bytes. {}",
            filler("alpha")
        )),
        call(filler("bravo")),
        call(filler("charlie")),
        // The summary Forge asks for when it folds the older steps.
        json!({"role":"assistant","content":"Earlier: looked at the importer and the clock."}),
        json!({"role":"assistant","content":"","tool_calls":[{"function":{"name":"recall_steps","arguments":{"query":"importer max_size"}}}]}),
        json!({"role":"assistant","content":"max_size is 104857600 bytes."}),
    ])
    .await;
    let backend = backend(url);
    let env = env("recall-it");
    let mut store = Store::open_in_memory().unwrap();
    let t = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "What is the importer's size limit?".into(),
            ..Default::default()
        })
        .unwrap();
    let mut opts = RunOptions::new("m");
    opts.num_ctx = Some(2_000);
    let r = run_task(
        &mut store,
        &env,
        &backend,
        t.id,
        &opts,
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(r.outcome, Outcome::Done, "{:?}", r.error);
    assert!(
        !events(&store, t.id, "compacted").is_empty(),
        "the older steps were folded"
    );

    // recall_steps was offered once something was folded, and brought the
    // folded step back word for word.
    let asks = seen.lock().unwrap().clone();
    let offered = asks.iter().any(|a| {
        a["tools"]
            .as_array()
            .is_some_and(|t| t.iter().any(|t| t["function"]["name"] == "recall_steps"))
    });
    assert!(offered, "recall_steps is offered after folding");
    let after_recall = asks
        .iter()
        .find(|a| {
            a["messages"].as_array().is_some_and(|m| {
                m.iter().any(|m| {
                    m["role"] == "tool"
                        && m["content"]
                            .as_str()
                            .is_some_and(|c| c.starts_with("From the steps folded away"))
                })
            })
        })
        .expect("a request carried the recalled steps");
    let text = after_recall["messages"].to_string();
    assert!(text.contains("104857600"), "the recalled step is whole");

    let seen_ev = events(&store, t.id, "seen");
    assert_eq!(seen_ev[0]["folded"], true);
    assert!(seen_ev[0]["recalled"].as_u64().unwrap() >= 1);
    let read = seen_ev[0]["read"].as_u64().unwrap();
    let total = seen_ev[0]["total"].as_u64().unwrap();
    assert!(
        read < total,
        "it read less than the whole task: {read} of {total}"
    );
    let step_src = events(&store, t.id, "source");
    assert!(
        step_src.iter().any(|s| s["source"]["kind"] == "step"),
        "{step_src:?}"
    );
}
