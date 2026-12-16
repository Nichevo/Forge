//! Open WebUI's built-in tool switches against a fake Open WebUI: read,
//! Turn off (with a saved copy) and Undo.

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use forge_core::noticed::openwebui;
use serde_json::{json, Value};

#[derive(Default)]
struct Fake {
    rows: Vec<Value>,
    posts: Vec<(String, Value)>,
}

type S = Arc<Mutex<Fake>>;

async fn serve() -> (String, S) {
    let state: S = Arc::new(Mutex::new(Fake {
        rows: vec![
            json!({"id": "qwen", "name": "Qwen", "meta": {"description": "mine", "builtinTools": {"notes": true}}, "params": {}}),
        ],
        posts: Vec::new(),
    }));
    let app = Router::new()
        .route(
            "/api/models",
            get(|| async { Json(json!({"data": [{"id": "qwen", "name": "Qwen"}, {"id": "gemma", "name": "Gemma"}]})) }),
        )
        .route(
            "/api/v1/models/all",
            get(|State(s): State<S>| async move { Json(json!(s.lock().unwrap().rows.clone())) }),
        )
        .route(
            "/api/v1/models/model/update",
            post(|State(s): State<S>, Json(b): Json<Value>| async move {
                let mut f = s.lock().unwrap();
                let id = b["id"].clone();
                for r in f.rows.iter_mut().filter(|r| r["id"] == id) {
                    r["meta"] = b["meta"].clone();
                }
                f.posts.push(("update".into(), b));
                Json(json!({}))
            }),
        )
        .route(
            "/api/v1/models/create",
            post(|State(s): State<S>, Json(b): Json<Value>| async move {
                let mut f = s.lock().unwrap();
                f.rows.push(b.clone());
                f.posts.push(("create".into(), b));
                Json(json!({}))
            }),
        )
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), state)
}

#[tokio::test]
async fn turn_off_sets_only_missing_switches_and_undo_puts_them_back() {
    let (url, state) = serve().await;
    let http = reqwest::Client::new();
    let list = openwebui::read(&http, &url, "k").await.unwrap();
    assert_eq!(list[0].on, vec!["tools", "models", "skills"]);
    assert_eq!(list[0].set_on, vec!["notes"]);
    assert_eq!(list[1].on.len(), 4);
    let (found, _) = openwebui::candidate(&list, &url);
    assert!(found[0].title.contains("2 of your models"));

    let dir = std::env::temp_dir().join(format!("forge-owui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let changed = openwebui::turn_off(&http, &url, "k", &dir).await.unwrap();
    assert_eq!(changed.len(), 2);
    // A copy of the rows was saved first.
    let copies: Vec<_> = std::fs::read_dir(dir.join("openwebui")).unwrap().collect();
    assert_eq!(copies.len(), 1);
    {
        let f = state.lock().unwrap();
        let (kind, body) = &f.posts[0];
        assert_eq!(kind, "update");
        // Your own switch stays on, the rest of the row is kept.
        assert_eq!(
            body["meta"]["builtinTools"],
            json!({"notes": true, "tools": false, "models": false, "skills": false})
        );
        assert_eq!(body["meta"]["description"], "mine");
        assert_eq!(f.posts[1].0, "create");
    }
    let after = openwebui::read(&http, &url, "k").await.unwrap();
    assert!(after.iter().all(|m| m.on.is_empty()));
    assert!(openwebui::candidate(&after, &url).0.is_empty());

    assert_eq!(
        openwebui::undo(&http, &url, "k", &changed).await.unwrap(),
        2
    );
    let back = openwebui::read(&http, &url, "k").await.unwrap();
    assert_eq!(back[0].set_on, vec!["tools", "models", "skills", "notes"]);
    let _ = std::fs::remove_dir_all(&dir);
}
