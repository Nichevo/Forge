//! The service itself: updates, second copies, use over time, logs, changelog.

use super::*;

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

#[tokio::test]
async fn whats_wrong_looks_into_a_problem_and_never_counts_unchecked_as_fine() {
    let paths = temp_paths("whats-wrong");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (code, page) = c.get("/api/pc/trouble").await;
    assert_eq!(code, 200, "{page}");
    assert!(page["problems"].as_array().unwrap().len() >= 12);
    assert_eq!(page["parts"].as_array().unwrap().len(), 12);
    assert!(page["last"].is_null());
    // By your words, typo and all.
    let (code, r) = c
        .post(
            "/api/pc/trouble/run",
            json!({"text": "my printr is offline"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["diagnosis"]["problem"], "printer", "{r}");
    if !cfg!(windows) {
        // Off Windows the PowerShell checks can't run: Couldn't check, not fine.
        assert!(
            r["diagnosis"]["checks"]
                .as_array()
                .unwrap()
                .iter()
                .all(|c| c["state"] == "unknown"),
            "{r}"
        );
        assert!(!r["diagnosis"]["unknown"].as_array().unwrap().is_empty());
        let (_, f) = c
            .post("/api/pc/trouble/fix", json!({"key": "printer:stuck"}))
            .await;
        assert_eq!(f["ok"], false, "{f}");
    }
    let (_, page) = c.get("/api/pc/trouble").await;
    assert_eq!(page["last"]["problem"], "printer");
    assert!(page["problems"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["id"] == "printer" && !p["last"].is_null()));
    // Words that match nothing, with no model to ask.
    let (code, r) = c.post("/api/pc/trouble/run", json!({"text": "zzqx"})).await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["matched"], false);
    let (code, r) = c.get("/api/pc/code?q=0x80070005%20and%20Code%2043").await;
    assert_eq!(code, 200);
    assert_eq!(r["codes"][0]["name"], "E_ACCESSDENIED", "{r}");
    assert_eq!(r["codes"][1]["code"], "Code 43");
    let (code, r) = c.get("/api/pc/trouble/report").await;
    assert_eq!(code, 200);
    let md = r["markdown"].as_str().unwrap();
    assert!(
        md.starts_with("# PC report") && md.contains("Printer offline"),
        "{md}"
    );
    let (code, r) = c.post("/api/pc/trouble/report", json!({})).await;
    assert_eq!(code, 200, "{r}");
    assert!(std::path::Path::new(r["path"].as_str().unwrap()).is_file());
    let (_, r) = c.post("/api/pc/trouble/clear", json!({"id": 999})).await;
    assert_eq!(r["ok"], false);
    // Only links in Forge's own last result open; a key it doesn't have is refused.
    let (code, _) = c
        .post("/api/pc/trouble/open", json!({"key": "cmd /c calc"}))
        .await;
    assert_eq!(code, 400);
}
