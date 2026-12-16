use super::*;
use crate::store::Store;

const FILE: &str = "import os\n\ndef load(path):\n    return open(path).read()\n\ndef save(path, text):\n    open(path, 'w').write(text)\n";

#[test]
fn a_note_finds_its_line_after_lines_are_added_above() {
    let anchor = anchor_of(FILE, 6);
    assert_eq!(anchor, "def save(path, text):");
    assert_eq!(relocate(FILE, 6, &anchor), (6, true));
    let moved = format!("# header\n# more\n{FILE}");
    assert_eq!(relocate(&moved, 6, &anchor), (8, true));
    // Its line was rewritten: it stays where it was, inside the file.
    let gone = FILE.replace("def save(path, text):", "def store(p, t):");
    assert_eq!(relocate(&gone, 6, &anchor), (6, false));
    assert_eq!(relocate("one line", 40, &anchor), (1, false));
}

#[test]
fn the_nearest_matching_line_wins() {
    let text = "x = 1\nreturn x\ny = 2\nreturn x\n";
    assert_eq!(relocate(text, 5, "return x"), (4, true));
    assert_eq!(relocate(text, 1, "return x"), (2, true));
}

#[test]
fn notes_are_kept_moved_handed_to_a_task_and_listed_under_a_project() {
    let store = Store::open_in_memory().unwrap();
    let root = std::env::temp_dir().join("forge-notes-root");
    let folder = root.to_string_lossy().to_string();
    let sub = root.join("tools").to_string_lossy().to_string();
    let a = store
        .add_code_note(
            &folder,
            "app.py",
            6,
            "def save(path, text):",
            "Write to a temp file first",
        )
        .unwrap();
    let b = store
        .add_code_note(&sub, "clean.py", 2, "", "Why  is this\nhere?")
        .unwrap();
    store
        .add_code_note("/elsewhere", "x.py", 1, "", "not mine")
        .unwrap();
    assert_eq!(store.code_notes(&folder, "").unwrap().len(), 1);
    let moved = store.update_code_note(a.id, None, Some(8), None).unwrap();
    assert_eq!(moved.line, 8);
    assert_eq!(moved.body, "Write to a temp file first");

    let all = under(&root, store.all_code_notes().unwrap());
    let paths: Vec<&str> = all.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(paths, vec!["app.py", "tools/clean.py"]);
    let brief = brief_text(&all, 99);
    assert!(
        brief.contains("- app.py:8: Write to a temp file first"),
        "{brief}"
    );
    assert!(
        brief.contains("tools/clean.py:2: Why is this here?"),
        "{brief}"
    );

    let (title, spec) = fix_task("myapp", &all);
    assert_eq!(title, "Fix my notes in 2 files of myapp");
    assert!(
        spec.contains("`app.py` line 8 (`def save(path, text):`): Write to a temp file first"),
        "{spec}"
    );
    store.hand_code_notes(&[a.id], 7).unwrap();
    let all = under(&root, store.all_code_notes().unwrap());
    // Another task is on that note, so task 99 isn't told about it.
    assert!(!brief_text(&all, 99).contains("temp file"));
    assert!(brief_text(&all, 7).contains("temp file"));
    let (title, _) = fix_task("myapp", &all[..1]);
    assert_eq!(title, "Fix my note in app.py");
    assert!(store.delete_code_note(b.id).unwrap());
}

#[test]
fn a_ask_hears_the_notes_near_its_lines() {
    let store = Store::open_in_memory().unwrap();
    for (line, body) in [(2, "near the top"), (10, "on it"), (30, "far away")] {
        store.add_code_note("/f", "a.py", line, "", body).unwrap();
    }
    let notes = store.code_notes("/f", "a.py").unwrap();
    let text = ask_text(&near(&notes, 6, 12));
    assert!(text.contains("line 10: on it"));
    assert!(!text.contains("near the top"));
    assert!(!text.contains("far away"));
    assert!(ask_text(&[]).is_empty());
}

#[test]
fn asks_are_kept_with_what_became_of_them() {
    let store = Store::open_in_memory().unwrap();
    let id = store
        .add_code_ask(&crate::store::NewCodeAsk {
            folder: "/f",
            path: "a.py",
            kind: "fix",
            model: "m",
            first_line: 3,
            last_line: 4,
            selection: "x",
            answer: "fixed",
            code: Some("y"),
            ..Default::default()
        })
        .unwrap();
    store.set_code_ask_outcome(id, "kept", None).unwrap();
    let asks = store.code_asks("/f", "a.py", 10).unwrap();
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].outcome, "kept");
    assert_eq!(asks[0].code.as_deref(), Some("y"));
    assert!(store.code_asks("/f", "b.py", 10).unwrap().is_empty());
    assert_eq!(store.code_asks("/f", "", 10).unwrap().len(), 1);
}
