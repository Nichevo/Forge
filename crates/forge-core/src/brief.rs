//! The brief before a step: one cheap local pass gathers what bears on a
//! task (memory facts, past tasks in the project, the docs attached to it,
//! the git history of the files it names) and hands the model a short,
//! numbered list it can cite, in place of a long prompt or many lookups.
//!
//! No model is asked: it is word matching, so it costs nothing and works
//! the same on every backend. Each source is also recorded on the run, so
//! the task page can show what the model was given.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::store::{Store, Task, TaskStatus};

/// `[brief]` in forge.toml.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BriefConfig {
    /// Give tasks a brief before they start. Off: only memory facts are
    /// added, as before 0.48.
    pub on: bool,
    /// Past tasks of the same project to include, at most.
    pub past_tasks: usize,
    /// Sections of the task's reference docs to include, at most.
    pub docs: usize,
    /// Files the task names whose git history to include, at most.
    pub git_files: usize,
}

impl Default for BriefConfig {
    fn default() -> Self {
        Self {
            on: true,
            past_tasks: 3,
            docs: 3,
            git_files: 3,
        }
    }
}

/// One thing the brief, or the run, drew on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    /// Its number in the brief (0 for a source the run used later).
    #[serde(default)]
    pub n: usize,
    /// `summary`, `notes`, `chat`, `memory`, `task`, `docs`, `git`, `file`, `web`, `search`, `step`,
    /// `connection` or `tool`.
    pub kind: String,
    /// A short name for it: the fact, the task's title, a file's path.
    pub label: String,
    /// More about it, for the prompt and the tooltip.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// When it was written or done, as YYYY-MM-DD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// A web address, or a Forge page such as `#/tasks/12`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// Something to be careful of, such as a clash in memory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flag: Option<String>,
    /// A docs section's reference (`python#120`), so a citation of it
    /// opens the passage, and the PDF at its page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cite: Option<String>,
}

impl Source {
    fn new(kind: &str, label: impl Into<String>) -> Self {
        Self {
            n: 0,
            kind: kind.into(),
            label: label.into(),
            detail: String::new(),
            date: None,
            link: None,
            flag: None,
            cite: None,
        }
    }
}

/// What the brief may draw on for one task.
pub struct Inputs<'a> {
    pub store: &'a Store,
    pub task: &'a Task,
    pub memory: Option<&'a crate::memory::Memory>,
    /// How many memory facts to include.
    pub facts: usize,
    pub docs: Option<&'a crate::docs::Attached>,
    /// The task's folder, when it works in a git repository.
    pub repo_folder: Option<&'a Path>,
    /// The model runs in the cloud: past tasks' answers stay on this PC.
    pub cloud: bool,
}

/// Gather the brief's sources, numbered from 1.
pub fn gather(cfg: &BriefConfig, i: &Inputs) -> Vec<Source> {
    let query = format!(
        "{} {}",
        i.task.title,
        i.task.spec.chars().take(2_000).collect::<String>()
    );
    let mut out = Vec::new();
    // The project's own summary comes first: the big picture before single
    // facts. Built from past answers, so it stays on this PC like they do.
    if !i.cloud {
        out.extend(project_summary(i.store, &i.task.project));
        out.extend(code_notes(i.store, i.task));
    }
    if let Some(m) = i.memory {
        let clashing: HashSet<String> =
            m.conflicts().into_iter().flat_map(|(c, _)| c.ids).collect();
        for f in m.search(&query, i.facts).unwrap_or_default() {
            let mut s = Source::new("memory", f.body.lines().next().unwrap_or("").trim());
            s.detail = format!("{}, from {}", f.kind, f.source);
            s.date = Some(f.date.to_string());
            if clashing.contains(&f.id) {
                s.flag = Some("memory holds a clash about this that is not settled yet".into());
            }
            out.push(s);
        }
    }
    if !i.cloud && cfg.past_tasks > 0 {
        out.extend(past_tasks(i.store, i.task, &query, cfg.past_tasks));
        out.extend(old_chats(i.store, i.task, &query, 2));
    }
    if let Some(d) = i.docs.filter(|_| cfg.docs > 0) {
        if let Ok(hits) = d.library.search(&d.slugs(), &query, cfg.docs) {
            for h in hits {
                let mut s = Source::new("docs", h.place());
                s.detail = crate::tools::truncate_middle(h.text.trim(), 400);
                s.link = Some(format!("#/library/docs/{}", h.pack));
                s.cite = Some(h.reference());
                if let Some(p) = h.page() {
                    s.label = format!("{}, page {p}", s.label);
                }
                out.push(s);
            }
        }
    }
    if let Some(folder) = i.repo_folder.filter(|_| cfg.git_files > 0) {
        for f in named_files(&query, folder).into_iter().take(cfg.git_files) {
            if let Some(log) = git_log(folder, &f) {
                let mut s = Source::new("git", f);
                s.detail = log;
                out.push(s);
            }
        }
    }
    for (k, s) in out.iter_mut().enumerate() {
        s.n = k + 1;
    }
    out
}

/// The project's living summary (see `project_notes.rs`), if it has one.
fn project_summary(store: &Store, project: &str) -> Option<Source> {
    let note = store.project_note(project).ok().flatten()?;
    let text = crate::project_notes::brief_text(&note.body);
    if text.trim().is_empty() {
        return None;
    }
    let mut s = Source::new("summary", format!("{project} summary"));
    s.detail = crate::project_notes::cut(&text, 1_800);
    s.date = Some(note.updated_at.date_naive().to_string());
    s.link = Some(format!("#/projects/{project}/summary"));
    Some(s)
}

/// The notes you left on lines of the project's code (Code page).
fn code_notes(store: &Store, task: &Task) -> Option<Source> {
    let root = store.get_project(&task.project).ok().flatten()?.root?;
    let notes = crate::code_notes::under(std::path::Path::new(&root), store.all_code_notes().ok()?);
    let text = crate::code_notes::brief_text(&notes, task.id);
    if text.trim().is_empty() {
        return None;
    }
    let mut s = Source::new("notes", "Your notes on the code");
    s.detail = text;
    s.link = Some("#/editor".into());
    Some(s)
}

/// Chats from other apps (Open WebUI, ChatGPT, Claude) sorted into this
/// project that are most like this task.
fn old_chats(store: &Store, task: &Task, query: &str, k: usize) -> Vec<Source> {
    let Ok(chats) = store.old_chat_texts(&task.project) else {
        return Vec::new();
    };
    if chats.is_empty() {
        return Vec::new();
    }
    let mut index = crate::recall::WordIndex::new();
    for c in &chats {
        index.add(
            "chat",
            &format!(
                "{} {}",
                c.title,
                c.body.chars().take(3_000).collect::<String>()
            ),
        );
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for h in index.search(query, k * 3, &HashSet::new()) {
        if h.score < 0.25 {
            break;
        }
        let c = &chats[index.piece(h.piece).item - 1];
        if !seen.insert(c.id) {
            continue;
        }
        let mut s = Source::new("chat", format!("Old chat: {}", c.title));
        s.detail = crate::tools::truncate_middle(c.body.trim(), 600);
        s.date = c.created_at.map(|d| d.date_naive().to_string());
        s.link = Some(format!("#/oldchats/{}", c.id));
        out.push(s);
        if out.len() >= k {
            break;
        }
    }
    out
}

/// Done tasks in the same project that are most like this one.
fn past_tasks(store: &Store, task: &Task, query: &str, k: usize) -> Vec<Source> {
    let Ok(all) = store.list_tasks(Some(&task.project)) else {
        return Vec::new();
    };
    let done: Vec<Task> = all
        .into_iter()
        .filter(|t| t.id != task.id && t.status == TaskStatus::Done)
        .filter(|t| !crate::bench::is_bench(t))
        .take(300)
        .collect();
    let mut index = crate::recall::WordIndex::new();
    for t in &done {
        index.add("task", &format!("{} {}", t.title, t.spec));
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for h in index.search(query, k * 3, &HashSet::new()) {
        if h.score < 0.2 {
            break;
        }
        let t = &done[index.piece(h.piece).item - 1];
        if !seen.insert(t.id) {
            continue;
        }
        let answer = store
            .list_runs(Some(t.id))
            .ok()
            .and_then(|runs| {
                runs.into_iter()
                    .rev()
                    .find(|r| r.outcome.as_deref() == Some("done") && !r.output.trim().is_empty())
            })
            .map(|r| r.output)
            .unwrap_or_default();
        let mut s = Source::new("task", format!("#{} {}", t.id, t.title));
        s.detail = crate::tools::truncate_middle(answer.trim(), 400);
        s.date = Some(t.updated_at.date_naive().to_string());
        s.link = Some(format!("#/tasks/{}", t.id));
        out.push(s);
        if out.len() >= k {
            break;
        }
    }
    out
}

/// Files the task names that exist in `folder`, as relative paths.
fn named_files(text: &str, folder: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in text.split(|c: char| c.is_whitespace() || "`'\"()<>,;[]".contains(c)) {
        let w = raw
            .trim_end_matches(['.', ':', '!', '?'])
            .trim_start_matches("./");
        // Something with a file extension or a folder in it.
        let looks = w.len() > 2
            && !w.contains("://")
            && (w.contains('/')
                || w.contains('\\')
                || w.rsplit_once('.').is_some_and(|(a, e)| {
                    !a.is_empty()
                        && (1..=5).contains(&e.len())
                        && e.chars().all(|c| c.is_ascii_alphanumeric())
                }));
        if !looks {
            continue;
        }
        let rel = w.replace('\\', "/");
        let rel = rel.split(':').next().unwrap_or("").to_string();
        if rel.is_empty() || rel.starts_with('/') || rel.contains("..") {
            continue;
        }
        if folder.join(&rel).is_file() && !out.contains(&rel) {
            out.push(rel);
        }
    }
    out
}

/// The last three commits that changed `file`, one a line.
fn git_log(folder: &Path, file: &str) -> Option<String> {
    use crate::quiet::NoWindow;
    let out = std::process::Command::new("git")
        .args(["log", "-n", "3", "--format=%h %as %s", "--", file])
        .current_dir(folder)
        .no_window()
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

/// The brief as the model reads it, after the task.
pub fn prompt_text(sources: &[Source]) -> String {
    if sources.is_empty() {
        return String::new();
    }
    let mut t = String::from(
        "\n\nBrief from Forge before you start (it may be out of date; when you use a source, cite it \
         as [1], [2]):",
    );
    for s in sources {
        let what = match s.kind.as_str() {
            "memory" => "Memory".to_string(),
            "task" => "Past task".to_string(),
            "summary" => "Project summary".to_string(),
            "notes" => "Notes on the code".to_string(),
            "chat" => "Old chat".to_string(),
            "docs" => "Docs".to_string(),
            "git" => "Git history of".to_string(),
            k => k.to_string(),
        };
        let date = s
            .date
            .as_deref()
            .map(|d| format!(", {d}"))
            .unwrap_or_default();
        t.push_str(&format!("\n[{}] {what}{date}: {}", s.n, s.label));
        if !s.detail.is_empty() {
            let d = s.detail.replace('\n', "\n    ");
            t.push_str(&format!("\n    {d}"));
        }
        if let Some(f) = &s.flag {
            t.push_str(&format!("\n    Careful: {f}."));
        }
    }
    t.push_str(
        "\nIf these sources disagree with each other, or with what you find in the files, say so \
         plainly in your answer and go with the code and the newest source.",
    );
    t
}

/// The source a finished tool call drew on, if it read something.
pub fn used(name: &str, args: &serde_json::Value) -> Option<Source> {
    let s = |k: &str| {
        args.get(k)
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let (kind, label, link) = match name {
        "read_file" | "read_document" | "look_at" => ("file", s("path"), None),
        "web_fetch" | "get_repo" => ("web", s("url"), Some(s("url"))),
        "web_search" => ("search", s("query"), None),
        "search_docs" => ("docs", s("query"), None),
        "read_doc" => ("docs", s("ref"), None),
        "recall" => ("memory", s("query"), None),
        "recall_steps" => ("step", s("query"), None),
        "read_connection" => ("connection", s("name"), None),
        n if n.starts_with("mcp_") => ("tool", n.to_string(), None),
        _ => return None,
    };
    if label.is_empty() {
        return None;
    }
    let mut src = Source::new(kind, label);
    // Only web addresses are links: anything else a model wrote stays text.
    src.link = link.filter(|l| l.starts_with("https://") || l.starts_with("http://"));
    // A section it read opens as the passage (only a reference's shape).
    if name == "read_doc" {
        let r = src
            .label
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        if r.split_once('#').is_some_and(|(p, n)| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
                && n.parse::<u64>().is_ok()
        }) {
            src.cite = Some(r);
        }
    }
    Some(src)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_brief_numbers_sources_and_asks_for_disagreements() {
        let mut a = Source::new("memory", "Retry limit is 3");
        a.n = 1;
        a.date = Some("2026-11-30".into());
        a.flag = Some("memory holds a clash about this that is not settled yet".into());
        let mut b = Source::new("git", "src/importer.rs");
        b.n = 2;
        b.detail = "abc123 2026-11-20 Add retry".into();
        let t = prompt_text(&[a, b]);
        assert!(
            t.contains("[1] Memory, 2026-11-30: Retry limit is 3"),
            "{t}"
        );
        assert!(t.contains("Careful: memory holds a clash"), "{t}");
        assert!(
            t.contains("[2] Git history of: src/importer.rs\n    abc123"),
            "{t}"
        );
        assert!(t.contains("say so"), "{t}");
        assert_eq!(prompt_text(&[]), "");
    }

    #[test]
    fn tools_that_read_count_as_sources() {
        let f = used("read_file", &json!({"path": "src/a.rs"})).unwrap();
        assert_eq!((f.kind.as_str(), f.label.as_str()), ("file", "src/a.rs"));
        let w = used("web_fetch", &json!({"url": "https://example.com/x"})).unwrap();
        assert_eq!(w.link.as_deref(), Some("https://example.com/x"));
        let bad = used("web_fetch", &json!({"url": "javascript:alert(1)"})).unwrap();
        assert!(bad.link.is_none(), "only web addresses become links");
        assert!(used("write_file", &json!({"path": "a"})).is_none());
        assert!(used("read_file", &json!({})).is_none());
    }

    #[test]
    fn files_the_task_names_are_found_in_its_folder() {
        let dir = std::env::temp_dir().join(format!("forge-brief-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/importer.rs"), "x").unwrap();
        std::fs::write(dir.join("README.md"), "x").unwrap();
        let found = named_files(
            "Fix `src/importer.rs:42` and update README.md. See https://x.io/a.rs and ../secret.txt",
            &dir,
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found, vec!["src/importer.rs", "README.md"]);
    }
}
