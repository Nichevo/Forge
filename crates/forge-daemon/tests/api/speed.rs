//! Timing of the window's endpoints on a big store (run by hand, --ignored).

use super::*;
use forge_core::store::{NewTask, RunStatus};

#[tokio::test]
#[ignore]
async fn endpoint_timings() {
    let paths = temp_paths("speed");
    let data = paths.data_dir.clone();
    let real = std::env::var("REAL_DB").ok();
    if let Some(r) = &real {
        std::fs::copy(r, &paths.db).unwrap();
        let _ = std::fs::copy(format!("{r}-wal"), paths.db.with_extension("db-wal"));
        for f in [&paths.db, &paths.db.with_extension("db-wal")] {
            if let Ok(m) = std::fs::metadata(f) {
                let mut p = m.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                p.set_readonly(false);
                let _ = std::fs::set_permissions(f, p);
            }
        }
    }
    let ollama = fake_ollama(vec![]).await;
    let (base, shared) = start(
        paths,
        &format!("[[backends]]\nname=\"local\"\nkind=\"ollama\"\nurl=\"{ollama}\"\n"),
    )
    .await;
    if real.is_none() {
        let mut store = shared.store().unwrap();
        for p in 0..5 {
            store.ensure_project(&format!("p{p}")).unwrap();
        }
        let n: i64 = std::env::var("SEED")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(3000);
        for i in 0..n {
            let t = store
                .add_task(&NewTask {
                    project: format!("p{}", i % 5),
                    title: format!("task {i} with a title"),
                    spec: "do something useful ".repeat(40),
                    ..Default::default()
                })
                .unwrap();
            for _ in 0..2 {
                let r = store.start_run(t.id, "local", "qwen3:8b", None).unwrap();
                for k in 0..15 {
                    store
                        .add_event(r, "tool_call", &json!({"name":"read_file","args":{"path":format!("f{k}.rs")},"result":"x".repeat(400)}))
                        .unwrap();
                }
                let samples: Vec<forge_core::monitor::Sample> = (0..300)
                    .map(|_| forge_core::monitor::Sample {
                        taken_at: chrono::Utc::now(),
                        gpu: Some(forge_core::monitor::GpuSnapshot {
                            index: 0,
                            name: "GPU".into(),
                            vram_used_mb: 1,
                            vram_total_mb: 2,
                            util_percent: Some(90),
                            temperature_c: Some(60),
                            power_w: Some(400.0),
                        }),
                        system: forge_core::monitor::SystemSnapshot {
                            ram_used_mb: 1,
                            ram_total_mb: 2,
                            cpu_percent: 1.0,
                        },
                    })
                    .collect();
                store.add_samples(Some(r), &samples).unwrap();
                store
                    .finish_run(r, RunStatus::Succeeded, &"answer ".repeat(200), None, None)
                    .unwrap();
            }
            store.add_note(t.id, "forge", "message", "a note").unwrap();
            store
                .set_task_status(t.id, forge_core::store::TaskStatus::Done)
                .unwrap();
        }
    }
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let paths = [
        "/api/status",
        "/api/tasks",
        "/api/tasks/5",
        "/api/approvals",
        "/api/schedules/day",
        "/api/activity",
        "/api/activity/year",
        "/api/resources",
        "/api/resources/history",
        "/api/notices",
        "/api/notices/history",
        "/api/lineup",
        "/api/costs",
        "/api/noticed",
        "/api/problems",
        "/api/scores",
        "/api/grading/quality",
        "/api/tuning",
        "/api/health-report",
        "/api/models",
        "/api/feedback",
        "/api/projects",
        "/api/epics",
        "/api/spend",
        "/api/report",
        "/api/sessions",
        "/api/prompts",
        "/api/minds",
        "/api/pair",
        "/api/try",
        "/api/home",
        "/api/ai-use",
        "/api/ai-use?range=30d",
        "/api/pairs/agreement",
        "/api/bench",
        "/api/scout",
        "/api/reports",
        "/api/bin",
        "/api/projects/unsorted",
        "/api/oldchats",
        "/api/history",
        "/api/tools",
        "/api/tools/mine",
        "/api/timetable",
        "/api/runbooks",
        "/api/programs",
        "/api/important",
        "/api/schedules",
        "/api/schedules/upcoming?days=2",
        "/api/web-searches",
        "/api/terminal",
        "/api/events",
        "/api/editor/places",
        "/api/memory",
        "/api/connections",
        "/api/variety",
        "/api/grading",
        "/api/models/installed",
        "/api/command-rules",
        "/api/diagnostics",
        "/api/docs",
    ];
    for p in paths {
        let _ = c.get(p).await;
        let t = std::time::Instant::now();
        let mut code = 0;
        for _ in 0..5 {
            code = c.get(p).await.0;
        }
        eprintln!(
            "TIMING {:>8.1} ms  {code} {p}",
            t.elapsed().as_secs_f64() * 1000.0 / 5.0
        );
    }
}
