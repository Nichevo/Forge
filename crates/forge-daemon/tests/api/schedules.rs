//! Schedules: from words, kinds, quiet hours, catch-up and starters.

use super::*;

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
async fn a_schedule_set_to_report_reads_as_news() {
    let ollama = fake_ollama(vec![say(
        "In short: one real change.\n\n\
         - NEW: **llama.cpp b13104** — a Vulkan fix. [Release](https://github.com/ggml-org/llama.cpp/releases/tag/b13104)\n\
         - NO CHANGE: **Ollama** — still v0.40.22.\n\n\
         Assumed: pre-releases count.",
    )])
    .await;
    let paths = temp_paths("sched-report");
    let data = paths.data_dir.clone();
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
            "/api/schedules",
            json!({"ask": "Find what's new for local AI models", "when": "every day at 7am", "profile": "chat"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let name = r["name"].as_str().unwrap().to_string();

    // A Task until you say; Forge only suggests, with its reason.
    let (_, list) = c.get("/api/schedules").await;
    assert_eq!(list[0]["show_as"]["report"], false, "{list}");
    assert!(list[0]["show_as"]["suggest"]
        .as_str()
        .unwrap()
        .contains("what's new"));
    let (_, reps) = c.get("/api/reports").await;
    assert_eq!(reps["reports"], json!([]));
    assert_eq!(reps["suggested"][0]["name"], name.as_str(), "{reps}");

    let (code, r) = c
        .post(
            &format!("/api/schedules/{name}/show-as"),
            json!({"as": "report"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["show_as"]["why"], "You set this schedule to Report.");

    let (_, run) = c
        .post(&format!("/api/schedules/{name}/run"), json!({}))
        .await;
    let id = run["task"].as_i64().unwrap();
    wait_for_status(&c, id, "done").await;

    // Read in Reports, not in To read; the sidebar counts it as new.
    let (_, st) = c.get("/api/status").await;
    assert_eq!(st["reports"]["count"], 1, "{}", st["reports"]);
    assert_eq!(st["reports"]["unread"], 1);
    assert!(!st["to_read"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["id"] == id));
    let (code, rep) = c.get(&format!("/api/reports/{name}")).await;
    assert_eq!(code, 200, "{rep}");
    let issue = &rep["issue"];
    assert_eq!(issue["task"], id);
    assert_eq!(issue["n"], 1);
    assert_eq!(issue["read"]["short"], "one real change.");
    assert_eq!(issue["read"]["items"][0]["title"], "llama.cpp b13104");
    assert_eq!(issue["read"]["items"][0]["links"][0]["text"], "Release");
    assert_eq!(issue["read"]["items"][1]["kind"], "same");
    assert_eq!(rep["issues"][0]["headline"], "llama.cpp b13104");

    // Opening it reads it.
    c.post("/api/inbox/read", json!({"ids": [id]})).await;
    let (_, st) = c.get("/api/status").await;
    assert_eq!(st["reports"]["unread"], 0);

    // Back to a Task: its results go back to To read.
    c.post(
        &format!("/api/schedules/{name}/show-as"),
        json!({"as": "task"}),
    )
    .await;
    let (_, st) = c.get("/api/status").await;
    assert_eq!(st["reports"]["count"], 0);
}

#[tokio::test]
async fn web_for_a_schedule_and_the_search_engine_are_yours_to_pick() {
    let ollama = fake_ollama(vec![]).await;
    let paths = temp_paths("sched-web");
    let data = paths.data_dir.clone();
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
            "/api/schedules",
            json!({"ask": "Give me a Morning Brief of the news from the last 24 hours", "when": "every weekday at 7am"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let name = r["name"].as_str().unwrap().to_string();

    // No profile set: Forge's guess, shown with its reason.
    let (_, list) = c.get("/api/schedules").await;
    let web = &list[0]["web"];
    assert_eq!(web["on"], true, "{web}");
    assert_eq!(web["profile"], "research");
    assert!(web["why"].as_str().unwrap().contains("guess"), "{web}");

    // Off, then on again: your pick, kept on the schedule.
    let (code, r) = c
        .post(&format!("/api/schedules/{name}/web"), json!({"on": false}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["web"]["on"], false);
    assert_eq!(r["web"]["profile"], "chat");
    assert_eq!(r["web"]["why"], "set on this schedule");
    let (_, r) = c
        .post(&format!("/api/schedules/{name}/web"), json!({"on": true}))
        .await;
    assert_eq!(r["web"]["on"], true);
    assert_eq!(r["web"]["profile"], "research");

    // Where it works: a new folder each run until you give it one.
    assert_eq!(
        list[0]["works"]["folder"],
        Value::Null,
        "{}",
        list[0]["works"]
    );
    assert_eq!(list[0]["works"]["commands"], "off");
    let mine = data.join("..").join("sched-web-mine");
    std::fs::create_dir_all(&mine).unwrap();
    let mine = mine.canonicalize().unwrap();
    let (code, r) = c
        .post(
            &format!("/api/schedules/{name}/folder"),
            json!({"folder": mine.to_string_lossy()}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["works"]["folder"], json!(mine.to_string_lossy()));
    assert_eq!(r["works"]["from"], "kept on this schedule");
    let (code, _) = c
        .post(
            &format!("/api/schedules/{name}/folder"),
            json!({"folder": "relative/path"}),
        )
        .await;
    assert_eq!(code, 400);
    let (_, r) = c
        .post(
            &format!("/api/schedules/{name}/folder"),
            json!({"folder": ""}),
        )
        .await;
    assert_eq!(r["works"]["folder"], Value::Null);

    // The search engine: forge.toml's until you pick one in the window.
    let (_, t) = c.get("/api/task-tools").await;
    assert_eq!(t["web_search"]["provider"], "brave", "{t}");
    assert_eq!(t["web_search"]["choices"].as_array().unwrap().len(), 3);
    let (code, r) = c
        .post("/api/web-searches/provider", json!({"provider": "browser"}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["provider"], "browser");
    let (_, t) = c.get("/api/task-tools").await;
    assert_eq!(t["web_search"]["provider"], "browser");
    let (_, h) = c.get("/api/web-searches").await;
    assert_eq!(h["provider"], "browser");
    let (code, _) = c
        .post("/api/web-searches/provider", json!({"provider": "bing"}))
        .await;
    assert_eq!(code, 400);
    let (_, r) = c
        .post("/api/web-searches/provider", json!({"provider": null}))
        .await;
    assert_eq!(r["provider"], "brave");
}
