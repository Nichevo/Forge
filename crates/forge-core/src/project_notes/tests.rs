use super::*;
use crate::store::{NewTask, RunStatus};

fn task(store: &Store, project: &str, title: &str, spec: &str, done: bool) -> i64 {
    let t = store
        .add_task(&NewTask {
            project: project.into(),
            title: title.into(),
            spec: spec.into(),
            ..Default::default()
        })
        .unwrap();
    if done {
        let run = store.start_run(t.id, "local", "m", None).unwrap();
        store
            .finish_run(
                run,
                RunStatus::Succeeded,
                "It worked: use port 8080.",
                None,
                None,
            )
            .unwrap();
        store.set_task_status(t.id, TaskStatus::Done).unwrap();
    }
    t.id
}

const GOOD: &str = "GROUP: Coding\n## Key facts\n- Runs with `python -m app`\n## What's been learned\n- Port 8080 works (#3)\n## Open questions\n- none yet\n";

#[test]
fn parse_reads_the_three_parts_and_the_group() {
    let r = parse(&format!("<think>hmm</think>\n```markdown\n{GOOD}```")).unwrap();
    assert_eq!(r.group.as_deref(), Some("Coding"));
    assert!(r
        .body
        .starts_with("## Key facts\n- Runs with `python -m app`"));
    assert!(r.body.contains("## Open questions\n- none yet"));
}

#[test]
fn parse_refuses_a_reply_missing_a_part() {
    let e = parse("## Key facts\n- one\n## Open questions\n- two").unwrap_err();
    assert!(format!("{e}").contains("What's been learned"));
}

#[test]
fn parse_caps_bullets_in_a_part() {
    let many: String = (0..20).map(|i| format!("- fact {i}\n")).collect();
    let r = parse(&format!(
        "## Key facts\n{many}## What's been learned\n- a\n## Open questions\n- b"
    ))
    .unwrap();
    assert_eq!(r.body.matches("- fact").count(), MAX_BULLETS);
}

#[test]
fn brief_text_drops_empty_parts() {
    let body = parse(GOOD).unwrap().body;
    let b = brief_text(&body);
    assert!(b.contains("Port 8080"));
    assert!(!b.contains("Open questions"));
    assert!(!b.contains("none yet"));
}

#[test]
fn cut_stops_at_a_line() {
    let t = "aaaa\nbbbb\ncccc";
    assert_eq!(cut(t, 10), "aaaa\nbbbb");
    assert_eq!(cut(t, 100), t);
}

#[test]
fn notes_and_groups_round_trip_in_the_store() {
    let store = Store::open_in_memory().unwrap();
    store.set_project("recipes", None, None).unwrap();
    store
        .set_project_group("recipes", "  Around the house ")
        .unwrap();
    assert_eq!(
        store.get_project("recipes").unwrap().unwrap().group,
        "Around the house"
    );
    let n = store
        .refresh_project_note("recipes", "## Key facts\n- x", "m1", Some(4), "folder:abc")
        .unwrap();
    assert_eq!(n.by_model, "m1");
    assert_eq!(n.last_task, Some(4));
    assert!(n.edited_at.is_none());
    let e = store
        .edit_project_note("recipes", "## Key facts\n- mine")
        .unwrap();
    assert!(e.edited_at.is_some());
    assert_eq!(e.last_task, Some(4), "an edit keeps what was taken in");
    assert_eq!(store.project_notes().unwrap().len(), 1);
}

#[test]
fn due_on_new_work_then_waits_between_tries() {
    let store = Store::open_in_memory().unwrap();
    let p = store.set_project("app", None, None).unwrap();
    let now = Utc::now();
    assert_eq!(due(&p, None, None, "", now), None, "nothing to write yet");
    assert_eq!(due(&p, None, Some(3), "", now), Some("new finished work"));
    store.tried_project_note("app").unwrap();
    let n = store.project_note("app").unwrap().unwrap();
    assert_eq!(due(&p, Some(&n), Some(3), "", now), None, "tried just now");
    let later = now + Duration::minutes(GAP_MINUTES + 1);
    assert_eq!(
        due(&p, Some(&n), Some(3), "", later),
        Some("new finished work")
    );
    let n = store
        .refresh_project_note("app", "## Key facts\n- x", "m", Some(3), "folder:1")
        .unwrap();
    assert_eq!(due(&p, Some(&n), Some(3), "folder:1", later), None);
    assert_eq!(
        due(&p, Some(&n), Some(3), "folder:2", later),
        Some("its sources changed")
    );
    let mut off = p.clone();
    off.defaults.summary_off = true;
    assert_eq!(due(&off, Some(&n), Some(9), "folder:2", later), None);
}

#[test]
fn finished_since_skips_bench_and_unfinished_work() {
    let store = Store::open_in_memory().unwrap();
    let a = task(&store, "app", "Pick a port", "Which port?", true);
    task(&store, "app", "Still going", "", false);
    let b = store
        .add_task(&NewTask {
            project: "app".into(),
            title: "bench".into(),
            batch: Some(format!("{}1", crate::bench::BATCH_PREFIX)),
            ..Default::default()
        })
        .unwrap();
    store.set_task_status(b.id, TaskStatus::Done).unwrap();
    let w = finished_since(&store, "app", None).unwrap();
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].id, a);
    assert!(w[0].answer.contains("port 8080"));
    assert!(finished_since(&store, "app", Some(a)).unwrap().is_empty());
    assert_eq!(newest_finished(&store, "app").unwrap(), Some(a));
}

#[test]
fn messages_carry_the_owners_edit_and_the_work() {
    let store = Store::open_in_memory().unwrap();
    let p = store.set_project("app", None, Some("pytest -q")).unwrap();
    let n = store
        .edit_project_note("app", "## Key facts\n- mine")
        .unwrap();
    task(&store, "app", "Pick a port", "Which port?", true);
    let w = finished_since(&store, "app", None).unwrap();
    let (system, user) = messages(&p, Some(&n), &w, &["Coding".into()], None);
    assert!(system.contains("GROUP:"));
    assert!(user.contains("keep their lines"));
    assert!(user.contains("pytest -q"));
    assert!(user.contains("Pick a port"));
    assert!(user.contains("reuse one if it fits): Coding"));
}

#[test]
fn guess_finds_the_project_by_its_past_work_and_name() {
    let store = Store::open_in_memory().unwrap();
    task(
        &store,
        "newsletter",
        "Fix the RSS feed parser",
        "feeds break on bad xml",
        true,
    );
    task(
        &store,
        "newsletter",
        "Shorter summaries",
        "summaries of each feed",
        true,
    );
    task(
        &store,
        "garden",
        "When to plant tomatoes",
        "tomatoes seedlings",
        true,
    );
    task(&store, "inbox", "rss rss rss", "", true);
    let g = guess(&store, "the rss feed parser chokes again", 3).unwrap();
    assert_eq!(g[0].project, "newsletter");
    assert!(
        g.iter().all(|x| x.project != "inbox"),
        "the inbox is no evidence"
    );
    let g = guess(&store, "ask garden about it", 3).unwrap();
    assert_eq!(g[0].project, "garden");
    assert!(g[0].sure);
    assert!(guess(&store, "   ", 3).unwrap().is_empty());
}

#[test]
fn groups_in_use_and_tidy_group() {
    let store = Store::open_in_memory().unwrap();
    for (n, g) in [
        ("a", "Coding"),
        ("b", "Coding"),
        ("c", "Research"),
        ("d", ""),
    ] {
        store.set_project(n, None, None).unwrap();
        store.set_project_group(n, g).unwrap();
    }
    let groups = groups_in_use(&store.list_projects().unwrap());
    assert_eq!(groups, vec!["Coding".to_string(), "Research".to_string()]);
    assert_eq!(tidy_group("  coding ", &groups), "Coding");
    assert_eq!(tidy_group("Around  the house", &groups), "Around the house");
}

#[test]
fn source_mark_changes_with_the_folder_and_docs() {
    let dir = std::env::temp_dir().join(format!("forge-notes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("README.md"), "# App\nRuns things.").unwrap();
    let a = source_mark(Some(&dir), &[]);
    assert!(a.starts_with("folder:"));
    let b = source_mark(Some(&dir), &[("python".into(), Some(Utc::now()))]);
    assert_ne!(a, b);
    assert!(folder_peek(&dir).contains("Runs things."));
    assert_eq!(source_mark(None, &[]), "");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn short_common_words_do_not_pull_an_ask_to_the_busiest_project() {
    let store = Store::open_in_memory().unwrap();
    for title in [
        "Recipe photos in the list",
        "Move to a new recipe store",
        "Fix slow import in the app",
    ] {
        task(&store, "Recipe app", title, "", true);
    }
    task(
        &store,
        "Garden planner",
        "Frost dates for the garden planner",
        "",
        true,
    );
    let g = guess(&store, "what to plant in the garden in March", 3).unwrap();
    assert_eq!(g[0].project, "Garden planner", "{g:?}");
}
