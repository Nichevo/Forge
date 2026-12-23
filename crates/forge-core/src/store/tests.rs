use super::*;
use crate::monitor::{GpuSnapshot, SystemSnapshot};

fn sample(vram: u64, ram: u64) -> Sample {
    Sample {
        taken_at: Utc::now(),
        gpu: Some(GpuSnapshot {
            index: 0,
            name: "Test GPU".into(),
            vram_used_mb: vram,
            vram_total_mb: 32_000,
            util_percent: Some(50),
            temperature_c: Some(60),
            power_w: Some(300.0),
        }),
        system: SystemSnapshot {
            ram_used_mb: ram,
            ram_total_mb: 96_000,
            cpu_percent: 10.0,
        },
    }
}

#[test]
fn tasks_round_trip() {
    let store = Store::open_in_memory().unwrap();
    let t = store
        .add_task(&NewTask {
            project: "forge".into(),
            title: "Write a haiku".into(),
            spec: "About GPUs".into(),
            kind: Some("docs".into()),
            model: Some("qwen3:8b".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(t.status, TaskStatus::Ready);
    assert_eq!(t.project, "forge");

    store
        .add_task(&NewTask {
            project: "other".into(),
            title: "x".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(store.list_tasks(None).unwrap().len(), 2);
    assert_eq!(store.list_tasks(Some("forge")).unwrap().len(), 1);

    store
        .set_task_status(t.id, TaskStatus::NeedsReview)
        .unwrap();
    assert_eq!(
        store.get_task(t.id).unwrap().unwrap().status,
        TaskStatus::NeedsReview
    );
    assert!(store.set_task_status(999, TaskStatus::Done).is_err());
}

#[test]
fn empty_titles_are_rejected() {
    let store = Store::open_in_memory().unwrap();
    assert!(store
        .add_task(&NewTask {
            project: "p".into(),
            title: "  ".into(),
            ..Default::default()
        })
        .is_err());
}

#[test]
fn runs_count_attempts_and_store_stats() {
    let mut store = Store::open_in_memory().unwrap();
    let t = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "t".into(),
            ..Default::default()
        })
        .unwrap();

    let r1 = store.start_run(t.id, "local", "m", Some(8192)).unwrap();
    store
        .finish_run(r1, RunStatus::Failed, "", Some("boom"), None)
        .unwrap();
    let r2 = store.start_run(t.id, "office-pc", "m", None).unwrap();
    let stats = ChatStats {
        completion_tokens: 100,
        eval_ns: 2_000_000_000,
        load_ns: 1_500_000_000,
        ..Default::default()
    };
    store
        .finish_run(r2, RunStatus::Succeeded, "hello", None, Some(&stats))
        .unwrap();
    store
        .add_samples(Some(r2), &[sample(10_000, 30_000), sample(20_000, 31_000)])
        .unwrap();

    let runs = store.list_runs(Some(t.id)).unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].attempt, 2);
    assert_eq!(runs[0].backend.as_deref(), Some("office-pc"));
    assert_eq!(runs[0].status, RunStatus::Succeeded);
    assert_eq!(runs[0].tokens_per_second, Some(50.0));
    assert_eq!(runs[0].load_ms, Some(1500));
    assert_eq!(runs[1].error.as_deref(), Some("boom"));

    let summary = store.resource_summary(r2).unwrap();
    assert_eq!(summary.samples, 2);
    assert_eq!(summary.peak_vram_mb, Some(20_000));
    assert_eq!(summary.peak_ram_mb, 31_000);
}

#[test]
fn old_pc_readings_go_and_runs_keep_their_power() {
    let mut store = Store::open_in_memory().unwrap();
    let t = store
        .add_task(&NewTask {
            project: "forge".into(),
            title: "t".into(),
            ..Default::default()
        })
        .unwrap();
    let r = store.start_run(t.id, "local", "m", None).unwrap();
    let mut old: Vec<Sample> = (0..6_000).map(|_| sample(1, 1)).collect();
    for s in &mut old {
        s.taken_at = Utc::now() - chrono::Duration::days(200);
    }
    store.add_samples(Some(r), &old).unwrap();
    store.add_samples(Some(r), &[sample(2, 2)]).unwrap();
    let gone = store
        .prune_samples(Utc::now() - chrono::Duration::days(180))
        .unwrap();
    assert_eq!(gone, 6_000, "removed in batches until none are left");
    assert_eq!(store.resource_summary(r).unwrap().samples, 1);
    let power: Option<f64> = store
        .conn
        .query_row("SELECT avg_power_w FROM runs WHERE id = ?1", [r], |x| {
            x.get(0)
        })
        .unwrap();
    assert_eq!(power, Some(300.0), "the run's average power stays");
}

#[test]
fn upgrades_a_version_1_database() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(MIGRATION_1).unwrap();
    conn.pragma_update(None, "user_version", 1).unwrap();
    conn.execute(
        "INSERT INTO projects (name, created_at) VALUES ('p', '2026-11-28T00:00:00+00:00')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO tasks (project_id, title, created_at, updated_at)
         VALUES (1, 'old task', '2026-11-28T00:00:00+00:00', '2026-11-28T00:00:00+00:00')",
        [],
    )
    .unwrap();
    let store = Store::init(conn).unwrap();
    let t = &store.list_tasks(None).unwrap()[0];
    assert_eq!(t.title, "old task");
    assert_eq!(t.backend, None);
}

#[test]
fn events_rebuild_the_conversation() {
    use crate::chat::ChatMessage;
    let store = Store::open_in_memory().unwrap();
    let t = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "t".into(),
            ..Default::default()
        })
        .unwrap();
    let run = store.start_run(t.id, "local", "m", None).unwrap();
    let m1 = ChatMessage::system("sys");
    let m2 = ChatMessage::user("do it");
    let s1 = store
        .add_event(run, "message", &serde_json::to_value(&m1).unwrap())
        .unwrap();
    let s2 = store
        .add_event(run, "message", &serde_json::to_value(&m2).unwrap())
        .unwrap();
    store
        .add_event(run, "decision", &serde_json::json!({"allow": true}))
        .unwrap();
    store
        .add_event(
            run,
            "message",
            &serde_json::to_value(ChatMessage::assistant("done", vec![])).unwrap(),
        )
        .unwrap();
    assert_eq!((s1, s2), (1, 2));
    assert_eq!(store.messages_until(run, Some(2)).unwrap(), vec![m1, m2]);
    assert_eq!(store.messages_until(run, None).unwrap().len(), 3);
    assert_eq!(store.list_events(run).unwrap().len(), 4);
}

#[test]
fn schedules_can_be_changed_in_place() {
    let s = Store::open_in_memory().unwrap();
    s.add_schedule(
        "daily",
        "0 8 * * *",
        &TaskTemplate {
            project: "inbox".into(),
            title: "placeholder".into(),
            spec: "placeholder".into(),
            ..Default::default()
        },
    )
    .unwrap();
    s.update_schedule(
        "daily",
        &crate::schedule::Change {
            cron: Some("30 9 * * *".into()),
            ask: Some("Ask a new question\nthen log it".into()),
            paused: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let all = s.list_schedules().unwrap();
    assert_eq!(all.len(), 1, "changed, not added");
    assert_eq!(all[0].cron, "30 9 * * *");
    assert_eq!(all[0].template.title, "Ask a new question");
    assert_eq!(all[0].template.spec, "Ask a new question\nthen log it");
    assert_eq!(all[0].template.project, "inbox");
    assert!(!all[0].enabled);
    assert!(s
        .update_schedule("nope", &crate::schedule::Change::default())
        .is_err());
}

#[test]
fn approvals_keep_their_details() {
    let store = Store::open_in_memory().unwrap();
    let t = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "t".into(),
            ..Default::default()
        })
        .unwrap();
    let mut d = crate::explain::details(
        &[crate::permissions::Action::Run("dir /b *.py".into())],
        std::path::Path::new("/w"),
        crate::explain::Undo::None,
    );
    d.why = "To find the scripts.".into();
    let a = store
        .create_approval(
            t.id,
            None,
            "run `dir /b *.py`",
            "commands ask first",
            Some(&d),
        )
        .unwrap();
    assert_eq!(store.get_approval(a).unwrap().unwrap().details, Some(d));
}

#[test]
fn notes_approvals_schedules_and_devices() {
    let store = Store::open_in_memory().unwrap();
    let t = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "t".into(),
            queued: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(t.status, TaskStatus::Queued);
    assert_eq!(
        store.tasks_with_status(TaskStatus::Queued).unwrap().len(),
        1
    );

    store
        .add_note(t.id, "you", "correction", "use British spelling")
        .unwrap();
    assert_eq!(store.list_notes(t.id).unwrap()[0].kind, "correction");
    assert!(store.add_note(999, "you", "message", "x").is_err());
    assert_eq!(store.add_handback(t.id).unwrap(), 1);

    let a = store
        .create_approval(t.id, None, "run `rm -rf x`", "destructive", None)
        .unwrap();
    assert!(store.get_approval(a).unwrap().unwrap().details.is_none());
    assert_eq!(
        store
            .list_approvals(Some(ApprovalStatus::Pending))
            .unwrap()
            .len(),
        1
    );
    let decided = store
        .decide_approval(a, false, "phone", Some("no"))
        .unwrap();
    assert_eq!(decided.status, ApprovalStatus::Denied);
    assert!(
        store.decide_approval(a, true, "phone", None).is_err(),
        "decided only once"
    );

    let tpl = TaskTemplate {
        project: "p".into(),
        title: "nightly".into(),
        ..Default::default()
    };
    store.add_schedule("nightly", "0 2 * * *", &tpl).unwrap();
    assert!(store.add_schedule("bad", "not cron", &tpl).is_err());
    assert_eq!(store.list_schedules().unwrap()[0].template.title, "nightly");
    store.set_schedule_enabled("nightly", false).unwrap();
    assert!(!store.list_schedules().unwrap()[0].enabled);

    store.add_device("phone", "hash1", "remote").unwrap();
    assert_eq!(
        store.device_for_token("hash1").unwrap().unwrap().name,
        "phone"
    );
    store.revoke_device("phone").unwrap();
    assert!(store.device_for_token("hash1").unwrap().is_none());
    store
        .set_project("p", Some("/tmp/p"), Some("cargo test"))
        .unwrap();
    assert_eq!(
        store
            .get_project("p")
            .unwrap()
            .unwrap()
            .check_cmd
            .as_deref(),
        Some("cargo test")
    );
}

#[test]
fn reopening_keeps_data() {
    let dir = std::env::temp_dir().join(format!("forge-store-test-{}", std::process::id()));
    let path = dir.join("forge.db");
    {
        let store = Store::open(&path).unwrap();
        store
            .add_task(&NewTask {
                project: "p".into(),
                title: "keep me".into(),
                ..Default::default()
            })
            .unwrap();
    }
    let store = Store::open(&path).unwrap();
    assert_eq!(store.list_tasks(None).unwrap()[0].title, "keep me");
    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn schedule_runs_and_tool_scores_are_kept() {
    use crate::schedule_plan::{Kind, Outcome, Plan};
    let store = Store::open_in_memory().unwrap();
    let plan = Plan {
        kind: Kind::Rounds,
        ..Default::default()
    };
    let tpl = TaskTemplate {
        project: "inbox".into(),
        title: "Fix it".into(),
        spec: "Fix it".into(),
        ..Default::default()
    };
    // A loop needs no timetable.
    let id = store.add_schedule_with("fix-it", "", &tpl, &plan).unwrap();
    assert!(store
        .add_schedule_with("bad", "", &tpl, &Plan::default())
        .is_err());
    let task = store
        .add_task(&NewTask {
            project: "inbox".into(),
            title: "Fix it".into(),
            ..Default::default()
        })
        .unwrap();
    let run = store
        .add_schedule_run(id, Some(task.id), 1, "round", Outcome::Running, "")
        .unwrap();
    let (s, r) = store.schedule_run_for_task(task.id).unwrap().unwrap();
    assert_eq!(
        (s.name.as_str(), s.plan.kind, r.id),
        ("fix-it", Kind::Rounds, run)
    );
    assert!(r.ended_at.is_none());
    store
        .finish_schedule_run(run, Outcome::NotYet, "2 tests fail", Some(6.5), "m")
        .unwrap();
    let runs = store.schedule_runs(id, 10).unwrap();
    assert_eq!(runs[0].outcome, "not_yet");
    assert_eq!(runs[0].score, Some(6.5));
    assert!(runs[0].ended_at.is_some());

    store
        .add_tool_score("m", "kind", true, Some(task.id), "task", "rounds")
        .unwrap();
    store
        .add_tool_score("m", "practice", false, None, "practice", "watch-release")
        .unwrap();
    let scores = store
        .tool_scores_since(Utc::now() - chrono::Duration::days(1))
        .unwrap();
    assert_eq!(scores.len(), 2);
    assert!(scores.iter().any(|s| s.metric == "practice" && !s.ok));

    store.delete_schedule("fix-it").unwrap();
    assert!(store.schedule_runs(id, 10).unwrap().is_empty());
}

#[test]
fn opening_a_new_database_from_many_threads_at_once_migrates_it_once() {
    for round in 0..5 {
        let dir =
            std::env::temp_dir().join(format!("forge-migrate-race-{}-{round}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("forge.db");
        let gate = std::sync::Arc::new(std::sync::Barrier::new(8));
        let opened: Vec<_> = (0..8)
            .map(|_| {
                let (gate, path) = (gate.clone(), path.clone());
                std::thread::spawn(move || {
                    gate.wait();
                    Store::open(&path).map(|_| ()).map_err(|e| format!("{e:#}"))
                })
            })
            .collect();
        for t in opened {
            t.join().unwrap().unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        // Windows keeps an open database's files locked.
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn repeated_problems_fold_into_one_until_seen() {
    use crate::problems::{Level, NewProblem};
    let store = Store::open_in_memory().unwrap();
    let p = || NewProblem::new(Level::Warning, "service", "did not shut down cleanly");
    let a = store.add_problem(&p()).unwrap();
    // Logged long ago still counts as the same one while unseen.
    store
        .conn
        .execute("UPDATE problems SET first_at = '2026-01-01T00:00:00Z', last_at = '2026-01-01T00:00:00Z'", [])
        .unwrap();
    assert_eq!(store.add_problem(&p()).unwrap(), a);
    // Rows from older versions, one per repeat, are folded on start.
    store
        .conn
        .execute(
            "INSERT INTO problems (first_at, last_at, level, source, task_id, run_id, summary, detail, context)
             VALUES ('2025-12-01T00:00:00Z', '2025-12-01T00:00:00Z', 'warning', 'service', NULL, NULL, 'did not shut down cleanly', '', '{}')",
            [],
        )
        .unwrap();
    assert_eq!(store.merge_repeat_problems().unwrap(), 1);
    let list = store.list_problems(10, false).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].count, 3);
    assert_eq!(list[0].first_at.format("%Y-%m").to_string(), "2025-12");
    store.mark_problems_seen().unwrap();
    assert_ne!(store.add_problem(&p()).unwrap(), a);
}

#[test]
fn notifications_are_kept_with_what_you_said() {
    let store = Store::open_in_memory().unwrap();
    let a = store
        .add_notice("Done: task 1", "t", "done", "task-done", "#/tasks/1", true)
        .unwrap();
    let b = store
        .add_notice("Bench round finished", "b", "info", "bench", "", false)
        .unwrap();
    assert!(b > a);
    assert_eq!(store.latest_notice_id().unwrap(), b);
    store.notice_feedback(a, Some("not_needed"), None).unwrap();
    store
        .notice_feedback(b, Some("unclear"), Some("which round?"))
        .unwrap();
    let recent = store.recent_notices(10).unwrap();
    assert_eq!(recent[0].id, b);
    assert_eq!(recent[0].feedback_note.as_deref(), Some("which round?"));
    assert!(!recent[0].popped);
    let counts = store
        .notice_counts(Utc::now() - chrono::Duration::days(1))
        .unwrap();
    assert!(counts.contains(&("task-done".to_string(), 1, 1, 1, 0)));
    assert!(store.notice_feedback(999, None, None).is_err());
    store.count_page("health").unwrap();
    store.count_page("health").unwrap();
    assert_eq!(
        store
            .page_use_since(Utc::now() - chrono::Duration::days(1))
            .unwrap(),
        vec![("health".to_string(), 2)]
    );
}

#[test]
fn the_command_history_keeps_and_finds_commands() {
    let store = Store::open_in_memory().unwrap();
    let mut c = CommandRecord {
        id: 0,
        live_key: "k1".into(),
        started_at: Utc::now(),
        ended_at: None,
        kind: "task".into(),
        task_id: Some(7),
        epic_id: None,
        command: "cargo test".into(),
        source: String::new(),
        place: "/work".into(),
        contained: false,
        exit_code: None,
        last_line: String::new(),
        tail: String::new(),
    };
    store.keep_command(&c).unwrap();
    c.ended_at = Some(Utc::now());
    c.exit_code = Some(1);
    c.last_line = "1 failed".into();
    store.keep_command(&c).unwrap();
    let mine = CommandRecord {
        live_key: "k2".into(),
        kind: "background".into(),
        task_id: None,
        command: "docker logs open-webui".into(),
        source: "A container's last lines".into(),
        ..c.clone()
    };
    store.keep_command(&mine).unwrap();
    let all = store
        .command_history(&HistoryQuery {
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].command, "docker logs open-webui");
    assert_eq!(all[1].exit_code, Some(1));
    let tasks = store
        .command_history(&HistoryQuery {
            who: "tasks".into(),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(tasks.len(), 1);
    let found = store
        .command_history(&HistoryQuery {
            text: "container".into(),
            limit: 10,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].source, "A container's last lines");
    assert_eq!(
        store.command_record(found[0].id).unwrap().unwrap(),
        found[0]
    );
}

#[test]
fn a_binned_task_leaves_the_lists_and_comes_back_or_goes_for_good() {
    let store = Store::open_in_memory().unwrap();
    let t = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "old ask".into(),
            ..Default::default()
        })
        .unwrap();
    let run = store.start_run(t.id, "local", "m", None).unwrap();
    store
        .add_event(run, "text", &serde_json::json!({"t": "x"}))
        .unwrap();
    store.add_note(t.id, "you", "message", "hi").unwrap();
    store.set_task_status(t.id, TaskStatus::Queued).unwrap();
    assert!(store.bin_task(t.id).unwrap());
    assert!(store.list_tasks(None).unwrap().is_empty());
    assert!(store
        .tasks_with_status(TaskStatus::Queued)
        .unwrap()
        .is_empty());
    assert!(store.binned_at(t.id).unwrap().is_some());
    assert_eq!(store.binned_tasks().unwrap()[0].task.id, t.id);
    assert!(store.unbin_task(t.id).unwrap());
    assert_eq!(store.list_tasks(None).unwrap().len(), 1);

    store.bin_task(t.id).unwrap();
    // Not old enough yet.
    assert!(store.empty_bin_older_than(BIN_DAYS).unwrap().is_empty());
    assert_eq!(store.empty_bin_older_than(-1).unwrap(), vec![t.id]);
    assert!(store.get_task(t.id).unwrap().is_none());
    assert!(store.binned_tasks().unwrap().is_empty());
}

#[test]
fn runs_since_names_each_runs_project_for_the_year_calendar() {
    let store = Store::open_in_memory().unwrap();
    let t = store
        .add_task(&NewTask {
            project: "shop".into(),
            title: "Export".into(),
            ..Default::default()
        })
        .unwrap();
    let r = store.start_run(t.id, "local", "qwen3:8b", None).unwrap();
    store
        .finish_run(r, RunStatus::Succeeded, "done", None, None)
        .unwrap();
    let runs = store
        .runs_since(Utc::now() - chrono::Duration::days(1))
        .unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].0, t.id);
    assert_eq!(runs[0].1, "shop");
}

#[test]
fn a_broken_query_is_told_apart_from_a_missing_row() {
    let store = Store::open_in_memory().unwrap();
    let bad = store
        .conn
        .query_row("SELECT nope FROM tasks", [], |r| r.get::<_, i64>(0))
        .map_err(anyhow::Error::from)
        .unwrap_err();
    assert!(is_query_fault(&bad), "{bad:#}");
    let none = store
        .conn
        .query_row("SELECT id FROM tasks WHERE id = -1", [], |r| {
            r.get::<_, i64>(0)
        })
        .map_err(anyhow::Error::from)
        .unwrap_err();
    assert!(!is_query_fault(&none));
}

#[test]
fn runs_on_the_cpu_are_marked_and_kept_out_of_the_scorecards() {
    let store = Store::open_in_memory().unwrap();
    let t = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "t".into(),
            ..Default::default()
        })
        .unwrap();
    let done = RunResult {
        outcome: "done".into(),
        kind: "research".into(),
        ..Default::default()
    };
    let r1 = store.start_run(t.id, "local", "m", None).unwrap();
    store.set_run_result(r1, &done).unwrap();
    let r2 = store.start_run(t.id, "local", "m", None).unwrap();
    store.set_run_result(r2, &done).unwrap();
    let other = store.start_run(t.id, "office-pc", "m", None).unwrap();
    store.set_run_result(other, &done).unwrap();
    // Ollama ran without the card from a minute ago until now.
    let from = Utc::now() - chrono::Duration::minutes(1);
    store
        .conn
        .execute(
            "UPDATE runs SET started_at = ?1 WHERE id = ?2",
            params![(from - chrono::Duration::hours(1)).to_rfc3339(), r1],
        )
        .unwrap();
    let n = store
        .mark_run_placement(&["local".into()], from, None, "cpu")
        .unwrap();
    assert_eq!(n, 1, "only the local run inside the stretch");
    let cpu = store.cpu_runs().unwrap();
    assert_eq!(cpu.len(), 1);
    assert_eq!(
        (cpu[0].model.as_str(), cpu[0].runs, cpu[0].done),
        ("m", 1, 1)
    );
    let scores = store.scorecards(None).unwrap();
    let local = scores.iter().find(|s| s.backend == "local").unwrap();
    assert_eq!(local.runs, 1, "the CPU run doesn't count");
    // Marked runs stay as they are.
    assert_eq!(
        store
            .mark_run_placement(&["local".into()], from, None, "gpu")
            .unwrap(),
        0
    );
}
