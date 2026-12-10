//! Questions a task asks you, and what happens with or without an answer.

use super::*;

#[tokio::test]
async fn running_again_without_an_answer_carries_on_with_an_assumption() {
    let ollama = fake_ollama(vec![
        call_tool("ask_human", json!({"question": "Which country?"})),
        say("Assuming New Zealand: the holiday is on 25 December."),
    ])
    .await;
    let paths = temp_paths("noanswer");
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
            json!({"project": "p", "title": "When is Christmas?"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "waiting").await;
    // The run that asked is "waiting", not just "succeeded".
    assert_eq!(t["runs"][0]["outcome"], "waiting", "{t}");
    assert_eq!(t["waiting"]["kind"], "question");

    // Run again with no answer: it does not stop at once with nothing done.
    let (code, _) = c.post(&format!("/api/tasks/{id}/queue"), json!({})).await;
    assert_eq!(code, 200);
    let t = wait_for_status(&c, id, "done").await;
    assert_eq!(t["runs"][0]["outcome"], "done", "{t}");
    assert!(t["runs"][0]["output"]
        .as_str()
        .unwrap()
        .starts_with("Assuming New Zealand"));
    assert!(t["notes"].as_array().unwrap().iter().any(
        |n| n["author"] == "forge" && n["body"].as_str().unwrap().contains("without an answer")
    ));
}

#[tokio::test]
async fn questions_come_with_answers_to_pick_and_a_recommended_one() {
    let ollama = fake_ollama(vec![
        call_tool(
            "ask_human",
            json!({"intro": "Two things decide how it works.", "questions": [
                {"question": "Remove deleted photos from the backup?", "why": "Mirror or safety net.",
                 "options": [{"answer": "Keep them 30 days", "leads_to": "Mistakes can be undone for a month."},
                             {"answer": "Remove them", "leads_to": "An exact mirror."}],
                 "recommended": 0, "recommended_why": "mistakes can be undone"},
                {"question": "When should it run?", "options": ["2am", "When the PC is idle"], "recommended": 1,
                 "recommended_why": "it won't slow you down"}]}),
        ),
        say("Done, keeping 30 days and running when idle."),
    ])
    .await;
    let paths = temp_paths("choices");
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
            json!({"project": "p", "title": "Back up photos"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "waiting").await;
    // The note is readable text, with the recommended answer marked.
    let q = t["notes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["kind"] == "question")
        .unwrap()["body"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        q.contains(
            "a) Keep them 30 days (recommended, mistakes can be undone): Mistakes can be undone"
        ),
        "{q}"
    );
    assert!(
        q.contains("b) When the PC is idle (recommended, it won't slow you down)"),
        "{q}"
    );
    // The conversation carries the options for the window to show.
    let ask = t["conversation"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["who"] == "ask")
        .cloned()
        .unwrap();
    assert_eq!(ask["asked"]["questions"][0]["recommended"], 0, "{ask}");
    assert_eq!(
        ask["asked"]["questions"][1]["options"][1]["answer"],
        "When the PC is idle"
    );
    assert_eq!(ask["asked"]["intro"], "Two things decide how it works.");

    // Carrying on without answering goes with the recommended answers.
    let (code, _) = c.post(&format!("/api/tasks/{id}/queue"), json!({})).await;
    assert_eq!(code, 200);
    let t = wait_for_status(&c, id, "done").await;
    let said = t["notes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["author"] == "forge")
        .unwrap()["body"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(said.contains("recommended answers"), "{said}");
    assert!(
        said.contains("2. When should it run? -> When the PC is idle"),
        "{said}"
    );
}

#[tokio::test]
async fn a_task_waiting_on_you_can_be_cancelled() {
    let ollama = fake_ollama(vec![call_tool(
        "ask_human",
        json!({"question": "Delete it another way?"}),
    )])
    .await;
    let paths = temp_paths("cancel-waiting");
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
        .post("/api/tasks", json!({"project": "p", "title": "Tidy up"}))
        .await;
    let id = task["id"].as_i64().unwrap();
    wait_for_status(&c, id, "waiting").await;
    // Saying no: it stops, and no longer waits for you.
    let (code, r) = c.post(&format!("/api/tasks/{id}/drop"), json!({})).await;
    assert_eq!(code, 200, "{r}");
    let (_, t) = c.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(t["task"]["status"], "cancelled", "{t}");
    let (_, s) = c.get("/api/status").await;
    assert!(
        !s["waiting"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["id"] == id),
        "{s}"
    );
    // Already cancelled: nothing more to do.
    let (code, _) = c.post(&format!("/api/tasks/{id}/drop"), json!({})).await;
    assert_eq!(code, 400);
}

#[tokio::test]
async fn questions_wait_for_your_answer_then_resume() {
    let ollama = fake_ollama(vec![
        call_tool("ask_human", json!({"question": "Blue or green?"})),
        say("Painted it green"),
    ])
    .await;
    let paths = temp_paths("question");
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
            json!({"project": "p", "title": "Paint the shed"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    let t = wait_for_status(&c, id, "waiting").await;
    assert!(t["notes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n["kind"] == "question" && n["body"] == "Blue or green?"));
    // The task, Home and the walkthrough all say why it waits.
    assert_eq!(t["waiting"]["kind"], "question", "{t}");
    assert!(t["waiting"]["why"]
        .as_str()
        .unwrap()
        .contains("Blue or green?"));
    let (_, s) = c.get("/api/status").await;
    assert_eq!(s["waiting"][0]["waiting"]["kind"], "question", "{s}");
    let run = t["runs"][0]["id"].as_i64().unwrap();
    let (_, w) = c.get(&format!("/api/runs/{run}/walkthrough")).await;
    let page = w.to_string();
    assert!(
        page.contains("Blue or green?") && page.contains("What to do"),
        "{page}"
    );

    let (_, r) = c
        .post(
            &format!("/api/tasks/{id}/notes"),
            json!({"kind": "answer", "body": "Green", "remember": true}),
        )
        .await;
    assert_eq!(r["requeued"], true);
    assert!(r["remembered"]["id"].is_string(), "{r}");
    let t = wait_for_status(&c, id, "done").await;
    assert_eq!(t["runs"][0]["output"], "Painted it green");
    // The next task is told the remembered answer, and where the person is.
    let run = t["runs"][0]["id"].as_i64().unwrap();
    let (_, events) = c.get(&format!("/api/runs/{run}/events")).await;
    let text = events.to_string();
    assert!(text.contains("What Forge knows about the person"), "{text}");
    assert!(text.contains("they answered: Green"), "{text}");
}

#[tokio::test]
async fn cancelling_a_task_stops_its_child_steps_too() {
    // A research pair cancelled while its turn ran kept that turn going,
    // and the GPU busy, with nothing on the list to stop.
    let ollama = fake_ollama(vec![
        call_tool("ask_human", json!({"question": "Which one?"})),
        call_tool("ask_human", json!({"question": "And this?"})),
    ])
    .await;
    let paths = temp_paths("cancel-children");
    let data = paths.data_dir.clone();
    let config =
        format!("default_model='m'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\n");
    let (base, shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (_, parent) = c
        .post("/api/tasks", json!({"project": "p", "title": "The pair"}))
        .await;
    let parent = parent["id"].as_i64().unwrap();
    wait_for_status(&c, parent, "waiting").await;
    let (_, child) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "[pair A1] its turn"}),
        )
        .await;
    let child = child["id"].as_i64().unwrap();
    wait_for_status(&c, child, "waiting").await;
    shared.store().unwrap().set_parent(child, parent).unwrap();

    let (code, r) = c
        .post(&format!("/api/tasks/{parent}/drop"), json!({}))
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["children"], 1, "{r}");
    let (_, t) = c.get(&format!("/api/tasks/{child}")).await;
    assert_eq!(t["task"]["status"], "cancelled", "{t}");
    let (_, s) = c.get("/api/status").await;
    assert!(
        !s["waiting"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["id"] == child),
        "{s}"
    );
}

/// A command only you can run: the task waits with the command on its
/// card, and your "done" (with what it printed) goes back to the model.
#[tokio::test]
async fn a_task_hands_a_command_to_you_and_carries_on() {
    let ollama = fake_ollama(vec![
        call_tool(
            "hand_to_you",
            json!({"command": "docker login ghcr.io", "why": "it asks for your password", "check": "docker info shows you signed in"}),
        ),
        say("Signed in; carrying on."),
    ])
    .await;
    let paths = temp_paths("handoff");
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
            json!({"project": "p", "title": "Publish the preview image", "profile": "builder"}),
        )
        .await;
    let id = task["id"].as_i64().unwrap();
    wait_for_status(&c, id, "waiting").await;
    let (_, s) = c.get("/api/status").await;
    let w = s["waiting"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == id)
        .cloned()
        .unwrap();
    assert_eq!(
        w["asked"]["handoff"]["command"], "docker login ghcr.io",
        "{w}"
    );
    assert_eq!(
        w["asked"]["handoff"]["check"],
        "docker info shows you signed in"
    );
    let (code, _) = c
        .post(
            &format!("/api/tasks/{id}/notes"),
            json!({"kind": "answer", "body": "I've done it\nWhat it printed:\nLogin Succeeded"}),
        )
        .await;
    assert_eq!(code, 200);
    wait_for_status(&c, id, "done").await;
}
