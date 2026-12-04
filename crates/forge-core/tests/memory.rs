//! A task recalls what memory knows and can add to it; facts from a task
//! that read the web wait for approval.

use std::sync::{Arc, Mutex};

use axum::routing::{get, post};
use axum::{Json, Router};
use forge_core::backend::{Backend, BackendConfig, BackendKind};
use forge_core::memory::{NewFact, Status};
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
                    let msg = replies.lock().unwrap().next().unwrap_or(json!({"role":"assistant","content":"done"}));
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

#[tokio::test]
async fn tasks_recall_and_add_to_memory() {
    let (url, seen) = scripted(vec![
        json!({"role":"assistant","content":"","tool_calls":[{"function":{"name":"remember","arguments":{"fact":"The office PC has an RTX 2080","type":"reference"}}}]}),
        json!({"role":"assistant","content":"Noted."}),
    ])
    .await;
    let backend = Backend::connect(&BackendConfig {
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
    .unwrap();
    let mut env = Env::ephemeral();
    env.data_dir = std::env::temp_dir().join(format!("forge-memory-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&env.data_dir);
    let mut store = Store::open_in_memory().unwrap();
    let memory = env.memory(&store).unwrap();
    memory
        .add(
            &NewFact {
                body: "Jobs that need a GPU should prefer the RTX 5090".into(),
                kind: "preference".into(),
                source: "you".into(),
                ..Default::default()
            },
            &env.secrets,
        )
        .unwrap();

    let t = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Which GPU should run the nightly jobs?".into(),
            profile: Some("research".into()),
            ..Default::default()
        })
        .unwrap();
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

    // The prompt carried the remembered preference.
    let first = seen.lock().unwrap()[0].clone();
    let user = first["messages"][1]["content"].as_str().unwrap();
    assert!(user.contains("prefer the RTX 5090"), "{user}");
    // The new fact was saved, attributed to the task, and is in use.
    let facts = memory.all().unwrap();
    let added = facts.iter().find(|f| f.body.contains("2080")).unwrap();
    assert_eq!(added.source, format!("task:{}", t.id));
    assert_eq!(added.status, Status::Active);
}
