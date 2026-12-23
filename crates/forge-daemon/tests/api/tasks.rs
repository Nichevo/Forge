//! Tasks: running, conversations, folders, git, review, pause and close.

use super::*;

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

#[tokio::test]
async fn mockups_are_kept_commented_on_and_approved() {
    let ollama = fake_ollama(vec![
        call_tool(
            "write_file",
            json!({"path": "design/settings.html", "content": "<html><head><meta name=\"viewport\" content=\"width=device-width\"></head><body><button>Save</button></body></html>"}),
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
async fn projects_keep_a_summary_a_group_and_guess_where_asks_go() {
    let ollama = fake_ollama(vec![say(
        "GROUP: Cooking\n## Key facts\n- Recipes live in recipes/\n\n## What's been learned\n- Search needs an index\n\n## Open questions\n- none yet",
    )])
    .await;
    let paths = temp_paths("project-summary");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    c.post("/api/hold", json!({"on_hold": true})).await;
    c.post("/api/projects", json!({"name": "Recipes"})).await;
    for title in ["Add recipe search", "Recipe photos in the recipe list"] {
        c.post(
            "/api/tasks",
            json!({"project": "Recipes", "title": title, "queue": false}),
        )
        .await;
    }
    let (_, t) = c
        .post(
            "/api/tasks",
            json!({"project": "inbox", "title": "recipe search is slow", "queue": false}),
        )
        .await;
    let loose = t["id"].as_i64().unwrap();

    // No summary yet; the model writes one and puts the project in a group.
    let (code, s) = c.get("/api/projects/Recipes/summary").await;
    assert_eq!(code, 200, "{s}");
    assert!(s["note"].is_null(), "{s}");
    let (code, r) = c
        .post("/api/projects/Recipes/summary/refresh", json!({}))
        .await;
    assert_eq!(code, 200, "{r}");
    let (_, s) = c.get("/api/projects/Recipes/summary").await;
    assert!(
        s["note"]["body"]
            .as_str()
            .unwrap()
            .contains("Search needs an index"),
        "{s}"
    );
    assert_eq!(s["group"], "Cooking", "{s}");

    // Your own edit is kept, and the group can be changed.
    let (code, _) = c
        .put(
            "/api/projects/Recipes/summary",
            json!({"body": "## Key facts\n- Run with make serve"}),
        )
        .await;
    assert_eq!(code, 200);
    let (_, s) = c.get("/api/projects/Recipes/summary").await;
    assert!(s["note"]["edited_at"].is_string(), "{s}");
    c.post("/api/projects/Recipes/group", json!({"group": "Home"}))
        .await;
    let (_, o) = c.get("/api/projects").await;
    let p = o["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Recipes")
        .unwrap()
        .clone();
    assert_eq!(p["group"], "Home", "{p}");

    // Asks about recipes are guessed into Recipes, and the loose one is
    // suggested a home.
    let (_, g) = c.get("/api/projects/guess?text=recipe%20search").await;
    assert_eq!(g["guesses"][0]["project"], "Recipes", "{g}");
    let (_, u) = c.get("/api/projects/unsorted").await;
    assert_eq!(u["unsorted"], 1, "{u}");
    assert_eq!(u["suggestions"][0]["task"], loose, "{u}");
    assert_eq!(u["suggestions"][0]["project"], "Recipes", "{u}");
}

#[tokio::test]
async fn notes_on_code_follow_their_lines_and_asks_are_kept() {
    let ollama = fake_ollama(vec![say(
        "```python\ndef load(name):\n    return None\n```\nIt now returns None when the file is missing.",
    )])
    .await;
    let paths = temp_paths("code-notes");
    let data = paths.data_dir.clone();
    let folder = data.join("app");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("a.py"),
        "import json\n\ndef load(name):\n    return 1\n",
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
    c.post("/api/hold", json!({"on_hold": true})).await;
    let dir = folder.to_string_lossy().to_string();
    c.post("/api/projects", json!({"name": "app", "root": dir}))
        .await;

    let (code, n) = c
        .post(
            "/api/editor/notes",
            json!({"folder": dir, "path": "a.py", "line": 3, "body": "What if the file is missing?"}),
        )
        .await;
    assert_eq!(code, 200, "{n}");
    assert_eq!(n["anchor"], "def load(name):");
    // Lines added above it on disk: the note finds its line again.
    std::fs::write(
        folder.join("a.py"),
        "import json\nimport os\n\n\ndef load(name):\n    return 1\n",
    )
    .unwrap();
    let q = format!("/api/editor/notes?folder={}&path=a.py", urlencode(&dir));
    let (_, list) = c.get(&q).await;
    assert_eq!(list["notes"][0]["line"], 5, "{list}");
    assert_eq!(list["project"], "app");

    // Fix my notes: a task's words with each note, then the notes show it.
    let (code, plan) = c
        .get(&format!(
            "/api/editor/notes/fix?folder={}&path=a.py",
            urlencode(&dir)
        ))
        .await;
    assert_eq!(code, 200, "{plan}");
    assert_eq!(plan["project"], "app");
    assert!(
        plan["spec"].as_str().unwrap().contains("`a.py` line 5"),
        "{plan}"
    );
    let (_, t) = c
        .post(
            "/api/tasks",
            json!({"project": "app", "title": plan["title"], "spec": plan["spec"], "queue": false}),
        )
        .await;
    c.post(
        "/api/editor/notes/hand",
        json!({"ids": plan["ids"], "task": t["id"]}),
    )
    .await;
    let (_, list) = c.get(&q).await;
    assert_eq!(list["notes"][0]["task_id"], t["id"], "{list}");
    // That note is taken, so there's nothing left to hand over.
    let (code, _) = c
        .get(&format!(
            "/api/editor/notes/fix?folder={}&path=a.py",
            urlencode(&dir)
        ))
        .await;
    assert_eq!(code, 400);

    // A Ctrl+K ask is kept with what became of it.
    let (code, r) = c
        .post(
            "/api/editor/ask",
            json!({"folder": dir, "path": "a.py", "text": "def load(name):\n    return 1\n",
                   "selection": "def load(name):\n    return 1\n", "first_line": 5, "last_line": 6, "kind": "fix"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let id = r["ask_id"].as_i64().unwrap();
    c.post(
        &format!("/api/editor/asks/{id}"),
        json!({"outcome": "kept"}),
    )
    .await;
    let (_, asks) = c
        .get(&format!(
            "/api/editor/asks?folder={}&path=a.py",
            urlencode(&dir)
        ))
        .await;
    assert_eq!(asks["asks"][0]["outcome"], "kept", "{asks}");
    assert_eq!(asks["asks"][0]["kind"], "fix");

    let nid = list["notes"][0]["id"].as_i64().unwrap();
    let (code, _) = c.delete(&format!("/api/editor/notes/{nid}")).await;
    assert_eq!(code, 200);
    let (_, list) = c.get(&q).await;
    assert!(list["notes"].as_array().unwrap().is_empty());
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[tokio::test]
async fn tasks_go_in_the_bin_and_come_back() {
    let paths = temp_paths("bin");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    c.post("/api/hold", json!({"on_hold": true})).await;
    let mut ids = Vec::new();
    for title in ["old one", "older one"] {
        let (_, t) = c
            .post(
                "/api/tasks",
                json!({"project": "inbox", "title": title, "queue": false}),
            )
            .await;
        ids.push(t["id"].as_i64().unwrap());
    }
    let (_, q) = c
        .post(
            "/api/tasks",
            json!({"project": "inbox", "title": "queued", "queue": true}),
        )
        .await;
    let queued = q["id"].as_i64().unwrap();

    let (code, r) = c
        .post("/api/tasks/bin", json!({"ids": [ids[0], ids[1], queued]}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["binned"], json!(ids), "{r}");
    assert_eq!(r["skipped"][0]["id"], queued);
    assert!(r["skipped"][0]["why"]
        .as_str()
        .unwrap()
        .contains("cancel or pause"));

    let (_, list) = c.get("/api/tasks").await;
    let shown: Vec<i64> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_i64().unwrap())
        .collect();
    assert_eq!(shown, vec![queued]);
    let (_, bin) = c.get("/api/bin").await;
    assert_eq!(bin["tasks"].as_array().unwrap().len(), 2, "{bin}");
    let (_, one) = c.get(&format!("/api/tasks/{}", ids[0])).await;
    assert!(one["binned_at"].is_string(), "{one}");

    let (_, back) = c.post("/api/tasks/unbin", json!({"ids": [ids[0]]})).await;
    assert_eq!(back["restored"], json!([ids[0]]));
    // Running one from the bin takes it out too.
    c.post(&format!("/api/tasks/{}/queue", ids[1]), json!({}))
        .await;
    let (_, bin) = c.get("/api/bin").await;
    assert!(bin["tasks"].as_array().unwrap().is_empty(), "{bin}");
}

#[tokio::test]
async fn a_task_keeps_its_thinking_level_and_a_snip_goes_with_it() {
    let paths = temp_paths("think-snip");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base: base.clone(),
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    c.post("/api/hold", json!({"on_hold": true})).await;
    let (code, t) = c
        .post(
            "/api/tasks",
            json!({"project": "inbox", "title": "Why?", "spec": "Why?", "queue": false, "think": "low"}),
        )
        .await;
    assert_eq!(code, 200, "{t}");
    let id = t["id"].as_i64().unwrap();
    assert_eq!(c.get(&format!("/api/tasks/{id}")).await.1["think"], "low");
    let (code, r) = c
        .post(&format!("/api/tasks/{id}/think"), json!({"level": "high"}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(c.get(&format!("/api/tasks/{id}")).await.1["think"], "high");
    let (code, _) = c
        .post(&format!("/api/tasks/{id}/think"), json!({"level": "loud"}))
        .await;
    assert_eq!(code, 400);
    c.post(&format!("/api/tasks/{id}/think"), json!({"level": null}))
        .await;
    assert!(c.get(&format!("/api/tasks/{id}")).await.1["think"].is_null());

    // A snip: kept, served back, and attached to the task.
    let png = b"\x89PNG\r\n\x1a\nnot really a picture".to_vec();
    let r: Value = c
        .http
        .post(format!("{base}/api/snips"))
        .bearer_auth(&c.token)
        .body(png.clone())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let name = r["name"].as_str().unwrap().to_string();
    assert!(name.starts_with("snip-"), "{r}");
    let back = c
        .http
        .get(format!("{base}/api/snips/{name}"))
        .bearer_auth(&c.token)
        .send()
        .await
        .unwrap();
    assert_eq!(back.headers()["content-type"], "image/png");
    assert_eq!(back.bytes().await.unwrap().to_vec(), png);
    let (_, p) = c.get(&format!("/api/snips/{name}/path")).await;
    assert_eq!(p["path"], r["path"]);
    let not_a_picture = c
        .http
        .post(format!("{base}/api/snips"))
        .bearer_auth(&c.token)
        .body("hello")
        .send()
        .await
        .unwrap();
    assert_eq!(not_a_picture.status(), 400);
    let (code, _) = c.get("/api/snips/..%2Fforge.db").await;
    assert_eq!(code, 404);
    let (code, r2) = c
        .post(
            &format!("/api/tasks/{id}/notes"),
            json!({"kind": "attachment", "body": r["path"]}),
        )
        .await;
    assert_eq!(code, 200, "{r2}");
}

#[tokio::test]
async fn minimizing_to_the_tray_and_the_mini_view_are_saved_for_the_tray() {
    let paths = temp_paths("minimize");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    // As Windows does it, until you choose otherwise.
    let (_, d) = c.get("/api/window/minimize").await;
    assert_eq!(d["prefs"]["mode"], "taskbar", "{d}");
    let (_, news) = c.get("/api/notices?tray=true").await;
    assert_eq!(news["window"]["mode"], "taskbar", "{news}");

    let (code, saved) = c
        .post(
            "/api/window/minimize",
            json!({"mode": "mini", "graphs": ["cpu", "bogus", "gpu"], "summary": false,
                   "ask": true, "corner": "top-left", "on_top": false}),
        )
        .await;
    assert_eq!(code, 200, "{saved}");
    assert_eq!(saved["prefs"]["graphs"], json!(["gpu", "cpu"]));
    let (_, news) = c.get("/api/notices?tray=true").await;
    assert_eq!(news["window"]["mode"], "mini");
    assert_eq!(news["window"]["corner"], "top-left");
    assert_eq!(news["window"]["on_top"], false);
    assert_eq!(news["window"]["width"], 340);

    // Show it now: the tray (and only the tray) gets the ask, once.
    let (code, _) = c.post("/api/window/mini", json!({"open": true})).await;
    assert_eq!(code, 200);
    let (_, window) = c.get("/api/notices").await;
    assert_eq!(window["tray_ask"], Value::Null);
    let (_, news) = c.get("/api/notices?tray=true").await;
    assert_eq!(news["tray_ask"], "open_mini", "{news}");
    let (_, news) = c.get("/api/notices?tray=true").await;
    assert_eq!(news["tray_ask"], Value::Null);
}
