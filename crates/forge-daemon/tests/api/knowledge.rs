//! Doc packs and Noticed.

use super::*;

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

    let (_, found) = c.get("/api/docs/search?q=left%20merge").await;
    let hits = &found["hits"];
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

    // This service's own background look may be running: wait for it.
    let mut r = Value::Null;
    for _ in 0..600 {
        r = c.post("/api/noticed/look", json!({})).await.1;
        if r["started"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(r["started"], true, "{r}");
    // Up to a minute: on a busy Windows runner the look (every source,
    // with the other tests' services running) took longer than 10 s.
    let mut page = Value::Null;
    for _ in 0..600 {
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
async fn old_chats_come_in_once_and_move_between_projects() {
    let paths = temp_paths("oldchats");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let export = json!([
        {"uuid": "a1", "name": "Pandas groupby", "created_at": "2025-03-01T10:00:00Z",
         "chat_messages": [
            {"sender": "human", "text": "How do I group rows by month in pandas?"},
            {"sender": "assistant", "text": "Use df.groupby(df.date.dt.to_period('M'))."}
         ]},
        {"uuid": "a2", "name": "Empty", "chat_messages": []}
    ]);
    let upload = |body: Vec<u8>| {
        c.http
            .post(format!("{}/api/oldchats/upload", c.base))
            .bearer_auth(&c.token)
            .body(body)
            .send()
    };
    let bytes = serde_json::to_vec(&export).unwrap();
    let r: Value = upload(bytes.clone()).await.unwrap().json().await.unwrap();
    assert_eq!(r["found"], 1, "{r}");
    assert_eq!(r["added"], 1, "{r}");
    let r: Value = upload(bytes).await.unwrap().json().await.unwrap();
    assert_eq!(r["already"], 1, "a chat brought in twice is kept once: {r}");
    let bad = upload(b"not a chat".to_vec()).await.unwrap();
    assert_eq!(bad.status().as_u16(), 400);

    let (_, list) = c.get("/api/oldchats").await;
    let chats = list["chats"].as_array().unwrap();
    assert_eq!(chats.len(), 1);
    assert_eq!(chats[0]["project"], "inbox");
    assert_eq!(chats[0]["source"], "claude");
    let id = chats[0]["id"].as_i64().unwrap();

    let (_, one) = c.get(&format!("/api/oldchats/{id}")).await;
    assert!(one["body"].as_str().unwrap().contains("to_period"), "{one}");

    c.post("/api/projects", json!({"name": "data"})).await;
    let (code, m) = c
        .post(
            &format!("/api/oldchats/{id}/project"),
            json!({"project": "data"}),
        )
        .await;
    assert_eq!(code, 200, "{m}");
    let (_, inbox) = c.get("/api/oldchats?project=inbox").await;
    assert_eq!(inbox["chats"].as_array().unwrap().len(), 0);
    let (_, moved) = c.get("/api/oldchats?project=data").await;
    assert_eq!(moved["chats"].as_array().unwrap().len(), 1);

    let (_, gone) = c.delete(&format!("/api/oldchats/{id}")).await;
    assert_eq!(gone["removed"], true);
    let (code, _) = c.get(&format!("/api/oldchats/{id}")).await;
    assert_eq!(code, 404);
}
