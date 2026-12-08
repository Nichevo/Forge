//! Models: placement, downloads, prompt trials, the bench and the scout.

use super::*;

#[tokio::test]
async fn automatic_placement_uses_the_second_pc_when_the_first_is_busy() {
    let main = fake_ollama(vec![say("Done on the main PC")]).await;
    let second = fake_ollama(vec![say("Done on the second PC")]).await;
    let paths = temp_paths("placement");
    let data = paths.data_dir.clone();
    let config = format!(
        "default_model='m'\n[limits]\nmax_running=2\nmin_free_disk_mb=0\n\
         [placement]\nauto=true\n\
         [[backends]]\nname='main-pc'\nkind='ollama'\nurl='{main}'\n\
         [[backends]]\nname='pc-2080'\nkind='ollama'\nurl='{second}'\n"
    );
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    // Queue two tasks while on hold, then let them both go at once.
    c.post("/api/hold", json!({"on_hold": true})).await;
    let mut ids = Vec::new();
    for title in ["First", "Second"] {
        let (_, t) = c
            .post("/api/tasks", json!({"project": "p", "title": title}))
            .await;
        ids.push(t["id"].as_i64().unwrap());
    }
    c.post("/api/hold", json!({"on_hold": false})).await;
    let mut places = Vec::new();
    for id in ids {
        let t = wait_for_status(&c, id, "done").await;
        let run = t["runs"][0]["id"].as_i64().unwrap();
        places.push(t["runs"][0]["backend"].as_str().unwrap().to_string());
        let (_, events) = c.get(&format!("/api/runs/{run}/events")).await;
        assert!(events.to_string().contains("placed on"), "{events}");
    }
    places.sort();
    assert_eq!(places, vec!["main-pc", "pc-2080"]);
}

#[tokio::test]
async fn models_are_listed_downloaded_tried_and_removed() {
    let ollama = fake_ollama_models(vec![("small:7b", 5), ("huge:70b", 40)]).await;
    let paths = temp_paths("models");
    let data = paths.data_dir.clone();
    let config = format!(
        "default_model='small:7b'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\nvram_gb=32\nram_gb=64\n[models]\ntrials=false\n[limits]\nmin_free_disk_mb=0\n"
    );
    let (base, shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };

    let (code, r) = c.get("/api/models/installed").await;
    assert_eq!(code, 200, "{r}");
    let pc = &r["backends"][0];
    assert_eq!(pc["backend"], "main-pc");
    assert_eq!(pc["manages"], true);
    let fit = |r: &Value, name: &str| {
        r["backends"][0]["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == name)
            .map(|m| m["fit"].clone())
    };
    assert_eq!(fit(&r, "small:7b"), Some(json!("fits")));
    assert_eq!(fit(&r, "huge:70b"), Some(json!("spills")));
    let small = r["backends"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "small:7b")
        .unwrap()
        .clone();
    assert_eq!(
        small["in_use"], true,
        "the default model is never suggested"
    );
    assert_eq!(small["capabilities"], json!(["completion", "tools"]));

    // The router's pick for each kind of work, leaving out what does not fit.
    let coding = r["choice"]["main-pc"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["skill"] == "coding")
        .unwrap()
        .clone();
    assert_eq!(coding["model"], "small:7b", "{coding}");
    assert!(
        coding["why"]
            .as_str()
            .unwrap()
            .contains("starting estimate"),
        "{coding}"
    );
    // Avoid it, and nothing is left to pick; allow it again.
    let (code, a) = c
        .post(
            "/api/models/avoid",
            json!({"model": "small:7b", "avoid": true, "reason": "too slow"}),
        )
        .await;
    assert_eq!(code, 200, "{a}");
    let (_, r2) = c.get("/api/models/installed").await;
    assert_eq!(r2["avoid"]["models"][0]["reason"], "too slow", "{r2}");
    assert_eq!(r2["choice"]["main-pc"][0]["model"], Value::Null, "{r2}");
    c.post(
        "/api/models/avoid",
        json!({"model": "small:7b", "avoid": false}),
    )
    .await;
    let (_, r2) = c.get("/api/models/installed").await;
    assert_eq!(r2["avoid"]["models"], json!([]), "{r2}");
    // You can choose a task's model, or give the choice back.
    let (_, t) = c
        .post(
            "/api/tasks",
            json!({"project": "p", "title": "Fix the bug in the Python script", "queue": false}),
        )
        .await;
    let tid = t["id"].as_i64().unwrap();
    let (code, _) = c
        .post(
            &format!("/api/tasks/{tid}/model"),
            json!({"model": "huge:70b"}),
        )
        .await;
    assert_eq!(code, 200);
    let (_, t) = c.get(&format!("/api/tasks/{tid}")).await;
    assert_eq!(
        (t["task"]["model"].as_str(), t["skill"].as_str()),
        (Some("huge:70b"), Some("coding"))
    );
    c.post(&format!("/api/tasks/{tid}/model"), json!({"model": null}))
        .await;
    let (_, t) = c.get(&format!("/api/tasks/{tid}")).await;
    assert_eq!(t["task"]["model"], Value::Null);

    // Download one; the page follows its progress.
    let (_, n0) = c.get("/api/notices").await;
    let (code, _) = c
        .post(
            "/api/models/pull",
            json!({"backend": "main-pc", "model": "new:8b"}),
        )
        .await;
    assert_eq!(code, 200);
    let (code, _) = c
        .post(
            "/api/models/pull",
            json!({"backend": "main-pc", "model": "rm -rf /"}),
        )
        .await;
    assert_eq!(code, 400);
    let mut done = false;
    for _ in 0..50 {
        let (_, r) = c.get("/api/models/installed").await;
        if r["pulls"][0]["done"] == true {
            assert_eq!(r["pulls"][0]["status"], "done", "{r}");
            assert!(fit(&r, "new:8b").is_some());
            done = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(done, "the download finished");
    let (_, news) = c.get(&format!("/api/notices?after={}", n0["latest"])).await;
    assert!(news.to_string().contains("Downloaded new:8b"), "{news}");

    // Try it on a past task: the service runs the trial and says when it ends.
    let store = shared.store().unwrap();
    let past = store
        .add_task(&forge_core::store::NewTask {
            project: "p".into(),
            title: "Summarise the notes".into(),
            ..Default::default()
        })
        .unwrap();
    store.set_task_status(past.id, TaskStatus::Done).unwrap();
    let (code, t) = c
        .post(
            "/api/models/trial",
            json!({"backend": "main-pc", "model": "new:8b"}),
        )
        .await;
    assert_eq!(code, 200, "{t}");
    assert_eq!(t["queued"], 1);
    let mut tried = false;
    for _ in 0..100 {
        let (_, news) = c.get(&format!("/api/notices?after={}", n0["latest"])).await;
        if news.to_string().contains("Tried new:8b") {
            assert!(
                !news.to_string().contains("Done: task"),
                "trials do not notify per task: {news}"
            );
            tried = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (_, st) = c.get("/api/status").await;
    assert!(tried, "the trial finished: {}", st["waiting_reasons"]);
    let (_, r) = c.get("/api/models/installed").await;
    let new = r["backends"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "new:8b")
        .unwrap()
        .clone();
    assert_eq!(new["trial"]["done"], 1, "{new}");
    assert_eq!(new["runs"], 1);

    // Remove the one that does not fit.
    let (code, _) = c
        .post(
            "/api/models/remove",
            json!({"backend": "main-pc", "model": "huge:70b"}),
        )
        .await;
    assert_eq!(code, 200);
    let (_, r) = c.get("/api/models/installed").await;
    assert!(fit(&r, "huge:70b").is_none());
}

#[tokio::test]
async fn prompts_are_ab_tested_and_numbers_go_to_prometheus() {
    let paths = temp_paths("measure");
    let data = paths.data_dir.clone();
    let (base, _s) = start(paths, "").await;
    let c = Client {
        base: base.clone(),
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    c.post("/api/prompts/system", json!({"body": "Be terse."}))
        .await;
    c.post("/api/prompts/system", json!({"body": "Be very terse."}))
        .await;
    let (code, t) = c
        .post(
            "/api/prompts/system/trial",
            json!({"version": 1, "share": 30}),
        )
        .await;
    assert_eq!(code, 200, "{t}");
    let (code, _) = c
        .post("/api/prompts/system/trial", json!({"version": 2}))
        .await;
    assert_eq!(
        code, 400,
        "the version in use can't be tested against itself"
    );
    let (_, list) = c.get("/api/prompts").await;
    let sys = list
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "system")
        .unwrap();
    assert_eq!(sys["trial"]["version"], 1);
    assert_eq!(sys["trial"]["share"], 30);
    assert!(sys["trial"]["verdict"]
        .as_str()
        .unwrap()
        .starts_with("Not enough runs"));
    assert_eq!(c.delete("/api/prompts/system/trial").await.0, 200);
    let (_, list) = c.get("/api/prompts").await;
    assert!(list[0]["trial"].is_null());

    c.post("/api/tasks", json!({"project": "p", "title": "Count me"}))
        .await;
    // Metrics need a token, and come as Prometheus text.
    let r = reqwest::get(format!("{base}/metrics")).await.unwrap();
    assert_eq!(r.status().as_u16(), 401);
    let r = c
        .http
        .get(format!("{base}/metrics"))
        .bearer_auth(&c.token)
        .send()
        .await
        .unwrap();
    assert!(r.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("text/plain"));
    let text = r.text().await.unwrap();
    assert!(text.contains("# TYPE forge_tasks gauge"), "{text}");
    assert!(text.contains(",project=\"p\"} 1"), "{text}");
    assert!(text.contains("forge_approvals_pending 0"), "{text}");
    assert!(text.contains(&format!(
        "forge_info{{version=\"{}\"}} 1",
        env!("CARGO_PKG_VERSION")
    )));
    // A metrics key opens /metrics and nothing else.
    let (_, k) = c
        .post(
            "/api/memory/keys",
            json!({"name": "prometheus", "access": "metrics"}),
        )
        .await;
    let key = k["key"].as_str().unwrap().to_string();
    let with = |path: &str| c.http.get(format!("{base}{path}")).bearer_auth(&key).send();
    assert_eq!(with("/metrics").await.unwrap().status().as_u16(), 200);
    assert_eq!(with("/api/status").await.unwrap().status().as_u16(), 401);
    let r = c
        .http
        .post(format!("{base}/mcp/memory"))
        .bearer_auth(&key)
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 403);
}

#[tokio::test]
async fn the_bench_runs_a_round_and_takes_your_own_tasks() {
    let paths = temp_paths("bench");
    let data = paths.data_dir.clone();
    // Hold new tasks so the round stays queued here.
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    c.post("/api/hold", json!({"on_hold": true})).await;
    let (code, b) = c.get("/api/bench").await;
    assert_eq!(code, 200, "{b}");
    let n = b["tasks"].as_array().unwrap().len();
    assert!(n >= 12, "{b}");
    assert_eq!(b["settings"]["nightly"], true);
    assert!(b["tasks"][0]["checks"][0].is_string());

    // Turn all but one off, then run.
    for t in b["tasks"].as_array().unwrap().iter().skip(1) {
        let key = t["task"]["key"].as_str().unwrap();
        c.post(&format!("/api/bench/tasks/{key}"), json!({"active": false}))
            .await;
    }
    let (code, r) = c.post("/api/bench/run", json!({})).await;
    assert_eq!(code, 200, "{r}");
    let task = r["round"]["outcomes"][0]["task_id"].as_i64().unwrap();
    let (_, t) = c.get(&format!("/api/tasks/{task}")).await;
    assert_eq!(t["task"]["project"], "bench");
    // Queued, or waiting here as the test PC has no models.
    assert!(
        ["queued", "waiting"].contains(&t["task"]["status"].as_str().unwrap()),
        "{t}"
    );
    // One round at a time.
    let (code, _) = c.post("/api/bench/run", json!({})).await;
    assert_eq!(code, 400);
    let batch = r["round"]["batch"].as_str().unwrap().to_string();
    let (code, _) = c.post("/api/bench/stop", json!({"batch": batch})).await;
    assert_eq!(code, 200);
    let (_, b) = c.get("/api/bench").await;
    assert_eq!(b["rounds"][0]["done"], true);

    // A task of your own goes on the bench, judged by a score.
    let (_, made) = c
        .post(
            "/api/tasks",
            json!({"title": "Draft a note to the landlord", "project": "home"}),
        )
        .await;
    let id = made["id"].as_i64().or(made["task"]["id"].as_i64()).unwrap();
    let (code, r) = c.post(&format!("/api/tasks/{id}/bench"), json!({})).await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["task"]["checks"][0]["kind"], "score");
    let (_, b) = c.get("/api/bench").await;
    assert_eq!(b["tasks"].as_array().unwrap().len(), n + 1);
}

#[tokio::test]
async fn the_model_scout_keeps_only_what_you_say() {
    let paths = temp_paths("scout");
    let data = paths.data_dir.clone();
    // Trial hours that are never now, so the page always has them to wait
    // for, whatever time of day the test runs.
    let h = chrono::Timelike::hour(&chrono::Local::now());
    let config = format!(
        "[models]\ntrial_hours = \"{}-{}\"\n",
        (h + 2) % 24,
        (h + 3) % 24
    );
    let (base, shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (code, s) = c.get("/api/scout").await;
    assert_eq!(code, 200, "{s}");
    assert_eq!(s["scout"]["on"], true);
    assert_eq!(s["scout"]["every_days"], 30);
    let (code, s) = c
        .post("/api/scout", json!({"on": false, "max_gb": 500}))
        .await;
    assert_eq!(code, 200, "{s}");
    assert_eq!(s["scout"]["on"], false);
    assert_eq!(s["scout"]["max_gb"], 200.0, "kept to a sane size");

    // A tried model: keep it.
    {
        let store = shared.store().unwrap();
        forge_core::scout::start_look(
            &store,
            vec![
                {
                    let mut t = forge_core::scout::Trial::new("newmodel:8b", Some(5.0), "test");
                    t.state = "on the bench".into();
                    t
                },
                {
                    let mut t = forge_core::scout::Trial::new("later:7b", Some(4.0), "test");
                    t.state = "waiting".into();
                    t
                },
            ],
            "Trying newmodel:8b",
        )
        .unwrap();
    }
    let (code, e) = c
        .post(
            "/api/scout/decide",
            json!({"model": "newmodel:8b", "keep": true}),
        )
        .await;
    assert_eq!(code, 400, "still on the bench: {e}");

    // The page says what a waiting model waits for, and how much it downloads.
    let (_, p) = c.get("/api/scout").await;
    assert!(
        p["waiting_for"].as_str().unwrap().contains("trial hours"),
        "{p}"
    );
    assert_eq!(p["download_gb"], 4.0, "{p}");
    // Skip only works on a waiting model.
    let (code, _) = c
        .post("/api/scout/skip", json!({"model": "newmodel:8b"}))
        .await;
    assert_eq!(code, 400);
    let (code, t) = c
        .post("/api/scout/skip", json!({"model": "later:7b"}))
        .await;
    assert_eq!(code, 200, "{t}");
    assert_eq!(t["trial"]["state"], "skipped");

    forge_core::scout::update(&shared.store().unwrap(), "newmodel:8b", |t| {
        t.state = "tried".into();
        t.passed = Some(10);
        t.judged = Some(16);
    })
    .unwrap();
    // A tried model shows in the Inbox with Forge's advice until you answer.
    let (_, st) = c.get("/api/status").await;
    assert_eq!(st["scout_decide"][0]["model"], "newmodel:8b", "{st}");
    assert!(st["scout_decide"][0]["advice"].as_str().is_some(), "{st}");
    let (code, t) = c
        .post(
            "/api/scout/decide",
            json!({"model": "newmodel:8b", "keep": true}),
        )
        .await;
    assert_eq!(code, 200, "{t}");
    assert_eq!(t["trial"]["state"], "kept");
    let (_, st) = c.get("/api/status").await;
    assert_eq!(
        st["scout_decide"],
        json!([]),
        "answered: gone from the Inbox"
    );

    // A model you name waits for the night like the scout's own picks.
    let (code, t) = c
        .post(
            "/api/scout/add",
            json!({"model": "hf.co/unsloth/Big-GGUF:UD-IQ4_XS"}),
        )
        .await;
    assert_eq!(code, 200, "{t}");
    assert_eq!(t["trial"]["state"], "waiting");
    let (code, _) = c
        .post("/api/scout/add", json!({"model": "not a name"}))
        .await;
    assert_eq!(code, 400);
    let (_, s) = c.get("/api/scout").await;
    assert!(
        s["verdicts"][0].as_str().unwrap().contains("10 of 16"),
        "{s}"
    );
}

#[tokio::test]
async fn a_models_tuning_is_set_by_hand_or_tried_on_the_bench() {
    let paths = temp_paths("tuning");
    let data = paths.data_dir.clone();
    let (base, _shared) = start(paths, "").await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    c.post("/api/hold", json!({"on_hold": true})).await;
    let (code, t) = c.get("/api/tuning").await;
    assert_eq!(code, 200, "{t}");
    assert!(t["trials"].as_array().unwrap().is_empty());

    let (code, r) = c
        .post(
            "/api/tuning/set",
            json!({"model": "qwen3:8b", "sampling": "family", "keep_thinking": true}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["tuning"]["by_hand"], true);
    let (code, _) = c
        .post("/api/tuning/set", json!({"model": "qwen3:8b"}))
        .await;
    assert_eq!(code, 200);

    // A trial: one round per way of asking, queued one at a time.
    let (code, r) = c
        .post(
            "/api/tuning/trial",
            json!({"model": "qwen3:8b", "now": true}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert!(r["trial"]["variants"].as_array().unwrap().len() >= 3, "{r}");
    let (code, _) = c
        .post("/api/tuning/trial", json!({"model": "other:1b"}))
        .await;
    assert_eq!(code, 400);
    let (code, _) = c.post("/api/tuning/stop", json!({})).await;
    assert_eq!(code, 200);
    let (_, t) = c.get("/api/tuning").await;
    assert!(t["trials"][0]["finished_at"].is_string(), "{t}");
}

#[tokio::test]
async fn how_often_to_use_a_model_is_set_per_model() {
    let ollama = fake_ollama_models(vec![("small:7b", 5), ("mid:14b", 9)]).await;
    let paths = temp_paths("usage");
    let data = paths.data_dir.clone();
    let config = format!(
        "default_model='small:7b'\n[[backends]]\nname='main-pc'\nkind='ollama'\nurl='{ollama}'\nvram_gb=32\n[models]\ntrials=false\n"
    );
    let (base, _shared) = start(paths, &config).await;
    let c = Client {
        base,
        token: read_local_token(&data).unwrap(),
        http: reqwest::Client::new(),
    };
    let (code, r) = c
        .post(
            "/api/lineup/turn",
            json!({"model": "mid:14b", "usage": "lots"}),
        )
        .await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["usage"]["mid:14b"], "lots");
    // The line-up lists models once Forge has asked the PC for them.
    c.get("/api/models/installed").await;
    let (_, lu) = c.get("/api/lineup").await;
    let mid = lu["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["model"] == "mid:14b")
        .cloned()
        .unwrap();
    assert_eq!(mid["usage"], "lots");
    assert_eq!(mid["takes_turns"], true);
    // Back to normal; a word Forge doesn't know is refused.
    let (_, r) = c
        .post(
            "/api/lineup/turn",
            json!({"model": "mid:14b", "usage": "normal"}),
        )
        .await;
    assert!(r["usage"].as_object().unwrap().is_empty(), "{r}");
    let (code, _) = c
        .post(
            "/api/lineup/turn",
            json!({"model": "mid:14b", "usage": "always"}),
        )
        .await;
    assert_eq!(code, 400);
}
