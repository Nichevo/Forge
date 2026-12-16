//! Each project's living summary, and the project an ask most likely
//! belongs to.
//!
//! The summary is a short Markdown page in three parts: **Key facts**
//! (what the project is, how it runs, where things are), **What's been
//! learned** (what finished work found out) and **Open questions**. A
//! local model rewrites it after work in the project finishes, or when
//! the project's folder or docs packs change, keeping anything you wrote
//! yourself. Its tasks read it first, before single memory facts and past
//! tasks (see `brief.rs`). The same model pass suggests a group for a
//! project that has none (Coding, Research…), so the Tasks page can show
//! groups › projects › tasks without you sorting anything.
//!
//! The project guess is plain word matching (see `recall.rs`): no model,
//! so it can run as you type.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use anyhow::{bail, Result};
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;

use crate::store::{Project, ProjectNote, Store, TaskStatus};

/// The summary's parts, in order.
pub const SECTIONS: [&str; 3] = ["Key facts", "What's been learned", "Open questions"];

/// A summary longer than this is cut at a line.
pub const MAX_CHARS: usize = 3_000;

/// At most this many bullets in each part.
pub const MAX_BULLETS: usize = 10;

/// Minutes between two tries at refreshing one project, worked or not.
pub const GAP_MINUTES: i64 = 20;

/// At most this many finished tasks go into one refresh.
pub const MAX_WORK: usize = 8;

/// The project that holds tasks nobody sorted yet.
pub const UNSORTED: &str = "inbox";

/// One finished task, as the refresh reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Work {
    pub id: i64,
    pub title: String,
    pub ask: String,
    pub answer: String,
    /// `done` or `failed`.
    pub outcome: String,
    pub date: String,
}

/// Is this task the project's own work, as opposed to a bench task, a
/// trial or a bake-off that only borrowed the project?
fn own_work(t: &crate::store::Task) -> bool {
    !crate::bench::is_bench(t)
        && !t.batch.as_deref().is_some_and(|b| {
            b.starts_with("trial-") || b.starts_with("bakeoff-") || b.starts_with("holdout")
        })
}

/// The project's newest finished task (done or failed), if any.
pub fn newest_finished(store: &Store, project: &str) -> Result<Option<i64>> {
    Ok(store
        .list_tasks(Some(project))?
        .into_iter()
        .filter(|t| matches!(t.status, TaskStatus::Done | TaskStatus::Failed) && own_work(t))
        .map(|t| t.id)
        .max())
}

/// Finished tasks after `after` (the newest first, at most `MAX_WORK`),
/// returned oldest first so the model reads them in order.
pub fn finished_since(store: &Store, project: &str, after: Option<i64>) -> Result<Vec<Work>> {
    let mut tasks: Vec<_> = store
        .list_tasks(Some(project))?
        .into_iter()
        .filter(|t| matches!(t.status, TaskStatus::Done | TaskStatus::Failed) && own_work(t))
        .filter(|t| after.is_none_or(|a| t.id > a))
        .collect();
    tasks.sort_by_key(|t| std::cmp::Reverse(t.id));
    tasks.truncate(MAX_WORK);
    tasks.reverse();
    let mut out = Vec::new();
    for t in tasks {
        let answer = store
            .list_runs(Some(t.id))?
            .into_iter()
            .rev()
            .find(|r| !r.output.trim().is_empty())
            .map(|r| r.output)
            .unwrap_or_default();
        out.push(Work {
            id: t.id,
            title: t.title.clone(),
            ask: crate::tools::truncate_middle(t.spec.trim(), 400),
            answer: crate::tools::truncate_middle(
                crate::variety::strip_thinking(&answer).trim(),
                900,
            ),
            outcome: if t.status == TaskStatus::Done {
                "done".into()
            } else {
                "failed".into()
            },
            date: t.updated_at.date_naive().to_string(),
        });
    }
    Ok(out)
}

/// What the project's sources look like now: its folder's git commit (or,
/// outside git, its newest top-level file) and when each of its docs packs
/// was last built. A change means the summary may be out of date.
pub fn source_mark(root: Option<&Path>, packs: &[(String, Option<DateTime<Utc>>)]) -> String {
    let mut parts = Vec::new();
    if let Some(root) = root.filter(|r| r.is_dir()) {
        parts.push(format!("folder:{}", folder_mark(root)));
    }
    let mut packs: Vec<_> = packs.to_vec();
    packs.sort();
    for (slug, built) in packs {
        parts.push(format!(
            "docs:{slug}@{}",
            built.map(|b| b.timestamp()).unwrap_or(0)
        ));
    }
    parts.join(" ")
}

fn folder_mark(root: &Path) -> String {
    if root.join(".git").exists() {
        use crate::quiet::NoWindow;
        let out = std::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(root)
            .no_window()
            .output();
        if let Ok(o) = out {
            let head = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if o.status.success() && !head.is_empty() {
                return head.chars().take(12).collect();
            }
        }
    }
    let newest = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .take(500)
        .filter_map(|e| e.metadata().ok()?.modified().ok())
        .max();
    newest
        .map(|t| DateTime::<Utc>::from(t).timestamp().to_string())
        .unwrap_or_default()
}

/// Why the project's summary needs a refresh now, or `None`.
pub fn due(
    project: &Project,
    note: Option<&ProjectNote>,
    newest_task: Option<i64>,
    mark: &str,
    now: DateTime<Utc>,
) -> Option<&'static str> {
    if project.defaults.summary_off {
        return None;
    }
    if let Some(n) = note {
        if n.tried_at
            .is_some_and(|t| now - t < Duration::minutes(GAP_MINUTES))
        {
            return None;
        }
    }
    let body = note.map(|n| n.body.trim()).unwrap_or("");
    let taken = note.and_then(|n| n.last_task);
    if newest_task.is_some_and(|t| taken.is_none_or(|l| t > l)) {
        return Some("new finished work");
    }
    if body.is_empty() {
        // A project with a folder gets a first look even before any work.
        return project
            .root
            .as_deref()
            .filter(|r| Path::new(r).is_dir())
            .map(|_| "a first look at its folder");
    }
    let before = note.map(|n| n.mark.as_str()).unwrap_or("");
    (!mark.is_empty() && !before.is_empty() && mark != before).then_some("its sources changed")
}

/// What the refresh can see of the project's folder: its top-level names
/// and the start of its README.
pub fn folder_peek(root: &Path) -> String {
    let mut names: Vec<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with('.') || n == "target" || n == "node_modules" {
                return None;
            }
            let dir = e.file_type().ok()?.is_dir();
            Some(if dir { format!("{n}/") } else { n })
        })
        .collect();
    names.sort();
    names.truncate(60);
    let mut out = format!("Files at the top of the folder: {}", names.join(", "));
    for readme in ["README.md", "README.txt", "README", "readme.md"] {
        if let Ok(text) = std::fs::read_to_string(root.join(readme)) {
            out.push_str(&format!(
                "\n\n{readme} (start):\n{}",
                text.chars().take(1_500).collect::<String>()
            ));
            break;
        }
    }
    out
}

/// The messages that ask a model to rewrite the summary.
pub fn messages(
    project: &Project,
    note: Option<&ProjectNote>,
    work: &[Work],
    groups: &[String],
    folder: Option<&str>,
) -> (String, String) {
    let system = format!(
        "You keep a short, living summary of one project for its owner and for the AI models that work in it. \
         Rewrite the summary from the current one and the new information. Write plain, specific bullets, one fact each, \
         newest understanding first. Keep every line the owner wrote by hand unless new work clearly shows it is wrong; then correct it and say so. \
         Drop what is no longer true. Never invent facts, names, numbers or commands that are not in what you were given. \
         At most {MAX_BULLETS} bullets in each part.\n\n\
         Answer in exactly this form and nothing else:\n\
         GROUP: <one or two words naming the kind of project, e.g. Coding, Research, Writing, Around the house>\n\
         ## Key facts\n- what the project is, how to run or check it, where things are\n\
         ## What's been learned\n- what finished work found out, with the task number like (#12)\n\
         ## Open questions\n- what is still undecided or waiting on the owner\n\
         Leave a part with a single bullet \"- none yet\" when there is nothing for it."
    );
    let mut user = format!("Project: {}\n", project.name);
    if let Some(r) = &project.root {
        user.push_str(&format!("Folder: {r}\n"));
    }
    if let Some(c) = &project.check_cmd {
        user.push_str(&format!("Check command: {c}\n"));
    }
    if !groups.is_empty() {
        user.push_str(&format!(
            "Groups the owner already uses (reuse one if it fits): {}\n",
            groups.join(", ")
        ));
    }
    match note.map(|n| n.body.trim()).filter(|b| !b.is_empty()) {
        Some(b) => {
            let edited = note.is_some_and(|n| {
                n.edited_at
                    .is_some_and(|e| e >= n.updated_at - Duration::seconds(1))
            });
            user.push_str(&format!(
                "\nCurrent summary{}:\n{b}\n",
                if edited {
                    " (the owner edited it by hand last: keep their lines)"
                } else {
                    ""
                }
            ));
        }
        None => user.push_str("\nThere is no summary yet: write the first one.\n"),
    }
    if let Some(f) = folder {
        user.push_str(&format!("\nThe project's folder:\n{f}\n"));
    }
    if work.is_empty() {
        user.push_str("\nNo new finished work since the last summary.\n");
    } else {
        user.push_str("\nFinished work since the last summary, oldest first:\n");
        for w in work {
            user.push_str(&format!(
                "\n#{} {} ({}, {})\nAsked: {}\nAnswer: {}\n",
                w.id,
                w.title,
                w.outcome,
                w.date,
                w.ask,
                if w.answer.is_empty() {
                    "(none)"
                } else {
                    &w.answer
                }
            ));
        }
    }
    (system, user)
}

/// A model's rewrite, checked and tidied.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Rewrite {
    /// The group it suggests, if it gave one.
    pub group: Option<String>,
    pub body: String,
}

/// Read a model's reply: the group line and the three parts. Fails when
/// a part is missing, so a rambling answer never replaces a good summary.
pub fn parse(reply: &str) -> Result<Rewrite> {
    let text = crate::variety::strip_thinking(reply).trim();
    let text = text
        .trim_start_matches("```markdown")
        .trim_start_matches("```md")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let mut group = None;
    let mut parts: HashMap<usize, Vec<String>> = HashMap::new();
    let mut at: Option<usize> = None;
    for line in text.lines() {
        let l = line.trim();
        if let Some(g) = l
            .strip_prefix("GROUP:")
            .or_else(|| l.strip_prefix("Group:"))
        {
            let g: String = g
                .trim()
                .trim_matches(|c: char| c == '*' || c == '"' || c == '.')
                .chars()
                .take(30)
                .collect();
            if !g.is_empty() {
                group = Some(g);
            }
            continue;
        }
        if let Some(h) = l.strip_prefix('#') {
            let h = h.trim_start_matches('#').trim().trim_end_matches(':');
            at = SECTIONS.iter().position(|s| s.eq_ignore_ascii_case(h));
            continue;
        }
        let Some(i) = at else { continue };
        let bullet = l
            .strip_prefix("- ")
            .or_else(|| l.strip_prefix("* "))
            .or_else(|| l.strip_prefix("• "))
            .map(str::trim);
        if let Some(b) = bullet.filter(|b| !b.is_empty()) {
            let list = parts.entry(i).or_default();
            if list.len() < MAX_BULLETS {
                list.push(b.to_string());
            }
        }
    }
    let missing: Vec<&str> = SECTIONS
        .iter()
        .enumerate()
        .filter(|(i, _)| !parts.contains_key(i))
        .map(|(_, s)| *s)
        .collect();
    if !missing.is_empty() {
        bail!("the model's summary had no {} part", missing.join(" or "));
    }
    let mut body = String::new();
    for (i, s) in SECTIONS.iter().enumerate() {
        body.push_str(&format!("## {s}\n"));
        for b in &parts[&i] {
            body.push_str(&format!("- {b}\n"));
        }
        body.push('\n');
    }
    Ok(Rewrite {
        group,
        body: cut(body.trim_end(), MAX_CHARS),
    })
}

/// `text` cut to at most `max` characters, at a line.
pub fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out = String::new();
    for line in text.lines() {
        if out.chars().count() + line.chars().count() + 1 > max {
            break;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim_end().to_string()
}

/// The summary as a task's brief shows it: the parts with something in
/// them, without "none yet" lines.
pub fn brief_text(body: &str) -> String {
    let mut out = String::new();
    for line in body.lines() {
        let l = line.trim();
        if l.is_empty() || l.eq_ignore_ascii_case("- none yet") {
            continue;
        }
        out.push_str(l);
        out.push('\n');
    }
    // Headings with nothing under them go.
    let lines: Vec<&str> = out.lines().collect();
    let mut kept = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let heading = l.starts_with('#');
        let next_heading = lines.get(i + 1).is_none_or(|n| n.starts_with('#'));
        if heading && next_heading {
            continue;
        }
        kept.push(*l);
    }
    kept.join("\n")
}

/// A project an ask may belong to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Guess {
    pub project: String,
    /// 0 to 1: the share of the ask's word weight found in the project.
    pub score: f64,
    /// Forge is sure enough to file the ask there by itself.
    pub sure: bool,
}

/// The projects `text` most likely belongs to, best first, from their
/// names, groups, summaries and past tasks. Tasks nobody sorted (the
/// inbox) and bench work don't count as evidence.
pub fn guess(store: &Store, text: &str, k: usize) -> Result<Vec<Guess>> {
    let text = text.trim();
    // Two-letter words ("in", "to", "of") are in nearly every task, so
    // they would pull an ask towards the busiest project.
    let query = crate::recall::words(text)
        .into_iter()
        .filter(|w| w.chars().count() >= 3)
        .collect::<Vec<_>>()
        .join(" ");
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let projects: Vec<Project> = store
        .list_projects()?
        .into_iter()
        .filter(|p| p.name != UNSORTED)
        .collect();
    if projects.is_empty() {
        return Ok(Vec::new());
    }
    let notes: HashMap<String, String> = store
        .project_notes()?
        .into_iter()
        .map(|n| (n.project, n.body))
        .collect();
    let mut index = crate::recall::WordIndex::new();
    for p in &projects {
        let note = notes.get(&p.name).map(String::as_str).unwrap_or("");
        index.add(
            &p.name,
            &format!("{} {} {} {}", p.name, p.name, p.group, brief_text(note)),
        );
    }
    let names: HashSet<&str> = projects.iter().map(|p| p.name.as_str()).collect();
    for t in store.list_tasks(None)?.into_iter().rev().take(2_000) {
        if !names.contains(t.project.as_str()) || !own_work(&t) {
            continue;
        }
        index.add(
            &t.project,
            &format!(
                "{} {}",
                t.title,
                t.spec.chars().take(300).collect::<String>()
            ),
        );
    }
    let lower = text.to_lowercase();
    let mut best: HashMap<String, (f64, usize)> = HashMap::new();
    for h in index.search(&query, 60, &HashSet::new()) {
        let e = best
            .entry(index.piece(h.piece).label.clone())
            .or_insert((0.0, 0));
        e.0 = e.0.max(h.score);
        e.1 += 1;
    }
    for p in &projects {
        // The ask names the project: strong evidence on its own.
        let n = p.name.to_lowercase();
        let named = n.len() >= 3
            && lower
                .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
                .any(|w| w == n)
            || (n.contains(' ') || n.contains('-')) && lower.contains(&n);
        if named {
            best.entry(p.name.clone()).or_insert((0.0, 0)).0 += 0.5;
        }
    }
    let mut out: Vec<Guess> = best
        .into_iter()
        .map(|(project, (top, hits))| Guess {
            project,
            score: (top + 0.04 * (hits.saturating_sub(1).min(5) as f64)).min(1.0),
            sure: false,
        })
        .filter(|g| g.score >= 0.12)
        .collect();
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.project.cmp(&b.project))
    });
    if let Some(first) = out.first() {
        let second = out.get(1).map(|g| g.score).unwrap_or(0.0);
        let sure = first.score >= 0.35 && first.score >= second * 1.4;
        out[0].sure = sure;
    }
    out.truncate(k);
    Ok(out)
}

/// The groups in use, most used first, then by name.
pub fn groups_in_use(projects: &[Project]) -> Vec<String> {
    let mut count: HashMap<&str, usize> = HashMap::new();
    for p in projects {
        if !p.group.trim().is_empty() {
            *count.entry(p.group.trim()).or_default() += 1;
        }
    }
    let mut out: Vec<(&str, usize)> = count.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    out.into_iter().map(|(g, _)| g.to_string()).collect()
}

/// A group name as typed, matched to one in use when only the case or
/// spacing differs.
pub fn tidy_group(group: &str, in_use: &[String]) -> String {
    let g: String = group.split_whitespace().collect::<Vec<_>>().join(" ");
    in_use
        .iter()
        .find(|u| u.eq_ignore_ascii_case(&g))
        .cloned()
        .unwrap_or(g)
}

#[cfg(test)]
mod tests;
