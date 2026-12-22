//! Epics: planning, splitting, two minds, archive and delete.

use super::*;

#[tokio::test]
async fn a_goal_is_planned_into_an_epic_and_every_requirement_is_met() {
    let gap = json!({
        "requirements": [{"id": "R1", "text": "A list"}, {"id": "R2", "text": "A total"}],
        "tasks": [{"title": "Make the list", "spec": "Write it.", "covers": ["R1"]}]
    });
    let plan = json!({
        "requirements": [{"id": "R1", "text": "A list"}, {"id": "R2", "text": "A total"}],
        "tasks": [
            {"title": "Make the list", "spec": "Write it.", "covers": ["R1"]},
            {"title": "Add the total", "spec": "Sum it.", "role": "", "covers": ["R2"]}
        ]
    });
    let ollama = fake_ollama(vec![
        say(&gap.to_string()),
        say(&plan.to_string()),
        say("The list is written."),
        say("The total is 12."),
        say(r#"{"met": ["R1", "R2"], "unmet": []}"#),
        say(&json!({
            "questions": [{"q": "Which shop?", "assume": "The nearest one"}],
            "requirements": [{"id": "R1", "text": "The shopping is bought"}],
            "tasks": [{"title": "Buy it", "spec": "Go shopping.", "role": "you", "covers": ["R1"]}]
        })
        .to_string()),
    ])
    .await;
    let paths = temp_paths("epic");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (code, started) = c
        .post(
            "/api/epics",
            json!({"goal": "A shopping list with a total", "review": false}),
        )
        .await;
    assert_eq!(code, 200, "{started}");
    let epic = started["epic"]["id"].as_i64().unwrap();
    let plan_task = started["task"]["id"].as_i64().unwrap();

    // The first plan leaves R2 uncovered, so it is handed back and redone.
    let t = wait_for_status(&c, plan_task, "done").await;
    assert!(
        t["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["body"].as_str().unwrap().contains("no task covers R2")),
        "{t}"
    );
    let mut e = Value::Null;
    for _ in 0..100 {
        e = c.get(&format!("/api/epics/{epic}")).await.1;
        if e["status"] == "done" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(e["status"], "done", "{e}");
    assert_eq!(e["total"], 2);
    // It was checked against each requirement before it counted as done.
    let log: Vec<&str> = e["log"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["kind"].as_str().unwrap())
        .collect();
    assert!(log.contains(&"check") && log.contains(&"done"), "{log:?}");
    assert!(e["requirements"]
        .as_array()
        .unwrap()
        .iter()
        .all(|r| r["met"] == true));
    // The setup card: no folder for the inbox project, so no git or branches,
    // and every task's tools are listed.
    let setup = &e["setup"];
    assert_eq!(setup["project"], "inbox", "{setup}");
    assert_eq!(setup["git"], false);
    // The inbox has no folder, so the epic got one of its own that every
    // step shares, with one container.
    assert_eq!(setup["kind"], "own", "{setup}");
    assert!(setup["folder"]
        .as_str()
        .unwrap()
        .ends_with(&format!("epic-{epic}")));
    assert_eq!(setup["container"], format!("forge-epic-{epic}"));
    let rows = setup["tasks"].as_array().unwrap();
    assert_eq!(rows.len(), 4, "{setup}");
    assert!(
        rows.iter().all(|r| r["tools"]["python"].is_string()),
        "{setup}"
    );

    let (_, list) = c.get("/api/epics").await;
    assert_eq!(list[0]["requirements_met"], 2);

    // By default the plan waits for you, with its questions.
    let (_, second) = c
        .post("/api/epics", json!({"goal": "Do the shopping"}))
        .await;
    let second = second["epic"]["id"].as_i64().unwrap();
    let mut e = Value::Null;
    for _ in 0..100 {
        e = c.get(&format!("/api/epics/{second}")).await.1;
        if e["status"] == "review" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(e["status"], "review", "{e}");
    assert_eq!(e["total"], 0);
    assert_eq!(
        e["epic"]["proposal"]["plan"]["questions"][0]["assume"],
        "The nearest one"
    );
    // It shows in the Inbox's Needs you, and on the task that planned it.
    let (_, s) = c.get("/api/status").await;
    let review = s["epic_reviews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == second)
        .cloned()
        .unwrap_or_else(|| panic!("{s}"));
    assert_eq!(
        (review["questions"].as_i64(), review["steps"].as_i64()),
        (Some(1), Some(1))
    );
    let planner = review["planner_task"].as_i64().unwrap();
    let (_, pt) = c.get(&format!("/api/tasks/{planner}")).await;
    assert_eq!(pt["epic_review"]["epic"], second, "{pt}");
    // While you look over the plan, the setup shows what each step would get.
    let planned = e["setup"]["planned"].as_array().unwrap();
    assert!(!planned.is_empty(), "{e}");
    assert!(planned[0]["tools"]["files"].is_string(), "{e}");
    // A folder that is not there is refused; the project's folder is fine.
    let (code, r) = c
        .post(
            &format!("/api/epics/{second}/space"),
            json!({"space": "/no/such/folder/here"}),
        )
        .await;
    assert_eq!(code, 400, "{r}");
    let (code, r) = c
        .post(
            &format!("/api/epics/{second}/space"),
            json!({"space": "own", "python": "data"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["epic"]["python"], "data");
    let (code, r) = c
        .post(
            &format!("/api/epics/{second}/approve"),
            json!({"answers": ["The market"], "profiles": ["read-only"]}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let step = r["tasks"][0].as_i64().unwrap();
    let (_, t) = c.get(&format!("/api/tasks/{step}")).await;
    let profile = t["task"]["profile"].clone();
    let profile = if profile.is_null() {
        t["profile"].clone()
    } else {
        profile
    };
    // A step that is yours to do keeps no freedom of its own.
    assert!(profile.is_null(), "{t}");
    // Before it starts, its freedom can be changed again.
    let (code, r) = c
        .post(
            &format!("/api/tasks/{step}/profile"),
            json!({"profile": "nope"}),
        )
        .await;
    assert_eq!(code, 400, "{r}");
    assert!(
        t["task"]["spec"]
            .as_str()
            .unwrap_or_default()
            .contains("Which shop? The market")
            || t["spec"]
                .as_str()
                .unwrap_or_default()
                .contains("Which shop? The market"),
        "{t}"
    );
    let (code, _) = c
        .post(&format!("/api/epics/{second}/approve"), json!({}))
        .await;
    assert_eq!(code, 400, "nothing is waiting any more");
    let (code, r) = c
        .post(&format!("/api/epics/{second}/stop"), json!({}))
        .await;
    assert_eq!((code, r["cancelled"].as_i64()), (200, Some(1)), "{r}");
    let (code, report) = c.get("/api/report?hours=1").await;
    assert_eq!(code, 200);
    assert!(report["markdown"]
        .as_str()
        .unwrap()
        .contains("2 of 2 requirements met"));
    let (code, prompts) = c.get("/api/prompts").await;
    assert_eq!(code, 200);
    assert!(prompts
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["name"] == "planner"));
    let (code, v) = c
        .post(
            "/api/prompts/system",
            json!({"body": "Be brief.", "note": "test"}),
        )
        .await;
    assert_eq!((code, v["version"].as_i64()), (200, Some(1)));
    let (code, e) = c
        .post(&format!("/api/tasks/{plan_task}/escalate"), json!({}))
        .await;
    assert_eq!(code, 400, "no cloud backend is set: {e}");
    assert_eq!(c.get("/api/spend").await.0, 200);

    // A plan written elsewhere comes in as a TASKS.md and waits for you.
    let md = "# Tidy the garden\n\n## Requirements\n- R1: The lawn is mown\n\n## Milestone 1: Lawn\n- [ ] Mow the lawn (covers R1) @you\n";
    let (code, r) = c
        .post(
            "/api/epics/import",
            json!({"markdown": md, "project": "home"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let imported = r["epic"]["id"].as_i64().unwrap();
    let (_, e) = c.get(&format!("/api/epics/{imported}")).await;
    assert_eq!(e["status"], "review", "{e}");
    assert_eq!(e["epic"]["goal"], "Tidy the garden");
    let (code, out) = c.get(&format!("/api/epics/{imported}/markdown")).await;
    assert_eq!(code, 200);
    let out = out["markdown"].as_str().unwrap();
    assert!(out.contains("- [ ] Mow the lawn (covers R1) @you"), "{out}");
    let (code, r) = c
        .post("/api/epics/import", json!({"markdown": "just words"}))
        .await;
    assert_eq!(code, 400, "{r}");
}

#[tokio::test]
async fn epics_can_be_archived_and_deleted() {
    let paths = temp_paths("epic-delete");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let md = "# Tidy the garden\n\n## Requirements\n- R1: The lawn is mown\n\n## Milestone 1: Lawn\n- [ ] Mow the lawn (covers R1) @you\n";
    let import = |space: &'static str| {
        let c = &c;
        async move {
            let (code, r) = c
                .post(
                    "/api/epics/import",
                    json!({"markdown": md, "project": "home", "space": space}),
                )
                .await;
            assert_eq!(code, 200, "{r}");
            let id = r["epic"]["id"].as_i64().unwrap();
            let (code, r) = c.post(&format!("/api/epics/{id}/approve"), json!({})).await;
            assert_eq!(code, 200, "{r}");
            (id, r["tasks"][0].as_i64().unwrap())
        }
    };

    // Archive: it stops and leaves the list, and comes back.
    let (a, _) = import("project").await;
    let (code, r) = c.post(&format!("/api/epics/{a}/archive"), json!({})).await;
    assert_eq!(code, 200, "{r}");
    let (_, list) = c.get("/api/epics").await;
    assert!(
        !list.as_array().unwrap().iter().any(|e| e["id"] == a),
        "{list}"
    );
    let (_, list) = c.get("/api/epics?archived=true").await;
    assert_eq!(list[0]["id"], a, "{list}");
    // Archived means stopped, never "running".
    assert_eq!(list[0]["status"], "stopped", "{list}");
    let (_, e) = c.get(&format!("/api/epics/{a}")).await;
    assert_eq!(e["epic"]["stage"], "stopped", "{e}");
    assert_eq!(e["status"], "stopped", "{e}");
    c.post(&format!("/api/epics/{a}/archive"), json!({"on": false}))
        .await;
    let (_, list) = c.get("/api/epics").await;
    assert!(
        list.as_array().unwrap().iter().any(|e| e["id"] == a),
        "{list}"
    );

    // Delete, keeping its folder: the epic and its tasks are gone.
    let (b, step) = import("own").await;
    c.post(
        &format!("/api/tasks/{step}/notes"),
        json!({"kind": "message", "body": "hello"}),
    )
    .await;
    let folder = data.join("epics").join(format!("epic-{b}"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("notes.md"), "x").unwrap();
    let (code, r) = c.post(&format!("/api/epics/{b}/delete"), json!({})).await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["tasks"], 1, "{r}");
    assert!(folder.join("notes.md").exists());
    assert_eq!(c.get(&format!("/api/epics/{b}")).await.0, 404);
    assert_eq!(c.get(&format!("/api/tasks/{step}")).await.0, 404);

    // Delete with its files: Forge's folder for it goes too.
    let (d, _) = import("own").await;
    let folder = data.join("epics").join(format!("epic-{d}"));
    std::fs::create_dir_all(&folder).unwrap();
    let (code, r) = c
        .post(
            &format!("/api/epics/{d}/delete"),
            json!({"remove_files": true}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert!(!folder.exists());
    assert_eq!(c.get(&format!("/api/epics/{a}")).await.0, 200);
}

#[tokio::test]
async fn a_step_splits_into_children_that_run_then_it_finishes_up() {
    let ollama = fake_ollama(vec![
        call_tool(
            "split_task",
            json!({"steps": [
                {"title": "Write the parser", "spec": "Read the CSV"},
                "Write the report"
            ], "reason": "two separate jobs"}),
        ),
        say("Parser written."),
        say("Report written."),
        say("Put together: the parser feeds the report."),
    ])
    .await;
    let paths = temp_paths("split");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    // Split on its own, without asking first.
    let (code, r) = c.post("/api/settings/split", json!({"mode": "auto"})).await;
    assert_eq!(code, 200, "{r}");
    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Build the CSV report"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "done").await;
    let kids = t["children"].as_array().unwrap();
    assert_eq!(kids.len(), 2, "{t}");
    assert!(kids.iter().all(|k| k["status"] == "done"), "{t}");
    assert_eq!(kids[0]["title"], "Write the parser");
    // The first run split; the last one put the parts together.
    let runs = t["runs"].as_array().unwrap();
    assert!(runs.iter().any(|r| r["outcome"] == "split"), "{t}");
    assert!(runs.iter().any(|r| r["output"]
        .as_str()
        .unwrap_or("")
        .starts_with("Put together")));
    let kid = kids[1]["id"].as_i64().unwrap();
    let (_, k) = c.get(&format!("/api/tasks/{kid}")).await;
    assert_eq!(k["parent"]["id"], id);
    assert_eq!(k["may_split"], true);

    // The activity map shows what ended.
    let (_, a) = c.get("/api/activity").await;
    assert!(a["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["name"] == "main-pc"));
    assert!(a["ended"].as_array().unwrap().iter().any(|e| e["id"] == id));

    // You can split one yourself; a done step, or one split already, is refused.
    let (_, other) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Later", "queue": false}),
        )
        .await;
    let other = other["id"].as_i64().unwrap();
    let (code, _) = c
        .post(
            &format!("/api/tasks/{other}/split"),
            json!({"steps": ["only one"]}),
        )
        .await;
    assert_eq!(code, 400);
    let (code, r) = c
        .post(
            &format!("/api/tasks/{other}/split"),
            json!({"steps": ["a", {"title": "b", "spec": "do b"}]}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["children"].as_array().unwrap().len(), 2);
    let (code, _) = c
        .post(
            &format!("/api/tasks/{other}/split"),
            json!({"steps": ["c", "d"]}),
        )
        .await;
    assert_ne!(code, 200);
    let (code, _) = c
        .post(
            &format!("/api/tasks/{id}/split"),
            json!({"steps": ["c", "d"]}),
        )
        .await;
    assert_ne!(code, 200);
}

#[tokio::test]
async fn a_split_waits_for_you_and_home_can_decide_it() {
    let ollama = fake_ollama(vec![
        call_tool(
            "queue_task",
            json!({"title": "Tidy the old reports", "spec": "Move them to an archive folder."}),
        ),
        call_tool(
            "split_task",
            json!({"steps": ["Read", {"title": "Chart", "after": [1]}, {"title": "Write", "after": [1]}], "reason": "three outputs"}),
        ),
        say("Read done."),
        say("Chart done."),
        say("Write done."),
        say("All put together."),
    ])
    .await;
    let paths = temp_paths("split-ask");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, m) = c.get("/api/settings/split").await;
    assert_eq!(m["mode"], "ask");
    let (code, _) = c
        .post("/api/settings/split", json!({"mode": "sometimes"}))
        .await;
    assert_eq!(code, 400);
    let (_, task) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Budget report"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "waiting").await;
    assert_eq!(t["proposal"]["parts"].as_array().unwrap().len(), 3, "{t}");
    assert_eq!(t["waiting"]["kind"], "split");
    assert!(t["children"].as_array().unwrap().is_empty());
    // The proposal does not show as a message in the conversation.
    assert!(!t["conversation"].to_string().contains("\"parts\""), "{t}");

    // Home sees the proposal and the suggested follow-up.
    let (_, s) = c.get("/api/status").await;
    let w = s["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == id)
        .unwrap()
        .clone();
    assert_eq!(w["proposal"]["kind"], "split", "{w}");
    let sug = s["suggested"].as_array().unwrap();
    assert_eq!(sug.len(), 1, "{s}");
    assert_eq!(sug[0]["title"], "Tidy the old reports");
    let follow = sug[0]["id"].as_i64().unwrap();
    let (code, _) = c
        .post(&format!("/api/tasks/{follow}/drop"), json!({}))
        .await;
    assert_eq!(code, 200);
    let (_, s) = c.get("/api/status").await;
    assert!(s["suggested"].as_array().unwrap().is_empty());

    // Split it, with the parts edited: two parts, the second a writer's.
    let (code, r) = c
        .post(
            &format!("/api/tasks/{id}/split-decision"),
            json!({"choice": "split", "parts": [{"title": "Read"}, {"title": "Write", "after": [1], "role": "writer"}]}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let kids = r["children"].as_array().unwrap();
    assert_eq!(kids.len(), 2);
    assert_eq!(kids[1]["role"], "writer");
    let t = wait_for_status(&c, id, "done").await;
    assert!(t["proposal"].is_null());
    assert!(t["children"]
        .as_array()
        .unwrap()
        .iter()
        .all(|k| k["status"] == "done"));
    // Deciding again on an ended task is refused.
    let (code, _) = c
        .post(
            &format!("/api/tasks/{id}/split-decision"),
            json!({"choice": "one"}),
        )
        .await;
    assert_eq!(code, 400);
}

#[tokio::test]
async fn two_minds_answer_then_merge_and_epics_lock_their_models() {
    let ollama = fake_ollama(vec![
        say("Retry the upload three times."),
        say("Check the file size first."),
        say("Check the size, then retry.\n\nWhere it came from:\n- size: mind 2\n- retry: mind 1"),
    ])
    .await;
    let paths = temp_paths("two-minds");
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
            json!({"project": "p", "title": "Why do big uploads fail?", "minds": true}),
        )
        .await;
    assert_eq!(task["minds"], 1, "{task}");
    let id = task["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "done").await;
    let minds = t["minds"].as_array().unwrap();
    assert_eq!(minds.len(), 2, "{t}");
    assert!(minds
        .iter()
        .all(|m| m["status"] == "done" && m["model"] == "m"));
    assert!(t["notes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n["body"].as_str().unwrap().contains("answers twice")));
    assert!(t["runs"][0]["output"]
        .as_str()
        .unwrap()
        .contains("Where it came from"));
    // Too late to turn it off: it has its two answers.
    let (code, _) = c
        .post(&format!("/api/tasks/{id}/minds"), json!({"on": false}))
        .await;
    assert_eq!(code, 409);

    // An epic locked to its models, local only.
    let md = "# Tidy\n\n## Requirements\n- R1: Tidy\n\n## Milestone 1: Tidy\n- [ ] Tidy up (covers R1) @you\n";
    let (code, r) = c
        .post(
            "/api/epics/import",
            json!({"markdown": md, "project": "home"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let epic = r["epic"]["id"].as_i64().unwrap();
    let (code, r) = c
        .post(
            &format!("/api/epics/{epic}/models"),
            json!({"only": [" qwen3:32b ", ""], "local_only": true}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["epic"]["models"]["only"], json!(["qwen3:32b"]));
    assert_eq!(r["epic"]["models"]["local_only"], true);
    let (code, r) = c
        .post(
            &format!("/api/epics/{epic}/models"),
            json!({"roles": {"nobody-like-this": "m"}}),
        )
        .await;
    assert_eq!(code, 400, "{r}");
    let (code, v) = c.get("/api/variety").await;
    assert_eq!(code, 200, "{v}");
    assert!(v["map"]["gaps"].as_array().unwrap().len() >= 4, "{v}");
}

#[tokio::test]
async fn a_research_pair_drafts_reviews_revises_then_finishes() {
    let ollama = fake_ollama(vec![
        say("SQLite is simpler to ship.\nComplete: 70% - no numbers yet"),
        say("1. Add query timings.\n2. Cite the docs.\nComplete: 60% - thin"),
        say("1. fixed: added timings\n2. fixed: cited\n\nSQLite ships in one file; DuckDB is faster for analytics.\nComplete: 90%"),
        say("1. Fine now.\nComplete: 88%"),
        say("SQLite for the app, DuckDB for reports.\n\nWhat changed through review:\n- timings added"),
        // Go more rounds at 95%: one more revision and review, a new answer.
        say("1. fixed: added a benchmark table\n\nThe full draft.\nComplete: 96%"),
        say("1. Good.\nComplete: 95%"),
        say("SQLite for the app, DuckDB for reports, with a benchmark.\n\nWhat changed through review:\n- benchmark"),
    ])
    .await;
    let paths = temp_paths("research-pair");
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
            json!({"project": "p", "title": "Compare SQLite and DuckDB", "pair": true,
                   "pair_threshold": 85, "pair_rounds": 3,
                   "pair_creativity": 4, "pair_toughness": 5}),
        )
        .await;
    assert_eq!(task["minds"], 3, "{task}");
    let id = task["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "done").await;
    let turns = t["pair"]["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 4, "{t}");
    let pcts: Vec<i64> = turns
        .iter()
        .map(|x| x["percent"].as_i64().unwrap())
        .collect();
    assert_eq!(pcts, vec![70, 60, 90, 88]);
    assert_eq!(turns[1]["who"], "B");
    assert_eq!(turns[0]["used"]["max_rounds"], 3, "{t}");
    assert_eq!(turns[0]["used"]["creativity"], 4, "{t}");
    assert_eq!(turns[1]["used"]["toughness"], 5, "{t}");
    // Swap the drafter on the finished pair: its next turns use it.
    let (_, r) = c
        .post(
            &format!("/api/tasks/{id}/pair-models"),
            json!({"drafter": "m2"}),
        )
        .await;
    assert_eq!(r["pair"]["drafter"], "m2", "{r}");
    assert_eq!(r["picks"]["reviewer"], Value::Null, "{r}");
    // How fast they agreed.
    let a = &t["pair"]["agreement"];
    assert_eq!(a["agreed"], true, "{a}");
    assert_eq!(a["turns_to_agree"], 4);
    assert_eq!(a["gaps"], json!([10, 2]));
    assert_eq!(a["closed_per_round"], 8.0);
    assert_eq!(t["pair"]["effective"]["max_rounds"], 3);
    assert!(t["pair"]["pair"]["finished"]
        .as_str()
        .unwrap()
        .contains("both rate it"));
    assert!(t["runs"][0]["output"]
        .as_str()
        .unwrap()
        .contains("What changed through review"));

    // One conversation: every turn in it, in order, then the final answer.
    let conv = t["conversation"].as_array().unwrap();
    let said: Vec<&str> = conv
        .iter()
        .filter(|m| m["who"] == "pair")
        .map(|m| m["label"].as_str().unwrap())
        .collect();
    assert_eq!(
        said,
        vec!["Draft", "Review 1", "Revision 1", "Review 2"],
        "{t}"
    );
    let first_turn = conv.iter().position(|m| m["who"] == "pair").unwrap();
    let answer = conv.iter().rposition(|m| m["who"] == "model").unwrap();
    assert!(first_turn < answer, "{t}");
    assert_eq!(conv[first_turn]["percent"], 70);

    // The turns are not in the task list; the pair is, once.
    let (_, list) = c.get("/api/tasks").await;
    let titles: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, vec!["Compare SQLite and DuckDB"], "{list}");
    let (_, all) = c.get("/api/tasks?turns=true").await;
    assert_eq!(all.as_array().unwrap().len(), 5, "{all}");

    // One notice, for the pair's answer; none for its turns.
    let (_, h) = c.get("/api/notices/history").await;
    let done: Vec<&Value> = h["notices"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["title"].as_str().unwrap_or("").starts_with("Done: task"))
        .collect();
    assert_eq!(done.len(), 1, "{h}");
    assert_eq!(done[0]["title"], format!("Done: task {id}"));
    assert!(
        done[0]["body"]
            .as_str()
            .unwrap()
            .contains("Research pair: 2 reviews"),
        "{h}"
    );

    // Models › Research pairs: one run, agreed in 2 rounds.
    let (code, s) = c.get("/api/pairs/agreement").await;
    assert_eq!(code, 200, "{s}");
    assert_eq!(s["summary"]["runs"], 1, "{s}");
    assert_eq!(s["summary"]["pairs"][0]["rounds_to_agree"], 2.0, "{s}");
    assert_eq!(s["summary"]["grid"][0]["runs"], 1, "{s}");
    let (_, s) = c.get("/api/pairs/agreement?threshold=95").await;
    assert_eq!(s["summary"]["runs"], 0, "{s}");

    // Raise Agree at to 95% and go one more round: it carries on and
    // writes the answer again.
    let (code, r) = c
        .post(
            &format!("/api/tasks/{id}/pair-style"),
            json!({"creativity": 3, "toughness": 3, "threshold": 95, "max_rounds": 3}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let (code, r) = c
        .post(&format!("/api/tasks/{id}/pair-more"), json!({"extra": 1}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["max_rounds"], 3);
    let mut t = Value::Null;
    for _ in 0..200 {
        let (_, x) = c.get(&format!("/api/tasks/{id}")).await;
        if x["task"]["status"] == "done"
            && x["pair"]["pair"]["finished"].is_string()
            && x["runs"].as_array().unwrap().len() >= 2
        {
            t = x;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(!t.is_null(), "the pair did not finish its extra round");
    assert_eq!(t["pair"]["turns"].as_array().unwrap().len(), 6, "{t}");
    assert_eq!(t["pair"]["agreement"]["reviews"], 3);
    assert_eq!(t["pair"]["agreement"]["threshold"], 95);
    assert_eq!(t["pair"]["agreement"]["turns_to_agree"], 6);
    assert!(
        t["runs"][0]["output"]
            .as_str()
            .unwrap()
            .contains("benchmark"),
        "{t}"
    );
    // Asking again while it is finished works; on a task that is no pair it does not.
    let (_, other) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "x", "queue": false}),
        )
        .await;
    let (code, _) = c
        .post(&format!("/api/tasks/{}/pair-more", other["id"]), json!({}))
        .await;
    assert_eq!(code, 409);
}

#[tokio::test]
async fn an_epic_can_be_paused_resumed_and_sent_back_a_step() {
    let paths = temp_paths("epic-pause");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let md = "# Tidy the garden\n\n## Requirements\n- R1: The lawn is mown\n- R2: The beds are weeded\n\n## Milestone 1: Garden\n- [ ] Mow the lawn (covers R1) @you\n- [ ] Weed the beds (covers R2) @you\n";
    let (code, r) = c
        .post(
            "/api/epics/import",
            json!({"markdown": md, "project": "home"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    let id = r["epic"]["id"].as_i64().unwrap();
    let (code, r) = c.post(&format!("/api/epics/{id}/approve"), json!({})).await;
    assert_eq!(code, 200, "{r}");
    let first = r["tasks"][0].as_i64().unwrap();

    let (code, r) = c.post(&format!("/api/epics/{id}/pause"), json!({})).await;
    assert_eq!(code, 200, "{r}");
    let (_, e) = c.get(&format!("/api/epics/{id}")).await;
    assert_eq!(e["status"], "paused", "{e}");

    // Pressing Run on a step doesn't start it while its epic is paused.
    let (code, r) = c
        .post(&format!("/api/tasks/{first}/queue"), json!({}))
        .await;
    assert_eq!(code, 200, "{r}");
    wait_for_reason(&c, first, "its epic is paused").await;

    let (code, r) = c
        .post(
            &format!("/api/epics/{id}/back"),
            json!({"step": first, "why": "use the mulcher"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["again"].as_array().unwrap().len(), 2, "{r}");

    let (code, r) = c.post(&format!("/api/epics/{id}/resume"), json!({})).await;
    assert_eq!(code, 200, "{r}");
    let (_, e) = c.get(&format!("/api/epics/{id}")).await;
    assert_ne!(e["status"], "paused", "{e}");
    // Not paused any more, so resuming again is refused.
    let (code, _) = c.post(&format!("/api/epics/{id}/resume"), json!({})).await;
    assert_eq!(code, 400);
}
