//! The Phase 2 gate: the router picks models from measured results. Also
//! roles: an answer without the role's sections is asked for them once, then
//! handed back, and every run's result feeds the scorecards.

use std::sync::{Arc, Mutex};

use axum::routing::{get, post};
use axum::{Json, Router};
use forge_core::backend::{Backend, BackendConfig, BackendKind};
use forge_core::router::pick_model;
use forge_core::runner::{run_task, Env, Outcome, RunOptions, Unattended};
use forge_core::store::{NewTask, RunResult, RunStatus, Store};
use serde_json::{json, Value};

/// A fake Ollama with two models; chats answer with `reply`.
async fn fake_ollama(reply: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
    let chats = Arc::new(Mutex::new(Vec::new()));
    let seen = chats.clone();
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async {
                Json(json!({"models": [
                    {"name": "steady:14b", "size": 9_000_000_000u64},
                    {"name": "flaky:32b", "size": 20_000_000_000u64},
                ]}))
            }),
        )
        .route("/api/ps", get(|| async { Json(json!({"models": []})) }))
        .route(
            "/api/show",
            post(|| async { Json(json!({"capabilities": ["completion", "tools"], "details": {"family": "x"}})) }),
        )
        .route(
            "/api/chat",
            post(move |Json(body): Json<Value>| {
                let seen = seen.clone();
                async move {
                    seen.lock().unwrap().push(body["model"].as_str().unwrap_or("").to_string());
                    let line1 = json!({"message": {"role": "assistant", "content": reply}, "done": false});
                    let line2 = json!({"message": {"role": "assistant", "content": ""}, "done": true, "eval_count": 5, "eval_duration": 100000000});
                    format!("{line1}\n{line2}\n")
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, chats)
}

fn backend(url: &str) -> Backend {
    Backend::connect(&BackendConfig {
        name: "main".into(),
        kind: BackendKind::Ollama,
        url: url.into(),
        api_key_env: None,
        api_key: None,
        max_parallel: None,
        vram_gb: Some(32.0),
        ram_gb: None,
        cloud: false,
        note: None,
        agent_url: None,
        agent_token: None,
        effort: None,
    })
    .unwrap()
}

/// Record `n` past runs of `model` on `kind`, `done` of which finished.
fn history(store: &Store, model: &str, kind: &str, n: usize, done: usize) {
    let t = store
        .add_task(&NewTask {
            project: "past".into(),
            title: format!("past {model}"),
            kind: Some(kind.into()),
            ..Default::default()
        })
        .unwrap();
    for i in 0..n {
        let run = store.start_run(t.id, "main", model, None).unwrap();
        store
            .finish_run(run, RunStatus::Succeeded, "x", None, None)
            .unwrap();
        store
            .set_run_result(
                run,
                &RunResult {
                    outcome: if i < done { "done" } else { "handed-back" }.into(),
                    kind: kind.into(),
                    ..Default::default()
                },
            )
            .unwrap();
    }
}

#[tokio::test]
async fn the_router_picks_the_model_that_has_done_best_at_this_kind_of_work() {
    let (url, _) = fake_ollama("ok").await;
    let b = backend(&url);
    let mut store = Store::open_in_memory().unwrap();
    // The bigger model is worse at summaries; the smaller one is reliable.
    history(&store, "flaky:32b", "summarise", 10, 3);
    history(&store, "steady:14b", "summarise", 10, 9);
    // ...but for planning it is the other way round.
    history(&store, "flaky:32b", "plan", 10, 9);
    history(&store, "steady:14b", "plan", 10, 4);

    let mut env = Env::ephemeral();
    env.config.router.explore = 0.0;
    let task = |kind: &str| NewTask {
        project: "p".into(),
        title: "t".into(),
        kind: Some(kind.into()),
        ..Default::default()
    };
    let summary = store.add_task(&task("summarise")).unwrap();
    let plan = store.add_task(&task("plan")).unwrap();

    let c = pick_model(&mut store, &env, &b, &summary)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(c.model, "steady:14b", "{}", c.why);
    let c = pick_model(&mut store, &env, &b, &plan)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(c.model, "flaky:32b", "{}", c.why);

    // The registry learned both models and what they can do.
    let known = store.list_models(Some("main")).unwrap();
    assert_eq!(known.len(), 2);
    assert!(known
        .iter()
        .all(|m| m.capabilities.contains(&"tools".to_string())));

    // A pin on the task still wins.
    let mut pinned = task("plan");
    pinned.model = Some("steady:14b".into());
    let pinned = store.add_task(&pinned).unwrap();
    let c = pick_model(&mut store, &env, &b, &pinned)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (c.model.as_str(), c.why.as_str()),
        ("steady:14b", "set on the task")
    );
}

#[tokio::test]
async fn a_role_answer_without_its_sections_is_handed_back_and_scored() {
    let (url, chats) = fake_ollama("Here is what I found: it depends.").await;
    let b = backend(&url);
    let mut store = Store::open_in_memory().unwrap();
    let t = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Compare two GPUs".into(),
            role: Some("researcher".into()),
            ..Default::default()
        })
        .unwrap();
    // The researcher's profile uses tools, so give it a scratch data folder.
    let report = run_task(
        &mut store,
        &Env::ephemeral(),
        &b,
        t.id,
        &RunOptions::new("steady:14b"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    match &report.outcome {
        Outcome::HandedBack(why) => assert!(why.contains("Sources"), "{why}"),
        other => panic!("expected a hand-back, got {other:?}"),
    }
    // It was asked once, in the same run, for the missing sections.
    assert_eq!(chats.lock().unwrap().len(), 2);
    let events = store.list_events(report.run_id).unwrap();
    assert!(events
        .iter()
        .any(|e| e.kind == "nudge" && e.data["why"] == "missing sections"));
    let system = &events[0].data["content"];
    assert!(system
        .as_str()
        .unwrap()
        .contains("working as the researcher"));
    let page = std::fs::read_to_string(report.walkthrough.as_ref().unwrap()).unwrap();
    assert!(page.contains("## Missing sections"), "{page}");
    assert!(page.contains("as the researcher"), "{page}");
    let scores = store.scorecards(Some("research")).unwrap();
    assert_eq!(scores.len(), 1);
    assert_eq!((scores[0].runs, scores[0].handed_back), (1, 1));
}
