//! End-to-end check of the Phase 0 gate: a task runs against a (fake) Ollama
//! server, its reply streams back, and the run is stored with its stats.

use std::time::Duration;

use forge_core::ollama::OllamaClient;
use forge_core::runner::{run_task, RunOptions};
use forge_core::store::{NewTask, RunStatus, Store, TaskStatus};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Serve one HTTP request with the given status and body, then close.
async fn fake_ollama(status: &'static str, body: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        // Read the request headers and body; contents are not checked here.
        let mut buf = vec![0u8; 64 * 1024];
        let _ = tokio::time::timeout(Duration::from_millis(500), sock.read(&mut buf)).await;
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/x-ndjson\r\nConnection: close\r\n\r\n"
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
    let url = fake_ollama("200 OK", body).await;
    let client = OllamaClient::new(&url).unwrap();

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
    let report = run_task(&mut store, &client, task.id, &opts, |t| {
        streamed.push_str(t)
    })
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
    let url = fake_ollama(
        "404 Not Found",
        "{\"error\":\"model 'nope' not found\"}".to_string(),
    )
    .await;
    let client = OllamaClient::new(&url).unwrap();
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
        &client,
        task.id,
        &RunOptions::new("nope"),
        |_| {},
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
