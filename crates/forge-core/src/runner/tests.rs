use super::*;

#[test]
fn tasks_are_told_where_they_are_working() {
    assert_eq!(environment(&["read_file"], None, false, &[]), None);
    let with_python = environment(&["run_command", "run_python"], None, true, &[]).unwrap();
    assert!(
        with_python.contains("sees only this task's"),
        "{with_python}"
    );
    assert!(with_python.contains("system_info"), "{with_python}");
    assert!(
        with_python.contains("Never install software"),
        "{with_python}"
    );
    assert!(with_python.contains("use run_python"), "{with_python}");
    assert!(
        with_python.contains("inside this task's container"),
        "every command runs in the container: {with_python}"
    );
    assert!(!with_python.contains("cmd.exe"), "{with_python}");
    assert!(with_python.contains("Do not look for Python on the PC"));
    assert!(with_python.contains("never by their full path"));
    let reads = [(std::path::PathBuf::from("C:\\"), "/read/C".to_string())];
    let with_reads = environment(&["run_command", "run_python"], None, true, &reads).unwrap();
    assert!(with_reads.contains("C:\\ is at /read/C"), "{with_reads}");
    let shared = environment(&["run_command", "run_python"], None, false, &[]).unwrap();
    assert!(!shared.contains("inside this task's container"), "{shared}");
    assert!(shared.contains("never on the PC"), "{shared}");
    let no_python = environment(&["run_command"], None, false, &[]).unwrap();
    assert!(no_python.contains("call it as python"), "{no_python}");
    let no_docker =
        environment(&["run_command"], Some("Docker is not running"), false, &[]).unwrap();
    assert!(
        no_docker.contains("no Python container for this task (Docker is not running)"),
        "{no_docker}"
    );
    assert!(!no_docker.contains("call it as python"), "{no_docker}");
}

#[test]
fn older_steps_are_folded_but_tool_results_stay_with_their_calls() {
    let call = ToolCall {
        id: "c1".into(),
        name: "read_file".into(),
        arguments: json!({}),
    };
    let mut m = vec![ChatMessage::system("s"), ChatMessage::user("task")];
    for _ in 0..5 {
        m.push(ChatMessage::assistant("", vec![call.clone()]));
        m.push(ChatMessage::tool_result(&call, "x"));
    }
    let r = compact_range(&m).unwrap();
    assert_eq!(r.start, 2);
    assert_ne!(m[r.end].role, "tool");
    assert!(compact_range(&m[..6]).is_none(), "too short to fold");
}

#[test]
fn long_tool_results_are_shortened_but_the_task_stays() {
    // Like task 34: a few fetched web pages overflow a 16k window.
    let call = ToolCall {
        id: "c1".into(),
        name: "web_fetch".into(),
        arguments: json!({"url": "https://example.com"}),
    };
    let mut m = vec![
        ChatMessage::system("s".repeat(2_600)),
        ChatMessage::user("Task: Search the web for current encryption maths"),
    ];
    for _ in 0..4 {
        m.push(ChatMessage::assistant("", vec![call.clone()]));
        m.push(ChatMessage::tool_result(&call, "page ".repeat(4_800)));
    }
    let budget = prompt_budget(16_384);
    assert!(estimate_tokens(&m) > 16_384, "overflows before");
    let n = fit_to_window(&mut m, budget);
    assert!(n > 0);
    assert!(
        estimate_tokens(&m) <= budget * 4 / 5,
        "fits after, with room to spare"
    );
    assert_eq!(m[0].content, "s".repeat(2_600));
    assert_eq!(m[1].role, "user");
    assert!(m[1].content.contains("encryption maths"));
    assert!(m[3].content.starts_with("[Forge: shortened"));
    // Already fitting: nothing changes.
    let before = m.clone();
    assert_eq!(fit_to_window(&mut m, budget), 0);
    assert_eq!(m, before);
}

#[test]
fn fitting_stops_when_nothing_is_left_to_shorten() {
    let mut m = vec![
        ChatMessage::system("s".repeat(30_000)),
        ChatMessage::user("task"),
    ];
    assert_eq!(fit_to_window(&mut m, 100), 0);
    assert_eq!(m[0].content.len(), 30_000);
}

#[test]
fn replies_that_stop_short_are_spotted() {
    assert_eq!(visible("<think>hmm</think>\n Done."), "Done.");
    assert_eq!(visible("<think>still going"), "");
    assert!(unfinished("", true).is_some());
    assert_eq!(
        unfinished("<think>plan</think>", false),
        Some("only thought, and gave no answer")
    );
    assert!(unfinished("I found the file. Let me read it now.", true).is_some());
    assert!(unfinished("Here is what I will change:", true).is_some());
    assert!(
        unfinished("Let me read it.", false).is_none(),
        "no tools: nothing to call"
    );
    assert!(unfinished("The total is 12.", true).is_none());
    assert!(unfinished("I'll be brief: the answer is 42.", true).is_none());
}
use crate::store::NewTask;

#[test]
fn messages_carry_the_conversation() {
    let store = Store::open_in_memory().unwrap();
    let t = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Write".into(),
            spec: "A poem".into(),
            ..Default::default()
        })
        .unwrap();
    store
        .add_note(t.id, "you", "correction", "Make it rhyme")
        .unwrap();
    store
        .add_note(t.id, "you", "attachment", "https://example.com/style")
        .unwrap();
    let notes = store.list_notes(t.id).unwrap();
    let m = build_messages(
        &t,
        &notes,
        None,
        Means::default(),
        None,
        &[],
        &crate::prompts::Prompts::built_in(),
    );
    assert_eq!(m.len(), 2);
    assert!(m[1].content.contains("Make it rhyme"));
    assert!(m[1].content.contains("web page https://example.com/style"));
    assert!(!m[0].content.contains("You have tools"));
    assert!(build_messages(
        &t,
        &notes,
        Some(Path::new("/w")),
        Means {
            tools: true,
            files: true,
            sees: false,
        },
        None,
        &[],
        &crate::prompts::Prompts::built_in(),
    )[0]
    .content
    .contains("You have tools"));
}

#[test]
fn unanswered_calls_are_found() {
    let c1 = ToolCall {
        id: "1".into(),
        name: "a".into(),
        arguments: json!({}),
    };
    let c2 = ToolCall {
        id: "2".into(),
        name: "b".into(),
        arguments: json!({}),
    };
    let msgs = vec![
        ChatMessage::user("x"),
        ChatMessage::assistant("", vec![c1.clone(), c2.clone()]),
        ChatMessage::tool_result(&c1, "done"),
    ];
    assert_eq!(unanswered_calls(&msgs), vec![c2]);
}

#[test]
fn answers_follow_their_question() {
    let store = Store::open_in_memory().unwrap();
    let t = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "t".into(),
            ..Default::default()
        })
        .unwrap();
    store
        .add_note(t.id, "m", "question", "Which colour?")
        .unwrap();
    assert_eq!(
        answer_after_question(&store.list_notes(t.id).unwrap(), "Which colour?"),
        None
    );
    store.add_note(t.id, "you", "answer", "Blue").unwrap();
    assert_eq!(
        answer_after_question(&store.list_notes(t.id).unwrap(), "Which colour?").as_deref(),
        Some("The person answered: Blue")
    );
}

#[test]
fn repeated_hand_backs_go_to_the_cloud_within_the_caps() {
    let store = Store::open_in_memory().unwrap();
    let mut env = Env::ephemeral();
    env.config = ForgeConfig::parse(
        "[[backends]]\nname='local'\nkind='ollama'\nurl='http://127.0.0.1:11434'\n\
         [[backends]]\nname='claude'\nkind='anthropic'\ncloud=true\napi_key='secret:anthropic'\n\
         [cloud]\nbackend='claude'\nescalate_after_handbacks=2\n",
    )
    .unwrap();
    let task = store
        .add_task(&crate::store::NewTask {
            project: "p".into(),
            title: "Fix the build".into(),
            ..Default::default()
        })
        .unwrap();
    let back = || Outcome::HandedBack("tests fail".into());
    settle_task(&store, &env, &task, back()).unwrap();
    let t = store.get_task(task.id).unwrap().unwrap();
    assert_eq!(t.backend, None, "one hand-back stays on this PC");
    settle_task(&store, &env, &t, back()).unwrap();
    let t = store.get_task(task.id).unwrap().unwrap();
    assert_eq!(t.backend.as_deref(), Some("claude"));
    assert_eq!(t.model.as_deref(), Some("claude-opus-5-5"));
    assert_eq!(t.handbacks, 0);
    assert_eq!(t.status, TaskStatus::HandedBack);

    // With the month's cap used up, a task waits for you instead.
    store
        .add_spend(None, None, "claude", "claude-opus-5-5", 0, 0, 100.0)
        .unwrap();
    let other = store
        .add_task(&crate::store::NewTask {
            project: "p".into(),
            title: "Another".into(),
            ..Default::default()
        })
        .unwrap();
    for _ in 0..3 {
        let t = store.get_task(other.id).unwrap().unwrap();
        settle_task(&store, &env, &t, back()).unwrap();
    }
    let t = store.get_task(other.id).unwrap().unwrap();
    assert_eq!(t.backend, None);
    assert_eq!(t.status, TaskStatus::Waiting);
}

#[test]
fn the_same_hand_back_twice_is_one_note() {
    let store = Store::open_in_memory().unwrap();
    let t = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "t".into(),
            ..Default::default()
        })
        .unwrap();
    let count = |s: &Store| {
        s.list_notes(t.id)
            .unwrap()
            .iter()
            .filter(|n| n.kind == "hand-back")
            .count()
    };
    finish::note_hand_back(&store, t.id, "G: is missing").unwrap();
    finish::note_hand_back(&store, t.id, "G: is missing").unwrap();
    assert_eq!(count(&store), 1);
    store
        .add_note(t.id, "you", "answer", "Leave G: out")
        .unwrap();
    finish::note_hand_back(&store, t.id, "G: is missing").unwrap();
    assert_eq!(count(&store), 2, "a reply in between keeps both");
}

#[test]
fn a_container_that_will_not_start_says_what_to_do() {
    let ask = container_down_ask(
        "docker: invalid mount config: bind source path does not exist: /run/desktop/mnt/host/g",
    );
    assert!(ask.contains("Remove it in the epic's Setup"), "{ask}");
    let ask = container_down_ask("Docker is not running");
    assert!(ask.contains("Start Docker Desktop"), "{ask}");
}

#[test]
fn a_container_that_will_not_start_tries_again_before_asking_you() {
    let store = Store::open_in_memory().unwrap();
    let env = Env::ephemeral();
    let t = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "Local AI news".into(),
            ..Default::default()
        })
        .unwrap();
    let down =
        container_down_ask("Cannot connect to the Docker daemon. Is the docker daemon running?");
    for n in 1..=finish::CONTAINER_RETRIES {
        let out = finish::settle_task(&store, &env, &t, Outcome::Waiting(down.clone())).unwrap();
        assert!(matches!(out, Outcome::HandedBack(_)), "try {n}: {out:?}");
        let now = store.get_task(t.id).unwrap().unwrap();
        assert_eq!(now.status, TaskStatus::Queued);
        assert!(now.not_before.is_some());
    }
    // After the last try it waits for you, with the plain steps.
    let out = finish::settle_task(&store, &env, &t, Outcome::Waiting(down)).unwrap();
    assert!(matches!(out, Outcome::Waiting(_)), "{out:?}");
    assert_eq!(
        store.get_task(t.id).unwrap().unwrap().status,
        TaskStatus::Waiting
    );
    // A folder Docker can't see won't fix itself: it asks at once.
    let t2 = store
        .add_task(&NewTask {
            project: "p".into(),
            title: "t2".into(),
            ..Default::default()
        })
        .unwrap();
    let cant = container_down_ask("invalid mount config: bind source path does not exist: /g");
    let out = finish::settle_task(&store, &env, &t2, Outcome::Waiting(cant)).unwrap();
    assert!(matches!(out, Outcome::Waiting(_)), "{out:?}");
}

#[test]
fn a_fold_keeps_files_changed_and_the_checklist() {
    let dir = std::env::temp_dir().join(format!("forge-fold-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("app.py"), "print('hello')\n").unwrap();
    let call = |name: &str, path: &str| ToolCall {
        id: path.into(),
        name: name.into(),
        arguments: json!({"path": path}),
    };
    let steps = vec![
        ChatMessage::assistant(
            "",
            vec![call("write_file", "app.py"), call("read_file", "x.md")],
        ),
        ChatMessage::assistant(
            "",
            vec![
                call("replace_in_file", "README.md"),
                call("write_file", "app.py"),
            ],
        ),
    ];
    assert_eq!(files_changed(&steps), vec!["README.md", "app.py"]);
    let list =
        json!([{"text": "Write app.py", "state": "done"}, {"text": "Test it", "state": "todo"}]);
    let note = compaction_note(
        4,
        "Done so far:\n- wrote it",
        &steps,
        Some(&list),
        Some(&dir),
    );
    assert!(note.contains("4 earlier messages"));
    assert!(note.contains("- app.py") && note.contains("- README.md"));
    assert!(note.contains("app.py as it is now:\nprint('hello')"));
    assert!(note.contains("- [x] Write app.py") && note.contains("- [ ] Test it"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn garbled_tool_calls_are_told_apart() {
    assert!(garbled_call(
        "Ollama error: expected element type <function> but have <parameter>"
    ));
    assert!(garbled_call(
        "Ollama returned 500: error parsing tool call: raw='{'"
    ));
    assert!(!garbled_call(
        "Ollama returned 500 Internal Server Error: no user query found"
    ));
    assert!(!garbled_call("model does not support tools"));
}

#[test]
fn a_turn_that_filled_the_window_is_seen() {
    // Task #302's turns: 16,383 or 16,384 of a 16,384 window, nothing said.
    assert!(filled_window(16_384, 16_384));
    assert!(filled_window(16_383, 16_384));
    assert!(!filled_window(14_000, 16_384));
    assert!(!filled_window(0, 16_384));
    // After one, half the window is left for thinking and the answer.
    assert_eq!(room_for_prompt(16_384, 0), prompt_budget(16_384));
    assert_eq!(room_for_prompt(16_384, 1), 8_192);
}

#[test]
fn a_resumed_run_drops_empty_turns_and_their_nudges() {
    let mut m = vec![
        ChatMessage::system("sys"),
        ChatMessage::user("task"),
        ChatMessage::assistant(String::new(), Vec::new()),
        ChatMessage::user(nudge_text("gave no answer", true)),
        ChatMessage::assistant("<think>hmm</think>".to_string(), Vec::new()),
        ChatMessage::user(nudge_text("gave no answer", true)),
        ChatMessage::assistant("Costa Rica.".to_string(), Vec::new()),
        // A nudge-like message that does not follow an empty turn stays.
        ChatMessage::user(nudge_text("gave no answer", true)),
    ];
    assert_eq!(drop_empty_turns(&mut m), 4);
    assert_eq!(m.len(), 4);
    assert_eq!(m[2].content, "Costa Rica.");
}
