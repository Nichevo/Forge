//! A browser specialist driving a real page: a fake model server answers
//! with MolmoWeb-style actions. Skips when no browser is installed.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use forge_core::backend::{Backend, BackendConfig, BackendKind};
use forge_core::specialist::{drive_browser, Helper};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Answers each chat request with the next reply, and keeps the requests.
async fn scripted(replies: Vec<&'static str>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    tokio::spawn(async move {
        for reply in replies {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let mut chunk = vec![0u8; 64 * 1024];
            loop {
                let n = tokio::time::timeout(Duration::from_secs(5), sock.read(&mut chunk))
                    .await
                    .unwrap()
                    .unwrap();
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                if let Some(end) = text.find("\r\n\r\n") {
                    let len = text[..end]
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|v| v.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if buf.len() >= end + 4 + len {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            kept.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&buf).to_string());
            let body = format!(
                "data: {}\n\ndata: [DONE]\n\n",
                serde_json::json!({"choices":[{"delta":{"content": reply}}]})
            );
            let head =
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
            sock.write_all(head.as_bytes()).await.unwrap();
            sock.write_all(body.as_bytes()).await.unwrap();
            sock.shutdown().await.unwrap();
        }
    });
    (format!("http://{addr}/v1"), seen)
}

#[tokio::test]
async fn a_browser_specialist_clicks_where_it_looks() {
    let Some(browser) =
        forge_core::browser::find_browser(std::env::var("FORGE_TEST_BROWSER").ok().as_deref())
    else {
        return; // no browser on this machine
    };
    let dir = std::env::temp_dir().join(format!("forge-specialist-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let page = dir.join("page.html");
    std::fs::write(
        &page,
        r#"<body style="margin:0"><button style="position:absolute;left:0;top:0;width:640px;height:400px"
 onclick="document.getElementById('out').innerText='Clicked it'">Press</button><p id="out" style="position:absolute;top:500px"></p></body>"#,
    )
    .unwrap();
    let (url, seen) = scripted(vec![
        "Pressing the button.\n<tool_call>{\"name\": \"computer_use\", \"arguments\": {\"action\": \"left_click\", \"coordinate\": [250, 250]}}</tool_call>",
        "<tool_call>{\"name\": \"computer_use\", \"arguments\": {\"action\": \"terminate\", \"answer\": \"The page says Clicked it\"}}</tool_call>",
    ])
    .await;
    let helper = Helper {
        kind: "browser".into(),
        model: "molmoweb2-4b".into(),
        backend: Arc::new(
            Backend::connect(&BackendConfig {
                name: "sglang".into(),
                kind: BackendKind::OpenAi,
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
            .unwrap(),
        ),
    };
    let run = drive_browser(
        &helper,
        &browser,
        &dir.join("profile"),
        &forge_core::browser::file_url(&page),
        "Press the button and say what the page says",
        5,
    )
    .await
    .unwrap();
    assert_eq!(run.answer.as_deref(), Some("The page says Clicked it"));
    assert!(run.text.contains("Clicked it"), "{run:?}");
    assert_eq!(run.log[0], "click at (320, 200)");
    let seen = seen.lock().unwrap();
    assert!(seen[0].contains("\"system\"") && seen[0].contains("molmoweb"));
    assert!(seen[0].contains("data:image/png;base64,"));
    assert!(seen[0].contains("\"enable_thinking\":false"));
    let _ = std::fs::remove_dir_all(&dir);
}
