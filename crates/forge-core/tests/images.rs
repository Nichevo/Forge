//! Image generation against a fake ComfyUI.

use std::sync::{Arc, Mutex};

use axum::extract::Query;
use axum::routing::{get, post};
use axum::{Json, Router};
use forge_core::images::{Comfy, ImageRequest, ImagesConfig};
use serde_json::{json, Value};

#[tokio::test]
async fn images_are_made_and_saved_with_their_settings() {
    let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let app = Router::new()
        .route(
            "/prompt",
            post(move |Json(body): Json<Value>| {
                let log = log.clone();
                async move {
                    log.lock().unwrap().push(body);
                    Json(json!({"prompt_id": "p1"}))
                }
            }),
        )
        .route(
            "/history/p1",
            get(|| async {
                Json(
                    json!({"p1": {"status": {"status_str": "success"}, "outputs": {"9": {"images": [
                    {"filename": "forge_00001_.png", "subfolder": "", "type": "output"}]}}}}),
                )
            }),
        )
        .route(
            "/view",
            get(
                |Query(q): Query<std::collections::HashMap<String, String>>| async move {
                    assert_eq!(q["filename"], "forge_00001_.png");
                    vec![0x89u8, b'P', b'N', b'G', 1, 2, 3]
                },
            ),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let dir = std::env::temp_dir().join(format!("forge-images-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cfg = ImagesConfig {
        url,
        ..Default::default()
    };
    let comfy = Comfy::new(&cfg, &dir).unwrap();
    let made = comfy
        .generate(
            &ImageRequest {
                prompt: "A blacksmith's forge at night".into(),
                template: "icon".into(),
                seed: Some(100),
                count: 2,
                ..Default::default()
            },
            &dir.join("out"),
        )
        .await
        .unwrap();
    assert_eq!(made.len(), 2);
    assert_eq!((made[0].seed, made[1].seed), (100, 101));
    for m in &made {
        assert!(std::fs::read(&m.file).unwrap().starts_with(b"\x89PNG"));
        let side: Value = serde_json::from_str(
            &std::fs::read_to_string(m.file.replace(".png", ".json")).unwrap(),
        )
        .unwrap();
        assert_eq!(side["template"], "icon");
        assert!(side["prompt"].as_str().unwrap().contains("app icon"));
    }
    let sent = seen.lock().unwrap();
    assert_eq!(sent[0]["prompt"]["3"]["inputs"]["seed"], 100);
    assert_eq!(
        sent[0]["prompt"]["4"]["inputs"]["ckpt_name"],
        "sd_xl_base_1.0.safetensors"
    );
}
