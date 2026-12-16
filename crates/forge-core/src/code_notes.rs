//! Notes beside your code: notes you leave on lines on the Code page,
//! found again when the file changes, given to Ctrl+K asks about those
//! lines and to tasks in the project, and handed to one task with "Fix my
//! notes". The store keeps them (`store/code_notes.rs`).

use crate::store::CodeNote;
use std::path::Path;

/// The longest anchor kept: enough to find a line again.
const ANCHOR_CHARS: usize = 200;
/// Lines either side of a selection whose notes a Ctrl+K ask is given.
pub const ASK_SLACK: i64 = 3;
/// Notes a task's brief lists at most.
pub const BRIEF_NOTES: usize = 15;

/// What a note remembers of its line, to find it again.
pub fn anchor_of(text: &str, line: i64) -> String {
    text.lines()
        .nth((line.max(1) - 1) as usize)
        .unwrap_or("")
        .trim()
        .chars()
        .take(ANCHOR_CHARS)
        .collect()
}

/// Where a note's line is now. The same line if it still reads the same;
/// else the nearest line that does; else the old number (kept inside the
/// file), with `false` to say its line wasn't found.
pub fn relocate(text: &str, line: i64, anchor: &str) -> (i64, bool) {
    let lines: Vec<&str> = text.lines().collect();
    let count = lines.len().max(1) as i64;
    let anchor = anchor.trim();
    let same = |i: usize| {
        lines
            .get(i)
            .is_some_and(|l| l.trim().chars().take(ANCHOR_CHARS).eq(anchor.chars()))
    };
    let at = (line.max(1) - 1) as usize;
    if anchor.is_empty() || same(at) {
        return (line.clamp(1, count), true);
    }
    let best = (0..lines.len())
        .filter(|&i| same(i))
        .min_by_key(|&i| (i as i64 - at as i64).abs());
    match best {
        Some(i) => (i as i64 + 1, true),
        None => (line.clamp(1, count), false),
    }
}

/// The notes on or near lines `first`..=`last`.
pub fn near(notes: &[CodeNote], first: i64, last: i64) -> Vec<&CodeNote> {
    notes
        .iter()
        .filter(|n| n.line >= first - ASK_SLACK && n.line <= last + ASK_SLACK)
        .collect()
}

/// The words a Ctrl+K ask is given about the person's notes there.
pub fn ask_text(notes: &[&CodeNote]) -> String {
    if notes.is_empty() {
        return String::new();
    }
    let mut s = String::from("Notes the person left on these lines (take them into account):");
    for n in notes {
        s.push_str(&format!("\n- line {}: {}", n.line, one_line(&n.body)));
    }
    s
}

/// The notes under a project's folder, as paths from that folder.
pub fn under(root: &Path, notes: Vec<CodeNote>) -> Vec<(String, CodeNote)> {
    notes
        .into_iter()
        .filter_map(|n| {
            let folder = Path::new(&n.folder);
            let rest = folder.strip_prefix(root).ok()?;
            let prefix = rest.to_string_lossy().replace('\\', "/");
            let path = if prefix.is_empty() {
                n.path.clone()
            } else {
                format!("{}/{}", prefix.trim_end_matches('/'), n.path)
            };
            Some((path, n))
        })
        .collect()
}

/// The open notes for a task's brief: ones no other task is working on.
pub fn brief_text(notes: &[(String, CodeNote)], task: i64) -> String {
    notes
        .iter()
        .filter(|(_, n)| n.task_id.is_none() || n.task_id == Some(task))
        .take(BRIEF_NOTES)
        .map(|(p, n)| format!("- {p}:{}: {}", n.line, one_line(&n.body)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// "Fix my notes": one task's title and words for every note given, each
/// with the line it is on now.
pub fn fix_task(label: &str, notes: &[(String, CodeNote)]) -> (String, String) {
    let files: std::collections::BTreeSet<&str> = notes.iter().map(|(p, _)| p.as_str()).collect();
    let title = if files.len() == 1 {
        let f = files.iter().next().copied().unwrap_or(label);
        let name = f.rsplit('/').next().unwrap_or(f);
        format!(
            "Fix my {} in {name}",
            if notes.len() == 1 { "note" } else { "notes" }
        )
    } else {
        format!("Fix my notes in {} files of {label}", files.len())
    };
    let mut spec = String::from(
        "I left these notes on lines of my code on the Code page. Work through each one: \
make the change it asks for, or, if it is a question, answer it. Change only what the notes need, \
keep my style, and say for each note what you did (or why you left it).\n",
    );
    for (p, n) in notes {
        spec.push_str(&format!("\n- `{p}` line {}", n.line));
        if !n.anchor.trim().is_empty() {
            spec.push_str(&format!(" (`{}`)", n.anchor.trim()));
        }
        spec.push_str(&format!(": {}", n.body.trim()));
    }
    spec.push_str("\n\nThe line numbers are from when the notes were read; find each line again before you change it.");
    (title, spec)
}

fn one_line(s: &str) -> String {
    let t = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() > 300 {
        t.chars().take(300).collect::<String>() + "…"
    } else {
        t
    }
}

#[cfg(test)]
mod tests;
