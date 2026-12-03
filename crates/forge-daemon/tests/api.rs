//! The background service end to end: auth, pairing, the queue, approvals
//! from another device, and schedule catch-up.

use std::sync::Arc;
use std::time::Duration;

use forge_core::store::{TaskStatus, TaskTemplate};
use forge_core::ForgeConfig;
use forge_daemon::{app, prepare, read_local_token, spawn_workers, Paths, Shared};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn temp_paths(name: &str) -> Paths {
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
async fn fake_ollama(replies: Vec<String>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut replies = replies.into_iter();
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 256 * 1024];
            let n = tokio::time::timeout(Duration::from_millis(300), sock.read(&mut buf))
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]);
            // Model lists are empty, so the router falls back to default_model;
            // chats get the next scripted reply.
            let body = if head.starts_with("GET /api/tags") || head.starts_with("GET /api/ps") {
                "{\"models\":[]}".to_string()
            } else {
                replies.next().unwrap_or_default()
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

const DONE: &str = "{\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true,\"eval_count\":1,\"eval_duration\":1000000}\n";

fn say(text: &str) -> String {
    format!(
        "{}\n{DONE}",
        json!({"message":{"role":"assistant","content":text},"done":false})
    )
}

fn call_tool(name: &str, args: Value) -> String {
    format!(
        "{}\n{DONE}",
        json!({"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":name,"arguments":args}}]},"done":false})
    )
}

async fn start(paths: Paths, config: &str) -> (String, Arc<Shared>) {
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

struct Client {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl Client {
    async fn get(&self, path: &str) -> (u16, Value) {
        let r = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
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
    async fn delete(&self, path: &str) -> (u16, Value) {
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
async fn wait_for_reason(c: &Client, task: i64, has: &str) -> String {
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

async fn wait_for_status(c: &Client, task: i64, want: &str) -> Value {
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

#[tokio::test]
async fn devices_need_tokens_and_remote_ones_cannot_manage_devices() {
    let paths = temp_paths("auth");
    let data = paths.data_dir.clone();
    // Step-aside on, as by default, to check what the setting reports.
    let (base, _shared) = start(paths, "[limits]\nstep_aside = true\n").await;
    let http = reqwest::Client::new();

    let health: Value = http
        .get(format!("{base}/api/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["ok"], true);
    let anon = http.get(format!("{base}/api/status")).send().await.unwrap();
    assert_eq!(anon.status().as_u16(), 401);

    let local = Client {
        base: base.clone(),
        token: read_local_token(&data).unwrap(),
        http: http.clone(),
    };
    assert_eq!(local.get("/api/status").await.0, 200);
    let (code, paired) = local.post("/api/devices", json!({"name": "phone"})).await;
    assert_eq!(code, 200, "{paired}");
    let phone = Client {
        base: base.clone(),
        token: paired["token"].as_str().unwrap().into(),
        http: http.clone(),
    };
    assert_eq!(phone.get("/api/status").await.0, 200);
    assert_eq!(
        phone.get("/api/devices").await.0,
        403,
        "only the main PC manages devices"
    );
    assert_eq!(
        phone.post("/api/devices", json!({"name": "x"})).await.0,
        403
    );
    assert_eq!(
        phone.post("/api/shutdown", json!({})).await.0,
        403,
        "only the main PC can stop the service"
    );
    assert_eq!(
        phone
            .post("/api/step-aside", json!({"list": ["game.exe"]}))
            .await
            .0,
        403,
        "only the main PC changes what Forge steps aside for"
    );
    let (code, saved) = local
        .post(
            "/api/step-aside",
            json!({"list": [" Game.exe ", "game.exe", "", "Resolve.exe"]}),
        )
        .await;
    assert_eq!(code, 200, "{saved}");
    assert_eq!(saved["list"], json!(["Game.exe", "Resolve.exe"]));
    let (_, aside) = phone.get("/api/step-aside").await;
    assert_eq!(aside["list"], json!(["Game.exe", "Resolve.exe"]));
    assert_eq!(aside["enabled"], true);
    let rate = json!({"electricity_per_kwh": 0.32, "currency": "nzd", "per_usd": 1.7});
    assert_eq!(phone.post("/api/costs/settings", rate.clone()).await.0, 403);
    let (code, saved) = local.post("/api/costs/settings", rate).await;
    assert_eq!(code, 200, "{saved}");
    assert_eq!(saved["currency"], "NZD");
    let (_, costs) = phone.get("/api/costs?days=7").await;
    assert_eq!(costs["settings"]["electricity_per_kwh"], 0.32);
    assert_eq!(costs["total"]["runs"], 0);
    assert_eq!(
        phone
            .post("/api/sandbox/enabled", json!({"enabled": false}))
            .await
            .0,
        403,
        "only the main PC switches Python off"
    );
    let (code, sb) = phone.get("/api/sandbox").await;
    assert_eq!(code, 200, "{sb}");
    assert!(sb["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["name"] == "data"));
    let (code, t) = local
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Chart it", "queue": false, "python": "own", "python_profile": "data"}),
        )
        .await;
    assert_eq!(code, 200, "{t}");
    assert_eq!(t["sandbox"], "own:data");
    let id = t["id"].as_i64().unwrap();
    let (code, _) = local
        .post(
            &format!("/api/tasks/{id}/sandbox"),
            json!({"mode": "own", "profile": "nope"}),
        )
        .await;
    assert_eq!(code, 400);
    let (_, r) = local
        .post(&format!("/api/tasks/{id}/sandbox"), json!({"mode": "off"}))
        .await;
    assert_eq!(r["sandbox"], "off");
    let (code, r) = local
        .post(
            "/api/sandbox/profiles",
            json!({"name": "web", "packages": ["requests", "x; rm -rf /"]}),
        )
        .await;
    assert_eq!(code, 400, "{r}");
    let (code, r) = local
        .post(
            "/api/sandbox/profiles",
            json!({"name": "web", "packages": ["requests"]}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert!(r["image"]
        .as_str()
        .unwrap()
        .starts_with("forge-sandbox-web:"));
    let (_, status) = local.get("/api/status").await;
    assert_eq!(status["version"], env!("CARGO_PKG_VERSION"));

    let revoke = http
        .delete(format!("{base}/api/devices/phone"))
        .bearer_auth(&local.token)
        .send()
        .await
        .unwrap();
    assert_eq!(revoke.status().as_u16(), 200);
    assert_eq!(phone.get("/api/status").await.0, 401);
}

#[tokio::test]
async fn a_phone_approves_an_action_and_the_task_finishes() {
    let ollama = fake_ollama(vec![
        call_tool(
            "run_command",
            json!({"command": "echo from-the-queue && mkdir made"}),
        ),
        say("All done"),
    ])
    .await;
    let paths = temp_paths("approve");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let http = reqwest::Client::new();
    let local = Client {
        base: base.clone(),
        token: read_local_token(&data).unwrap(),
        http: http.clone(),
    };
    let (_, paired) = local.post("/api/devices", json!({"name": "phone"})).await;
    let phone = Client {
        base,
        token: paired["token"].as_str().unwrap().into(),
        http,
    };

    let (code, task) = phone
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Run something", "profile": "coder"}),
        )
        .await;
    assert_eq!(code, 200, "{task}");
    let id = task["id"].as_i64().unwrap();

    // The command is not on the coder list, so it waits for approval.
    let mut pending = Value::Null;
    for _ in 0..100 {
        let (_, a) = phone.get("/api/approvals?status=pending").await;
        if a.as_array().map(|v| !v.is_empty()).unwrap_or(false) {
            pending = a[0].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        pending["action"], "run `echo from-the-queue && mkdir made`",
        "{pending}"
    );
    let (code, d) = phone
        .post(
            &format!("/api/approvals/{}", pending["id"]),
            json!({"allow": true}),
        )
        .await;
    assert_eq!(code, 200, "{d}");
    assert_eq!(d["resumed_live"], true);

    let t = wait_for_status(&phone, id, "done").await;
    assert_eq!(t["runs"][0]["output"], "All done");
    let (_, approvals) = phone.get("/api/approvals").await;
    assert_eq!(approvals[0]["decided_by"], "phone");
}

#[tokio::test]
async fn running_again_without_an_answer_carries_on_with_an_assumption() {
    let ollama = fake_ollama(vec![
        call_tool("ask_human", json!({"question": "Which country?"})),
        say("Assuming New Zealand: the holiday is on 25 December."),
    ])
    .await;
    let paths = temp_paths("noanswer");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "When is Christmas?"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "waiting").await;
    // The run that asked is "waiting", not just "succeeded".
    assert_eq!(t["runs"][0]["outcome"], "waiting", "{t}");
    assert_eq!(t["waiting"]["kind"], "question");

    // Run again with no answer: it does not stop at once with nothing done.
    let (code, _) = c.post(&format!("/api/tasks/{id}/queue"), json!({})).await;
    assert_eq!(code, 200);
    let t = wait_for_status(&c, id, "done").await;
    assert_eq!(t["runs"][0]["outcome"], "done", "{t}");
    assert!(t["runs"][0]["output"]
        .as_str()
        .unwrap()
        .starts_with("Assuming New Zealand"));
    assert!(t["notes"].as_array().unwrap().iter().any(
        |n| n["author"] == "forge" && n["body"].as_str().unwrap().contains("without an answer")
    ));
}

#[tokio::test]
async fn questions_come_with_answers_to_pick_and_a_recommended_one() {
    let ollama = fake_ollama(vec![
        call_tool(
            "ask_human",
            json!({"intro": "Two things decide how it works.", "questions": [
                {"question": "Remove deleted photos from the backup?", "why": "Mirror or safety net.",
                 "options": [{"answer": "Keep them 30 days", "leads_to": "Mistakes can be undone for a month."},
                             {"answer": "Remove them", "leads_to": "An exact mirror."}],
                 "recommended": 0, "recommended_why": "mistakes can be undone"},
                {"question": "When should it run?", "options": ["2am", "When the PC is idle"], "recommended": 1,
                 "recommended_why": "it won't slow you down"}]}),
        ),
        say("Done, keeping 30 days and running when idle."),
    ])
    .await;
    let paths = temp_paths("choices");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Back up photos"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "waiting").await;
    // The note is readable text, with the recommended answer marked.
    let q = t["notes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["kind"] == "question")
        .unwrap()["body"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        q.contains(
            "a) Keep them 30 days (recommended, mistakes can be undone): Mistakes can be undone"
        ),
        "{q}"
    );
    assert!(
        q.contains("b) When the PC is idle (recommended, it won't slow you down)"),
        "{q}"
    );
    // The conversation carries the options for the window to show.
    let ask = t["conversation"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["who"] == "ask")
        .cloned()
        .unwrap();
    assert_eq!(ask["asked"]["questions"][0]["recommended"], 0, "{ask}");
    assert_eq!(
        ask["asked"]["questions"][1]["options"][1]["answer"],
        "When the PC is idle"
    );
    assert_eq!(ask["asked"]["intro"], "Two things decide how it works.");

    // Carrying on without answering goes with the recommended answers.
    let (code, _) = c.post(&format!("/api/tasks/{id}/queue"), json!({})).await;
    assert_eq!(code, 200);
    let t = wait_for_status(&c, id, "done").await;
    let said = t["notes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["author"] == "forge")
        .unwrap()["body"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(said.contains("recommended answers"), "{said}");
    assert!(
        said.contains("2. When should it run? -> When the PC is idle"),
        "{said}"
    );
}

#[tokio::test]
async fn a_task_waiting_on_you_can_be_cancelled() {
    let ollama = fake_ollama(vec![call_tool(
        "ask_human",
        json!({"question": "Delete it another way?"}),
    )])
    .await;
    let paths = temp_paths("cancel-waiting");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, task) = c
        .post("/api/tasks", json!({"project": "p", "title": "Tidy up"}))
        .await;
    let id = task["id"].as_i64().unwrap();
    wait_for_status(&c, id, "waiting").await;
    // Saying no: it stops, and no longer waits for you.
    let (code, r) = c.post(&format!("/api/tasks/{id}/drop"), json!({})).await;
    assert_eq!(code, 200, "{r}");
    let (_, t) = c.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(t["task"]["status"], "cancelled", "{t}");
    let (_, s) = c.get("/api/status").await;
    assert!(
        !s["waiting"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["id"] == id),
        "{s}"
    );
    // Already cancelled: nothing more to do.
    let (code, _) = c.post(&format!("/api/tasks/{id}/drop"), json!({})).await;
    assert_eq!(code, 400);
}

#[tokio::test]
async fn questions_wait_for_your_answer_then_resume() {
    let ollama = fake_ollama(vec![
        call_tool("ask_human", json!({"question": "Blue or green?"})),
        say("Painted it green"),
    ])
    .await;
    let paths = temp_paths("question");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };

    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Paint the shed"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "waiting").await;
    assert!(t["notes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n["kind"] == "question" && n["body"] == "Blue or green?"));
    // The task, Home and the walkthrough all say why it waits.
    assert_eq!(t["waiting"]["kind"], "question", "{t}");
    assert!(t["waiting"]["why"]
        .as_str()
        .unwrap()
        .contains("Blue or green?"));
    let (_, s) = c.get("/api/status").await;
    assert_eq!(s["waiting"][0]["waiting"]["kind"], "question", "{s}");
    let run = t["runs"][0]["id"].as_i64().unwrap();
    let (_, w) = c.get(&format!("/api/runs/{run}/walkthrough")).await;
    let page = w.to_string();
    assert!(
        page.contains("Blue or green?") && page.contains("What to do"),
        "{page}"
    );

    let (_, r) = c
        .post(
            &format!("/api/tasks/{id}/notes"),
            json!({"kind": "answer", "body": "Green", "remember": true}),
        )
        .await;
    assert_eq!(r["requeued"], true);
    assert!(r["remembered"]["id"].is_string(), "{r}");
    let t = wait_for_status(&c, id, "done").await;
    assert_eq!(t["runs"][0]["output"], "Painted it green");
    // The next task is told the remembered answer, and where the person is.
    let run = t["runs"][0]["id"].as_i64().unwrap();
    let (_, events) = c.get(&format!("/api/runs/{run}/events")).await;
    let text = events.to_string();
    assert!(text.contains("What Forge knows about the person"), "{text}");
    assert!(text.contains("they answered: Green"), "{text}");
}

#[tokio::test]
async fn automatic_placement_uses_the_second_pc_when_the_first_is_busy() {
    let main = fake_ollama(vec![say("Done on the main PC")]).await;
    let second = fake_ollama(vec![say("Done on the second PC")]).await;
    let paths = temp_paths("placement");
    let data = paths.data_dir.clone();
    let config = format!(
        "default_model='m'\n[limits]\nmax_running=2\nmin_free_disk_mb=0\n\
         [placement]\nauto=true\n\
         [[backends]]\nname='main-pc'\nkind='ollama'\nurl='{main}'\n\
         [[backends]]\nname='pc-2080'\nkind='ollama'\nurl='{second}'\n"
    );
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    // Queue two tasks while on hold, then let them both go at once.
    c.post("/api/hold", json!({"on_hold": true})).await;
    let mut ids = Vec::new();
    for title in ["First", "Second"] {
        let (_, t) = c
            .post("/api/tasks", json!({"project": "p", "title": title}))
            .await;
        ids.push(t["id"].as_i64().unwrap());
    }
    c.post("/api/hold", json!({"on_hold": false})).await;
    let mut places = Vec::new();
    for id in ids {
        let t = wait_for_status(&c, id, "done").await;
        let run = t["runs"][0]["id"].as_i64().unwrap();
        places.push(t["runs"][0]["backend"].as_str().unwrap().to_string());
        let (_, events) = c.get(&format!("/api/runs/{run}/events")).await;
        assert!(events.to_string().contains("placed on"), "{events}");
    }
    places.sort();
    assert_eq!(places, vec!["main-pc", "pc-2080"]);
}

#[tokio::test]
async fn try_forge_examples_start_tasks_and_can_be_turned_off() {
    let paths = temp_paths("try");
    let data = paths.data_dir.clone();
    // Hold new tasks so the examples stay queued here.
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    c.post("/api/hold", json!({"on_hold": true})).await;
    let (_, list) = c.get("/api/try").await;
    assert_eq!(list["enabled"], true);
    assert!(list["examples"].as_array().unwrap().len() >= 8);
    assert!(list["examples"][0]["expect"].is_string());

    let (code, r) = c.post("/api/try/time", json!({})).await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["task"]["project"], "try-forge");
    assert_eq!(r["task"]["profile"], "chat");
    // A change to review runs in a practice git repository.
    let (code, r) = c.post("/api/try/change", json!({})).await;
    assert_eq!(code, 200, "{r}");
    assert!(data.join("try-forge-repo").join(".git").is_dir());
    let (code, _) = c.post("/api/try/nope", json!({})).await;
    assert_eq!(code, 404);

    c.post("/api/try/enabled", json!({"on": false})).await;
    assert_eq!(c.get("/api/try").await.1["enabled"], false);
}

#[tokio::test]
async fn asking_for_a_schedule_in_words_adds_it_after_your_ok() {
    let ollama = fake_ollama(vec![
        call_tool(
            "create_schedule",
            json!({"when": "every weekday at 7am", "ask": "Summarise the news about local AI"}),
        ),
        say("Set up: weekdays at 7am"),
    ])
    .await;
    let paths = temp_paths("sched-tool");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "inbox", "title": "Every weekday at 7am, summarise the news about local AI", "profile": "chat"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    let mut pending = Value::Null;
    for _ in 0..100 {
        let (_, a) = c.get("/api/approvals?status=pending").await;
        if a.as_array().map(|v| !v.is_empty()).unwrap_or(false) {
            pending = a[0].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        pending["action"],
        "add a schedule, weekdays at 07:00: \"Summarise the news about local AI\"",
        "{pending}"
    );
    // Nothing is added until you say yes.
    assert_eq!(c.get("/api/schedules").await.1, json!([]));
    c.post(
        &format!("/api/approvals/{}", pending["id"]),
        json!({"allow": true}),
    )
    .await;
    wait_for_status(&c, id, "done").await;
    let (_, list) = c.get("/api/schedules").await;
    assert_eq!(list[0]["when"], "weekdays at 07:00", "{list}");
    assert_eq!(list[0]["template"]["project"], "inbox");
    assert_eq!(list[0]["template"]["profile"], "chat");
}

#[tokio::test]
async fn mockups_are_kept_commented_on_and_approved() {
    let ollama = fake_ollama(vec![
        call_tool(
            "write_file",
            json!({"path": "design/settings.html", "content": "<html><head></head><body><button>Save</button></body></html>"}),
        ),
        say("## Options\nA and B\n## Recommendation\nA\n## Mockup\ndesign/settings.html"),
    ])
    .await;
    let paths = temp_paths("mockups");
    let data = paths.data_dir.clone();
    let config = format!(
        "default_model='m'\n[limits]\nmin_free_disk_mb=0\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n"
    );
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (code, r) = c
        .post(
            "/api/playbooks/ui-change/run",
            json!({"goal": "A settings page", "project": "p"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let design = r["tasks"][0]["id"].as_i64().unwrap();
    let gate = r["tasks"][1]["id"].as_i64().unwrap();
    let build = r["tasks"][2]["id"].as_i64().unwrap();
    wait_for_status(&c, design, "done").await;

    let (_, list) = c.get(&format!("/api/mockups?task={design}")).await;
    assert_eq!(list[0]["name"], "design/settings.html", "{list}");
    assert_eq!(list[0]["version"], 1);
    let id = list[0]["id"].as_i64().unwrap();
    let (code, html) = c.get(&format!("/api/mockups/{id}/html")).await;
    assert_eq!(code, 200);
    assert!(html["html"]
        .as_str()
        .unwrap()
        .contains("<button>Save</button>"));

    // A pinned comment goes back to the task as a change to make.
    let (code, _) = c
        .post(
            &format!("/api/mockups/{id}/comments"),
            json!({"x": 0.1, "y": 0.05, "target": "button \"Save\"", "body": "Make it green"}),
        )
        .await;
    assert_eq!(code, 200);
    let (_, one) = c.get(&format!("/api/mockups/{id}")).await;
    assert_eq!(one["comments"][0]["body"], "Make it green");
    assert_eq!(one["versions"].as_array().unwrap().len(), 1);
    c.post("/api/hold", json!({"on_hold": true})).await;
    let (code, r) = c
        .post(
            &format!("/api/mockups/{id}/changes"),
            json!({"note": "Calmer colours"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let (_, t) = c.get(&format!("/api/tasks/{design}")).await;
    let last = t["notes"].as_array().unwrap().last().unwrap()["body"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        last.contains("At button \"Save\" (10% across, 5% down): Make it green"),
        "{last}"
    );
    assert!(last.contains("Overall: Calmer colours"));
    // Queued, or waiting here as the test PC has no models.
    assert!(
        ["queued", "waiting"].contains(&t["task"]["status"].as_str().unwrap()),
        "{t}"
    );

    // Approving finishes your approval step and tells the build step.
    let (code, r) = c
        .post(&format!("/api/mockups/{id}/approve"), json!({}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["steps_done"], json!([gate]));
    assert_eq!(r["told"], json!([build]));
    let (_, t) = c.get(&format!("/api/tasks/{gate}")).await;
    assert_eq!(t["task"]["status"], "done");
    let (_, t) = c.get(&format!("/api/tasks/{build}")).await;
    assert!(t["notes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n["kind"] == "attachment"));
}

#[tokio::test]
async fn projects_have_defaults_priority_and_an_overview() {
    let paths = temp_paths("projects");
    let data = paths.data_dir.clone();
    let folder = data.join("recipe");
    std::fs::create_dir_all(&folder).unwrap();
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    c.post("/api/hold", json!({"on_hold": true})).await;

    let (code, p) = c
        .post(
            "/api/projects",
            json!({"name": "Recipe app", "root": folder.to_string_lossy(), "color": "#2f6fb0",
                   "priority": "high", "defaults": {"profile": "coder", "python": "off"}}),
        )
        .await;
    assert_eq!(code, 200, "{p}");
    assert_eq!(p["priority"], 1);
    let (code, _) = c
        .post("/api/projects", json!({"name": "x", "priority": "urgent"}))
        .await;
    assert_eq!(code, 400);
    let (code, _) = c
        .post(
            "/api/projects",
            json!({"name": "x", "root": "/no/such/folder"}),
        )
        .await;
    assert_eq!(code, 400);

    // A new task takes the project's defaults.
    let (_, t) = c
        .post(
            "/api/tasks",
            json!({"project": "Recipe app", "title": "Add search", "queue": false}),
        )
        .await;
    assert_eq!(t["profile"], "coder", "{t}");
    assert_eq!(t["sandbox"], "off", "{t}");
    let id = t["id"].as_i64().unwrap();
    c.post(
        "/api/tasks",
        json!({"project": "inbox", "title": "Quick ask", "queue": false}),
    )
    .await;

    let (_, o) = c.get("/api/projects").await;
    let recipe = o["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Recipe app")
        .unwrap()
        .clone();
    assert_eq!(recipe["tasks"], 1, "{o}");
    assert_eq!(recipe["priority"], "high");
    assert_eq!(recipe["color"], "#2f6fb0");
    assert!(o["projects"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["name"] == "inbox"));

    // Tasks can be listed per project, bumped, and moved.
    let (_, list) = c.get("/api/tasks?status=ready&project=inbox").await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    let (code, _) = c.post(&format!("/api/tasks/{id}/bump"), json!({})).await;
    assert_eq!(code, 200);
    assert_eq!(
        c.get(&format!("/api/tasks/{id}")).await.1["task"]["bump"],
        true
    );
    c.post(
        &format!("/api/tasks/{id}/move"),
        json!({"project": "inbox"}),
    )
    .await;
    let (_, list) = c.get("/api/tasks?project=inbox").await;
    assert_eq!(list.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn schedule_kinds_runs_week_and_tool_tracking() {
    let paths = temp_paths("sched-kinds");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };

    // Rounds until good enough: no clock, a stop rule, a plain summary.
    let (code, r) = c
        .post(
            "/api/schedules",
            json!({"kind": "rounds", "ask": "Fix the parser until its tests pass",
                   "done_when": "all parser tests pass", "stop": {"max_runs": 3}}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let rounds = r["name"].as_str().unwrap().to_string();
    let (_, list) = c.get("/api/schedules").await;
    let row = &list[0];
    assert_eq!(row["kind"], "rounds", "{row}");
    assert_eq!(row["cron"], "");
    assert!(row["summary"].as_str().unwrap().contains("3"), "{row}");

    // Run now: the task is told it is round 1 and how to report back.
    let (code, r) = c
        .post(&format!("/api/schedules/{rounds}/run"), json!({}))
        .await;
    assert_eq!(code, 200, "{r}");
    let (_, t) = c.get(&format!("/api/tasks/{}", r["task"])).await;
    let spec = t["task"]["spec"].as_str().unwrap();
    assert!(spec.contains("From the schedule"), "{spec}");
    assert!(spec.contains("report_outcome"), "{spec}");
    let (code, h) = c.get(&format!("/api/schedules/{rounds}/runs")).await;
    assert_eq!(code, 200, "{h}");
    assert_eq!(h["runs"].as_array().unwrap().len(), 1, "{h}");
    assert_eq!(h["runs"][0]["outcome"], "running");

    // A timetable can skip its next run, and the week view shows it.
    let (_, r) = c
        .post(
            "/api/schedules",
            json!({"ask": "Tidy the inbox", "when": "every hour"}),
        )
        .await;
    let hourly = r["name"].as_str().unwrap().to_string();
    let (code, r) = c
        .post(
            &format!("/api/schedules/{hourly}/skip"),
            json!({"skip": true}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let (code, up) = c.get("/api/schedules/upcoming?days=1").await;
    assert_eq!(code, 200, "{up}");
    let mine: Vec<_> = up["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["name"] == hourly.as_str())
        .collect();
    assert!(mine.len() >= 20, "{up}");
    assert_eq!(mine[0]["skipped"], true);
    assert_eq!(mine[1]["skipped"], false);

    // Look back › Schedule tools: the practice set and its switch.
    let (code, st) = c.get("/api/schedule-tools").await;
    assert_eq!(code, 200, "{st}");
    assert_eq!(st["practice"]["drills"].as_array().unwrap().len(), 8);
    assert_eq!(st["practice"]["on"], true);
    assert!(st["tiles"].is_object() && st["weeks"].is_array(), "{st}");
    c.post("/api/schedule-tools/practice", json!({"on": false}))
        .await;
    assert_eq!(
        c.get("/api/schedule-tools").await.1["practice"]["on"],
        false
    );
}

#[tokio::test]
async fn schedules_from_words_run_later_and_quiet_hours() {
    let paths = temp_paths("sched");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };

    // A schedule from plain words, checked before it is saved.
    let (code, p) = c
        .post(
            "/api/schedules/preview",
            json!({"when": "every weekday at 7am"}),
        )
        .await;
    assert_eq!(code, 200, "{p}");
    assert_eq!(p["cron"], "0 7 * * MON-FRI");
    assert_eq!(p["when"], "weekdays at 07:00");
    let (code, r) = c
        .post(
            "/api/schedules",
            json!({"ask": "Summarise the news", "when": "every weekday at 7am"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let name = r["name"].as_str().unwrap().to_string();
    let (_, list) = c.get("/api/schedules").await;
    assert_eq!(list[0]["when"], "weekdays at 07:00");
    assert!(list[0]["next_local"].is_string(), "{list}");
    assert_eq!(list[0]["template"]["spec"], "Summarise the news");
    let (code, _) = c
        .post("/api/schedules", json!({"ask": "x", "when": "sometimes"}))
        .await;
    assert_eq!(code, 400);
    // Run now: one task from it at once; its regular time stays.
    let (code, r) = c
        .post(&format!("/api/schedules/{name}/run"), json!({}))
        .await;
    assert_eq!(code, 200, "{r}");
    let (_, t) = c.get(&format!("/api/tasks/{}", r["task"])).await;
    assert_eq!(t["task"]["spec"], "Summarise the news", "{t}");
    assert_eq!(
        c.get("/api/schedules").await.1[0]["next_local"],
        list[0]["next_local"]
    );
    let (code, _) = c.post("/api/schedules/nope/run", json!({})).await;
    assert_ne!(code, 200);
    c.post(
        &format!("/api/schedules/{name}/enabled"),
        json!({"on": false}),
    )
    .await;
    assert_eq!(c.get("/api/schedules").await.1[0]["enabled"], false);
    let (code, _) = c.delete(&format!("/api/schedules/{name}")).await;
    assert_eq!(code, 200);
    assert_eq!(c.get("/api/schedules").await.1, json!([]));

    // Run later: the task waits, and says until when.
    let (code, t) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Later", "at": "in 2 hours"}),
        )
        .await;
    assert_eq!(code, 200, "{t}");
    assert!(t["not_before"].is_string(), "{t}");
    let id = t["id"].as_i64().unwrap();
    wait_for_reason(&c, id, "waits until").await;
    let (code, _) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "x", "at": "whenever"}),
        )
        .await;
    assert_eq!(code, 400);

    // Quiet hours all day hold it back once "Start now" is pressed.
    let (code, _) = c.post("/api/quiet-hours", json!({"hours": "0-24"})).await;
    assert_eq!(code, 200);
    assert_eq!(c.get("/api/status").await.1["quiet_hours"], "0-24");
    c.post(&format!("/api/tasks/{id}/later"), json!({})).await;
    let (_, t) = c.get(&format!("/api/tasks/{id}")).await;
    assert!(t["task"]["not_before"].is_null(), "{t}");
    wait_for_reason(&c, id, "quiet hours").await;
    let (code, _) = c.post("/api/quiet-hours", json!({"hours": "nope"})).await;
    assert_eq!(code, 400);
    c.post("/api/quiet-hours", json!({"hours": ""})).await;
    assert!(c.get("/api/status").await.1["quiet_hours"].is_null());
}

#[tokio::test]
async fn tasks_for_you_wait_and_missed_schedules_are_caught_up() {
    let paths = temp_paths("human");
    let data = paths.data_dir.clone();
    let (base, shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };

    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Sign the form", "backend": "you"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "waiting").await;
    assert_eq!(t["waiting"]["kind"], "you", "{t}");
    let (code, _) = c
        .post(
            &format!("/api/tasks/{id}/done"),
            json!({"result": "Signed"}),
        )
        .await;
    assert_eq!(code, 200);
    wait_for_status(&c, id, "done").await;

    // A step after one that is yours says so, rather than "waiting for room
    // on a GPU".
    let (_, mine) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Choose the colours", "backend": "you"}),
        )
        .await;
    let mine = mine["id"].as_i64().unwrap();
    wait_for_status(&c, mine, "waiting").await;
    let next = shared
        .store()
        .unwrap()
        .add_task(&forge_core::store::NewTask {
            project: "p".into(),
            title: "Paint it".into(),
            after_task: Some(mine),
            queued: true,
            ..Default::default()
        })
        .unwrap();
    let (_, status) = c.get("/api/status").await;
    let q = status["queued_tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == next.id)
        .cloned()
        .unwrap();
    let why = q["why"].as_str().unwrap();
    assert!(
        why.contains("not waiting for the GPU") && why.contains("yours to do"),
        "{why}"
    );
    c.post(
        &format!("/api/tasks/{}/done", mine),
        json!({"result": "Orange"}),
    )
    .await;

    // A reply on a step that is yours hands it to a model, instead of
    // putting it straight back on your list.
    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Sign off on the defaults", "backend": "you"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    wait_for_status(&c, id, "waiting").await;
    let (code, r) = c
        .post(
            &format!("/api/tasks/{id}/notes"),
            json!({"kind": "answer", "body": "8am is fine, but mix in some fun questions"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["handed_to_model"], true, "{r}");
    let t = shared.store().unwrap().get_task(id).unwrap().unwrap();
    assert_eq!(t.backend, None);
    let notes = shared.store().unwrap().list_notes(id).unwrap();
    assert_eq!(
        notes
            .iter()
            .filter(|n| n.body == "This task is assigned to you.")
            .count(),
        1
    );

    // A schedule that last fired five hours ago, hourly: one task, four missed.
    let store = shared.store().unwrap();
    let tpl = TaskTemplate {
        project: "p".into(),
        title: "Hourly digest".into(),
        backend: Some("you".into()),
        ..Default::default()
    };
    let sid = store.add_schedule("digest", "0 * * * *", &tpl).unwrap();
    store
        .set_schedule_fired(
            sid,
            chrono::Utc::now() - chrono::Duration::hours(5) - chrono::Duration::minutes(1),
        )
        .unwrap();
    let created = forge_daemon::fire_due_schedules(&shared).await.unwrap();
    assert_eq!(created.len(), 1);
    let notes = store.list_notes(created[0]).unwrap();
    assert!(
        notes.iter().any(|n| n.body.contains("Caught up")),
        "{notes:?}"
    );
    let (_, status) = c.get("/api/status").await;
    assert!(status["missed_schedules"][0]["missed"].as_u64().unwrap() >= 4);
    // The worker may already have moved it to your list.
    let status = store.get_task(created[0]).unwrap().unwrap().status;
    assert!(
        matches!(status, TaskStatus::Queued | TaskStatus::Waiting),
        "{status:?}"
    );

    // A schedule never fires more often than [limits] min_schedule_minutes.
    let every = store
        .add_schedule("every-minute", "* * * * *", &tpl)
        .unwrap();
    store
        .set_schedule_fired(every, chrono::Utc::now() - chrono::Duration::minutes(2))
        .unwrap();
    let created = forge_daemon::fire_due_schedules(&shared).await.unwrap();
    assert!(created.is_empty(), "fired too soon: {created:?}");
}

#[tokio::test]
async fn the_service_stops_for_an_update_only_when_idle_or_told_to() {
    let paths = temp_paths("shutdown");
    let data = paths.data_dir.clone();
    let (base, shared) = start(paths, "").await;
    let local = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let stopped = shared.clone();
    let waiter = tokio::spawn(async move { forge_daemon::wait_for_shutdown(&stopped).await });
    let (code, body) = local.post("/api/shutdown", json!({})).await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["requeued"], 0);
    tokio::time::timeout(Duration::from_secs(2), waiter)
        .await
        .expect("shutdown was signalled")
        .unwrap();
}

#[tokio::test]
async fn the_agent_reports_only_to_its_token() {
    let paths = temp_paths("agent");
    let token = forge_daemon::new_agent_token(&paths.data_dir).unwrap();
    let app = forge_daemon::agent_router(&paths.data_dir).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let cfg = ForgeConfig::parse(&format!(
        "[[backends]]\nname='office-pc'\nkind='ollama'\nurl='http://office:11434'\nagent_url='{url}'\nagent_token='secret:office-agent'\n"
    ))
    .unwrap();
    let office = cfg.find("office-pc").unwrap();
    let good = forge_core::secrets::Secrets::fixed(&[("office-agent", &token)]);
    let report = forge_core::agent::report(office, &good)
        .await
        .unwrap()
        .unwrap();
    assert!(report.ram_total_mb > 0);
    let bad = forge_core::secrets::Secrets::fixed(&[("office-agent", "forge_wrong")]);
    let err = forge_core::agent::report(office, &bad).await.unwrap_err();
    assert!(format!("{err:#}").contains("401"), "{err:#}");
    // A plain token in forge.toml is refused.
    assert!(ForgeConfig::parse(
        "[[backends]]\nname='x'\nkind='ollama'\nurl='http://x'\nagent_token='forge_abc'\n"
    )
    .is_err());
}

#[tokio::test]
async fn a_goal_is_planned_into_an_epic_and_every_requirement_is_met() {
    let gap = json!({
        "requirements": [{"id": "R1", "text": "A list"}, {"id": "R2", "text": "A total"}],
        "tasks": [{"title": "Make the list", "spec": "Write it.", "covers": ["R1"]}]
    });
    let plan = json!({
        "requirements": [{"id": "R1", "text": "A list"}, {"id": "R2", "text": "A total"}],
        "tasks": [
            {"title": "Make the list", "spec": "Write it.", "covers": ["R1"]},
            {"title": "Add the total", "spec": "Sum it.", "role": "", "covers": ["R2"]}
        ]
    });
    let ollama = fake_ollama(vec![
        say(&gap.to_string()),
        say(&plan.to_string()),
        say("The list is written."),
        say("The total is 12."),
        say(r#"{"met": ["R1", "R2"], "unmet": []}"#),
        say(&json!({
            "questions": [{"q": "Which shop?", "assume": "The nearest one"}],
            "requirements": [{"id": "R1", "text": "The shopping is bought"}],
            "tasks": [{"title": "Buy it", "spec": "Go shopping.", "role": "you", "covers": ["R1"]}]
        })
        .to_string()),
    ])
    .await;
    let paths = temp_paths("epic");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (code, started) = c
        .post(
            "/api/epics",
            json!({"goal": "A shopping list with a total", "review": false}),
        )
        .await;
    assert_eq!(code, 200, "{started}");
    let epic = started["epic"]["id"].as_i64().unwrap();
    let plan_task = started["task"]["id"].as_i64().unwrap();

    // The first plan leaves R2 uncovered, so it is handed back and redone.
    let t = wait_for_status(&c, plan_task, "done").await;
    assert!(
        t["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["body"].as_str().unwrap().contains("no task covers R2")),
        "{t}"
    );
    let mut e = Value::Null;
    for _ in 0..100 {
        e = c.get(&format!("/api/epics/{epic}")).await.1;
        if e["status"] == "done" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(e["status"], "done", "{e}");
    assert_eq!(e["total"], 2);
    // It was checked against each requirement before it counted as done.
    let log: Vec<&str> = e["log"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["kind"].as_str().unwrap())
        .collect();
    assert!(log.contains(&"check") && log.contains(&"done"), "{log:?}");
    assert!(e["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["met"] == true));
    // The setup card: no folder for the inbox project, so no git or branches,
    // and every task's tools are listed.
    let setup = &e["setup"];
    assert_eq!(setup["project"], "inbox", "{setup}");
    assert_eq!(setup["git"], false);
    // The inbox has no folder, so the epic got one of its own that every
    // step shares, with one container.
    assert_eq!(setup["kind"], "own", "{setup}");
    assert!(setup["folder"]
        .as_str()
        .unwrap()
        .ends_with(&format!("epic-{epic}")));
    assert_eq!(setup["container"], format!("forge-epic-{epic}"));
    let rows = setup["tasks"].as_array().unwrap();
    assert_eq!(rows.len(), 4, "{setup}");
    assert!(
        rows.iter().all(|r| r["tools"]["python"].is_string()),
        "{setup}"
    );

    let (_, list) = c.get("/api/epics").await;
    assert_eq!(list[0]["requirements_met"], 2);

    // By default the plan waits for you, with its questions.
    let (_, second) = c
        .post("/api/epics", json!({"goal": "Do the shopping"}))
        .await;
    let second = second["epic"]["id"].as_i64().unwrap();
    let mut e = Value::Null;
    for _ in 0..100 {
        e = c.get(&format!("/api/epics/{second}")).await.1;
        if e["status"] == "review" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(e["status"], "review", "{e}");
    assert_eq!(e["total"], 0);
    assert_eq!(
        e["epic"]["proposal"]["plan"]["questions"][0]["assume"],
        "The nearest one"
    );
    // It shows in the Inbox's Needs you, and on the task that planned it.
    let (_, s) = c.get("/api/status").await;
    let review = s["epic_reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == second)
        .cloned()
        .unwrap_or_else(|| panic!("{s}"));
    assert_eq!(
        (review["questions"].as_i64(), review["steps"].as_i64()),
        (Some(1), Some(1))
    );
    let planner = review["planner_task"].as_i64().unwrap();
    let (_, pt) = c.get(&format!("/api/tasks/{planner}")).await;
    assert_eq!(pt["epic_review"]["epic"], second, "{pt}");
    // While you look over the plan, the setup shows what each step would get.
    let planned = e["setup"]["planned"].as_array().unwrap();
    assert!(!planned.is_empty(), "{e}");
    assert!(planned[0]["tools"]["files"].is_string(), "{e}");
    // A folder that is not there is refused; the project's folder is fine.
    let (code, r) = c
        .post(
            &format!("/api/epics/{second}/space"),
            json!({"space": "/no/such/folder/here"}),
        )
        .await;
    assert_eq!(code, 400, "{r}");
    let (code, r) = c
        .post(
            &format!("/api/epics/{second}/space"),
            json!({"space": "own", "python": "data"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["epic"]["python"], "data");
    let (code, r) = c
        .post(
            &format!("/api/epics/{second}/approve"),
            json!({"answers": ["The market"], "profiles": ["read-only"]}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let step = r["tasks"][0].as_i64().unwrap();
    let (_, t) = c.get(&format!("/api/tasks/{step}")).await;
    let profile = t["task"]["profile"].clone();
    let profile = if profile.is_null() {
        t["profile"].clone()
    } else {
        profile
    };
    // A step that is yours to do keeps no freedom of its own.
    assert!(profile.is_null(), "{t}");
    // Before it starts, its freedom can be changed again.
    let (code, r) = c
        .post(
            &format!("/api/tasks/{step}/profile"),
            json!({"profile": "nope"}),
        )
        .await;
    assert_eq!(code, 400, "{r}");
    assert!(
        t["task"]["spec"]
            .as_str()
            .unwrap_or_default()
            .contains("Which shop? The market")
            || t["spec"]
                .as_str()
                .unwrap_or_default()
                .contains("Which shop? The market"),
        "{t}"
    );
    let (code, _) = c
        .post(&format!("/api/epics/{second}/approve"), json!({}))
        .await;
    assert_eq!(code, 400, "nothing is waiting any more");
    let (code, r) = c
        .post(&format!("/api/epics/{second}/stop"), json!({}))
        .await;
    assert_eq!((code, r["cancelled"].as_i64()), (200, Some(1)), "{r}");
    let (code, report) = c.get("/api/report?hours=1").await;
    assert_eq!(code, 200);
    assert!(report["markdown"]
        .as_str()
        .unwrap()
        .contains("2 of 2 requirements met"));
    let (code, prompts) = c.get("/api/prompts").await;
    assert_eq!(code, 200);
    assert!(prompts
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["name"] == "planner"));
    let (code, v) = c
        .post(
            "/api/prompts/system",
            json!({"body": "Be brief.", "note": "test"}),
        )
        .await;
    assert_eq!((code, v["version"].as_i64()), (200, Some(1)));
    let (code, e) = c
        .post(&format!("/api/tasks/{plan_task}/escalate"), json!({}))
        .await;
    assert_eq!(code, 400, "no cloud backend is set: {e}");
    assert_eq!(c.get("/api/spend").await.0, 200);

    // A plan written elsewhere comes in as a TASKS.md and waits for you.
    let md = "# Tidy the garden\n\n## Requirements\n- R1: The lawn is mown\n\n## Milestone 1: Lawn\n- [ ] Mow the lawn (covers R1) @you\n";
    let (code, r) = c
        .post(
            "/api/epics/import",
            json!({"markdown": md, "project": "home"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let imported = r["epic"]["id"].as_i64().unwrap();
    let (_, e) = c.get(&format!("/api/epics/{imported}")).await;
    assert_eq!(e["status"], "review", "{e}");
    assert_eq!(e["epic"]["goal"], "Tidy the garden");
    let (code, out) = c.get(&format!("/api/epics/{imported}/markdown")).await;
    assert_eq!(code, 200);
    let out = out["markdown"].as_str().unwrap();
    assert!(out.contains("- [ ] Mow the lawn (covers R1) @you"), "{out}");
    let (code, r) = c
        .post("/api/epics/import", json!({"markdown": "just words"}))
        .await;
    assert_eq!(code, 400, "{r}");
}

#[tokio::test]
async fn a_second_copy_of_the_service_leaves_no_trace() {
    // The first copy holds the port and its marker.
    let paths = temp_paths("second-copy");
    let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = held.local_addr().unwrap();
    std::fs::write(&paths.config, format!("[daemon]\nlisten = \"{addr}\"\n")).unwrap();
    let marker = forge_core::problems::running_marker(&paths.data_dir);
    std::fs::write(&marker, "4294967000\nstarted\n").unwrap();
    let data = paths.data_dir.clone();
    let err = forge_daemon::serve(paths).await.unwrap_err();
    assert!(format!("{err:#}").contains("already running"), "{err:#}");
    // The second copy neither took the marker nor logged a problem.
    assert_eq!(
        std::fs::read_to_string(&marker).unwrap(),
        "4294967000\nstarted\n"
    );
    assert!(
        !data.join("forge.db").exists()
            || forge_core::store::Store::open(&data.join("forge.db"))
                .unwrap()
                .list_problems(10, true)
                .map(|p| p.is_empty())
                .unwrap_or(true)
    );
    drop(held);
}

#[tokio::test]
async fn use_over_time_comes_from_the_minutes_kept() {
    let paths = temp_paths("usage-history");
    let data = paths.data_dir.clone();
    let (base, shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let m = forge_core::usage::Minute {
        at: chrono::Utc::now() - chrono::Duration::minutes(5),
        cpu_avg: 30.0,
        cpu_max: 88.0,
        ram_total_mb: 16000.0,
        ..Default::default()
    };
    shared.store().unwrap().add_usage_minute(&m).unwrap();
    let (code, r) = c.get("/api/resources/history?range=1h").await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["over"]["minutes"], 1, "{r}");
    assert_eq!(r["over"]["peaks"]["cpu"]["value"], 88.0, "{r}");
    assert_eq!(r["over"]["hours"].as_array().unwrap().len(), 24);
    let (code, _) = c.get("/api/resources/history?range=2y").await;
    assert_eq!(code, 400);
}

#[tokio::test]
async fn epics_can_be_archived_and_deleted() {
    let paths = temp_paths("epic-delete");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let md = "# Tidy the garden\n\n## Requirements\n- R1: The lawn is mown\n\n## Milestone 1: Lawn\n- [ ] Mow the lawn (covers R1) @you\n";
    let import = |space: &'static str| {
        let c = &c;
        async move {
            let (code, r) = c
                .post(
                    "/api/epics/import",
                    json!({"markdown": md, "project": "home", "space": space}),
                )
                .await;
            assert_eq!(code, 200, "{r}");
            let id = r["epic"]["id"].as_i64().unwrap();
            let (code, r) = c.post(&format!("/api/epics/{id}/approve"), json!({})).await;
            assert_eq!(code, 200, "{r}");
            (id, r["tasks"][0].as_i64().unwrap())
        }
    };

    // Archive: it stops and leaves the list, and comes back.
    let (a, _) = import("project").await;
    let (code, r) = c.post(&format!("/api/epics/{a}/archive"), json!({})).await;
    assert_eq!(code, 200, "{r}");
    let (_, list) = c.get("/api/epics").await;
    assert!(
        !list.as_array().unwrap().iter().any(|e| e["id"] == a),
        "{list}"
    );
    let (_, list) = c.get("/api/epics?archived=true").await;
    assert_eq!(list[0]["id"], a, "{list}");
    // Archived means stopped, never "running".
    assert_eq!(list[0]["status"], "stopped", "{list}");
    let (_, e) = c.get(&format!("/api/epics/{a}")).await;
    assert_eq!(e["epic"]["stage"], "stopped", "{e}");
    assert_eq!(e["status"], "stopped", "{e}");
    c.post(&format!("/api/epics/{a}/archive"), json!({"on": false}))
        .await;
    let (_, list) = c.get("/api/epics").await;
    assert!(
        list.as_array().unwrap().iter().any(|e| e["id"] == a),
        "{list}"
    );

    // Delete, keeping its folder: the epic and its tasks are gone.
    let (b, step) = import("own").await;
    c.post(
        &format!("/api/tasks/{step}/notes"),
        json!({"kind": "message", "body": "hello"}),
    )
    .await;
    let folder = data.join("epics").join(format!("epic-{b}"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("notes.md"), "x").unwrap();
    let (code, r) = c.post(&format!("/api/epics/{b}/delete"), json!({})).await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["tasks"], 1, "{r}");
    assert!(folder.join("notes.md").exists());
    assert_eq!(c.get(&format!("/api/epics/{b}")).await.0, 404);
    assert_eq!(c.get(&format!("/api/tasks/{step}")).await.0, 404);

    // Delete with its files: Forge's folder for it goes too.
    let (d, _) = import("own").await;
    let folder = data.join("epics").join(format!("epic-{d}"));
    std::fs::create_dir_all(&folder).unwrap();
    let (code, r) = c
        .post(
            &format!("/api/epics/{d}/delete"),
            json!({"remove_files": true}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert!(!folder.exists());
    assert_eq!(c.get(&format!("/api/epics/{a}")).await.0, 200);
}

#[tokio::test]
async fn failures_are_logged_with_their_context_and_diagnostics_stay_on_this_pc() {
    let ollama = fake_ollama(vec!["this is not what a model server says".into(); 4]).await;
    let paths = temp_paths("problems");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let http = reqwest::Client::new();
    let c = Client {
        base: base.clone(),
        token: read_local_token(&data).unwrap(),
        http: http.clone(),
    };
    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Break things"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    wait_for_status(&c, id, "failed").await;

    let mut found = Value::Null;
    for _ in 0..50 {
        let (_, p) = c.get("/api/problems").await;
        if let Some(hit) = p["problems"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["task_id"] == id)
        {
            found = hit.clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(found["source"], "task", "{found}");
    assert_eq!(found["level"], "error");
    assert!(!found["summary"].as_str().unwrap().is_empty());
    assert_eq!(found["context"]["model"], "m", "{found}");
    assert_eq!(found["context"]["backend"], "main-pc", "{found}");
    assert!(found["context"]["pc"].is_object(), "{found}");
    let (_, status) = c.get("/api/status").await;
    assert!(status["problems_unseen"].as_i64().unwrap() >= 1);

    let (code, d) = c.get("/api/diagnostics").await;
    assert_eq!(code, 200);
    let text = d["text"].as_str().unwrap();
    assert!(text.contains("# Forge diagnostics"), "{text}");
    assert!(text.contains(&format!("task {id}")), "{text}");

    let (_, paired) = c.post("/api/devices", json!({"name": "phone"})).await;
    let phone = Client {
        base,
        token: paired["token"].as_str().unwrap().into(),
        http,
    };
    assert_eq!(phone.get("/api/diagnostics").await.0, 403);
    assert_eq!(phone.post("/api/problems/seen", json!({})).await.0, 200);
    let (_, status) = c.get("/api/status").await;
    assert_eq!(status["problems_unseen"], 0);
}

#[cfg(unix)]
#[tokio::test]
async fn a_model_runs_python_in_the_shared_container() {
    if !forge_core::sandbox::status("docker").await.running {
        eprintln!("Docker is not running; skipping");
        return;
    }
    let ollama = fake_ollama(vec![
        call_tool("run_python", json!({"code": "print(6 * 7)"})),
        say("It is 42."),
    ])
    .await;
    let paths = temp_paths("python");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Work out 6 times 7"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "done").await;
    let run = t["runs"][0]["id"].as_i64().unwrap();
    let events = shared.store().unwrap().list_events(run).unwrap();
    let all = serde_json::to_string(&events).unwrap();
    let result = events
        .iter()
        .find(|e| {
            e.kind == "message" && e.data["role"] == "tool" && e.data["tool_name"] == "run_python"
        })
        .map(|e| e.data.to_string())
        .unwrap_or_default();
    assert!(
        result.contains("42"),
        "the code's output reaches the model: {all}"
    );
    let (_, sb) = c.get("/api/sandbox").await;
    assert!(
        sb["containers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "forge-shared-python" && c["running"] == true),
        "{sb}"
    );
    let _ = forge_core::sandbox::remove("docker", "forge-shared-python").await;
}

#[tokio::test]
async fn a_tasks_changes_are_reviewed_then_merged() {
    let git = |dir: &std::path::Path, args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    };
    let paths = temp_paths("review");
    let data = paths.data_dir.clone();
    let repo = data.join("project");
    std::fs::create_dir_all(&repo).unwrap();
    if !git(&repo, &["init", "-q", "-b", "main"]) {
        eprintln!("git is not installed; skipping");
        return;
    }
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    assert!(git(&repo, &["add", "-A"]) && git(&repo, &["commit", "-q", "-m", "start"]));

    let ollama = fake_ollama(vec!["not a model".into(); 4]).await;
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, first) = c.get("/api/notices").await;
    assert_eq!(first["notices"], json!([]));
    let latest = first["latest"].as_u64().unwrap();
    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Say hello louder"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    wait_for_status(&c, id, "failed").await;

    // The failure is a notification for the tray icon, leading to the task.
    let (_, news) = c
        .get(&format!("/api/notices?tray=true&after={latest}"))
        .await;
    let failed = news["notices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["kind"] == "failed")
        .cloned()
        .unwrap_or_else(|| panic!("{news}"));
    assert_eq!(failed["link"], format!("#/tasks/{id}"));
    let (_, s) = c.get("/api/status").await;
    assert_eq!(s["tray"], true, "the window leaves notifying to the tray");
    assert_eq!(s["tray_notify"], true);

    // Turned off, the tray gets nothing to show; the window still does.
    let (code, _) = c.post("/api/notify", json!({"tray": false})).await;
    assert_eq!(code, 200);
    let (_, quiet) = c
        .get(&format!("/api/notices?tray=true&after={latest}"))
        .await;
    assert_eq!(quiet["notices"], json!([]), "{quiet}");
    let (_, window) = c.get(&format!("/api/notices?after={latest}")).await;
    assert!(!window["notices"].as_array().unwrap().is_empty());
    assert_eq!(c.get("/api/status").await.1["tray_notify"], false);
    // A test you ask for still reaches the tray.
    let (_, before) = c.get("/api/notices").await;
    let (code, _) = c.post("/api/notify/test", json!({})).await;
    assert_eq!(code, 200);
    let (_, test) = c
        .get(&format!(
            "/api/notices?tray=true&after={}",
            before["latest"]
        ))
        .await;
    assert_eq!(test["notices"][0]["kind"], "test", "{test}");
    c.post("/api/notify", json!({"tray": true})).await;
    // The tray says Windows held it back: the window shows why, and it is
    // on the Problems page.
    let (code, _) = c
        .post(
            "/api/tray/report",
            json!({"shown": true, "windows": "full-screen", "title": "Test"}),
        )
        .await;
    assert_eq!(code, 200);
    let (_, s) = c.get("/api/status").await;
    assert_eq!(s["tray_report"]["windows"], "full-screen", "{s}");
    let (_, problems) = c.get("/api/problems").await;
    assert!(
        problems["problems"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["source"] == "tray"),
        "{problems}"
    );

    // On hold, new tasks wait; running ones would carry on.
    c.post("/api/hold", json!({"on_hold": true})).await;
    let (_, held) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Wait for me"}),
        )
        .await;
    let held = held["id"].as_i64().unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let (_, s) = c.get("/api/status").await;
    assert_eq!(s["on_hold"], true);
    assert!(
        s["waiting_reasons"][held.to_string()]
            .as_str()
            .unwrap_or_default()
            .contains("on hold"),
        "{s}"
    );
    c.post("/api/hold", json!({"on_hold": false})).await;
    wait_for_status(&c, held, "failed").await;

    // No repository: nothing to review.
    let (_, none) = c.get(&format!("/api/tasks/{id}/changes")).await;
    assert_eq!(none["available"], false, "{none}");

    // Give the task a worktree in a git project, as a coding run would.
    shared
        .store()
        .unwrap()
        .set_project("p", Some(&repo.to_string_lossy()), None)
        .unwrap();
    let ws = forge_core::workspace::prepare(&data, "p", Some(&repo), id, None)
        .await
        .unwrap();
    shared
        .store()
        .unwrap()
        .set_task_workspace(id, &ws.path.to_string_lossy(), ws.branch.as_deref())
        .unwrap();
    std::fs::write(ws.path.join("README.md"), "HELLO\n").unwrap();

    let (code, review) = c.get(&format!("/api/tasks/{id}/changes")).await;
    assert_eq!(code, 200);
    let ch = &review["changes"];
    assert_eq!(ch["uncommitted"], 1, "{review}");
    assert_eq!(ch["files"][0]["path"], "README.md");
    assert!(ch["diff"].as_str().unwrap().contains("+HELLO"));

    let (code, merged) = c
        .post(&format!("/api/tasks/{id}/changes/merge"), json!({}))
        .await;
    assert_eq!(code, 200, "{merged}");
    assert_eq!(
        std::fs::read_to_string(repo.join("README.md"))
            .unwrap()
            .trim(),
        "HELLO"
    );
    let (_, after) = c.get(&format!("/api/tasks/{id}/changes")).await;
    assert_eq!(after["changes"]["merged"], true, "{after}");

    // The merged branch shows in the project's branch list and is tidied.
    let (_, br) = c.get("/api/projects/p/branches").await;
    let list = br["branches"].as_array().unwrap();
    assert_eq!(list.len(), 1, "{br}");
    assert_eq!(list[0]["merged"], true);
    assert_eq!(list[0]["task"]["id"], id);
    let (code, cleaned) = c.post("/api/projects/p/branches", json!({})).await;
    assert_eq!(code, 200, "{cleaned}");
    assert_eq!(cleaned["deleted"].as_array().unwrap().len(), 1, "{cleaned}");
    let (_, br) = c.get("/api/projects/p/branches").await;
    assert!(br["branches"].as_array().unwrap().is_empty(), "{br}");

    // The project's .forgeignore is edited in the window.
    let (code, saved) = c
        .post(
            "/api/projects/p/ignore",
            json!({"text": "secrets/\r\n# notes\n*.pem\n"}),
        )
        .await;
    assert_eq!(code, 200, "{saved}");
    assert_eq!(saved["patterns"], json!(["secrets/", "*.pem"]));
    assert_eq!(
        std::fs::read_to_string(repo.join(".forgeignore")).unwrap(),
        "secrets/\n# notes\n*.pem\n"
    );
    let (_, ig) = c.get("/api/projects/p/ignore").await;
    assert_eq!(ig["patterns"], json!(["secrets/", "*.pem"]));
    c.post("/api/projects/p/ignore", json!({"text": "  "}))
        .await;
    assert!(!repo.join(".forgeignore").exists());
}

/// A fake Ollama with installed models that can be downloaded and removed.
async fn fake_ollama_models(installed: Vec<(&str, u64)>) -> String {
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

#[tokio::test]
async fn models_are_listed_downloaded_tried_and_removed() {
    let ollama = fake_ollama_models(vec![("small:7b", 5), ("huge:70b", 40)]).await;
    let paths = temp_paths("models");
    let data = paths.data_dir.clone();
    let config = format!(
        "default_model='small:7b'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\nvram_gb=32\n[models]\ntrials=false\n[limits]\nmin_free_disk_mb=0\n"
    );
    let (base, shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };

    let (code, r) = c.get("/api/models/installed").await;
    assert_eq!(code, 200, "{r}");
    let pc = &r["backends"][0];
    assert_eq!(pc["backend"], "main-pc");
    assert_eq!(pc["manages"], true);
    let fit = |r: &Value, name: &str| {
        r["backends"][0]["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == name)
            .map(|m| m["fit"].clone())
    };
    assert_eq!(fit(&r, "small:7b"), Some(json!("fits")));
    assert_eq!(fit(&r, "huge:70b"), Some(json!("spills")));
    let small = r["backends"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "small:7b")
        .unwrap()
        .clone();
    assert_eq!(
        small["in_use"], true,
        "the default model is never suggested"
    );
    assert_eq!(small["capabilities"], json!(["completion", "tools"]));

    // The router's pick for each kind of work, leaving out what does not fit.
    let coding = r["choice"]["main-pc"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["skill"] == "coding")
        .unwrap()
        .clone();
    assert_eq!(coding["model"], "small:7b", "{coding}");
    assert!(
        coding["why"]
            .as_str()
            .unwrap()
            .contains("starting estimate"),
        "{coding}"
    );
    // Avoid it, and nothing is left to pick; allow it again.
    let (code, a) = c
        .post(
            "/api/models/avoid",
            json!({"model": "small:7b", "avoid": true, "reason": "too slow"}),
        )
        .await;
    assert_eq!(code, 200, "{a}");
    let (_, r2) = c.get("/api/models/installed").await;
    assert_eq!(r2["avoid"]["models"][0]["reason"], "too slow", "{r2}");
    assert_eq!(r2["choice"]["main-pc"][0]["model"], Value::Null, "{r2}");
    c.post(
        "/api/models/avoid",
        json!({"model": "small:7b", "avoid": false}),
    )
    .await;
    let (_, r2) = c.get("/api/models/installed").await;
    assert_eq!(r2["avoid"]["models"], json!([]), "{r2}");
    // You can choose a task's model, or give the choice back.
    let (_, t) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Fix the bug in the Python script", "queue": false}),
        )
        .await;
    let tid = t["id"].as_i64().unwrap();
    let (code, _) = c
        .post(
            &format!("/api/tasks/{tid}/model"),
            json!({"model": "huge:70b"}),
        )
        .await;
    assert_eq!(code, 200);
    let (_, t) = c.get(&format!("/api/tasks/{tid}")).await;
    assert_eq!(
        (t["task"]["model"].as_str(), t["skill"].as_str()),
        (Some("huge:70b"), Some("coding"))
    );
    c.post(&format!("/api/tasks/{tid}/model"), json!({"model": null}))
        .await;
    let (_, t) = c.get(&format!("/api/tasks/{tid}")).await;
    assert_eq!(t["task"]["model"], Value::Null);

    // Download one; the page follows its progress.
    let (_, n0) = c.get("/api/notices").await;
    let (code, _) = c
        .post(
            "/api/models/pull",
            json!({"backend": "main-pc", "model": "new:8b"}),
        )
        .await;
    assert_eq!(code, 200);
    let (code, _) = c
        .post(
            "/api/models/pull",
            json!({"backend": "main-pc", "model": "rm -rf /"}),
        )
        .await;
    assert_eq!(code, 400);
    let mut done = false;
    for _ in 0..50 {
        let (_, r) = c.get("/api/models/installed").await;
        if r["pulls"][0]["done"] == true {
            assert_eq!(r["pulls"][0]["status"], "done", "{r}");
            assert!(fit(&r, "new:8b").is_some());
            done = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(done, "the download finished");
    let (_, news) = c.get(&format!("/api/notices?after={}", n0["latest"])).await;
    assert!(news.to_string().contains("Downloaded new:8b"), "{news}");

    // Try it on a past task: the service runs the trial and says when it ends.
    let store = shared.store().unwrap();
    let past = store
        .add_task(&forge_core::store::NewTask {
            project: "p".into(),
            title: "Summarise the notes".into(),
            ..Default::default()
        })
        .unwrap();
    store.set_task_status(past.id, TaskStatus::Done).unwrap();
    let (code, t) = c
        .post(
            "/api/models/trial",
            json!({"backend": "main-pc", "model": "new:8b"}),
        )
        .await;
    assert_eq!(code, 200, "{t}");
    assert_eq!(t["queued"], 1);
    let mut tried = false;
    for _ in 0..100 {
        let (_, news) = c.get(&format!("/api/notices?after={}", n0["latest"])).await;
        if news.to_string().contains("Tried new:8b") {
            assert!(
                !news.to_string().contains("Done: task"),
                "trials do not notify per task: {news}"
            );
            tried = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (_, st) = c.get("/api/status").await;
    assert!(tried, "the trial finished: {}", st["waiting_reasons"]);
    let (_, r) = c.get("/api/models/installed").await;
    let new = r["backends"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "new:8b")
        .unwrap()
        .clone();
    assert_eq!(new["trial"]["done"], 1, "{new}");
    assert_eq!(new["runs"], 1);

    // Remove the one that does not fit.
    let (code, _) = c
        .post(
            "/api/models/remove",
            json!({"backend": "main-pc", "model": "huge:70b"}),
        )
        .await;
    assert_eq!(code, 200);
    let (_, r) = c.get("/api/models/installed").await;
    assert!(fit(&r, "huge:70b").is_none());
}

#[tokio::test]
async fn a_model_that_stops_short_is_asked_to_carry_on() {
    let ollama = fake_ollama(vec![
        say("<think>I should add them up.</think>"),
        say("The total is 12."),
    ])
    .await;
    let paths = temp_paths("nudge");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, t) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Add 5 and 7"}),
        )
        .await;
    let id = t["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "done").await;
    let run = t["runs"][0]["id"].as_i64().unwrap();
    let (_, events) = c.get(&format!("/api/runs/{run}/events")).await;
    let text = events.to_string();
    assert!(text.contains("\"nudge\""), "{text}");
    assert!(text.contains("Carry on"), "{text}");
    assert!(
        t["runs"][0]["output"].as_str().unwrap().contains("12"),
        "{t}"
    );
}

#[tokio::test]
async fn a_nearly_full_context_folds_older_steps_into_a_summary() {
    // Each turn reports 900 of a 1,000-token window in use.
    let full = |body: String| {
        body.replace(
            "\"eval_count\":1",
            "\"eval_count\":1,\"prompt_eval_count\":900",
        )
    };
    let mut replies = Vec::new();
    for i in 0..4 {
        replies.push(full(call_tool(
            "calculate",
            json!({"expression": format!("{i} + 1")}),
        )));
    }
    replies.push(say("Summary: added up four numbers."));
    replies.push(say("All four sums are done."));
    let ollama = fake_ollama(replies).await;
    let paths = temp_paths("compact");
    let data = paths.data_dir.clone();
    let config = format!(
        "default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n[models]\ncontext=1000\ntrials=false\n"
    );
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, t) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Add some numbers"}),
        )
        .await;
    let id = t["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "done").await;
    let run = t["runs"][0]["id"].as_i64().unwrap();
    assert_eq!(t["runs"][0]["num_ctx"], 1000, "{t}");
    let (_, events) = c.get(&format!("/api/runs/{run}/events")).await;
    let text = events.to_string();
    assert!(text.contains("\"compacted\""), "{text}");
    assert!(text.contains("folded into this summary"), "{text}");
    assert!(text.contains("added up four numbers"), "{text}");
}

#[tokio::test]
async fn a_model_can_say_a_task_is_beyond_it() {
    let ollama = fake_ollama(vec![call_tool(
        "hand_back",
        json!({"reason": "the proof needs maths I can't do", "kind": "too_hard", "tried": "two approaches"}),
    )])
    .await;
    let paths = temp_paths("give-up");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, t) = c
        .post("/api/tasks", json!({"project": "p", "title": "Prove it"}))
        .await;
    let id = t["id"].as_i64().unwrap();
    // No cloud is set up, so it waits for you and says why.
    let t = wait_for_status(&c, id, "waiting").await;
    let text = t.to_string();
    assert!(text.contains("m says this is beyond it"), "{text}");
    assert!(text.contains("tried: two approaches"), "{text}");
}

#[tokio::test]
async fn everyday_polish_rules_notices_pairing_and_away_tasks() {
    let ollama = fake_ollama(vec![say("Done, in NZD.")]).await;
    let paths = temp_paths("polish");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };

    // A rule for every project, and one for this project, reach the model.
    assert_eq!(
        c.post("/api/rules", json!({"text": "Show money in NZD"}))
            .await
            .0,
        200
    );
    let (code, r) = c
        .post(
            "/api/rules",
            json!({"text": "Keep answers short", "project": "p"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["rules"]["projects"]["p"][0], "Keep answers short");
    let (_, t) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Price a GPU"}),
        )
        .await;
    let id = t["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "done").await;
    let run = t["runs"][0]["id"].as_i64().unwrap();
    let (_, events) = c.get(&format!("/api/runs/{run}/events")).await;
    let text = events.to_string();
    assert!(
        text.contains("Show money in NZD") && text.contains("Keep answers short"),
        "{text}"
    );
    let (_, r) = c
        .post(
            "/api/rules",
            json!({"text": "keep answers SHORT", "project": "p", "remove": true}),
        )
        .await;
    assert!(
        r["rules"]["projects"].as_object().unwrap().is_empty(),
        "{r}"
    );
    assert_eq!(c.post("/api/rules", json!({"text": "  "})).await.0, 400);

    // Prompt versions come with how their runs went.
    let (_, prompts) = c.get("/api/prompts").await;
    let system = prompts
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "system")
        .unwrap();
    assert_eq!(system["results"][0]["runs"], 1, "{system}");
    assert!(system["builtin"]
        .as_str()
        .unwrap()
        .contains("careful assistant"));

    // forge notify: a notice of your own.
    let (_, before) = c.get("/api/notices").await;
    let after = before["latest"].as_u64().unwrap();
    assert_eq!(
        c.post(
            "/api/notify/send",
            json!({"body": "Backup finished", "kind": "done"})
        )
        .await
        .0,
        200
    );
    assert_eq!(
        c.post("/api/notify/send", json!({"body": " "})).await.0,
        400
    );
    let (_, n) = c.get(&format!("/api/notices?after={after}")).await;
    assert_eq!(n["notices"][0]["body"], "Backup finished", "{n}");
    assert_eq!(n["notices"][0]["kind"], "done");

    // Pairing with an address gives a link and a QR code to scan.
    let (code, p) = c
        .post(
            "/api/devices",
            json!({"name": "ipad", "address": "forge-pc.tail1.ts.net"}),
        )
        .await;
    assert_eq!(code, 200, "{p}");
    let link = p["link"].as_str().unwrap();
    assert!(
        link.starts_with("https://forge-pc.tail1.ts.net/#token=forge_"),
        "{link}"
    );
    assert!(p["qr"].as_str().unwrap().contains("<svg"));
    let (code, addr) = c.get("/api/devices/address").await;
    assert_eq!(code, 200);
    assert!(addr.get("installed").is_some());

    // "When I'm away" is kept on the task.
    let (_, t) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Tidy the photos", "at": "away", "queue": false}),
        )
        .await;
    assert_eq!(t["away"], true, "{t}");
    assert!(t["not_before"].is_null());
}

#[tokio::test]
async fn a_step_splits_into_children_that_run_then_it_finishes_up() {
    let ollama = fake_ollama(vec![
        call_tool(
            "split_task",
            json!({"steps": [
                {"title": "Write the parser", "spec": "Read the CSV"},
                "Write the report"
            ], "reason": "two separate jobs"}),
        ),
        say("Parser written."),
        say("Report written."),
        say("Put together: the parser feeds the report."),
    ])
    .await;
    let paths = temp_paths("split");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    // Split on its own, without asking first.
    let (code, r) = c.post("/api/settings/split", json!({"mode": "auto"})).await;
    assert_eq!(code, 200, "{r}");
    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Build the CSV report"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "done").await;
    let kids = t["children"].as_array().unwrap();
    assert_eq!(kids.len(), 2, "{t}");
    assert!(kids.iter().all(|k| k["status"] == "done"), "{t}");
    assert_eq!(kids[0]["title"], "Write the parser");
    // The first run split; the last one put the parts together.
    let runs = t["runs"].as_array().unwrap();
    assert!(runs.iter().any(|r| r["outcome"] == "split"), "{t}");
    assert!(runs.iter().any(|r| r["output"]
        .as_str()
        .unwrap_or("")
        .starts_with("Put together")));
    let kid = kids[1]["id"].as_i64().unwrap();
    let (_, k) = c.get(&format!("/api/tasks/{kid}")).await;
    assert_eq!(k["parent"]["id"], id);
    assert_eq!(k["may_split"], true);

    // The activity map shows what ended.
    let (_, a) = c.get("/api/activity").await;
    assert!(a["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["name"] == "main-pc"));
    assert!(a["ended"].as_array().unwrap().iter().any(|e| e["id"] == id));

    // You can split one yourself; a done step, or one split already, is refused.
    let (_, other) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Later", "queue": false}),
        )
        .await;
    let other = other["id"].as_i64().unwrap();
    let (code, _) = c
        .post(
            &format!("/api/tasks/{other}/split"),
            json!({"steps": ["only one"]}),
        )
        .await;
    assert_eq!(code, 400);
    let (code, r) = c
        .post(
            &format!("/api/tasks/{other}/split"),
            json!({"steps": ["a", {"title": "b", "spec": "do b"}]}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["children"].as_array().unwrap().len(), 2);
    let (code, _) = c
        .post(
            &format!("/api/tasks/{other}/split"),
            json!({"steps": ["c", "d"]}),
        )
        .await;
    assert_ne!(code, 200);
    let (code, _) = c
        .post(
            &format!("/api/tasks/{id}/split"),
            json!({"steps": ["c", "d"]}),
        )
        .await;
    assert_ne!(code, 200);
}

#[tokio::test]
async fn a_split_waits_for_you_and_home_can_decide_it() {
    let ollama = fake_ollama(vec![
        call_tool(
            "queue_task",
            json!({"title": "Tidy the old reports", "spec": "Move them to an archive folder."}),
        ),
        call_tool(
            "split_task",
            json!({"steps": ["Read", {"title": "Chart", "after": [1]}, {"title": "Write", "after": [1]}], "reason": "three outputs"}),
        ),
        say("Read done."),
        say("Chart done."),
        say("Write done."),
        say("All put together."),
    ])
    .await;
    let paths = temp_paths("split-ask");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, m) = c.get("/api/settings/split").await;
    assert_eq!(m["mode"], "ask");
    let (code, _) = c
        .post("/api/settings/split", json!({"mode": "sometimes"}))
        .await;
    assert_eq!(code, 400);
    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Budget report"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "waiting").await;
    assert_eq!(t["proposal"]["parts"].as_array().unwrap().len(), 3, "{t}");
    assert_eq!(t["waiting"]["kind"], "split");
    assert!(t["children"].as_array().unwrap().is_empty());
    // The proposal does not show as a message in the conversation.
    assert!(!t["conversation"].to_string().contains("\"parts\""), "{t}");

    // Home sees the proposal and the suggested follow-up.
    let (_, s) = c.get("/api/status").await;
    let w = s["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == id)
        .unwrap()
        .clone();
    assert_eq!(w["proposal"]["kind"], "split", "{w}");
    let sug = s["suggested"].as_array().unwrap();
    assert_eq!(sug.len(), 1, "{s}");
    assert_eq!(sug[0]["title"], "Tidy the old reports");
    let follow = sug[0]["id"].as_i64().unwrap();
    let (code, _) = c
        .post(&format!("/api/tasks/{follow}/drop"), json!({}))
        .await;
    assert_eq!(code, 200);
    let (_, s) = c.get("/api/status").await;
    assert!(s["suggested"].as_array().unwrap().is_empty());

    // Split it, with the parts edited: two parts, the second a writer's.
    let (code, r) = c
        .post(
            &format!("/api/tasks/{id}/split-decision"),
            json!({"choice": "split", "parts": [{"title": "Read"}, {"title": "Write", "after": [1], "role": "writer"}]}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let kids = r["children"].as_array().unwrap();
    assert_eq!(kids.len(), 2);
    assert_eq!(kids[1]["role"], "writer");
    let t = wait_for_status(&c, id, "done").await;
    assert!(t["proposal"].is_null());
    assert!(t["children"]
        .as_array()
        .unwrap()
        .iter()
        .all(|k| k["status"] == "done"));
    // Deciding again on an ended task is refused.
    let (code, _) = c
        .post(
            &format!("/api/tasks/{id}/split-decision"),
            json!({"choice": "one"}),
        )
        .await;
    assert_eq!(code, 400);
}

#[tokio::test]
async fn claude_code_hands_forge_a_job_over_mcp() {
    let ollama = fake_ollama(vec![say("Forty-two.")]).await;
    let paths = temp_paths("mcp");
    let data = paths.data_dir.clone();
    // Claude Code's logs, as it keeps them.
    let claude = data.join("claude-home");
    let logs = claude.join("projects").join("-code-app");
    std::fs::create_dir_all(&logs).unwrap();
    let now = chrono::Utc::now().to_rfc3339();
    std::fs::write(
        logs.join("sess-mcp-test.jsonl"),
        [
            json!({"type": "user", "sessionId": "sess-mcp-test", "cwd": "/code/app", "timestamp": now,
                "message": {"role": "user", "content": "Tidy the readme"}}),
            json!({"type": "assistant", "sessionId": "sess-mcp-test", "cwd": "/code/app", "timestamp": now, "requestId": "r1",
                "message": {"id": "m1", "model": "claude-sonnet-5-5", "usage": {"input_tokens": 1000000, "output_tokens": 0}}}),
        ]
        .map(|v| v.to_string())
        .join("\n"),
    )
    .unwrap();
    let config = format!(
        "default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n[sessions]\nclaude_dirs=['{}']\n",
        claude.display().to_string().replace('\\', "/")
    );
    let (base, _shared) = start(paths, &config).await;
    let token = read_local_token(&data).unwrap();
    let c = Client {
        base: base.clone(),
        token: token.clone(),
        http: reqwest::Client::new(),
    };
    // A project whose folder Claude Code is working in.
    let app = data.join("app");
    std::fs::create_dir_all(app.join("src")).unwrap();
    let (code, r) = c
        .post(
            "/api/projects",
            json!({"name": "app", "root": app.display().to_string()}),
        )
        .await;
    assert_eq!(code, 200, "{r}");

    let d = forge_daemon::mcp::Daemon::new(base, token);
    let cwd = app.join("src").display().to_string();
    let ask = |v: Value| {
        let d = d.clone();
        let cwd = cwd.clone();
        async move { forge_daemon::mcp::handle(&d, &cwd, &v).await.unwrap() }
    };
    let init = ask(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})).await;
    assert_eq!(init["result"]["serverInfo"]["name"], "forge");
    // A notification gets no reply.
    assert!(forge_daemon::mcp::handle(
        &d,
        &cwd,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
    )
    .await
    .is_none());
    let list = ask(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).await;
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"forge_run") && names.contains(&"forge_answer"));

    let run = ask(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
        "name": "forge_run", "arguments": {"task": "What is six times seven?\nJust the number.", "wait_seconds": 20}}}))
    .await;
    let text = run["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("(project app): done"), "{text}");
    assert!(text.contains("Result:\nForty-two."), "{text}");
    assert!(text.contains("\"What is six times seven?\""), "{text}");

    let tasks = ask(
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {
        "name": "forge_tasks", "arguments": {"project": "app"}}}),
    )
    .await;
    assert!(tasks["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("[done] What is six times seven?"));
    let status = ask(json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "forge_status", "arguments": {}}})).await;
    assert!(
        status["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("main-pc: idle"),
        "{status}"
    );
    let bad = ask(
        json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {
        "name": "forge_answer", "arguments": {"id": 999, "answer": "x"}}}),
    )
    .await;
    assert_eq!(bad["result"]["isError"], true);

    // The window lists Claude Code's session and what it would cost.
    let (_, s) = c.get("/api/sessions?days=7").await;
    let mine = s["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == "sess-mcp-test")
        .unwrap_or_else(|| panic!("{s}"))
        .clone();
    assert_eq!(mine["title"], "Tidy the readme");
    assert!((mine["cost_usd"].as_f64().unwrap() - 2.0).abs() < 1e-9);
}

#[tokio::test]
async fn changes_in_a_folder_without_git_can_be_undone() {
    let ollama = fake_ollama(vec![
        call_tool(
            "write_file",
            json!({"path": "notes.txt", "content": "rewritten by the task"}),
        ),
        call_tool("run_command", json!({"command": "echo made > made.txt"})),
        say("Done: rewrote the notes."),
    ])
    .await;
    let paths = temp_paths("snapshot");
    let data = paths.data_dir.clone();
    // Outside Forge's data folder, like a real project.
    let folder = std::env::temp_dir().join(format!("forge-plain-folder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("notes.txt"), "my notes").unwrap();
    std::fs::write(folder.join("other.txt"), "untouched").unwrap();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (code, r) = c
        .post(
            "/api/projects",
            json!({"name": "plain", "root": folder.display().to_string()}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "plain", "title": "Rewrite the notes", "profile": "builder"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    wait_for_status(&c, id, "done").await;
    assert_eq!(
        std::fs::read_to_string(folder.join("notes.txt")).unwrap(),
        "rewritten by the task"
    );
    assert!(folder.join("made.txt").exists());

    let (_, s) = c.get(&format!("/api/tasks/{id}/snapshot")).await;
    assert_eq!(s["exists"], true, "{s}");
    let kinds: Vec<(String, String)> = s["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| {
            (
                x["path"].as_str().unwrap().to_string(),
                x["kind"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("made.txt".into(), "added".into()),
            ("notes.txt".into(), "changed".into())
        ]
    );
    let (code, r) = c
        .post(&format!("/api/tasks/{id}/snapshot/undo"), json!({}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["undone"]["restored"], 1);
    assert_eq!(r["undone"]["removed"], 1);
    assert_eq!(
        std::fs::read_to_string(folder.join("notes.txt")).unwrap(),
        "my notes"
    );
    assert!(!folder.join("made.txt").exists());
    assert_eq!(
        std::fs::read_to_string(folder.join("other.txt")).unwrap(),
        "untouched"
    );
    let (_, s) = c.get(&format!("/api/tasks/{id}/snapshot")).await;
    assert_eq!(s["exists"], false);
}

#[tokio::test]
async fn doc_packs_are_built_linked_and_searched_by_tasks() {
    let ollama = fake_ollama(vec![
        call_tool("search_docs", json!({"query": "keep rows without a match"})),
        say("Use how='left' [notes#2]."),
    ])
    .await;
    let paths = temp_paths("docs");
    let data = paths.data_dir.clone();
    let src = std::env::temp_dir().join(format!("forge-doc-notes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&src);
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("merge.md"),
        "# Merging tables\nIntro.\n\n## Keeping every row\nA left merge (how='left') keeps rows without a match.\n",
    )
    .unwrap();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, list) = c.get("/api/docs").await;
    assert_eq!(list["packs"], json!([]));
    assert!(list["catalog"]
        .as_array()
        .unwrap()
        .iter()
        .any(|x| x["slug"] == "python"));

    let (code, p) = c
        .post(
            "/api/docs",
            json!({"name": "Notes", "sources": [src.display().to_string()]}),
        )
        .await;
    assert_eq!(code, 200, "{p}");
    // Built in the background.
    let mut ready = Value::Null;
    for _ in 0..100 {
        let (_, list) = c.get("/api/docs").await;
        if list["packs"][0]["state"] == "ready" {
            ready = list["packs"][0].clone();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(ready["sections"], 2, "{ready}");
    assert_eq!(ready["private"], true);

    let (_, hits) = c.get("/api/docs/search?q=left%20merge").await;
    assert_eq!(hits[0]["ref"], "notes#2", "{hits}");
    assert_eq!(hits[0]["place"], "Merging tables › Keeping every row");

    let (code, used) = c
        .post("/api/docs/notes/links", json!({"projects": ["budget"]}))
        .await;
    assert_eq!(code, 200, "{used}");
    assert_eq!(used["projects"], json!(["budget"]));

    let (code, t) = c
        .post(
            "/api/tasks",
            json!({"project": "budget", "title": "Why do rows go missing in my merge?"}),
        )
        .await;
    assert_eq!(code, 200, "{t}");
    let id = t["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "done").await;
    assert_eq!(t["docs"]["packs"][0]["slug"], "notes", "{t}");
    let run = t["runs"][0]["id"].as_i64().unwrap();
    let (_, events) = c.get(&format!("/api/runs/{run}/events")).await;
    let text = events.to_string();
    assert!(text.contains("Reference docs you can search"), "{text}");
    assert!(
        text.contains("[notes#2] Merging tables › Keeping every row"),
        "{text}"
    );

    // A task elsewhere can pick the pack itself; unknown packs are refused.
    let (code, _) = c
        .post(
            "/api/tasks",
            json!({"project": "other", "title": "x", "queue": false, "docs": ["nope"]}),
        )
        .await;
    assert_eq!(code, 400);
    let (_, t2) = c
        .post(
            "/api/tasks",
            json!({"project": "other", "title": "x", "queue": false, "docs": ["notes"]}),
        )
        .await;
    let (_, t2) = c.get(&format!("/api/tasks/{}", t2["id"])).await;
    assert_eq!(t2["docs"]["picked"], json!(["notes"]), "{t2}");

    let (code, _) = c.delete("/api/docs/notes").await;
    assert_eq!(code, 200);
    let (_, t2) = c.get(&format!("/api/tasks/{}", t2["task"]["id"])).await;
    assert_eq!(t2["docs"]["picked"], json!([]), "{t2}");
    let _ = std::fs::remove_dir_all(&src);
}

#[tokio::test]
async fn a_task_reads_as_a_conversation_and_a_follow_up_carries_on() {
    let ollama = fake_ollama(vec![say("The total is 42."), say("With tax it is 48.30.")]).await;
    let paths = temp_paths("conversation");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, t) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Add up the receipts", "spec": "Add up the receipts in the folder"}),
        )
        .await;
    let id = t["id"].as_i64().unwrap();
    wait_for_status(&c, id, "done").await;

    let (_, list) = c.get("/api/tasks?expand=true").await;
    let conv = list[0]["conversation"].as_array().unwrap().clone();
    let who: Vec<&str> = conv.iter().map(|m| m["who"].as_str().unwrap()).collect();
    assert_eq!(who, vec!["you", "model"], "{list}");
    assert_eq!(conv[0]["body"], "Add up the receipts in the folder");
    assert_eq!(conv[1]["body"], "The total is 42.");
    assert_eq!(conv[1]["run"]["model"], "m");
    let (_, plain) = c.get("/api/tasks").await;
    assert!(plain[0].get("conversation").is_none());

    // A follow-up runs the task again, and the model sees what it said.
    let (code, r) = c
        .post(
            &format!("/api/tasks/{id}/notes"),
            json!({"kind": "message", "body": "Now add 15% tax", "run": true}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["requeued"], true);
    let mut t = Value::Null;
    for _ in 0..100 {
        let (_, x) = c.get(&format!("/api/tasks/{id}")).await;
        if x["task"]["status"] == "done" && x["runs"].as_array().unwrap().len() == 2 {
            t = x;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let conv = t["conversation"].as_array().unwrap();
    let bodies: Vec<&str> = conv.iter().map(|m| m["body"].as_str().unwrap()).collect();
    assert_eq!(
        bodies,
        vec![
            "Add up the receipts in the folder",
            "The total is 42.",
            "Now add 15% tax",
            "With tax it is 48.30."
        ]
    );
    let run = t["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_i64().unwrap())
        .max()
        .unwrap();
    let (_, events) = c.get(&format!("/api/runs/{run}/events")).await;
    let text = events.to_string();
    assert!(text.contains("[model reply] The total is 42."), "{text}");
    assert!(text.contains("[you message] Now add 15% tax"), "{text}");
}

#[tokio::test]
async fn a_task_uses_an_mcp_server_and_risky_tools_get_a_second_opinion() {
    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_err()
    {
        return;
    }
    let ollama = fake_ollama(vec![
        call_tool("mcp_notes_echo", json!({"text": "hello"})),
        call_tool("mcp_notes_delete_all", json!({})),
        // The second opinion on the risky one.
        say("{\"verdict\": \"suspicious\", \"why\": \"The task never asked to delete anything.\"}"),
        say("I left the notes alone."),
    ])
    .await;
    let paths = temp_paths("mcp");
    let data = paths.data_dir.clone();
    let script = data.join("fake_mcp.py");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(&script, FAKE_MCP).unwrap();
    let config = format!(
        "default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n\
         [screen]\nmodel='judge'\n\
         [[profiles]]\nname='notes'\nmcp='ask'\n\
         [[mcp_servers]]\nname='notes'\ncommand='python3'\nargs=[{script:?}]\nread_only=['echo']\n"
    );
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };

    let (_, tools) = c.get("/api/task-tools").await;
    assert_eq!(tools["mcp_servers"][0]["name"], "notes", "{tools}");
    assert_eq!(tools["screen_model"], "judge");
    assert_eq!(tools["mcp_profiles"][0]["name"], "notes");
    let (code, checked) = c.post("/api/task-tools/mcp/notes/check", json!({})).await;
    assert_eq!(code, 200, "{checked}");
    assert_eq!(checked["tools"][0]["name"], "echo");
    assert_eq!(checked["tools"][0]["read_only"], true);

    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Read my notes", "profile": "notes"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();

    // The read-only tool runs; the other one waits, with the second opinion.
    let mut pending = Value::Null;
    for _ in 0..150 {
        let (_, a) = c.get("/api/approvals?status=pending").await;
        if a.as_array().map(|v| !v.is_empty()).unwrap_or(false) {
            pending = a[0].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        pending["action"]
            .as_str()
            .unwrap_or("")
            .contains("delete_all"),
        "{pending}"
    );
    // The second opinion and what the action does are on the card.
    let opinion = pending["details"]["opinion"].as_str().unwrap_or("");
    assert!(
        opinion
            .starts_with("⚠ Second opinion (judge): looks risky or off-task. The task never asked"),
        "{pending}"
    );
    assert!(
        pending["details"]["what"]
            .as_str()
            .unwrap_or("")
            .contains("which can change things there"),
        "{pending}"
    );
    c.post(
        &format!("/api/approvals/{}", pending["id"]),
        json!({"allow": false}),
    )
    .await;
    let t = wait_for_status(&c, id, "done").await;
    assert_eq!(t["runs"][0]["output"], "I left the notes alone.");
    let (_, events) = c
        .get(&format!("/api/runs/{}/events", t["runs"][0]["id"]))
        .await;
    assert!(events.to_string().contains("echo: hello"), "{events}");
}

const FAKE_MCP: &str = r#"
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

#[tokio::test]
async fn other_tools_and_pcs_reach_memory_with_their_own_keys() {
    // The main PC.
    let paths = temp_paths("mem-main");
    let data = paths.data_dir.clone();
    let (base, _s) = start(paths, "").await;
    let main = Client {
        base: base.clone(),
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    for (body, privacy) in [
        ("Builds run on the RTX 5090 PC", "shared"),
        ("The PC upgrade budget is tight this year", "private"),
        ("The spare SSD is in the bottom drawer", "local"),
    ] {
        let (code, f) = main
            .post("/api/memory", json!({"body": body, "privacy": privacy}))
            .await;
        assert_eq!(code, 200, "{f}");
    }
    let (code, tool) = main
        .post(
            "/api/memory/keys",
            json!({"name": "laptop-claude", "access": "read"}),
        )
        .await;
    assert_eq!(code, 200, "{tool}");
    let (_, pc) = main
        .post(
            "/api/memory/keys",
            json!({"name": "laptop", "access": "pc"}),
        )
        .await;
    let (code, _) = main
        .post(
            "/api/memory/keys",
            json!({"name": "laptop", "access": "pc"}),
        )
        .await;
    assert_eq!(code, 400, "a name is used once");

    // A tool on the laptop uses the memory server with its key.
    let tool_key = tool["key"].as_str().unwrap().to_string();
    let rpc = |key: String, body: Value| {
        let url = format!("{base}/mcp/memory");
        async move {
            let r = reqwest::Client::new()
                .post(url)
                .bearer_auth(key)
                .json(&body)
                .send()
                .await
                .unwrap();
            (
                r.status().as_u16(),
                r.json::<Value>().await.unwrap_or(Value::Null),
            )
        }
    };
    let (code, tools) = rpc(
        tool_key.clone(),
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    )
    .await;
    assert_eq!(code, 200);
    assert_eq!(
        tools["result"]["tools"].as_array().unwrap().len(),
        2,
        "read keys cannot write"
    );
    let (_, found) = rpc(
        tool_key.clone(),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"memory_search","arguments":{"query":"RTX budget spare SSD"}}}),
    )
    .await;
    let text = found["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("RTX 5090") && !text.contains("budget") && !text.contains("SSD"),
        "{text}"
    );
    // A device token does not open memory, and a memory key opens nothing else.
    let (code, _) = rpc(
        main.token.clone(),
        json!({"jsonrpc":"2.0","id":3,"method":"ping"}),
    )
    .await;
    assert_eq!(code, 401);
    let other = Client {
        base: base.clone(),
        token: tool_key.clone(),
        http: reqwest::Client::new(),
    };
    assert_eq!(other.get("/api/status").await.0, 401);
    let (code, _) = other.get("/memory/sync").await;
    assert_eq!(code, 403, "a tool's key cannot sync");
    // What it read is logged.
    let (_, reads) = main.get("/api/memory/reads").await;
    assert_eq!(reads[0]["reader"], "laptop-claude", "{reads}");
    assert_eq!(reads[0]["action"], "search");
    assert_eq!(reads[0]["facts"].as_array().unwrap().len(), 1);

    // The laptop runs Forge too, and syncs with the main PC.
    std::env::set_var("FORGE_SECRET_MEMSYNC_TEST", pc["key"].as_str().unwrap());
    let lpaths = temp_paths("mem-laptop");
    let ldata = lpaths.data_dir.clone();
    let (lbase, _l) = start(
        lpaths,
        &format!("[memory]\nsync_from = '{base}'\nsync_key = 'secret:memsync-test'\nsync_minutes = 600\n"),
    )
    .await;
    let laptop = Client {
        base: lbase,
        token: read_local_token(&ldata).unwrap(),
        http: reqwest::Client::new(),
    };
    let (code, r) = laptop.post("/api/memory/sync", json!({})).await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["received"], 2, "{r}");
    let (_, facts) = laptop.get("/api/memory").await;
    let s = facts.to_string();
    assert!(s.contains("budget") && !s.contains("SSD"), "{s}");
    laptop
        .post(
            "/api/memory",
            json!({"body": "The laptop's Ollama runs qwen3:8b"}),
        )
        .await;
    let (_, r) = laptop.post("/api/memory/sync", json!({})).await;
    assert_eq!(
        (r["received"].as_u64(), r["sent"].as_u64()),
        (Some(0), Some(1)),
        "{r}"
    );
    let (_, facts) = main.get("/api/memory").await;
    assert!(facts.to_string().contains("laptop's Ollama"), "{facts}");
    let (_, keys) = laptop.get("/api/memory/keys").await;
    assert_eq!(keys["last_sync"]["ok"], true, "{keys}");

    // A removed key stops working.
    assert_eq!(main.delete("/api/memory/keys/laptop").await.0, 200);
    let (code, r) = laptop.post("/api/memory/sync", json!({})).await;
    assert_ne!(code, 200, "{r}");
}

#[tokio::test]
async fn prompts_are_ab_tested_and_numbers_go_to_prometheus() {
    let paths = temp_paths("measure");
    let data = paths.data_dir.clone();
    let (base, _s) = start(paths, "").await;
    let c = Client {
        base: base.clone(),
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    c.post("/api/prompts/system", json!({"body": "Be terse."}))
        .await;
    c.post("/api/prompts/system", json!({"body": "Be very terse."}))
        .await;
    let (code, t) = c
        .post(
            "/api/prompts/system/trial",
            json!({"version": 1, "share": 30}),
        )
        .await;
    assert_eq!(code, 200, "{t}");
    let (code, _) = c
        .post("/api/prompts/system/trial", json!({"version": 2}))
        .await;
    assert_eq!(
        code, 400,
        "the version in use can't be tested against itself"
    );
    let (_, list) = c.get("/api/prompts").await;
    let sys = list
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "system")
        .unwrap();
    assert_eq!(sys["trial"]["version"], 1);
    assert_eq!(sys["trial"]["share"], 30);
    assert!(sys["trial"]["verdict"]
        .as_str()
        .unwrap()
        .starts_with("Not enough runs"));
    assert_eq!(c.delete("/api/prompts/system/trial").await.0, 200);
    let (_, list) = c.get("/api/prompts").await;
    assert!(list[0]["trial"].is_null());

    c.post("/api/tasks", json!({"project": "p", "title": "Count me"}))
        .await;
    // Metrics need a token, and come as Prometheus text.
    let r = reqwest::get(format!("{base}/metrics")).await.unwrap();
    assert_eq!(r.status().as_u16(), 401);
    let r = c
        .http
        .get(format!("{base}/metrics"))
        .bearer_auth(&c.token)
        .send()
        .await
        .unwrap();
    assert!(r.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/plain"));
    let text = r.text().await.unwrap();
    assert!(text.contains("# TYPE forge_tasks gauge"), "{text}");
    assert!(text.contains(",project=\"p\"} 1"), "{text}");
    assert!(text.contains("forge_approvals_pending 0"), "{text}");
    assert!(text.contains(&format!(
        "forge_info{{version=\"{}\"}} 1",
        env!("CARGO_PKG_VERSION")
    )));
    // A metrics key opens /metrics and nothing else.
    let (_, k) = c
        .post(
            "/api/memory/keys",
            json!({"name": "prometheus", "access": "metrics"}),
        )
        .await;
    let key = k["key"].as_str().unwrap().to_string();
    let with = |path: &str| c.http.get(format!("{base}{path}")).bearer_auth(&key).send();
    assert_eq!(with("/metrics").await.unwrap().status().as_u16(), 200);
    assert_eq!(with("/api/status").await.unwrap().status().as_u16(), 401);
    let r = c
        .http
        .post(format!("{base}/mcp/memory"))
        .bearer_auth(&key)
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 403);
}

/// A web server that answers every request with this Atom feed.
async fn fake_feed(body: String) -> String {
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

#[tokio::test]
async fn forge_noticed_finds_repeat_failures_and_news_and_learns() {
    let now = chrono::Utc::now().to_rfc3339();
    let feed = fake_feed(format!(
        r#"<feed><entry><updated>{now}</updated><link href="https://example.com/releases/v9.9.0"/><title>v9.9.0</title><content>Faster model loading</content></entry></feed>"#
    ))
    .await;
    std::env::set_var("FORGE_NOTICED_GITHUB_URL", &feed);
    let paths = temp_paths("noticed");
    let data = paths.data_dir.clone();
    let (base, shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    // Two tasks that stopped at the same error.
    {
        let store = shared.store().unwrap();
        for n in 0..2 {
            let t = store
                .add_task(&forge_core::store::NewTask {
                    project: "inbox".into(),
                    title: format!("Sheet {n}"),
                    spec: "x".into(),
                    ..Default::default()
                })
                .unwrap();
            let mut p = forge_core::problems::NewProblem::new(
                forge_core::problems::Level::Error,
                "task",
                "ModuleNotFoundError: No module named 'openpyxl'",
            );
            p.task_id = Some(t.id);
            forge_core::problems::record(&store, &shared.env.secrets, p).unwrap();
        }
    }
    let (code, n) = c.get("/api/noticed").await;
    assert_eq!(code, 200, "{n}");
    assert_eq!(n["settings"]["sources"]["news"], false);
    assert_eq!(n["settings"]["max_per_day"], 5);
    // Turn news on, with only the fake release feed.
    let mut s = n["settings"].clone();
    s["sources"]["news"] = json!(true);
    s["sources"]["apps"] = json!(false);
    s["sources"]["pc"] = json!(false);
    s["news"]["releases"] = json!(["example/tool"]);
    let (code, saved) = c.post("/api/noticed/settings", s.clone()).await;
    assert_eq!(code, 200, "{saved}");
    s["news"]["releases"] = json!(["not a repo"]);
    let (code, _) = c.post("/api/noticed/settings", s).await;
    assert_eq!(code, 400);

    // The "looking" flag is shared by every daemon in this test binary, so
    // another test's look may be running: wait for it to finish.
    let mut r = Value::Null;
    for _ in 0..100 {
        r = c.post("/api/noticed/look", json!({})).await.1;
        if r["started"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(r["started"], true, "{r}");
    let mut page = Value::Null;
    for _ in 0..100 {
        let (_, p) = c.get("/api/noticed").await;
        // The looking flag is shared, and a look of its own may have
        // finished first: wait for the one asked for here.
        if p["last"]["by_hand"] == true && p["looking"] == false {
            page = p;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!page.is_null(), "the look did not finish");
    assert_eq!(page["last"]["by_hand"], true);
    let findings = page["findings"].as_array().unwrap().clone();
    let repeat = findings
        .iter()
        .find(|f| f["kind"] == "repeat-failure")
        .unwrap_or_else(|| panic!("{page}"));
    assert_eq!(repeat["title"], "2 tasks failed the same way this week");
    let release = findings
        .iter()
        .find(|f| f["kind"] == "release")
        .unwrap_or_else(|| panic!("{page}"));
    assert_eq!(release["title"], "example/tool v9.9.0");
    assert_eq!(release["link"], "https://example.com/releases/v9.9.0");
    let (_, st) = c.get("/api/status").await;
    assert_eq!(st["noticed"]["count"], findings.len());

    // Do it starts a task with the fix as you edited it.
    let (code, done) = c
        .post(
            &format!("/api/noticed/{}", repeat["id"]),
            json!({"action": "do", "fix": "Add openpyxl to the shared container."}),
        )
        .await;
    assert_eq!(code, 200, "{done}");
    let task = done["task_id"].as_i64().unwrap();
    let (_, t) = c.get(&format!("/api/tasks/{task}")).await;
    assert_eq!(
        t["task"]["spec"], "Add openpyxl to the shared container.",
        "{t}"
    );
    // Not interested hides it and is remembered.
    let (code, _) = c
        .post(
            &format!("/api/noticed/{}", release["id"]),
            json!({"action": "drop"}),
        )
        .await;
    assert_eq!(code, 200);
    let (_, p) = c.get("/api/noticed").await;
    assert!(p["findings"]
        .as_array()
        .unwrap()
        .iter()
        .all(|f| f["id"] != release["id"]));
    assert_eq!(p["learned"]["release"]["dropped"], 1);
    assert_eq!(p["learned"]["repeat-failure"]["done"], 1);
    let (code, _) = c
        .post(
            &format!("/api/noticed/{}", release["id"]),
            json!({"action": "sometime"}),
        )
        .await;
    assert_eq!(code, 400);
    // Watch my day: pause and forget work even with nothing written.
    let (_, r) = c
        .post("/api/noticed/day/pause", json!({"minutes": 60}))
        .await;
    assert!(!r["paused_until"].is_null());
    let (code, _) = c.post("/api/noticed/day/forget", json!({})).await;
    assert_eq!(code, 200);
}

#[tokio::test]
async fn two_minds_answer_then_merge_and_epics_lock_their_models() {
    let ollama = fake_ollama(vec![
        say("Retry the upload three times."),
        say("Check the file size first."),
        say("Check the size, then retry.\n\nWhere it came from:\n- size: mind 2\n- retry: mind 1"),
    ])
    .await;
    let paths = temp_paths("two-minds");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Why do big uploads fail?", "minds": true}),
        )
        .await;
    assert_eq!(task["minds"], 1, "{task}");
    let id = task["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "done").await;
    let minds = t["minds"].as_array().unwrap();
    assert_eq!(minds.len(), 2, "{t}");
    assert!(minds
        .iter()
        .all(|m| m["status"] == "done" && m["model"] == "m"));
    assert!(t["notes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n["body"].as_str().unwrap().contains("answers twice")));
    assert!(t["runs"][0]["output"]
        .as_str()
        .unwrap()
        .contains("Where it came from"));
    // Too late to turn it off: it has its two answers.
    let (code, _) = c
        .post(&format!("/api/tasks/{id}/minds"), json!({"on": false}))
        .await;
    assert_eq!(code, 409);

    // An epic locked to its models, local only.
    let md = "# Tidy\n\n## Requirements\n- R1: Tidy\n\n## Milestone 1: Tidy\n- [ ] Tidy up (covers R1) @you\n";
    let (code, r) = c
        .post(
            "/api/epics/import",
            json!({"markdown": md, "project": "home"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let epic = r["epic"]["id"].as_i64().unwrap();
    let (code, r) = c
        .post(
            &format!("/api/epics/{epic}/models"),
            json!({"only": [" qwen3:32b ", ""], "local_only": true}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["epic"]["models"]["only"], json!(["qwen3:32b"]));
    assert_eq!(r["epic"]["models"]["local_only"], true);
    let (code, r) = c
        .post(
            &format!("/api/epics/{epic}/models"),
            json!({"roles": {"nobody-like-this": "m"}}),
        )
        .await;
    assert_eq!(code, 400, "{r}");
    let (code, v) = c.get("/api/variety").await;
    assert_eq!(code, 200, "{v}");
    assert!(v["map"]["gaps"].as_array().unwrap().len() >= 4, "{v}");
}

#[tokio::test]
async fn the_bench_runs_a_round_and_takes_your_own_tasks() {
    let paths = temp_paths("bench");
    let data = paths.data_dir.clone();
    // Hold new tasks so the round stays queued here.
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    c.post("/api/hold", json!({"on_hold": true})).await;
    let (code, b) = c.get("/api/bench").await;
    assert_eq!(code, 200, "{b}");
    let n = b["tasks"].as_array().unwrap().len();
    assert!(n >= 12, "{b}");
    assert_eq!(b["settings"]["nightly"], true);
    assert!(b["tasks"][0]["checks"][0].is_string());

    // Turn all but one off, then run.
    for t in b["tasks"].as_array().unwrap().iter().skip(1) {
        let key = t["task"]["key"].as_str().unwrap();
        c.post(&format!("/api/bench/tasks/{key}"), json!({"active": false}))
            .await;
    }
    let (code, r) = c.post("/api/bench/run", json!({})).await;
    assert_eq!(code, 200, "{r}");
    let task = r["round"]["outcomes"][0]["task_id"].as_i64().unwrap();
    let (_, t) = c.get(&format!("/api/tasks/{task}")).await;
    assert_eq!(t["task"]["project"], "bench");
    // Queued, or waiting here as the test PC has no models.
    assert!(
        ["queued", "waiting"].contains(&t["task"]["status"].as_str().unwrap()),
        "{t}"
    );
    // One round at a time.
    let (code, _) = c.post("/api/bench/run", json!({})).await;
    assert_eq!(code, 400);
    let batch = r["round"]["batch"].as_str().unwrap().to_string();
    let (code, _) = c.post("/api/bench/stop", json!({"batch": batch})).await;
    assert_eq!(code, 200);
    let (_, b) = c.get("/api/bench").await;
    assert_eq!(b["rounds"][0]["done"], true);

    // A task of your own goes on the bench, judged by a score.
    let (_, made) = c
        .post(
            "/api/tasks",
            json!({"title": "Draft a note to the landlord", "project": "home"}),
        )
        .await;
    let id = made["id"].as_i64().or(made["task"]["id"].as_i64()).unwrap();
    let (code, r) = c.post(&format!("/api/tasks/{id}/bench"), json!({})).await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["task"]["checks"][0]["kind"], "score");
    let (_, b) = c.get("/api/bench").await;
    assert_eq!(b["tasks"].as_array().unwrap().len(), n + 1);
}

#[tokio::test]
async fn the_model_scout_keeps_only_what_you_say() {
    let paths = temp_paths("scout");
    let data = paths.data_dir.clone();
    let (base, shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (code, s) = c.get("/api/scout").await;
    assert_eq!(code, 200, "{s}");
    assert_eq!(s["scout"]["on"], true);
    assert_eq!(s["scout"]["every_days"], 30);
    let (code, s) = c
        .post("/api/scout", json!({"on": false, "max_gb": 500}))
        .await;
    assert_eq!(code, 200, "{s}");
    assert_eq!(s["scout"]["on"], false);
    assert_eq!(s["scout"]["max_gb"], 200.0, "kept to a sane size");

    // A tried model: keep it.
    {
        let store = shared.store().unwrap();
        forge_core::scout::start_look(
            &store,
            vec![
                forge_core::scout::Trial {
                    model: "newmodel:8b".into(),
                    gb: Some(5.0),
                    why: "test".into(),
                    state: "on the bench".into(),
                    batch: None,
                    passed: None,
                    judged: None,
                    note: String::new(),
                    progress: None,
                },
                forge_core::scout::Trial {
                    model: "later:7b".into(),
                    gb: Some(4.0),
                    why: "test".into(),
                    state: "waiting".into(),
                    batch: None,
                    passed: None,
                    judged: None,
                    note: String::new(),
                    progress: None,
                },
            ],
            "Trying newmodel:8b",
        )
        .unwrap();
    }
    let (code, e) = c
        .post(
            "/api/scout/decide",
            json!({"model": "newmodel:8b", "keep": true}),
        )
        .await;
    assert_eq!(code, 400, "still on the bench: {e}");

    // The page says what a waiting model waits for, and how much it downloads.
    let (_, p) = c.get("/api/scout").await;
    assert!(
        p["waiting_for"].as_str().unwrap().contains("trial hours"),
        "{p}"
    );
    assert_eq!(p["download_gb"], 4.0, "{p}");
    // Skip only works on a waiting model.
    let (code, _) = c
        .post("/api/scout/skip", json!({"model": "newmodel:8b"}))
        .await;
    assert_eq!(code, 400);
    let (code, t) = c
        .post("/api/scout/skip", json!({"model": "later:7b"}))
        .await;
    assert_eq!(code, 200, "{t}");
    assert_eq!(t["trial"]["state"], "skipped");

    forge_core::scout::update(&shared.store().unwrap(), "newmodel:8b", |t| {
        t.state = "tried".into();
        t.passed = Some(10);
        t.judged = Some(16);
    })
    .unwrap();
    let (code, t) = c
        .post(
            "/api/scout/decide",
            json!({"model": "newmodel:8b", "keep": true}),
        )
        .await;
    assert_eq!(code, 200, "{t}");
    assert_eq!(t["trial"]["state"], "kept");
    let (_, s) = c.get("/api/scout").await;
    assert!(
        s["verdicts"][0].as_str().unwrap().contains("10 of 16"),
        "{s}"
    );
}

#[tokio::test]
async fn asks_with_a_link_may_read_the_web_and_web_can_be_allowed_later() {
    let ollama = fake_ollama(vec![say("Done."), say("Done.")]).await;
    let paths = temp_paths("allow-web");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    // A link and no role: the research permissions, and a note that says why.
    let (code, t) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Check this repo https://github.com/a/b", "queue": false}),
        )
        .await;
    assert_eq!(code, 200, "{t}");
    assert_eq!(t["profile"], "research", "{t}");
    assert_eq!(t["web_why"], "it has a link");
    // No link: the chat permissions, as before.
    let (_, t) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Check that repo of mine", "queue": false}),
        )
        .await;
    let id = t["id"].as_i64().unwrap();
    assert!(t["profile"].is_null(), "{t}");
    c.post(&format!("/api/tasks/{id}/drop"), json!({})).await;
    let (_, d) = c.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(d["web_offer"], false, "nothing asked for the web yet");
    c.post(
        &format!("/api/tasks/{id}/notes"),
        json!({"body": "you should have web access"}),
    )
    .await;
    let (_, d) = c.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(d["web_offer"], true, "{d}");
    let (code, r) = c
        .post(&format!("/api/tasks/{id}/allow-web"), json!({}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["profile"], "research");
    let (_, d) = c.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(d["task"]["profile"], "research", "{d}");
    assert_eq!(d["web_offer"], false);
}

#[tokio::test]
async fn tasks_can_be_paused_resumed_closed_and_reopened() {
    let paths = temp_paths("pause-close");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, t) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Sort my notes", "queue": false}),
        )
        .await;
    let id = t["id"].as_i64().unwrap();
    let (code, r) = c.post(&format!("/api/tasks/{id}/pause"), json!({})).await;
    assert_eq!(code, 200, "{r}");
    let (_, d) = c.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(d["task"]["status"], "paused");
    let (_, s) = c.get("/api/status").await;
    assert!(
        s["paused"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == id),
        "{s}"
    );
    // Resume tomorrow: queued, not before then, and told to carry on.
    let (code, r) = c
        .post(
            &format!("/api/tasks/{id}/resume"),
            json!({"at": "tomorrow at 8am"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert!(r["not_before"].is_string(), "{r}");
    let (_, d) = c.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(d["task"]["status"], "queued");
    let (code, _) = c.post(&format!("/api/tasks/{id}/resume"), json!({})).await;
    assert_eq!(code, 400, "only a paused task resumes");
    // Close: finished, and closed until reopened.
    let (code, r) = c.post(&format!("/api/tasks/{id}/close"), json!({})).await;
    assert_eq!(code, 200, "{r}");
    let (_, d) = c.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(d["task"]["status"], "done");
    assert_eq!(d["closed"], true);
    c.post(&format!("/api/tasks/{id}/reopen"), json!({})).await;
    let (_, d) = c.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(d["closed"], false);
}

#[tokio::test]
async fn starter_schedules_are_added_and_removed_together() {
    let paths = temp_paths("starters");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "[update]\nrepo = \"owner/forge\"\n").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (code, r) = c.get("/api/schedules/starters").await;
    assert_eq!(code, 200, "{r}");
    let list = r["starters"].as_array().unwrap();
    assert_eq!(list.len(), 8, "{r}");
    assert!(list.iter().all(|s| s["added"] == false));
    assert!(
        list.iter()
            .any(|s| s["ask"].as_str().unwrap().contains("owner/forge")),
        "{r}"
    );
    // One picked, then the rest.
    let (code, a) = c
        .post(
            "/api/schedules/starters",
            json!({"names": ["starter-disk-check"]}),
        )
        .await;
    assert_eq!(code, 200, "{a}");
    assert_eq!(a["added"], json!(["starter-disk-check"]));
    let (_, a) = c.post("/api/schedules/starters", json!({})).await;
    assert_eq!(a["added"].as_array().unwrap().len(), 7, "{a}");
    let (_, all) = c.get("/api/schedules").await;
    assert_eq!(all.as_array().unwrap().len(), 8);
    let (_, r) = c.get("/api/schedules/starters").await;
    assert_eq!(r["added"], 8);
    let (_, gone) = c.post("/api/schedules/starters/remove", json!({})).await;
    assert_eq!(gone["removed"].as_array().unwrap().len(), 8);
    let (_, all) = c.get("/api/schedules").await;
    assert!(all.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn this_version_has_a_changelog_entry() {
    let paths = temp_paths("changelog");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (code, r) = c.get("/api/changelog").await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["version"], env!("CARGO_PKG_VERSION"));
    assert!(
        r["notes"].as_str().unwrap().starts_with("- "),
        "add a section for this version to CHANGELOG.md: {r}"
    );
}
