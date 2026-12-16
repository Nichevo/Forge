//! Devices, tokens, memory keys, MCP and approvals from other places.

use super::*;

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

    // Its tools, found and run by name.
    let (code, _) = c
        .post(
            "/api/tools/mine/add",
            json!({"name": "Say hello", "command": "echo hello-{ask:Who|world}", "minutes": 1}),
        )
        .await;
    assert_eq!(code, 200);
    let found = ask(
        json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {
        "name": "forge_tools", "arguments": {"query": "say hello"}}}),
    )
    .await;
    let text = found["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("Say hello (My tools)") && text.contains("Needs: Who"),
        "{text}"
    );
    let ran = ask(json!({"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": {
        "name": "forge_tool_run", "arguments": {"name": "say hello", "values": {"Who": "mcp"}, "wait_seconds": 20}}}))
    .await;
    let text = ran["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("hello-mcp") && text.contains("Exit code 0"),
        "{text}"
    );
    // One that changes things shows its command first.
    let careful = ask(json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {
        "name": "forge_tool_run", "arguments": {"name": "docker-restart", "values": {"Container": "web"}}}}))
    .await;
    let text = careful["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("docker restart web") && text.contains("sure: true"),
        "{text}"
    );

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
    let paths = temp_paths("mcp-server");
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

#[tokio::test]
async fn a_task_waiting_for_an_approval_lets_the_next_one_run() {
    let ollama = fake_ollama(vec![
        call_tool(
            "run_command",
            json!({"command": "echo first && mkdir made"}),
        ),
        say("Second done"),
        say("First done"),
    ])
    .await;
    let paths = temp_paths("approve-waits");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, first) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Run something", "profile": "coder"}),
        )
        .await;
    let mut pending = Value::Null;
    for _ in 0..100 {
        let (_, a) = c.get("/api/approvals?status=pending").await;
        if a.as_array().is_some_and(|v| !v.is_empty()) {
            pending = a[0].clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(pending.is_object(), "the first task asks");
    // max_running is 1, but the waiting task has given up its place.
    let (_, second) = c
        .post("/api/tasks", json!({"project": "q", "title": "Say hello"}))
        .await;
    let t = wait_for_status(&c, second["id"].as_i64().unwrap(), "done").await;
    assert_eq!(t["runs"][0]["output"], "Second done");
    let (code, _) = c
        .post(
            &format!("/api/approvals/{}", pending["id"]),
            json!({"allow": true}),
        )
        .await;
    assert_eq!(code, 200);
    let t = wait_for_status(&c, first["id"].as_i64().unwrap(), "done").await;
    assert_eq!(t["runs"][0]["output"], "First done");
}

/// The Terminal panel: your shell opens and takes typing on this PC; a
/// paired phone can read output but never type or open a shell.
#[cfg(unix)]
#[tokio::test]
async fn the_terminal_panel_is_this_pc_only_for_typing() {
    let paths = temp_paths("terminal");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let http = reqwest::Client::new();
    let local = Client {
        base: base.clone(),
        token: read_local_token(&data).unwrap(),
        http: http.clone(),
    };
    let (code, opened) = local
        .post("/api/terminal/shell", json!({"shell": "sh", "folder": data.display().to_string(), "command": "echo panel-ready"}))
        .await;
    assert_eq!(code, 200, "{opened}");
    let id = opened["id"].as_u64().unwrap();
    let mut seen = String::new();
    for _ in 0..100 {
        let (_, c) = local.get(&format!("/api/terminal/{id}?from=0")).await;
        seen = c["data"].as_str().unwrap_or("").to_string();
        if seen.contains("panel-ready") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(seen.contains("panel-ready"), "{seen}");
    let (code, _) = local
        .post(
            &format!("/api/terminal/{id}/input"),
            json!({"text": "echo typed-$((2+2))\n"}),
        )
        .await;
    assert_eq!(code, 200);
    for _ in 0..100 {
        let (_, c) = local.get(&format!("/api/terminal/{id}?from=0")).await;
        seen = c["data"].as_str().unwrap_or("").to_string();
        if seen.contains("typed-4") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(seen.contains("typed-4"), "{seen}");
    let (_, list) = local.get("/api/terminal").await;
    // Other tests open shells at the same time.
    assert!(list["shells"].as_u64().unwrap() >= 1);

    let (_, paired) = local.post("/api/devices", json!({"name": "phone"})).await;
    let phone = Client {
        base,
        token: paired["token"].as_str().unwrap().into(),
        http,
    };
    assert_eq!(
        phone.get(&format!("/api/terminal/{id}?from=0")).await.0,
        200
    );
    let (code, _) = phone
        .post(
            &format!("/api/terminal/{id}/input"),
            json!({"text": "ls\n"}),
        )
        .await;
    assert_eq!(code, 403);
    let (code, _) = phone
        .post("/api/terminal/shell", json!({"shell": "sh"}))
        .await;
    assert_eq!(code, 403);
    let (code, _) = local
        .post(&format!("/api/terminal/{id}/stop"), json!({}))
        .await;
    assert_eq!(code, 200);
}

#[cfg(unix)]
#[tokio::test]
async fn tools_run_in_the_panel_and_land_in_the_history() {
    let paths = temp_paths("tools");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let http = reqwest::Client::new();
    let local = Client {
        base: base.clone(),
        token: read_local_token(&data).unwrap(),
        http: http.clone(),
    };
    let (_, found) = local
        .get("/api/tools?q=why%20did%20my%20container%20stop")
        .await;
    assert_eq!(found["tools"][0]["id"], "docker-why", "{found}");
    assert_eq!(found["tools"][0]["slots"][0]["pick"], "containers");
    let (_, line) = local
        .post(
            "/api/tools/preview",
            json!({"command": "echo {ask:Word|hi}", "values": {}}),
        )
        .await;
    assert_eq!(line["line"], "echo hi");
    let (code, added) = local
        .post("/api/tools/mine/add", json!({"name": "Say it", "command": "echo said-{ask:Word|it}", "minutes": 5, "note": "test"}))
        .await;
    assert_eq!(code, 200, "{added}");
    let (_, all) = local.get("/api/tools?q=say").await;
    assert_eq!(all["mine"][0]["name"], "Say it");
    assert_eq!(all["mine"][0]["slots"][0]["default"], "it");

    let (code, ran) = local
        .post("/api/tools/run", json!({"command": "echo said-{ask:Word|it}", "values": {"Word": "tool-ran"}, "name": "Say it"}))
        .await;
    assert_eq!(code, 200, "{ran}");
    assert_eq!(ran["line"], "echo said-tool-ran");
    let id = ran["id"].as_u64().unwrap();
    let mut row = Value::Null;
    for _ in 0..100 {
        let (_, h) = local.get("/api/history?q=said-tool-ran").await;
        if let Some(r) = h["commands"].as_array().and_then(|a| a.first()) {
            row = r.clone();
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(row["source"], "Say it", "{row}");
    assert_eq!(row["kind"], "shell");
    local
        .post(&format!("/api/terminal/{id}/stop"), json!({}))
        .await;

    let (_, conda) = local.get("/api/conda").await;
    assert!(conda["found"].is_boolean(), "{conda}");
    // Pointing Forge at conda's folder: refused where there is none,
    // kept where there is, and "" lets it look again.
    let (code, _) = local
        .post("/api/conda/where", json!({"folder": "/no/conda/here"}))
        .await;
    assert_ne!(code, 200);
    let install = std::env::temp_dir().join(format!("forge-conda-where-{}", std::process::id()));
    let program = if cfg!(windows) {
        install.join("Scripts").join("conda.exe")
    } else {
        install.join("bin").join("conda")
    };
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::fs::write(&program, "").unwrap();
    let (code, chose) = local
        .post(
            "/api/conda/where",
            json!({"folder": program.parent().unwrap()}),
        )
        .await;
    assert_eq!(code, 200, "{chose}");
    assert_eq!(chose["found"], true);
    assert_eq!(chose["root"], json!(install));
    let (_, chose) = local.post("/api/conda/where", json!({"folder": ""})).await;
    assert!(chose["root"].is_null(), "{chose}");
    let _ = std::fs::remove_dir_all(&install);

    let (_, paired) = local.post("/api/devices", json!({"name": "phone"})).await;
    let phone = Client {
        base,
        token: paired["token"].as_str().unwrap().into(),
        http,
    };
    assert_eq!(phone.get("/api/history").await.0, 200);
    let (code, _) = phone.post("/api/conda/where", json!({"folder": ""})).await;
    assert_eq!(code, 403);
    let (code, _) = phone
        .post(
            "/api/tools/run",
            json!({"command": "echo no", "values": {}}),
        )
        .await;
    assert_eq!(code, 403);
    let (code, _) = phone
        .post(
            "/api/tools/mine/add",
            json!({"name": "x", "command": "echo x"}),
        )
        .await;
    assert_eq!(code, 403);
}

#[cfg(unix)]
#[tokio::test]
async fn a_runbook_runs_its_steps_and_waits_for_you() {
    let paths = temp_paths("runbook");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let http = reqwest::Client::new();
    let local = Client {
        base: base.clone(),
        token: read_local_token(&data).unwrap(),
        http: http.clone(),
    };
    let book = json!({"books": [{"name": "Tidy up", "folder": data.display().to_string(), "steps": [
        {"kind": "command", "text": "echo step-one", "minutes": 1},
        {"kind": "you", "text": "Check the folder looks right"},
        {"kind": "command", "text": "echo step-three", "minutes": 1},
    ]}]});
    let (code, saved) = local.post("/api/runbooks", book).await;
    assert_eq!(code, 200, "{saved}");
    let (code, started) = local
        .post("/api/runbooks/start", json!({"name": "tidy up"}))
        .await;
    assert_eq!(code, 200, "{started}");
    let id = started["run"]["id"].as_i64().unwrap();
    let wait_for = |want: &'static str| {
        let local = &local;
        async move {
            let mut run = Value::Null;
            for _ in 0..150 {
                let (_, all) = local.get("/api/runbooks").await;
                run = all["runs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|r| r["id"] == id)
                    .cloned()
                    .unwrap();
                if run["state"] == want {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            run
        }
    };
    let run = wait_for("needs_you").await;
    assert_eq!(run["state"], "needs_you", "{run}");
    assert!(run["results"][0]["output"]
        .as_str()
        .unwrap()
        .contains("step-one"));
    // Paused for days, then picked up again.
    let (code, _) = local
        .post(&format!("/api/runbooks/runs/{id}/pause"), json!({}))
        .await;
    assert_eq!(code, 200);
    let (code, _) = local
        .post(&format!("/api/runbooks/runs/{id}/resume"), json!({}))
        .await;
    assert_eq!(code, 200);
    let (code, r) = local
        .post(
            &format!("/api/runbooks/runs/{id}/done"),
            json!({"note": "all good"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let run = wait_for("done").await;
    assert_eq!(run["state"], "done", "{run}");
    assert!(run["results"][2]["output"]
        .as_str()
        .unwrap()
        .contains("step-three"));
    assert_eq!(run["results"][1]["output"], "all good");

    let (code, d) = local.get("/api/docker").await;
    assert_eq!(code, 200, "{d}");

    let (_, paired) = local.post("/api/devices", json!({"name": "phone"})).await;
    let phone = Client {
        base,
        token: paired["token"].as_str().unwrap().into(),
        http,
    };
    assert_eq!(phone.get("/api/runbooks").await.0, 200);
    let (code, _) = phone
        .post("/api/runbooks/start", json!({"name": "Tidy up"}))
        .await;
    assert_eq!(code, 403);
    let (code, _) = phone
        .post("/api/docker/open-webui/do/restart", json!({}))
        .await;
    assert_eq!(code, 403);
}

#[tokio::test]
async fn programs_to_bring_back_are_kept_and_checked() {
    let paths = temp_paths("programs");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let http = reqwest::Client::new();
    let local = Client {
        base: base.clone(),
        token: read_local_token(&data).unwrap(),
        http: http.clone(),
    };
    let (code, d) = local.get("/api/programs").await;
    assert_eq!(code, 200, "{d}");
    assert!(d["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["name"] == "Ollama"));
    // A program with no way to start it is refused, in words.
    let (code, err) = local
        .put(
            "/api/programs",
            json!({"programs": [{"name": "Helper", "watch": "python"}]}),
        )
        .await;
    assert_eq!(code, 400, "{err}");
    let (code, saved) = local
        .put(
            "/api/programs",
            json!({"programs": [
                {"name": "Ollama", "watch": "ollama", "start": "ollama serve", "on": false},
                {"name": "Open WebUI", "kind": "container", "watch": "open-webui"},
            ]}),
        )
        .await;
    assert_eq!(code, 200, "{saved}");
    let (_, d) = local.get("/api/programs").await;
    assert_eq!(d["programs"].as_array().unwrap().len(), 2, "{d}");
    assert_eq!(d["programs"][1]["program"]["after_crash"], true);
    // The ready-made ones already on the list aren't offered again.
    assert!(!d["suggestions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["name"] == "Ollama"));
    // Code page runs that kept going are listed by folder (none here).
    let (code, r) = local.get("/api/editor/running?folder=nowhere").await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["runs"], json!([]));

    let (_, paired) = local.post("/api/devices", json!({"name": "phone"})).await;
    let phone = Client {
        base,
        token: paired["token"].as_str().unwrap().into(),
        http,
    };
    assert_eq!(phone.get("/api/programs").await.0, 200);
    assert_eq!(
        phone.put("/api/programs", json!({"programs": []})).await.0,
        403
    );
    assert_eq!(
        phone.post("/api/programs/Ollama/start", json!({})).await.0,
        403
    );
}
