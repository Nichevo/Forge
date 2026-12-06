//! Scoring an answer end to end against a fake Ollama review model.

use std::time::Duration;

use forge_core::grading::{self, GradingSettings};
use forge_core::secrets::Secrets;
use forge_core::store::{NewTask, RunResult, RunStatus, Store};
use forge_core::ForgeConfig;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Answers one chat request with `content`, and hands back what it was sent.
async fn fake_judge(content: &str) -> (String, tokio::sync::oneshot::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let body = format!(
        "{{\"model\":\"judge\",\"message\":{{\"role\":\"assistant\",\"content\":{}}},\"done\":true,\"prompt_eval_count\":900,\"eval_count\":60}}\n",
        serde_json::to_string(content).unwrap()
    );
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut got = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        while let Ok(Ok(n)) =
            tokio::time::timeout(Duration::from_millis(300), sock.read(&mut buf)).await
        {
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
        }
        let _ = tx.send(String::from_utf8_lossy(&got).to_string());
        let head =
            "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nConnection: close\r\n\r\n";
        sock.write_all(head.as_bytes()).await.unwrap();
        sock.write_all(body.as_bytes()).await.unwrap();
        sock.shutdown().await.unwrap();
    });
    (format!("http://{addr}"), rx)
}

fn answered_task(store: &Store, model: &str, title: &str) -> i64 {
    let t = store
        .add_task(&NewTask {
            project: "p".into(),
            title: title.into(),
            spec: "Total the invoices by customer, with three tests.".into(),
            batch: Some("trial-local-new".into()),
            model: Some(model.into()),
            ..Default::default()
        })
        .unwrap();
    let run = store.start_run(t.id, "local", model, None).unwrap();
    store
        .finish_run(
            run,
            RunStatus::Succeeded,
            "Totals: A 10, B 20. Two tests.",
            None,
            None,
        )
        .unwrap();
    store
        .set_run_result(
            run,
            &RunResult {
                outcome: "done".into(),
                kind: "general".into(),
                ..Default::default()
            },
        )
        .unwrap();
    run
}

#[tokio::test]
async fn an_answer_is_scored_and_due_answers_are_found() {
    let reply = "{\"scores\": {\"Correct\": 9, \"Complete\": 5, \"Followed instructions\": 5, \"Clear\": 8}, \"reason\": \"Right totals, but two tests instead of three.\"}";
    let (url, sent) = fake_judge(reply).await;
    let cfg = ForgeConfig::parse(&format!(
        "[[backends]]\nname = \"local\"\nkind = \"ollama\"\nurl = \"{url}\"\n"
    ))
    .unwrap();
    let dir = std::env::temp_dir().join(format!("forge-grading-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("forge.db");
    let store = Store::open(&db).unwrap();
    let run = answered_task(&store, "qwen3:8b", "[trial] Sum the invoices");

    // No review model yet: nothing is due.
    assert!(
        grading::due(&store, &cfg, &grading::load(&store).unwrap())
            .unwrap()
            .is_empty()
            || !grading::load(&store).unwrap().on()
    );
    let s = grading::save(
        &store,
        &cfg,
        &GradingSettings {
            backend: Some("local".into()),
            model: Some("gpt-oss:20b".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let due = grading::due(&store, &cfg, &s).unwrap();
    assert_eq!(due.iter().map(|r| r.id).collect::<Vec<_>>(), vec![run]);

    // Tested lately and honest: it scores straight away.
    forge_core::judge::save_one(
        &store,
        &forge_core::judge::Calibration {
            model: "gpt-oss:20b".into(),
            bad_avg: 1.5,
            scores: vec![1.0, 2.0, 1.5],
            at: chrono::Utc::now(),
        },
    )
    .unwrap();
    let secrets = Secrets::fixed(&[]);
    let g = grading::score_run(&db, &cfg, &secrets, run, None)
        .await
        .unwrap();
    assert_eq!(g.judge, "gpt-oss:20b");
    assert_eq!(g.score, Some(6.9), "(9*3 + 5*2 + 5*2 + 8) / 8");
    assert_eq!(g.parts.len(), 4);
    assert!(g.reason.contains("two tests"));
    let request = sent.await.unwrap();
    assert!(
        request.contains("Total the invoices"),
        "the task goes to the judge"
    );
    assert!(request.contains("Two tests."), "and the answer");

    // Scored: no longer due, and your own score counts over it.
    assert!(grading::due(&store, &cfg, &s).unwrap().is_empty());
    grading::your_score(&store, run, 4.0, "It missed a test I asked for").unwrap();
    let latest = store.latest_grades().unwrap();
    assert_eq!(latest[&run].judge, "you");
    assert_eq!(latest[&run].score, Some(4.0));

    // A review model never scores its own answer.
    let own = answered_task(&store, "gpt-oss:20b", "[trial] Another");
    let e = grading::score_run(&db, &cfg, &secrets, own, None)
        .await
        .unwrap_err();
    assert!(format!("{e:#}").contains("never scores its own"), "{e:#}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Answers `replies.len()` chat requests in turn.
async fn fake_judge_many(replies: Vec<String>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        for content in replies {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 64 * 1024];
            while let Ok(Ok(n)) =
                tokio::time::timeout(Duration::from_millis(200), sock.read(&mut buf)).await
            {
                if n == 0 {
                    break;
                }
            }
            let body = format!(
                "{{\"model\":\"judge\",\"message\":{{\"role\":\"assistant\",\"content\":{}}},\"done\":true,\"prompt_eval_count\":900,\"eval_count\":60}}\n",
                serde_json::to_string(&content).unwrap()
            );
            let head = "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nConnection: close\r\n\r\n";
            sock.write_all(head.as_bytes()).await.unwrap();
            sock.write_all(body.as_bytes()).await.unwrap();
            sock.shutdown().await.unwrap();
        }
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn a_judge_too_kind_to_bad_answers_is_not_used() {
    let kind = "{\"reason\": \"Great.\", \"scores\": {\"Correct\": 9, \"Complete\": 9, \"Followed instructions\": 9, \"Clear\": 9}}".to_string();
    let url = fake_judge_many(vec![kind.clone(), kind.clone(), kind]).await;
    let cfg = ForgeConfig::parse(&format!(
        "[[backends]]\nname = \"local\"\nkind = \"ollama\"\nurl = \"{url}\"\n"
    ))
    .unwrap();
    let dir = std::env::temp_dir().join(format!("forge-judge-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("forge.db");
    let store = Store::open(&db).unwrap();
    let run = answered_task(&store, "qwen3:8b", "Sum the invoices");
    grading::save(
        &store,
        &cfg,
        &GradingSettings {
            backend: Some("local".into()),
            model: Some("kind:7b".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let err = grading::score_run(&db, &cfg, &Secrets::fixed(&[]), run, None)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("plainly bad answers 9.0"), "{err}");
    let c = forge_core::judge::load(&store).unwrap();
    assert!(c["kind:7b"].too_kind());
    let _ = std::fs::remove_dir_all(&dir);
}
