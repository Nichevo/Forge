//! End-to-end check of the Phase 0 gate: a task runs against a (fake) Ollama
//! server, its reply streams back, and the run is stored with its stats.

use std::time::Duration;

use forge_core::backend::{Backend, BackendConfig, BackendKind};
use forge_core::chat::{ChatMessage, ToolCall};
use forge_core::ollama::OllamaClient;
use forge_core::runner::{run_task, Answer, Env, Outcome, RunHooks, RunOptions, Unattended};
use forge_core::store::{NewTask, RunStatus, Store, TaskStatus};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Serve one HTTP request with the given status and body, then close.
async fn fake_server(status: &'static str, content_type: &'static str, body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        // Read the request headers and body; contents are not checked here.
        let mut buf = vec![0u8; 64 * 1024];
        let _ = tokio::time::timeout(Duration::from_millis(500), sock.read(&mut buf)).await;
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nConnection: close\r\n\r\n"
        );
        sock.write_all(head.as_bytes()).await.unwrap();
        // Send the body in two pieces so a line is split across reads.
        let (a, b) = body.split_at(body.len() / 2);
        sock.write_all(a.as_bytes()).await.unwrap();
        sock.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        sock.write_all(b.as_bytes()).await.unwrap();
        sock.shutdown().await.unwrap();
    });
    format!("http://{addr}")
}

fn backend(name: &str, kind: BackendKind, url: &str) -> Backend {
    Backend::connect(&BackendConfig {
        name: name.into(),
        kind,
        url: url.into(),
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

fn chunk(content: &str) -> String {
    format!(
        "{{\"model\":\"test\",\"message\":{{\"role\":\"assistant\",\"content\":{}}},\"done\":false}}\n",
        serde_json::to_string(content).unwrap()
    )
}

#[tokio::test]
async fn task_runs_end_to_end_and_is_stored() {
    let body = [
        chunk("Hello"),
        chunk(", "),
        chunk("Forge"),
        "{\"model\":\"test\",\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true,\
         \"prompt_eval_count\":20,\"eval_count\":30,\"eval_duration\":500000000,\"load_duration\":2000000000,\
         \"total_duration\":2600000000}\n"
            .to_string(),
    ]
    .concat();
    let url = fake_server("200 OK", "application/x-ndjson", body).await;
    let client = backend("local", BackendKind::Ollama, &url);

    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "forge".into(),
            title: "Say hello".into(),
            spec: "Greet Forge.".into(),
            ..Default::default()
        })
        .unwrap();

    let mut streamed = String::new();
    let mut opts = RunOptions::new("test-model");
    opts.sample_every = Duration::from_millis(10);
    let report = run_task(
        &mut store,
        &Env::ephemeral(),
        &client,
        task.id,
        &opts,
        &mut Unattended(|t: &str| streamed.push_str(t)),
    )
    .await
    .unwrap();

    assert_eq!(report.status, RunStatus::Succeeded);
    assert_eq!(report.output, "Hello, Forge");
    assert_eq!(streamed, "Hello, Forge");
    assert!(
        report.resources.samples >= 1,
        "at least one resource sample is taken"
    );

    let stored = &store.list_runs(Some(task.id)).unwrap()[0];
    assert_eq!(stored.output, "Hello, Forge");
    assert_eq!(stored.model, "test-model");
    assert_eq!(stored.completion_tokens, Some(30));
    assert_eq!(stored.tokens_per_second, Some(60.0));
    assert_eq!(stored.load_ms, Some(2000));
    assert_eq!(
        store.get_task(task.id).unwrap().unwrap().status,
        TaskStatus::Done
    );
}

#[tokio::test]
async fn model_errors_are_recorded_on_the_run() {
    let url = fake_server(
        "404 Not Found",
        "application/json",
        "{\"error\":\"model 'nope' not found\"}".to_string(),
    )
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "t".into(),
            ..Default::default()
        })
        .unwrap();

    let report = run_task(
        &mut store,
        &Env::ephemeral(),
        &client,
        task.id,
        &RunOptions::new("nope"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();

    assert_eq!(report.status, RunStatus::Failed);
    let err = report.error.unwrap();
    assert!(err.contains("model 'nope' not found"), "got: {err}");
    assert_eq!(
        store.get_task(task.id).unwrap().unwrap().status,
        TaskStatus::Failed
    );
    assert_eq!(
        store.list_runs(Some(task.id)).unwrap()[0].status,
        RunStatus::Failed
    );
}

#[tokio::test]
async fn unreachable_ollama_gives_a_clear_error() {
    // Bind then drop a listener so the port is very likely closed.
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let client = OllamaClient::new(&format!("127.0.0.1:{port}")).unwrap();
    let err = client.list_models().await.unwrap_err();
    assert!(format!("{err:#}").contains("could not reach Ollama"));
}

#[tokio::test]
async fn openai_compatible_backend_runs_and_records_where() {
    let body = [
        "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Where am I?\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"From \"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"the 2080\"}}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":4}}\n\n",
        "data: [DONE]\n\n",
    ]
    .concat();
    // The server says its window first (SGLang and vLLM send max_model_len).
    let models = r#"{"data":[{"id":"llama","max_model_len":32768}]}"#.to_string();
    let (url, seen) = scripted_server(vec![
        ("application/json", models),
        ("text/event-stream", body),
    ])
    .await;
    let office = backend("office-pc", BackendKind::OpenAi, &format!("{url}/v1"));

    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Say where you are".into(),
            backend: Some("office-pc".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(task.backend.as_deref(), Some("office-pc"));

    let report = run_task(
        &mut store,
        &Env::ephemeral(),
        &office,
        task.id,
        &RunOptions::new("llama"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.status, RunStatus::Succeeded);
    assert_eq!(report.output, "From the 2080");
    assert_eq!(report.backend, "office-pc");

    let run = &store.list_runs(Some(task.id)).unwrap()[0];
    assert_eq!(run.backend.as_deref(), Some("office-pc"));
    assert_eq!(run.completion_tokens, Some(4));
    assert_eq!(run.prompt_tokens, Some(9));
    // The run keeps to the server's window, and thinking stays out of the answer.
    assert_eq!(run.num_ctx, Some(32768));
    assert_eq!(seen.lock().unwrap().len(), 2);
}

/// Serve a sequence of HTTP responses, one per connection, and record the
/// request bodies.
async fn scripted_server(
    responses: Vec<(&'static str, String)>,
) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        for (content_type, body) in responses {
            let (mut sock, _) = listener.accept().await.unwrap();
            let req = read_request(&mut sock).await;
            log.lock().unwrap().push(req);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            sock.write_all(head.as_bytes()).await.unwrap();
            sock.write_all(body.as_bytes()).await.unwrap();
            sock.shutdown().await.unwrap();
        }
    });
    (format!("http://{addr}"), seen)
}

/// Read one HTTP request (headers plus a Content-Length body).
async fn read_request(sock: &mut tokio::net::TcpStream) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = tokio::time::timeout(Duration::from_secs(5), sock.read(&mut chunk))
            .await
            .unwrap()
            .unwrap();
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf).to_string();
        if let Some(end) = text.find("\r\n\r\n") {
            let len = text[..end]
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                })
                .unwrap_or(0);
            if buf.len() >= end + 4 + len {
                return text[end + 4..].to_string();
            }
        }
    }
    String::from_utf8_lossy(&buf).to_string()
}

fn final_chunk(text: &str) -> String {
    format!(
        "{}{{\"message\":{{\"role\":\"assistant\",\"content\":\"\"}},\"done\":true,\"eval_count\":5,\"eval_duration\":100000000}}\n",
        chunk(text)
    )
}

fn tool_chunk(name: &str, args: serde_json::Value) -> String {
    format!(
        "{}\n{{\"message\":{{\"role\":\"assistant\",\"content\":\"\"}},\"done\":true,\"eval_count\":5,\"eval_duration\":100000000}}\n",
        serde_json::json!({"message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":name,"arguments":args}}]},"done":false})
    )
}

fn temp_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("forge-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[tokio::test]
async fn the_model_uses_tools_and_every_step_is_logged() {
    let (url, seen) = scripted_server(vec![
        (
            "application/x-ndjson",
            tool_chunk(
                "write_file",
                serde_json::json!({"path":"hello.txt","content":"hi from forge"}),
            ),
        ),
        (
            "application/x-ndjson",
            tool_chunk("read_file", serde_json::json!({"path":"hello.txt"})),
        ),
        (
            "application/x-ndjson",
            final_chunk("Wrote and checked hello.txt"),
        ),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("tools");
    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "notes".into(),
            title: "Write hello.txt".into(),
            profile: Some("coder".into()),
            ..Default::default()
        })
        .unwrap();

    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(report.output, "Wrote and checked hello.txt");
    assert_eq!(report.steps, 3);
    let ws = std::path::PathBuf::from(report.workspace.unwrap());
    assert_eq!(
        std::fs::read_to_string(ws.join("hello.txt")).unwrap(),
        "hi from forge"
    );

    // The tool list was offered and the file's contents went back to the model.
    let requests = seen.lock().unwrap().clone();
    assert!(requests[0].contains("\"tools\""));
    assert!(requests[2].contains("hi from forge"));

    // The log holds every message and decision, and rebuilds the conversation.
    let events = store.list_events(report.run_id).unwrap();
    let decisions = events.iter().filter(|e| e.kind == "decision").count();
    assert_eq!(decisions, 2);
    let messages = store.messages_until(report.run_id, None).unwrap();
    assert_eq!(
        messages.len(),
        2 + 3 + 2,
        "system, user, 3 replies, 2 tool results"
    );
    assert_eq!(
        store.get_task(task.id).unwrap().unwrap().status,
        TaskStatus::Done
    );
}

struct Recorder {
    asked: Vec<String>,
    answer: Answer,
    explained: Vec<forge_core::explain::Details>,
}

impl RunHooks for Recorder {
    fn approve(
        &mut self,
        _id: i64,
        action: &str,
        _reason: &str,
        details: &forge_core::explain::Details,
    ) -> impl std::future::Future<Output = Answer> + Send {
        self.asked.push(action.to_string());
        self.explained.push(details.clone());
        std::future::ready(self.answer.clone())
    }
}

#[tokio::test]
async fn risky_actions_wait_for_a_person_and_can_resume() {
    // The model wants to run a command that is not on the coder profile's list.
    let (url, _) = scripted_server(vec![
        (
            "application/x-ndjson",
            tool_chunk(
                "run_command",
                serde_json::json!({"command":"echo approved-run && mkdir made-here", "why": "To check the shell works before the real job."}),
            ),
        ),
        ("application/x-ndjson", final_chunk("Ran it")),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("approve");
    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Run a command".into(),
            profile: Some("coder".into()),
            ..Default::default()
        })
        .unwrap();

    // Nobody answers: the task waits, with a pending approval.
    let mut later = Recorder {
        asked: vec![],
        answer: Answer::Later,
        explained: vec![],
    };
    let first = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut later,
    )
    .await
    .unwrap();
    assert!(matches!(first.outcome, Outcome::Waiting(_)), "{first:?}");
    assert_eq!(
        later.asked,
        vec!["run `echo approved-run && mkdir made-here`"]
    );
    // The card says why the model wants it and what it does.
    let d = &later.explained[0];
    assert_eq!(d.why, "To check the shell works before the real job.");
    assert_eq!(d.why_by, "m");
    assert_eq!(d.command, "echo approved-run && mkdir made-here");
    assert_eq!(
        d.what,
        "Prints some text. Then it creates the folder made-here."
    );
    assert_eq!(d.tags[0].label, "Changes files");
    assert_eq!(d.always, vec!["echo", "mkdir"]);
    let pending = store
        .list_approvals(Some(forge_core::store::ApprovalStatus::Pending))
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].details.as_ref(), Some(d));

    // You approve from your phone; the task resumes without asking again.
    store
        .decide_approval(pending[0].id, true, "phone", None)
        .unwrap();
    let mut opts = RunOptions::new("m");
    opts.resume_from = Some((first.run_id, None));
    let mut never = Recorder {
        asked: vec![],
        answer: Answer::Later,
        explained: vec![],
    };
    let second = run_task(&mut store, &env, &client, task.id, &opts, &mut never)
        .await
        .unwrap();
    assert_eq!(second.outcome, Outcome::Done, "{second:?}");
    assert!(never.asked.is_empty(), "the earlier yes was used");
    let msgs = store.messages_until(second.run_id, None).unwrap();
    assert!(msgs
        .iter()
        .any(|m| m.role == "tool" && m.content.contains("approved-run")));
}

#[tokio::test]
async fn a_failing_check_hands_the_task_back() {
    // The failure goes back to the model first; it answers without trying
    // again, so the task is handed back.
    let (url, seen) = scripted_server(vec![
        ("application/x-ndjson", final_chunk("Done, I think")),
        (
            "application/x-ndjson",
            final_chunk("It was failing before."),
        ),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("check");
    let project_dir = temp_dir("check-project");
    let mut store = Store::open_in_memory().unwrap();
    store
        .set_project("p", Some(&project_dir.to_string_lossy()), Some("exit 1"))
        .unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Fix it".into(),
            profile: Some("read-only".into()),
            ..Default::default()
        })
        .unwrap();
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert!(
        matches!(report.outcome, Outcome::HandedBack(_)),
        "{report:?}"
    );
    assert!(!report.check.unwrap().passed);
    let t = store.get_task(task.id).unwrap().unwrap();
    assert_eq!(t.status, TaskStatus::HandedBack);
    assert_eq!(t.handbacks, 1);
    let requests = seen.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].contains("Forge ran `exit 1` and it failed"));
}

#[tokio::test]
async fn a_failing_check_is_fixed_in_the_same_run() {
    // The check passes once fixed.txt exists: the model writes it after
    // seeing the failure, and the task is done in one run.
    let (url, seen) = scripted_server(vec![
        ("application/x-ndjson", final_chunk("Done")),
        (
            "application/x-ndjson",
            tool_chunk(
                "write_file",
                serde_json::json!({"path":"fixed.txt","content":"ok"}),
            ),
        ),
        (
            "application/x-ndjson",
            final_chunk("Fixed it; the check passes."),
        ),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("fix-in-run");
    let project_dir = temp_dir("fix-in-run-project");
    let mut store = Store::open_in_memory().unwrap();
    let check = if cfg!(windows) {
        "if exist fixed.txt (exit 0) else (exit 1)"
    } else {
        "test -f fixed.txt"
    };
    store
        .set_project("p", Some(&project_dir.to_string_lossy()), Some(check))
        .unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Make the check pass".into(),
            profile: Some("coder".into()),
            ..Default::default()
        })
        .unwrap();
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert!(report.check.unwrap().passed);
    let requests = seen.lock().unwrap().clone();
    assert!(
        requests[0].contains("run_check"),
        "the model can run the check itself"
    );
    assert!(requests[1].contains("and it failed"));
    let events = store.list_events(report.run_id).unwrap();
    let rounds: Vec<_> = events
        .iter()
        .filter(|e| e.kind == "note" && e.data.get("check_in_run").is_some())
        .collect();
    assert_eq!(rounds.len(), 2, "failed once, then passed");
}

#[tokio::test]
async fn a_task_finds_and_changes_a_schedule_with_forges_tools() {
    let (url, seen) = scripted_server(vec![
        (
            "application/x-ndjson",
            tool_chunk("list_schedules", serde_json::json!({})),
        ),
        (
            "application/x-ndjson",
            tool_chunk(
                "update_schedule",
                serde_json::json!({"name":"placeholder-0800","ask":"Ask one new would-you-rather question"}),
            ),
        ),
        ("application/x-ndjson", final_chunk("Changed it")),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("schedules");
    let mut store = Store::open_in_memory().unwrap();
    store
        .add_schedule(
            "placeholder-0800",
            "0 8 * * *",
            &forge_core::store::TaskTemplate {
                project: "inbox".into(),
                title: "placeholder".into(),
                spec: "placeholder".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let task = store
        .add_task(&NewTask {
            project: "inbox".into(),
            title: "Finalise the daily schedule".into(),
            profile: Some("coder".into()),
            ..Default::default()
        })
        .unwrap();
    let mut yes = Recorder {
        asked: vec![],
        answer: Answer::Allow { by: "you".into() },
        explained: vec![],
    };
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut yes,
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");

    // Listing needs no OK; the change does.
    assert_eq!(
        yes.asked,
        vec!["change schedule 'placeholder-0800': ask \"Ask one new would-you-rather question\""]
    );
    let requests = seen.lock().unwrap().clone();
    assert!(requests[0].contains("list_schedules"));
    assert!(
        requests[0].contains("It is empty"),
        "the empty folder is named"
    );
    assert!(requests[0].contains("Forge's own things are not files"));
    assert!(requests[1].contains("placeholder-0800 [timetable]"));
    assert!(requests[1].contains("every day at 08:00"));
    let s = &store.list_schedules().unwrap()[0];
    assert_eq!(s.template.spec, "Ask one new would-you-rather question");
    assert_eq!(s.cron, "0 8 * * *");
}

#[tokio::test]
async fn planning_cannot_add_schedules() {
    let (url, seen) = scripted_server(vec![(
        "application/x-ndjson",
        final_chunk("{\"requirements\": [], \"tasks\": []}"),
    )])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("plan-tools");
    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "inbox".into(),
            title: "Plan: a daily question".into(),
            kind: Some("plan".into()),
            profile: Some("chat".into()),
            ..Default::default()
        })
        .unwrap();
    let _ = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await;
    let requests = seen.lock().unwrap().clone();
    assert!(requests[0].contains("list_schedules"), "it may look");
    assert!(!requests[0].contains("\"create_schedule\""));
    assert!(!requests[0].contains("\"update_schedule\""));
    assert!(requests[0].contains("Planning does not do the work"));
}

#[tokio::test]
async fn a_task_keeps_a_checklist_suggests_a_follow_up_and_asks_before_splitting() {
    let (url, _) = scripted_server(vec![
        (
            "application/x-ndjson",
            tool_chunk(
                "update_checklist",
                serde_json::json!({"items": [
                    {"text": "Read the statements", "state": "doing"},
                    {"text": "Write the report"}
                ]}),
            ),
        ),
        (
            "application/x-ndjson",
            tool_chunk(
                "queue_task",
                serde_json::json!({"title": "Fix the date parser", "spec": "It drops 29 Feb.", "reason": "saw a bug"}),
            ),
        ),
        (
            "application/x-ndjson",
            tool_chunk(
                "split_task",
                serde_json::json!({"steps": [
                    {"title": "Read the statements"},
                    {"title": "Categorise", "after": [1]},
                    {"title": "Charts", "after": [1]},
                    {"title": "Write up", "after": [2, 3]}
                ], "reason": "four outputs"}),
            ),
        ),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("split-ask");
    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "money".into(),
            title: "Budget report".into(),
            profile: Some("coder".into()),
            ..Default::default()
        })
        .unwrap();
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert!(
        matches!(&report.outcome, Outcome::Waiting(w) if w.starts_with("wants to split into 4 parts")),
        "{report:?}"
    );
    let task = store.get_task(task.id).unwrap().unwrap();
    assert_eq!(task.status, TaskStatus::Waiting);
    // Nothing was split yet: the parts wait for you.
    assert!(store.children_of(task.id).unwrap().is_empty());
    let proposal = forge_core::steps::open_proposal(&store, &task)
        .unwrap()
        .unwrap();
    assert_eq!(proposal.parts.len(), 4);
    let why = forge_core::waiting::for_task(&store, &task)
        .unwrap()
        .unwrap();
    assert_eq!(why.kind, "split");

    // The checklist and the suggested task were kept.
    let notes = store.list_notes(task.id).unwrap();
    let list = notes.iter().rev().find(|n| n.kind == "checklist").unwrap();
    assert!(list.body.contains("Read the statements") && list.body.contains("doing"));
    let suggested = store
        .notes_of_kind(forge_core::runner::SUGGESTED_NOTE, 5)
        .unwrap();
    assert_eq!(suggested.len(), 1);
    let follow = store.get_task(suggested[0].task_id).unwrap().unwrap();
    assert_eq!(
        follow.status,
        TaskStatus::Ready,
        "it waits for you to start it"
    );
    assert_eq!(follow.title, "Fix the date parser");

    // You split it: parts 2 and 3 both wait only for part 1.
    let decided = forge_core::steps::decide(
        &store,
        &[],
        &task,
        forge_core::steps::Choice::Split,
        None,
        "you",
    )
    .unwrap();
    let forge_core::steps::Decided::Split(kids) = decided else {
        panic!("{decided:?}");
    };
    assert_eq!(kids[1].wait_for, vec![kids[0].id]);
    assert_eq!(kids[2].wait_for, vec![kids[0].id]);
    assert_eq!(kids[3].wait_for, vec![kids[1].id, kids[2].id]);
    assert_eq!(
        store.get_task(task.id).unwrap().unwrap().status,
        TaskStatus::Queued
    );
}

#[tokio::test]
async fn done_when_lines_need_evidence_and_missing_tools_are_noted() {
    let open = serde_json::json!({"items":[{"text":"hello.txt says hi","state":"todo"}]});
    let done = serde_json::json!({"items":[{"text":"hello.txt says hi","state":"done",
        "evidence":"read_file hello.txt returned: hi from forge"}]});
    let (url, seen) = scripted_server(vec![
        ("application/x-ndjson", tool_chunk("update_checklist", open)),
        (
            "application/x-ndjson",
            tool_chunk("list_widgets", serde_json::json!({})),
        ),
        (
            "application/x-ndjson",
            tool_chunk(
                "write_file",
                serde_json::json!({"path":"hello.txt","content":"hi from forge"}),
            ),
        ),
        (
            "application/x-ndjson",
            tool_chunk("read_file", serde_json::json!({"path":"hello.txt"})),
        ),
        // Finishes with the line still open: asked once to finish it.
        ("application/x-ndjson", final_chunk("Done")),
        ("application/x-ndjson", tool_chunk("update_checklist", done)),
        ("application/x-ndjson", final_chunk("Wrote hello.txt")),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("proof");
    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "notes".into(),
            title: "Write hello.txt".into(),
            profile: Some("coder".into()),
            ..Default::default()
        })
        .unwrap();
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert!(seen.lock().unwrap()[0].contains("Never mark a line"));
    let events = store.list_events(report.run_id).unwrap();
    assert!(events
        .iter()
        .any(|e| e.kind == "nudge" && e.data["why"] == "checklist lines not done"));
    let proof = events.iter().find(|e| e.kind == "proof").expect("proof");
    assert_eq!(proof.data["lines"][0]["backed"], true, "{:?}", proof.data);
    let gaps = store
        .tool_gaps_since(chrono::Utc::now() - chrono::Duration::hours(1))
        .unwrap();
    assert!(gaps
        .iter()
        .any(|g| g.kind == "unknown" && g.name == "list_widgets"));
}

#[tokio::test]
async fn a_hand_back_tells_the_next_try_what_the_last_one_did() {
    let (url, _) = scripted_server(vec![
        (
            "application/x-ndjson",
            tool_chunk("list_dir", serde_json::json!({"path":"."})),
        ),
        ("application/x-ndjson", final_chunk("Done, I think")),
        ("application/x-ndjson", final_chunk("Still done, I think")),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("last-try");
    let project_dir = temp_dir("last-try-project");
    let mut store = Store::open_in_memory().unwrap();
    store
        .set_project("p", Some(&project_dir.to_string_lossy()), Some("exit 1"))
        .unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Fix it".into(),
            profile: Some("read-only".into()),
            ..Default::default()
        })
        .unwrap();
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert!(
        matches!(report.outcome, Outcome::HandedBack(_)),
        "{report:?}"
    );
    let note = store
        .list_notes(task.id)
        .unwrap()
        .into_iter()
        .find(|n| n.kind == forge_core::feedback::LAST_TRY_NOTE)
        .expect("a last-try note");
    assert!(
        note.body.contains("The last try (m) was handed back"),
        "{}",
        note.body
    );
    assert!(note.body.contains("list_dir"), "{}", note.body);
    assert!(note.body.contains("different approach"));
}

#[tokio::test]
async fn an_epic_step_in_scratch_asks_for_space_and_gets_the_epics_folder() {
    let (url, seen) = scripted_server(vec![
        (
            "application/x-ndjson",
            tool_chunk(
                "write_file",
                serde_json::json!({"path":"recipes.json","content":"[]"}),
            ),
        ),
        (
            "application/x-ndjson",
            tool_chunk(
                "ask_for_space",
                serde_json::json!({"reason":"The search step needs the recipe files."}),
            ),
        ),
        (
            "application/x-ndjson",
            tool_chunk(
                "write_file",
                serde_json::json!({"path":"more.json","content":"[1]"}),
            ),
        ),
        ("application/x-ndjson", final_chunk("Saved the recipes")),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("space");
    let mut store = Store::open_in_memory().unwrap();
    let epic = store
        .add_epic("recipes", "A recipe app", "", false)
        .unwrap();
    // Made before epics got a folder of their own: the project's folder,
    // and the project has none.
    store.set_epic_space(epic, "").unwrap();
    let task = store
        .add_task(&NewTask {
            project: "recipes".into(),
            title: "Collect recipes".into(),
            profile: Some("coder".into()),
            epic_id: Some(epic),
            ..Default::default()
        })
        .unwrap();

    // No project folder and no space: a scratch folder, and it is told so.
    let first = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert!(matches!(first.outcome, Outcome::Waiting(_)), "{first:?}");
    let requests = seen.lock().unwrap().clone();
    assert!(requests[0].contains("ask_for_space"));
    assert!(requests[0].contains("scratch folder only this step can see"));
    let notes = store.list_notes(task.id).unwrap();
    let q = notes.iter().find(|n| n.kind == "question").unwrap();
    assert!(
        q.body.starts_with(forge_core::space::ASK_INTRO),
        "{}",
        q.body
    );

    // You pick a folder of its own: the epic gets one that every step
    // shares, and what the step wrote is copied there.
    store
        .add_note(task.id, "you", "answer", forge_core::space::ANSWER_OWN)
        .unwrap();
    let mut opts = RunOptions::new("m");
    opts.resume_from = Some((first.run_id, None));
    let second = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &opts,
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(second.outcome, Outcome::Done, "{second:?}");
    assert_eq!(store.get_epic(epic).unwrap().unwrap().space, "own");
    let folder = forge_core::space::epic_folder(&env.data_dir, epic);
    assert_eq!(std::path::PathBuf::from(second.workspace.unwrap()), folder);
    assert_eq!(
        std::fs::read_to_string(folder.join("recipes.json")).unwrap(),
        "[]"
    );
    assert_eq!(
        std::fs::read_to_string(folder.join("more.json")).unwrap(),
        "[1]"
    );
    let notes = store.list_notes(task.id).unwrap();
    assert!(notes
        .iter()
        .any(|n| n.kind == "space" && n.body.contains("1 file(s)")));
    // The model was told where it works now.
    let msgs = store.messages_until(second.run_id, None).unwrap();
    assert!(
        msgs.iter()
            .any(|m| m.role == "tool" && m.content.contains("shared by every step of epic")),
        "{msgs:#?}"
    );
}

#[tokio::test]
async fn read_only_commands_run_without_asking_and_are_logged() {
    let (url, _) = scripted_server(vec![
        (
            "application/x-ndjson",
            tool_chunk(
                "run_command",
                serde_json::json!({"command":"echo read-only-ok", "why": "To see the shell works."}),
            ),
        ),
        ("application/x-ndjson", final_chunk("Done")),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("read-only");
    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Look around".into(),
            profile: Some("coder".into()),
            ..Default::default()
        })
        .unwrap();
    let mut never = Recorder {
        asked: vec![],
        answer: Answer::Later,
        explained: vec![],
    };
    let out = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut never,
    )
    .await
    .unwrap();
    assert_eq!(out.outcome, Outcome::Done, "{out:?}");
    assert!(never.asked.is_empty(), "a read-only command did not ask");
    let log = forge_core::allow::read_log(&store);
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].action, "run `echo read-only-ok`");
    assert_eq!(log[0].rule, "read-only, inside the task folder");

    // Turned off, the same command asks.
    let rules = forge_core::allow::CommandRules {
        read_only: false,
        ..Default::default()
    };
    rules.save(&store).unwrap();
    let (url, _) = scripted_server(vec![(
        "application/x-ndjson",
        tool_chunk(
            "run_command",
            serde_json::json!({"command":"echo read-only-ok"}),
        ),
    )])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut later = Recorder {
        asked: vec![],
        answer: Answer::Later,
        explained: vec![],
    };
    let out = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut later,
    )
    .await
    .unwrap();
    assert!(matches!(out.outcome, Outcome::Waiting(_)), "{out:?}");
    assert_eq!(later.asked, vec!["run `echo read-only-ok`"]);
}

#[tokio::test]
async fn lean_tools_hide_what_a_step_does_not_need_but_keep_it_one_call_away() {
    let (url, seen) = scripted_server(vec![
        (
            "application/x-ndjson",
            tool_chunk("more_tools", serde_json::json!({})),
        ),
        // A hidden tool called by its name just works.
        (
            "application/x-ndjson",
            tool_chunk("calculate", serde_json::json!({"expression": "6*7"})),
        ),
        ("application/x-ndjson", final_chunk("It is 42.")),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("lean");
    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "notes".into(),
            title: "Fix the parser".into(),
            profile: Some("coder".into()),
            ..Default::default()
        })
        .unwrap();
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let requests = seen.lock().unwrap().clone();
    let tools = |i: usize| -> Vec<String> {
        let v: serde_json::Value = serde_json::from_str(&requests[i]).unwrap();
        v["tools"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|t| t["function"]["name"].as_str().unwrap().to_string())
                    .collect()
            })
            .unwrap_or_default()
    };
    let first = tools(0);
    assert!(first.contains(&"read_file".to_string()), "{first:?}");
    assert!(first.contains(&"more_tools".to_string()), "{first:?}");
    assert!(!first.contains(&"create_schedule".to_string()), "{first:?}");
    assert!(!first.contains(&"calculate".to_string()), "{first:?}");
    // more_tools listed the hidden ones.
    assert!(requests[1].contains("create_schedule:"), "{}", requests[1]);
    // calculate was turned on and ran.
    assert!(tools(2).contains(&"calculate".to_string()));
    assert!(requests[2].contains("42"));
}

#[tokio::test]
async fn your_reply_to_a_hand_back_reaches_the_model() {
    let (url, seen) = scripted_server(vec![
        (
            "application/x-ndjson",
            tool_chunk(
                "hand_back",
                serde_json::json!({"reason":"G: is missing","kind":"needs_you"}),
            ),
        ),
        (
            "application/x-ndjson",
            final_chunk("Done, with G left out."),
        ),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("hand-back-reply");
    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Look at the drives".into(),
            profile: Some("read-only".into()),
            ..Default::default()
        })
        .unwrap();
    let first = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert!(matches!(first.outcome, Outcome::Waiting(_)), "{first:?}");

    store
        .add_note(task.id, "you", "answer", "Leave G: out")
        .unwrap();
    let mut opts = RunOptions::new("m");
    opts.resume_from = Some((first.run_id, None));
    let second = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &opts,
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(second.outcome, Outcome::Done, "{second:?}");
    let asked = seen.lock().unwrap();
    assert!(
        asked.last().unwrap().contains("Leave G: out"),
        "the reply was sent to the model"
    );
    let events = store.list_events(second.run_id).unwrap();
    assert!(events
        .iter()
        .any(|e| e.kind == "note" && e.data["hand_back_answered"] == true));
}

#[tokio::test]
async fn the_same_call_over_and_over_is_stopped() {
    let same = || {
        (
            "application/x-ndjson",
            tool_chunk("list_dir", serde_json::json!({"path":"."})),
        )
    };
    let (url, seen) = scripted_server(vec![same(), same(), same(), same(), same()]).await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("same-call");
    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Look around".into(),
            profile: Some("read-only".into()),
            ..Default::default()
        })
        .unwrap();
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert!(
        matches!(&report.outcome, Outcome::Waiting(w) if w.contains("same list_dir call 5 times")),
        "{report:?}"
    );
    // Told on the third time, before it was stopped.
    assert!(seen.lock().unwrap()[3].contains("third time you made this exact call"));
    let events = store.list_events(report.run_id).unwrap();
    assert!(events
        .iter()
        .any(|e| e.kind == "nudge" && e.data["why"] == "the same call again"));
}

/// A tool call with thinking before it, as a thinking model sends it.
fn thinking_tool_chunk(thinking: &str, name: &str, args: serde_json::Value) -> String {
    format!(
        "{}\n{}",
        serde_json::json!({"message":{"role":"assistant","content":"","thinking":thinking},"done":false}),
        tool_chunk(name, args)
    )
}

#[tokio::test]
async fn thinking_and_sampling_follow_the_models_tuning() {
    for keep in [false, true] {
        let (url, seen) = scripted_server(vec![
            (
                "application/x-ndjson",
                thinking_tool_chunk(
                    "the plan: write it, then answer",
                    "write_file",
                    serde_json::json!({"path":"a.txt","content":"x"}),
                ),
            ),
            ("application/x-ndjson", final_chunk("Wrote a.txt")),
        ])
        .await;
        let client = backend("local", BackendKind::Ollama, &url);
        let mut env = Env::ephemeral();
        env.data_dir = temp_dir(&format!("tuning-{keep}"));
        let mut store = Store::open_in_memory().unwrap();
        forge_core::tuning::set_by_hand(
            &store,
            "qwen3:8b",
            forge_core::tuning::Sampling::Family,
            keep,
            false,
            false,
        )
        .unwrap();
        let task = store
            .add_task(&NewTask {
                project: "notes".into(),
                title: "Write a.txt".into(),
                profile: Some("coder".into()),
                ..Default::default()
            })
            .unwrap();
        let report = run_task(
            &mut store,
            &env,
            &client,
            task.id,
            &RunOptions::new("qwen3:8b"),
            &mut Unattended(|_: &str| {}),
        )
        .await
        .unwrap();
        assert_eq!(report.outcome, Outcome::Done, "{report:?}");
        let requests = seen.lock().unwrap().clone();
        // The family's sampling is sent with every request.
        assert!(requests[0].contains("\"top_k\":20"), "{}", requests[0]);
        assert!(requests[0].contains("\"temperature\":0.6"));
        // The thinking goes back with the model's turn only when kept.
        assert_eq!(
            requests[1].contains("the plan: write it"),
            keep,
            "keep={keep}"
        );
    }
}

#[tokio::test]
async fn a_freehand_model_gets_a_short_prompt_the_shell_and_a_meter() {
    let (url, seen) = scripted_server(vec![
        (
            "application/x-ndjson",
            tool_chunk("run_command", serde_json::json!({"command": "ls"})),
        ),
        ("application/x-ndjson", final_chunk("Listed the folder.")),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("freehand");
    let mut store = Store::open_in_memory().unwrap();
    forge_core::tuning::set_by_hand(
        &store,
        "qwen3:32b",
        forge_core::tuning::Sampling::Own,
        false,
        true,
        false,
    )
    .unwrap();
    let task = store
        .add_task(&NewTask {
            project: "notes".into(),
            title: "List the folder".into(),
            profile: Some("coder".into()),
            ..Default::default()
        })
        .unwrap();
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("qwen3:32b"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let requests = seen.lock().unwrap().clone();
    assert!(requests[0].contains("You have a shell"), "{}", requests[0]);
    assert!(requests[0].contains("\"run_command\""));
    assert!(!requests[0].contains("\"write_file\""), "only the shell");
    assert!(requests[1].contains("[meter] tokens"), "{}", requests[1]);
    let events = store.list_events(report.run_id).unwrap();
    assert!(events.iter().any(|e| e.data["freehand"] == true));
}

#[tokio::test]
async fn a_model_can_see_and_fold_its_own_history() {
    let (url, seen) = scripted_server(vec![
        (
            "application/x-ndjson",
            tool_chunk("list_dir", serde_json::json!({"path": "."})),
        ),
        (
            "application/x-ndjson",
            tool_chunk("my_context", serde_json::json!({"action": "view"})),
        ),
        (
            "application/x-ndjson",
            tool_chunk(
                "my_context",
                serde_json::json!({"action": "fold", "from": 2, "to": 3, "summary": "the folder is empty"}),
            ),
        ),
        ("application/x-ndjson", final_chunk("The folder is empty.")),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("own-context");
    let mut store = Store::open_in_memory().unwrap();
    forge_core::tuning::set_by_hand(
        &store,
        "qwen3:32b",
        forge_core::tuning::Sampling::Own,
        false,
        false,
        true,
    )
    .unwrap();
    let task = store
        .add_task(&NewTask {
            project: "notes".into(),
            title: "What is in the folder?".into(),
            profile: Some("coder".into()),
            ..Default::default()
        })
        .unwrap();
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("qwen3:32b"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let requests = seen.lock().unwrap().clone();
    assert!(requests[0].contains("\"my_context\""));
    assert!(
        requests[2].contains("can be folded or dropped"),
        "{}",
        requests[2]
    );
    // After the fold, the list_dir step is a summary, and recall_steps is offered.
    assert!(requests[3].contains("into this summary"), "{}", requests[3]);
    assert!(requests[3].contains("\"recall_steps\""));
    let events = store.list_events(report.run_id).unwrap();
    assert!(events.iter().any(|e| e.data["self_view"] == "fold"));
}

#[tokio::test]
async fn after_forge_stops_midway_changes_are_not_redone_blindly() {
    let (url, seen) = scripted_server(vec![(
        "application/x-ndjson",
        final_chunk("Checked: the notes file was not written, so I wrote it."),
    )])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("stopped-midway");
    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "notes".into(),
            title: "Write notes.txt".into(),
            profile: Some("coder".into()),
            ..Default::default()
        })
        .unwrap();
    // A run that was going when Forge stopped: its last turn asked to write
    // a file and to read one, with no results yet.
    let old = store.start_run(task.id, "local", "m", None).unwrap();
    let write = ToolCall {
        id: "w1".into(),
        name: "write_file".into(),
        arguments: serde_json::json!({"path": "notes.txt", "content": "x"}),
    };
    let read = ToolCall {
        id: "r1".into(),
        name: "list_dir".into(),
        arguments: serde_json::json!({"path": "."}),
    };
    for m in [
        ChatMessage::system("You are a helper."),
        ChatMessage::user("Write notes.txt"),
        ChatMessage::assistant("", vec![write, read]),
    ] {
        store
            .add_event(old, "message", &serde_json::to_value(&m).unwrap())
            .unwrap();
    }
    store.cancel_stale_runs().unwrap();
    assert!(store.stopped_midway(old).unwrap());

    let mut opts = RunOptions::new("m");
    opts.resume_from = Some((old, None));
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &opts,
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let ws = std::path::PathBuf::from(report.workspace.unwrap());
    assert!(!ws.join("notes.txt").exists(), "the write was not redone");
    let req = seen.lock().unwrap()[0].clone();
    assert!(req.contains("may or may not have happened"), "{req}");
    // The read-only call ran again: its result is a real listing.
    let events = store.list_events(report.run_id).unwrap();
    assert_eq!(
        events.iter().filter(|e| e.kind == "decision").count(),
        1,
        "only list_dir ran"
    );
}

#[tokio::test]
async fn out_of_turns_it_is_warned_then_writes_up_what_it_has() {
    let mut script: Vec<(&'static str, String)> = (0..12)
        .map(|i| {
            (
                "application/x-ndjson",
                tool_chunk("list_dir", serde_json::json!({ "path": format!("d{i}") })),
            )
        })
        .collect();
    script.push((
        "application/x-ndjson",
        final_chunk("FPH: partial answer.\nComplete: 40%"),
    ));
    let (url, seen) = scripted_server(script).await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("out-of-turns");
    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Look around".into(),
            profile: Some("read-only".into()),
            ..Default::default()
        })
        .unwrap();
    let mut opts = RunOptions::new("m");
    opts.max_steps = 12;
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &opts,
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.status, RunStatus::Failed, "{report:?}");
    let run = &store.list_runs(Some(task.id)).unwrap()[0];
    assert_eq!(run.output, "FPH: partial answer.\nComplete: 40%");
    assert!(run.error.as_deref().unwrap().contains("kept as its answer"));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 13);
    // Told five turns before the last, once.
    assert!(seen[7].contains("5 model turns left of 12"), "{}", seen[7]);
    assert!(!seen[6].contains("model turns left"));
    // The last ask has no tools.
    assert!(seen[12].contains("used all your model turns"));
    assert!(!seen[12].contains("\"tools\""));
}

#[tokio::test]
async fn a_research_pair_turn_never_stops_to_ask_you() {
    let (url, seen) = scripted_server(vec![
        (
            "application/x-ndjson",
            tool_chunk(
                "ask_human",
                serde_json::json!({"question":"Save it to a file, or is this message enough?",
                    "options":[{"answer":"This message is enough"},{"answer":"Save it to a file"}],
                    "recommended":0,"recommended_why":"The draft is the deliverable"}),
            ),
        ),
        (
            "application/x-ndjson",
            final_chunk("The whole revised draft.\nComplete: 80% ok"),
        ),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let env = Env::ephemeral();
    let mut store = Store::open_in_memory().unwrap();
    let parent = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Best country".into(),
            ..Default::default()
        })
        .unwrap();
    store
        .set_task_minds(parent.id, forge_core::pair::ON)
        .unwrap();
    let parent = store.get_task(parent.id).unwrap().unwrap();
    let a1 = forge_core::pair::start(&store, &parent, "m", "r", "why").unwrap();
    let report = run_task(
        &mut store,
        &env,
        &client,
        a1.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert!(matches!(report.outcome, Outcome::Done), "{report:?}");
    let requests = seen.lock().unwrap().clone();
    // It was not offered ask_human, and asking anyway got its own pick back.
    assert!(!requests[0].contains("\"ask_human\""));
    assert!(requests[1].contains("Nobody can answer questions"));
    assert!(requests[1].contains("This message is enough"));
    let notes = store.list_notes(a1.id).unwrap();
    assert!(notes.iter().all(|n| n.kind != "question"));
}

#[tokio::test]
async fn a_helper_looks_into_a_question_with_a_fresh_window() {
    let (url, seen) = scripted_server(vec![
        (
            "application/x-ndjson",
            tool_chunk(
                "write_file",
                serde_json::json!({"path":"notes.txt","content":"The answer is 42"}),
            ),
        ),
        (
            "application/x-ndjson",
            tool_chunk(
                "look_into",
                serde_json::json!({"question":"What answer does notes.txt give?"}),
            ),
        ),
        // The helper reads the file, then reports.
        (
            "application/x-ndjson",
            tool_chunk("read_file", serde_json::json!({"path":"notes.txt"})),
        ),
        (
            "application/x-ndjson",
            final_chunk("The answer is 42 (notes.txt, line 1)."),
        ),
        ("application/x-ndjson", final_chunk("It says 42.")),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("helper");
    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "notes".into(),
            title: "Find the answer in notes".into(),
            profile: Some("coder".into()),
            ..Default::default()
        })
        .unwrap();
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert_eq!(report.output, "It says 42.");

    let requests = seen.lock().unwrap().clone();
    assert_eq!(requests.len(), 5);
    // The helper starts fresh: its question, not the task's conversation,
    // and only reading tools, never look_into or write_file.
    let helper_first = &requests[2];
    assert!(helper_first.contains("What answer does notes.txt give?"));
    assert!(!helper_first.contains("Find the answer in notes"));
    assert!(helper_first.contains("\"read_file\""));
    assert!(!helper_first.contains("\"write_file\""));
    assert!(!helper_first.contains("\"look_into\""));
    // The task's model gets the report, not the file read behind it.
    assert!(requests[4].contains("Helper report (m, 1 tool call)"));
    assert!(requests[4].contains("notes.txt, line 1"));

    // The helper's work is logged for the folded step.
    let events = store.list_events(report.run_id).unwrap();
    let helper = events
        .iter()
        .find(|e| e.kind == "helper")
        .expect("helper event");
    assert_eq!(helper.data["calls"][0]["name"], "read_file");
    assert!(helper.data["tokens"].as_u64().unwrap() > 0);
}

/// A project folder the task may write in, and a task in it.
fn writing_task(name: &str, title: &str) -> (Store, Env, forge_core::store::Task) {
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir(&format!("{name}-data"));
    let dir = temp_dir(name);
    let store = Store::open_in_memory().unwrap();
    store
        .set_project("p", Some(&dir.to_string_lossy()), None)
        .unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: title.into(),
            profile: Some("builder".into()),
            ..Default::default()
        })
        .unwrap();
    (store, env, task)
}

fn shown(store: &Store, run: i64) -> forge_core::shown::Report {
    forge_core::shown::Report::of(&store.list_events(run).unwrap()).expect("a shown event")
}

#[tokio::test]
async fn an_invented_quotation_goes_back_once_and_the_fixed_answer_stands() {
    const J: &str = "application/x-ndjson";
    let (url, seen) = scripted_server(vec![
        (
            J,
            tool_chunk("write_file", serde_json::json!({"path":"notes.log","content":"The kererū is the only bird that can swallow the largest native fruit."})),
        ),
        (
            J,
            tool_chunk("read_document", serde_json::json!({"path":"notes.log"})),
        ),
        (
            J,
            final_chunk("It says “the kererū is the only bird that eats every kind of fruit”. See https://birds.nz/made-up."),
        ),
        (
            J,
            final_chunk("It says “the kererū is the only bird that can swallow the largest native fruit”."),
        ),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let (mut store, env, task) = writing_task("quotes", "What do my notes say?");
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert!(report.output.contains("largest native fruit"));
    let asked = seen.lock().unwrap().last().unwrap().clone();
    assert!(
        asked.contains("eats every kind of fruit") && asked.contains("birds.nz/made-up"),
        "the model is told what was not found"
    );
    let r = shown(&store, report.run_id);
    assert_eq!(r.sources.quotes.len(), 1);
    assert!(r.sources.quotes[0].found, "{r:?}");
}

#[tokio::test]
async fn a_document_is_read_back_and_compared_with_the_ask_only() {
    const J: &str = "application/x-ndjson";
    let (url, seen) = scripted_server(vec![
        (
            J,
            tool_chunk(
                "write_file",
                serde_json::json!({"path":"tips.md","content":"# Tips\n1. Rest"}),
            ),
        ),
        (J, final_chunk("I wrote all three tips, as asked.")),
        // The comparing model: which models are loaded, then its answer.
        ("application/json", r#"{"models":[]}"#.to_string()),
        (J, final_chunk("{\"missing\": [\"two of the three tips\"]}")),
        (
            J,
            tool_chunk(
                "write_file",
                serde_json::json!({"path":"tips.md","content":"# Tips\n1. Rest\n2. Eat\n3. Walk"}),
            ),
        ),
        (J, final_chunk("Now all three tips are there.")),
        ("application/json", r#"{"models":[]}"#.to_string()),
        (J, final_chunk("{\"missing\": []}")),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let (mut store, env, task) = writing_task("tips", "Write three tips in tips.md");
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let sent = seen.lock().unwrap().clone();
    assert!(sent[3].contains("Write three tips") && sent[3].contains("1. Rest"));
    assert!(
        !sent[3].contains("I wrote all three tips"),
        "the comparing model never sees what the worker said"
    );
    assert!(sent[4].contains("two of the three tips"));
    let r = shown(&store, report.run_id);
    assert!(r.docs[0].compared && r.docs[0].fine(), "{r:?}");
}

#[tokio::test]
async fn a_page_that_stays_broken_hands_the_task_back_once() {
    if forge_core::browser::find_browser(None).is_none() {
        return; // no browser on this machine
    }
    const J: &str = "application/x-ndjson";
    let bad = "<!doctype html><meta name=\"viewport\" content=\"width=device-width\"><h1>Shop</h1><script>start()</script>";
    let tries = || {
        vec![
            (J, final_chunk("The page is done.")),
            (J, final_chunk("Fixed.")),
            (J, final_chunk("Fixed now.")),
        ]
    };
    let mut script = vec![(
        J,
        tool_chunk(
            "write_file",
            serde_json::json!({"path":"shop.html","content":bad}),
        ),
    )];
    script.extend(tries());
    script.push((
        J,
        tool_chunk(
            "write_file",
            serde_json::json!({"path":"shop.html","content":bad}),
        ),
    ));
    script.extend(tries());
    let (url, seen) = scripted_server(script).await;
    let client = backend("local", BackendKind::Ollama, &url);
    let (mut store, env, task) = writing_task("shop", "Build a shop page");
    let mut outcomes = Vec::new();
    for _ in 0..2 {
        let report = run_task(
            &mut store,
            &env,
            &client,
            task.id,
            &RunOptions::new("m"),
            &mut Unattended(|_: &str| {}),
        )
        .await
        .unwrap();
        let r = shown(&store, report.run_id);
        assert!(
            r.pages[0].broken[0].contains("start is not defined"),
            "{r:?}"
        );
        assert_eq!(r.pages[0].shots.len(), 4);
        outcomes.push(report.outcome);
    }
    assert!(
        matches!(&outcomes[0], Outcome::HandedBack(w) if w.contains("start is not defined")),
        "{outcomes:?}"
    );
    // The same fault on the next try is left to the person, with a note.
    assert_eq!(outcomes[1], Outcome::Done);
    assert!(store
        .list_notes(task.id)
        .unwrap()
        .iter()
        .any(|n| n.body.starts_with("Still the same after another try.")));
    assert!(seen.lock().unwrap()[2].contains("phone's width"));
}

#[tokio::test]
async fn a_finished_answer_stands_when_the_server_fails_on_the_fix() {
    const J: &str = "application/x-ndjson";
    let note = || {
        (
            J,
            tool_chunk(
                "write_file",
                serde_json::json!({"path":"notes.log","content":"The tui sings at dawn, and again at dusk."}),
            ),
        )
    };
    let read = (
        J,
        tool_chunk("read_document", serde_json::json!({"path":"notes.log"})),
    );
    let made_up = (
        J,
        final_chunk("It says “the tui sings all night long in every season”."),
    );
    // The server is gone when Forge asks for the fix.
    let (url, _) = scripted_server(vec![note(), read.clone(), made_up.clone()]).await;
    let client = backend("local", BackendKind::Ollama, &url);
    let (mut store, env, task) = writing_task("stands", "What do my notes say?");
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    assert!(report.output.contains("all night long"));
    let r = shown(&store, report.run_id);
    assert!(!r.sources.quotes[0].found, "what is wrong still shows");

    // Gone once the model has begun on the fix: the run failed.
    let (url, _) = scripted_server(vec![note(), read, made_up, note()]).await;
    let client = backend("local", BackendKind::Ollama, &url);
    let (mut store, env, task) = writing_task("half-way", "What do my notes say?");
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert!(matches!(report.outcome, Outcome::Failed(_)), "{report:?}");
}

#[tokio::test]
async fn a_model_keeps_a_reminder_and_only_when_asked_to() {
    const J: &str = "application/x-ndjson";
    let (url, seen) = scripted_server(vec![
        (
            J,
            tool_chunk(
                "remind_me",
                serde_json::json!({"note": "check the tests", "when": "this task finishes"}),
            ),
        ),
        (
            J,
            final_chunk("Written. I'll remind you to check the tests."),
        ),
        (J, final_chunk("Written.")),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let (mut store, env, task) = writing_task(
        "remind",
        "Write a haiku, and when you're done remind me to check the tests",
    );
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let requests = seen.lock().unwrap().clone();
    assert!(requests[0].contains("\"remind_me\""), "offered");
    assert!(requests[1].contains("Kept. Forge will show the person"));
    let waiting = store.waiting_notes("waiting").unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(
        waiting[0].when,
        forge_core::moments::When::Task { id: task.id }
    );
    // It is shown once the task has ended, and that is all.
    let up = forge_core::moments::bring_up_due(&store, chrono::Utc::now()).unwrap();
    assert_eq!(up.len(), 1);
    assert_eq!(store.list_tasks(None).unwrap().len(), 1);

    // An ask that says nothing of the sort isn't offered it up front.
    let other = store
        .add_task(&NewTask {
            project: task.project.clone(),
            title: "Write a haiku about rain".into(),
            profile: task.profile.clone(),
            ..Default::default()
        })
        .unwrap();
    run_task(
        &mut store,
        &env,
        &client,
        other.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    let requests = seen.lock().unwrap().clone();
    assert!(
        !requests[2].contains("\"name\":\"remind_me\""),
        "{}",
        requests[2]
    );
}

const EMAIL: &str = "From: Ann <ann@example.com>\r\nTo: you@example.com\r\nSubject: Poster order\r\n\r\nThree A2 posters, matte, by Friday.\r\n";

#[tokio::test]
async fn attached_files_and_marks_reach_a_model_that_cannot_open_them() {
    let (url, seen) = scripted_server(vec![(
        "application/x-ndjson",
        final_chunk("The total is right."),
    )])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("attached");
    let mut store = Store::open_in_memory().unwrap();
    // No profile: it may not open files, and it can't see.
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Check the order against the invoice".into(),
            ..Default::default()
        })
        .unwrap();
    let mail = env.data_dir.join("order.eml");
    std::fs::write(&mail, EMAIL).unwrap();
    let snips = env.data_dir.join("snips");
    std::fs::create_dir_all(&snips).unwrap();
    let picture = snips.join("snip-20261224-090000.png");
    // Not a whole picture: what you marked is passed on all the same.
    std::fs::write(&picture, b"\x89PNG\r\n\x1a\n").unwrap();
    let mark = forge_core::marks::Mark {
        x: 0.7,
        y: 0.8,
        w: 0.2,
        h: 0.1,
        note: "Is this total right?".into(),
    };
    forge_core::marks::keep(&picture, "", vec![mark]).unwrap();
    for file in [&mail, &picture] {
        store
            .add_note(task.id, "you", "attachment", &file.to_string_lossy())
            .unwrap();
    }
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let asked = seen.lock().unwrap()[0].clone();
    for said in [
        "its text follows below",
        "Three A2 posters, matte, by Friday.",
        "1 (bottom right, around 80% across and 85% down): Is this total right?",
    ] {
        assert!(asked.contains(said), "{said}: {asked}");
    }
    assert!(!asked.contains("read_document"), "{asked}");
}

#[tokio::test]
async fn a_file_attached_to_your_answer_reaches_the_run_that_carries_on() {
    let (url, seen) = scripted_server(vec![
        (
            "application/x-ndjson",
            tool_chunk(
                "hand_back",
                serde_json::json!({"reason":"Which order is it?","kind":"needs_you"}),
            ),
        ),
        (
            "application/x-ndjson",
            tool_chunk("date_time", serde_json::json!({})),
        ),
        ("application/x-ndjson", final_chunk("Three posters, then.")),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("attached-later");
    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Sort out the order".into(),
            profile: Some("read-only".into()),
            ..Default::default()
        })
        .unwrap();
    let run = |from: Option<i64>| {
        let mut o = RunOptions::new("m");
        o.resume_from = from.map(|r| (r, None));
        o
    };
    let first = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &run(None),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert!(matches!(first.outcome, Outcome::Waiting(_)), "{first:?}");
    let mail = env.data_dir.join("order.eml");
    std::fs::write(&mail, EMAIL).unwrap();
    store
        .add_note(task.id, "you", "attachment", &mail.to_string_lossy())
        .unwrap();
    store
        .add_note(task.id, "you", "answer", "This one")
        .unwrap();
    let second = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &run(Some(first.run_id)),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(second.outcome, Outcome::Done, "{second:?}");
    let asked = seen.lock().unwrap().clone();
    assert!(!asked[0].contains("Three A2 posters"));
    // Given once, and still there on the turns after.
    for later in &asked[1..] {
        assert_eq!(
            later.matches("Three A2 posters, matte").count(),
            1,
            "{later}"
        );
        assert_eq!(later.matches("The person attached:").count(), 1);
    }
}

/// A check that fails the first `fails` times it runs, then passes.
#[cfg(unix)]
fn fails_then_passes(fails: u32) -> String {
    format!("n=$(cat .runs 2>/dev/null || echo 0); n=$((n+1)); echo $n > .runs; [ $n -gt {fails} ]")
}

#[cfg(unix)]
#[tokio::test]
async fn a_check_that_passes_when_run_alone_counts_as_flaky() {
    // The in-run check and the final check fail; run alone three more
    // times it passes, so it counts as passed and is listed as flaky.
    let (url, _seen) = scripted_server(vec![
        ("application/x-ndjson", final_chunk("Done")),
        (
            "application/x-ndjson",
            final_chunk("It was failing before."),
        ),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("flaky");
    let project_dir = temp_dir("flaky-project");
    let mut store = Store::open_in_memory().unwrap();
    store
        .set_project(
            "p",
            Some(&project_dir.to_string_lossy()),
            Some(&fails_then_passes(2)),
        )
        .unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Tidy it".into(),
            profile: Some("read-only".into()),
            ..Default::default()
        })
        .unwrap();
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(report.outcome, Outcome::Done, "{report:?}");
    let c = report.check.unwrap();
    assert!(c.passed);
    assert!(c.output.contains("passed 3 times in a row"), "{}", c.output);
    assert_eq!(
        std::fs::read_to_string(project_dir.join(".runs"))
            .unwrap()
            .trim(),
        "5"
    );
    let flaky = forge_core::checks::rerun::list(&store).unwrap();
    assert_eq!(flaky.len(), 1);
    assert_eq!(flaky[0].project, "p");
    let notes = store.list_notes(task.id).unwrap();
    assert!(notes.iter().any(|n| n.body.contains("counts as passed")));
}

#[cfg(unix)]
#[tokio::test]
async fn a_check_that_fails_again_alone_is_handed_back_as_real() {
    let (url, _seen) = scripted_server(vec![
        ("application/x-ndjson", final_chunk("Done")),
        (
            "application/x-ndjson",
            final_chunk("It was failing before."),
        ),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("real-red");
    let project_dir = temp_dir("real-red-project");
    let mut store = Store::open_in_memory().unwrap();
    // Passes only on the fourth run: the second rerun still fails.
    store
        .set_project(
            "p",
            Some(&project_dir.to_string_lossy()),
            Some(&fails_then_passes(3)),
        )
        .unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Tidy it".into(),
            profile: Some("read-only".into()),
            ..Default::default()
        })
        .unwrap();
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    let Outcome::HandedBack(why) = &report.outcome else {
        panic!("{report:?}");
    };
    assert!(
        why.contains("passed 0 of 1") || why.contains("failure is real"),
        "{why}"
    );
    assert!(forge_core::checks::rerun::list(&store).unwrap().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn a_step_that_drops_tests_is_handed_back_once() {
    // The check passes with one test and fails with the two there were
    // before: the old tests are run on the new code and counted.
    let new_tests = "def test_a():\n    assert True\n";
    let (url, _seen) = scripted_server(vec![
        (
            "application/x-ndjson",
            tool_chunk(
                "write_file",
                serde_json::json!({"path":"tests/test_a.py","content":new_tests}),
            ),
        ),
        (
            "application/x-ndjson",
            final_chunk("Done, the check passes."),
        ),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("kept");
    let project_dir = temp_dir("kept-project");
    std::fs::create_dir_all(project_dir.join("tests")).unwrap();
    std::fs::write(
        project_dir.join("tests/test_a.py"),
        "def test_a():\n    assert True\n\ndef test_b():\n    assert slow()\n",
    )
    .unwrap();
    let mut store = Store::open_in_memory().unwrap();
    store
        .set_project(
            "p",
            Some(&project_dir.to_string_lossy()),
            Some("test $(grep -c 'def test' tests/test_a.py) -le 1"),
        )
        .unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Make the check pass".into(),
            profile: Some("coder".into()),
            ..Default::default()
        })
        .unwrap();
    let report = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    let Outcome::HandedBack(why) = &report.outcome else {
        panic!("{report:?}");
    };
    assert!(why.contains(forge_core::checks::kept::MARK), "{why}");
    assert!(why.contains("2 before this step, 1 now"), "{why}");
    assert!(why.contains("test_b"), "{why}");
    assert!(
        why.contains("The check fails with the tests as they were"),
        "{why}"
    );
    // The step's own file is back in place.
    assert_eq!(
        std::fs::read_to_string(project_dir.join("tests/test_a.py")).unwrap(),
        new_tests
    );
    assert!(!project_dir.join(".forge/kept-backup").exists());
    let events = store.list_events(report.run_id).unwrap();
    let kept = events
        .iter()
        .find(|e| e.kind == forge_core::checks::kept::EVENT)
        .expect("the finding is kept");
    assert_eq!(kept.data["tests_before"], 2);
    assert_eq!(kept.data["old_check"]["passed"], false);
}

#[tokio::test]
async fn every_reviewer_point_gets_an_answer() {
    let reply = |text: &str| {
        format!(
            "{}",
            serde_json::json!({"message":{"role":"assistant","content":text},"done":true})
        )
    };
    let (url, seen) = scripted_server(vec![
        ("application/x-ndjson", final_chunk("Here is the summary.")),
        (
            "application/json",
            reply(r#"{"verdict":"hand_back","reasons":["Totals are in USD","No source for the 2025 figure"],"unmet":[]}"#),
        ),
        (
            "application/x-ndjson",
            final_chunk("Here is the summary in NZD.\n\n## Reviewer's points\n1. fixed: totals now in NZD\n"),
        ),
        (
            "application/json",
            reply(r#"{"verdict":"accept","reasons":["fine"],"unmet":[]}"#),
        ),
    ])
    .await;
    let client = backend("local", BackendKind::Ollama, &url);
    let mut env = Env::ephemeral();
    env.data_dir = temp_dir("points");
    let mut store = Store::open_in_memory().unwrap();
    let task = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Sum up the costs".into(),
            reviewer: Some("r".into()),
            ..Default::default()
        })
        .unwrap();
    let first = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    let Outcome::HandedBack(why) = &first.outcome else {
        panic!("{first:?}");
    };
    assert!(why.contains("1. Totals are in USD"), "{why}");
    assert!(why.contains("2. No source for the 2025 figure"), "{why}");
    let second = run_task(
        &mut store,
        &env,
        &client,
        task.id,
        &RunOptions::new("m"),
        &mut Unattended(|_: &str| {}),
    )
    .await
    .unwrap();
    assert_eq!(second.outcome, Outcome::Done, "{second:?}");
    let points = forge_core::findings::load(&store, task.id).unwrap();
    assert_eq!(points[0].answer.as_ref().unwrap().counts, "fixed");
    assert_eq!(
        points[1].answer.as_ref().unwrap().why.as_deref(),
        Some("not answered")
    );
    let notes = store.list_notes(task.id).unwrap();
    assert!(notes
        .iter()
        .any(|n| n.body == "Reviewer's points: 1 fixed, 1 still open."));
    let requests = seen.lock().unwrap().clone();
    assert!(
        requests[2].contains("Reviewer's points"),
        "the next try is told how to answer"
    );
    assert!(requests[3].contains("Your earlier points and the answers"));
}
