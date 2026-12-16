//! Old chats brought in from other apps: Open WebUI (its database, read on
//! this PC, or its JSON export), ChatGPT and Claude export zips. Each chat
//! is kept as Markdown, sorted into a project by the project guess, found
//! by tasks in that project like a past task, and can suggest memory facts.

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, TimeZone, Utc};
use serde_json::Value;
use std::io::Read;

/// The most text one chat keeps.
pub const MAX_CHAT_CHARS: usize = 60_000;
/// The most JSON read from one export, unpacked.
pub const MAX_JSON_BYTES: u64 = 1024 * 1024 * 1024;
/// The most chats one import takes.
pub const MAX_CHATS: usize = 5_000;

/// One chat from another app.
#[derive(Debug, Clone, PartialEq)]
pub struct Chat {
    /// openwebui, chatgpt or claude.
    pub source: &'static str,
    /// The app's own id, so bringing the same chat in twice keeps one.
    pub ext_id: String,
    pub title: String,
    pub created_at: Option<DateTime<Utc>>,
    /// (user or assistant, text), oldest first.
    pub messages: Vec<(String, String)>,
}

impl Chat {
    /// The chat as Markdown, cut to `MAX_CHAT_CHARS`.
    pub fn markdown(&self) -> String {
        let mut s = String::new();
        for (role, text) in &self.messages {
            let who = if role == "user" { "You" } else { "Answer" };
            s.push_str(&format!("## {who}\n\n{}\n\n", text.trim()));
        }
        crate::tools::truncate_middle(s.trim_end(), MAX_CHAT_CHARS)
    }

    /// What the chat is about: its title and first ask, for the guess.
    pub fn gist(&self) -> String {
        let first = self
            .messages
            .iter()
            .find(|(r, _)| r == "user")
            .map(|(_, t)| t.chars().take(600).collect::<String>())
            .unwrap_or_default();
        format!("{} {first}", self.title)
    }
}

fn time_of(v: &Value) -> Option<DateTime<Utc>> {
    match v {
        Value::Number(n) => {
            let f = n.as_f64()?;
            // Seconds, or milliseconds, or nanoseconds (Open WebUI).
            let secs = if f > 1e17 {
                f / 1e9
            } else if f > 1e12 {
                f / 1e3
            } else {
                f
            };
            Utc.timestamp_opt(secs as i64, 0).single()
        }
        Value::String(s) => DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|d| d.with_timezone(&Utc)),
        _ => None,
    }
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| match p {
                Value::String(s) => Some(s.clone()),
                Value::Object(_) => p["text"].as_str().map(str::to_string),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn keep(role: &str, text: String, out: &mut Vec<(String, String)>) {
    let role = match role {
        "user" | "human" => "user",
        "assistant" => "assistant",
        _ => return,
    };
    if !text.trim().is_empty() {
        out.push((role.to_string(), text));
    }
}

fn titled(t: &str) -> String {
    let t = t.trim();
    if t.is_empty() {
        "Untitled chat".into()
    } else {
        t.chars().take(200).collect()
    }
}

/// ChatGPT's conversations.json: each chat's messages are a tree; the
/// branch you ended on is followed back from `current_node`.
pub fn chatgpt(all: &Value) -> Vec<Chat> {
    let mut out = Vec::new();
    for c in all.as_array().into_iter().flatten() {
        let map = &c["mapping"];
        let mut at = c["current_node"].as_str().map(str::to_string);
        let mut chain = Vec::new();
        let mut guard = 0;
        while let Some(id) = at {
            let node = &map[&id];
            if node.is_null() || guard > 10_000 {
                break;
            }
            guard += 1;
            chain.push(node.clone());
            at = node["parent"].as_str().map(str::to_string);
        }
        chain.reverse();
        let mut messages = Vec::new();
        for n in chain {
            let m = &n["message"];
            keep(
                m["author"]["role"].as_str().unwrap_or(""),
                text_of(&m["content"]["parts"]),
                &mut messages,
            );
        }
        if messages.is_empty() {
            continue;
        }
        out.push(Chat {
            source: "chatgpt",
            ext_id: c["id"]
                .as_str()
                .or(c["conversation_id"].as_str())
                .unwrap_or("")
                .to_string(),
            title: titled(c["title"].as_str().unwrap_or("")),
            created_at: time_of(&c["create_time"]),
            messages,
        });
    }
    out
}

/// Claude's conversations.json.
pub fn claude(all: &Value) -> Vec<Chat> {
    let mut out = Vec::new();
    for c in all.as_array().into_iter().flatten() {
        let mut messages = Vec::new();
        for m in c["chat_messages"].as_array().into_iter().flatten() {
            let mut text = m["text"].as_str().unwrap_or("").to_string();
            if text.trim().is_empty() {
                text = text_of(&m["content"]);
            }
            keep(m["sender"].as_str().unwrap_or(""), text, &mut messages);
        }
        if messages.is_empty() {
            continue;
        }
        out.push(Chat {
            source: "claude",
            ext_id: c["uuid"].as_str().unwrap_or("").to_string(),
            title: titled(c["name"].as_str().unwrap_or("")),
            created_at: time_of(&c["created_at"]),
            messages,
        });
    }
    out
}

/// One Open WebUI chat object (`chat` column, or an export's `chat`).
fn openwebui_one(id: &str, title: &str, created: &Value, chat: &Value) -> Option<Chat> {
    let mut messages = Vec::new();
    let list = chat["messages"].as_array();
    if let Some(list) = list.filter(|l| !l.is_empty()) {
        for m in list {
            keep(
                m["role"].as_str().unwrap_or(""),
                text_of(&m["content"]),
                &mut messages,
            );
        }
    } else {
        // Only the tree: follow the branch you ended on back.
        let tree = &chat["history"]["messages"];
        let mut at = chat["history"]["currentId"].as_str().map(str::to_string);
        let mut chain = Vec::new();
        while let Some(id) = at {
            let m = &tree[&id];
            if m.is_null() || chain.len() > 10_000 {
                break;
            }
            chain.push(m.clone());
            at = m["parentId"].as_str().map(str::to_string);
        }
        chain.reverse();
        for m in chain {
            keep(
                m["role"].as_str().unwrap_or(""),
                text_of(&m["content"]),
                &mut messages,
            );
        }
    }
    if messages.is_empty() {
        return None;
    }
    let title = if title.trim().is_empty() {
        chat["title"].as_str().unwrap_or("")
    } else {
        title
    };
    Some(Chat {
        source: "openwebui",
        ext_id: id.to_string(),
        title: titled(title),
        created_at: time_of(created).or_else(|| time_of(&chat["timestamp"])),
        messages,
    })
}

/// Open WebUI's "Export all chats" file.
pub fn openwebui_export(all: &Value) -> Vec<Chat> {
    all.as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            openwebui_one(
                c["id"].as_str().unwrap_or(""),
                c["title"].as_str().unwrap_or(""),
                &c["created_at"],
                &c["chat"],
            )
        })
        .collect()
}

/// Open WebUI's own database (`webui.db`), read only.
pub fn openwebui_db(path: &std::path::Path) -> Result<Vec<Chat>> {
    let conn = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .context("opening Open WebUI's database")?;
    let mut st = conn
        .prepare("SELECT id, title, chat, created_at FROM chat ORDER BY created_at")
        .context("that database has no chats table: is it Open WebUI's webui.db?")?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?.unwrap_or_default(),
            r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            r.get::<_, Option<i64>>(3)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, title, chat, created) = row?;
        let chat: Value = serde_json::from_str(&chat).unwrap_or(Value::Null);
        let created = created.map(Value::from).unwrap_or(Value::Null);
        if let Some(c) = openwebui_one(&id, &title, &created, &chat) {
            out.push(c);
        }
        if out.len() >= MAX_CHATS {
            break;
        }
    }
    Ok(out)
}

/// Which app a JSON list of chats came from.
fn from_json(all: &Value) -> Result<Vec<Chat>> {
    let first = all
        .as_array()
        .and_then(|a| a.first())
        .ok_or_else(|| anyhow!("that file holds no chats"))?;
    let chats = if first.get("mapping").is_some() {
        chatgpt(all)
    } else if first.get("chat_messages").is_some() {
        claude(all)
    } else if first.get("chat").is_some() {
        openwebui_export(all)
    } else {
        bail!("Forge doesn't know this file: bring in ChatGPT's or Claude's export zip, Open WebUI's export, or its webui.db");
    };
    Ok(chats.into_iter().take(MAX_CHATS).collect())
}

/// The chats in a file you gave: a ChatGPT or Claude export zip, the
/// conversations.json from one, an Open WebUI export, or its webui.db.
pub fn read_file(bytes: &[u8], scratch: &std::path::Path) -> Result<Vec<Chat>> {
    if bytes.starts_with(b"PK") {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes))
            .context("that zip file is damaged")?;
        let mut inner = z.by_name("conversations.json").map_err(|_| {
            anyhow!("no conversations.json in that zip: is it a ChatGPT or Claude export?")
        })?;
        // A zip can unpack to far more than it weighs: stop at the limit.
        if inner.size() > MAX_JSON_BYTES {
            bail!(
                "conversations.json is bigger than Forge reads ({} MB)",
                MAX_JSON_BYTES >> 20
            );
        }
        let mut text = String::new();
        (&mut inner)
            .take(MAX_JSON_BYTES + 1)
            .read_to_string(&mut text)
            .context("reading conversations.json")?;
        if text.len() as u64 > MAX_JSON_BYTES {
            bail!(
                "conversations.json is bigger than Forge reads ({} MB)",
                MAX_JSON_BYTES >> 20
            );
        }
        return parse_json(text.as_bytes());
    }
    if bytes.starts_with(b"SQLite format 3") {
        std::fs::create_dir_all(scratch)?;
        let path = scratch.join("webui-import.db");
        std::fs::write(&path, bytes)?;
        let r = openwebui_db(&path);
        let _ = std::fs::remove_file(&path);
        return r;
    }
    parse_json(bytes)
}

/// Read an export's JSON only after checking it looks like one: a list
/// of chat objects within the size limit. It is read as plain JSON
/// values, never into types the file could choose.
fn parse_json(bytes: &[u8]) -> Result<Vec<Chat>> {
    if bytes.len() as u64 > MAX_JSON_BYTES {
        bail!(
            "that file is bigger than Forge reads ({} MB)",
            MAX_JSON_BYTES >> 20
        );
    }
    let start = bytes.iter().find(|b| !b.is_ascii_whitespace());
    if start != Some(&b'[') && start != Some(&b'{') {
        bail!("Forge doesn't know this file: bring in ChatGPT's or Claude's export zip, Open WebUI's export, or its webui.db");
    }
    let v: Value = serde_json::from_slice(bytes).context("that file isn't valid JSON")?;
    // Open WebUI can export one chat as an object.
    let v = if v.is_object() {
        Value::Array(vec![v])
    } else {
        v
    };
    if !v.as_array().is_some_and(|a| a.iter().all(Value::is_object)) {
        bail!("Forge doesn't know this file: it should be a list of chats");
    }
    from_json(&v)
}

/// Words asking a model for lasting facts from one chat.
pub fn facts_prompt(chat_title: &str, markdown: &str) -> (String, String) {
    let system = "You read one past chat between a person and an AI assistant, and pick out what is worth \
remembering about the person for later work: their setup (PC, tools, versions), lasting preferences, decisions they \
made and facts about their projects. Leave out the assistant's general explanations, anything only true for that \
moment, and anything private like health, money or other people. Reply with at most 5 lines, each starting \"- \", \
each one plain sentence that stands on its own. Reply \"- none\" if nothing is worth keeping.";
    let user = format!(
        "Chat: {chat_title}\n\n{}",
        crate::tools::truncate_middle(markdown, 16_000)
    );
    (system.to_string(), user)
}

/// The facts in a model's reply.
pub fn parse_facts(reply: &str) -> Vec<String> {
    crate::variety::strip_thinking(reply)
        .lines()
        .filter_map(|l| l.trim().strip_prefix("- ").or(l.trim().strip_prefix("* ")))
        .map(|l| l.trim().to_string())
        .filter(|l| l.len() > 8 && !l.eq_ignore_ascii_case("none"))
        .take(5)
        .collect()
}

#[cfg(test)]
mod tests;
