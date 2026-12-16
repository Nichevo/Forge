use super::*;
use serde_json::json;

#[test]
fn chatgpt_follows_the_branch_you_ended_on() {
    let all = json!([{
        "id": "c1", "title": "Garden beds", "create_time": 1_700_000_000.5, "current_node": "n3",
        "mapping": {
            "root": {"message": null, "parent": null},
            "n1": {"parent": "root", "message": {"author": {"role": "user"}, "content": {"parts": ["How deep should a raised bed be?"]}}},
            "n2x": {"parent": "n1", "message": {"author": {"role": "assistant"}, "content": {"parts": ["(an answer you regenerated)"]}}},
            "n2": {"parent": "n1", "message": {"author": {"role": "assistant"}, "content": {"parts": ["About 30 cm."]}}},
            "n3": {"parent": "n2", "message": {"author": {"role": "system"}, "content": {"parts": ["hidden"]}}}
        }
    }]);
    let chats = chatgpt(&all);
    assert_eq!(chats.len(), 1);
    let c = &chats[0];
    assert_eq!(c.title, "Garden beds");
    assert_eq!(c.messages.len(), 2);
    assert_eq!(c.messages[1].1, "About 30 cm.");
    assert!(c.created_at.is_some());
    assert!(c.markdown().starts_with("## You\n\nHow deep"));
}

#[test]
fn claude_and_open_webui_exports_read_too() {
    let cl = json!([{"uuid": "u1", "name": "", "created_at": "2026-03-01T10:00:00Z", "chat_messages": [
        {"sender": "human", "text": "Rust or Go for a CLI?"},
        {"sender": "assistant", "text": "", "content": [{"type": "text", "text": "Rust, for a single binary."}]}
    ]}]);
    let c = &claude(&cl)[0];
    assert_eq!(c.title, "Untitled chat");
    assert_eq!(c.messages[1].1, "Rust, for a single binary.");

    let ow = json!([{"id": "w1", "title": "GPU", "created_at": 1_710_000_000, "chat": {
        "history": {"currentId": "b", "messages": {
            "a": {"role": "user", "content": "Is 32 GB VRAM enough for a 70B model?", "parentId": null},
            "b": {"role": "assistant", "content": "At 4 bits, nearly.", "parentId": "a"}
        }}
    }}]);
    let c = &read_file(ow.to_string().as_bytes(), &std::env::temp_dir()).unwrap()[0];
    assert_eq!(c.source, "openwebui");
    assert_eq!(c.messages.len(), 2);
    assert!(c.gist().contains("GPU Is 32 GB"));
}

#[test]
fn export_zips_and_open_webui_databases_are_read() {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        z.start_file(
            "conversations.json",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        std::io::Write::write_all(
            &mut z,
            json!([{"uuid": "u", "name": "n", "chat_messages": [{"sender": "human", "text": "hello there"}]}])
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        z.finish().unwrap();
    }
    let chats = read_file(buf.get_ref(), &std::env::temp_dir()).unwrap();
    assert_eq!(chats[0].source, "claude");

    let dir = std::env::temp_dir().join(format!("forge-owui-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("webui.db");
    let _ = std::fs::remove_file(&db);
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE chat (id TEXT, user_id TEXT, title TEXT, chat TEXT, created_at INTEGER);",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO chat VALUES ('x', 'u', 'Docker', ?1, 1710000000)",
        [json!({"messages": [{"role": "user", "content": "Why won't my container start?"}, {"role": "assistant", "content": "Check the logs."}]}).to_string()],
    )
    .unwrap();
    drop(conn);
    let bytes = std::fs::read(&db).unwrap();
    let chats = read_file(&bytes, &dir).unwrap();
    assert_eq!(chats[0].title, "Docker");
    assert_eq!(chats[0].messages.len(), 2);
    assert!(read_file(b"{\"x\":1}", &dir).is_err());
}

#[test]
fn facts_come_back_as_lines() {
    let f = parse_facts("<think>hmm</think>\n- Runs Ollama on Windows with an RTX 5090.\n- none\n* Prefers uv over pip.\nNot a fact");
    assert_eq!(
        f,
        vec![
            "Runs Ollama on Windows with an RTX 5090.",
            "Prefers uv over pip."
        ]
    );
}

#[test]
fn old_chats_are_kept_once_sorted_and_searched() {
    let store = crate::store::Store::open_in_memory().unwrap();
    let c = Chat {
        source: "chatgpt",
        ext_id: "c1".into(),
        title: "Recipe search".into(),
        created_at: None,
        messages: vec![
            ("user".into(), "make recipe search fast".into()),
            ("assistant".into(), "Use an index.".into()),
        ],
    };
    assert!(store.add_old_chat(&c, "Recipe app").unwrap());
    assert!(!store.add_old_chat(&c, "Recipe app").unwrap());
    let list = store.old_chats(Some("Recipe app")).unwrap();
    assert_eq!(list.len(), 1);
    assert!(store
        .old_chat(list[0].id)
        .unwrap()
        .unwrap()
        .body
        .contains("Use an index."));
    store.set_old_chat_project(list[0].id, "inbox").unwrap();
    assert!(store.old_chats(Some("Recipe app")).unwrap().is_empty());
    assert_eq!(store.old_chats(None).unwrap().len(), 1);
}

#[test]
fn files_that_are_not_chat_lists_are_refused() {
    let dir = std::env::temp_dir();
    assert!(read_file(b"hello", &dir).is_err());
    assert!(read_file(b"[1, 2]", &dir).is_err());
    assert!(read_file(b"\"text\"", &dir).is_err());
    assert!(read_file(b"[]", &dir).is_err());
}
