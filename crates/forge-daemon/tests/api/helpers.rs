//! Shared pieces: a fake Ollama, a service on a free port, and a client.

use super::*;

/// A fresh data folder for one test. Tests run at the same time in one
/// process, so each must use its own name.
pub(crate) fn temp_paths(name: &str) -> Paths {
    static USED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    {
        let mut used = USED.lock().unwrap_or_else(|e| e.into_inner());
        assert!(
            !used.iter().any(|u| u == name),
            "temp_paths(\"{name}\") is used by two tests; give each its own"
        );
        used.push(name.to_string());
    }
    let dir = std::env::temp_dir().join(format!("forge-daemon-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Paths {
        config: dir.join("forge.toml"),
        db: dir.join("forge.db"),
        data_dir: dir,
    }
}

/// A fake Ollama that answers each chat with the next scripted reply.
pub(crate) async fn fake_ollama(replies: Vec<String>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut replies = replies.into_iter();
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            // Read until the request line is in: on a busy Windows runner
            // it can come later than a fixed short wait, and an empty read
            // used to hand that request's scripted reply to nothing.
            let mut buf = vec![0u8; 256 * 1024];
            let mut n = 0;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while n < buf.len() && !buf[..n].windows(2).any(|w| w == b"\r\n") {
                match tokio::time::timeout_at(deadline, sock.read(&mut buf[n..])).await {
                    Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
                    Ok(Ok(k)) => n += k,
                }
            }
            let head = String::from_utf8_lossy(&buf[..n]);
            // Model lists are empty, so the router falls back to default_model.
            // Only chats take the next scripted reply: a background call such
            // as /api/show that lands first on a slow runner must not use up
            // the reply the task's chat is waiting for.
            let body =
                if head.starts_with("POST /api/chat") || head.starts_with("POST /api/generate") {
                    replies.next().unwrap_or_default()
                } else {
                    "{\"models\":[]}".to_string()
                };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = sock.write_all(head.as_bytes()).await;
            let _ = sock.write_all(body.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });
    format!("http://{addr}")
}

pub(crate) const DONE: &str = "{\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true,\"eval_count\":1,\"eval_duration\":1000000}\n";

pub(crate) fn say(text: &str) -> String {
    format!(
        "{}\n{DONE}",
        json!({"message":{"role":"assistant","content":text},"done":false})
    )
}

pub(crate) fn call_tool(name: &str, args: Value) -> String {
    format!(
        "{}\n{DONE}",
        json!({"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":name,"arguments":args}}]},"done":false})
    )
}

pub(crate) async fn start(paths: Paths, config: &str) -> (String, Arc<Shared>) {
    let mut cfg = ForgeConfig::parse(config).unwrap();
    // The PC's own load is not under test: on a busy CI runner the other
    // tests would make Forge step aside or wait for room. A test that sets
    // one of these limits keeps its own value.
    let l = &mut cfg.limits;
    if !config.contains("step_aside") {
        l.step_aside = false;
    }
    if !config.contains("max_cpu_percent") {
        l.max_cpu_percent = 100.0;
    }
    if !config.contains("min_free_ram_mb") {
        l.min_free_ram_mb = 0;
    }
    if !config.contains("min_free_disk_mb") {
        l.min_free_disk_mb = 0;
    }
    let shared = Arc::new(Shared::new(paths, cfg));
    prepare(&shared).unwrap();
    spawn_workers(shared.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = app(shared.clone());
    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap();
    });
    (format!("http://{addr}"), shared)
}

pub(crate) struct Client {
    pub(crate) base: String,
    pub(crate) token: String,
    pub(crate) http: reqwest::Client,
}

impl Client {
    pub(crate) async fn get(&self, path: &str) -> (u16, Value) {
        let r = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
    pub(crate) async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let r = self
            .http
            .post(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
    pub(crate) async fn put(&self, path: &str, body: Value) -> (u16, Value) {
        let r = self
            .http
            .put(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
    pub(crate) async fn delete(&self, path: &str) -> (u16, Value) {
        let r = self
            .http
            .delete(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
}

/// Wait until the worker gives a queued task a waiting reason containing `has`.
pub(crate) async fn wait_for_reason(c: &Client, task: i64, has: &str) -> String {
    for _ in 0..100 {
        let (_, s) = c.get("/api/status").await;
        if let Some(why) = s["waiting_reasons"][task.to_string()].as_str() {
            if why.contains(has) {
                return why.to_string();
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("task {task} never waited for '{has}'");
}

pub(crate) async fn wait_for_status(c: &Client, task: i64, want: &str) -> Value {
    for _ in 0..100 {
        let (_, t) = c.get(&format!("/api/tasks/{task}")).await;
        if t["task"]["status"] == want {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!(
        "task {task} never reached {want}: {:?}",
        c.get(&format!("/api/tasks/{task}")).await
    );
}

/// A fake Ollama with installed models that can be downloaded and removed.
pub(crate) async fn fake_ollama_models(installed: Vec<(&str, u64)>) -> String {
    let models = Arc::new(std::sync::Mutex::new(
        installed
            .into_iter()
            .map(|(n, gb)| (n.to_string(), gb * 1024 * 1024 * 1024))
            .collect::<Vec<_>>(),
    ));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let models = models.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = vec![0u8; 65536];
                // Read the head, then the body by Content-Length.
                let (head, body) = loop {
                    let n = match tokio::time::timeout(
                        Duration::from_millis(500),
                        sock.read(&mut chunk),
                    )
                    .await
                    {
                        Ok(Ok(n)) if n > 0 => n,
                        _ => break (String::from_utf8_lossy(&buf).to_string(), String::new()),
                    };
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    if let Some(i) = text.find("\r\n\r\n") {
                        let head = text[..i].to_string();
                        let len: usize = head
                            .lines()
                            .find_map(|l| {
                                l.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if buf.len() >= i + 4 + len {
                            break (head, text[i + 4..].to_string());
                        }
                    }
                };
                let first = head.lines().next().unwrap_or("").to_string();
                let req: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let name = req["model"].as_str().unwrap_or("").to_string();
                let reply = if first.starts_with("GET /api/tags") {
                    let list: Vec<Value> = models
                        .lock()
                        .unwrap()
                        .iter()
                        .map(|(n, size)| json!({"name": n, "size": size, "details": {"parameter_size": "7B", "quantization_level": "Q4_K_M"}}))
                        .collect();
                    json!({ "models": list }).to_string()
                } else if first.starts_with("GET /api/ps") {
                    "{\"models\":[]}".to_string()
                } else if first.starts_with("POST /api/show") {
                    json!({"capabilities": ["completion", "tools"], "details": {"family": "test"}})
                        .to_string()
                } else if first.starts_with("POST /api/pull") {
                    models
                        .lock()
                        .unwrap()
                        .push((name.clone(), 5 * 1024 * 1024 * 1024));
                    [
                        json!({"status": "pulling manifest"}),
                        json!({"status": "pulling abc", "completed": 100, "total": 200}),
                        json!({"status": "success"}),
                    ]
                    .iter()
                    .map(|v| v.to_string() + "\n")
                    .collect()
                } else if first.starts_with("DELETE /api/delete") {
                    models.lock().unwrap().retain(|(n, _)| *n != name);
                    "{}".to_string()
                } else if first.starts_with("POST /api/chat") {
                    say("Done, using the new model.")
                } else {
                    "{}".to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    format!("http://{addr}")
}

/// A web server that answers every request with this Atom feed.
pub(crate) async fn fake_feed(body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let body = body.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 8192];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/atom+xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

pub(crate) const FAKE_MCP: &str = r#"
import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m:
        continue
    method = m["method"]
    if method == "initialize":
        r = {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}, "serverInfo": {"name": "fake"}}
    elif method == "tools/list":
        r = {"tools": [
            {"name": "echo", "description": "Say it back", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}},
            {"name": "delete_all", "description": "Delete every note"}]}
    elif method == "tools/call":
        p = m["params"]
        r = {"content": [{"type": "text", "text": "echo: " + p["arguments"].get("text", "")}]}
    else:
        r = {}
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#;
