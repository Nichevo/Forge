//! Where a task keeps its files, and asking for a real folder.
//!
//! A task works in its epic's space if it has one, else its project's
//! folder, else a scratch folder that only it sees. An epic's space is
//! `own` (a folder Forge makes for it in its data folder, which every step
//! shares) or a folder on this PC. A task in a scratch folder can ask for
//! real space with `ask_for_space`: the person picks on a question card,
//! and the answer is settled when the task runs again.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::Serialize;

use crate::question::{Asked, Choice, Item};
use crate::store::{Store, Task};

/// An epic's `space` for a folder of its own.
pub const OWN: &str = "own";

/// The first line of an `ask_for_space` question; how it is found again.
pub const ASK_INTRO: &str = "This step asks for a real folder to keep its work in.";

/// The answers on the card, as the person picks them.
pub const ANSWER_OWN: &str = "Give it a folder of its own";
pub const ANSWER_FOLDER: &str = "Use this folder:";
pub const ANSWER_KEEP: &str = "No, keep it in scratch";

/// The folder Forge makes for an epic whose space is `own`.
pub fn epic_folder(data_dir: &Path, epic_id: i64) -> PathBuf {
    data_dir.join("epics").join(format!("epic-{epic_id}"))
}

/// The folder Forge makes for a task (not in an epic) given space of its own.
pub fn task_folder(data_dir: &Path, task_id: i64) -> PathBuf {
    data_dir.join("spaces").join(format!("task-{task_id}"))
}

/// Where scratch folders live.
pub fn scratch_root(data_dir: &Path) -> PathBuf {
    data_dir.join("workspaces")
}

/// An epic's space as a folder: `None` means its project's folder.
pub fn epic_space(data_dir: &Path, epic_id: i64, space: &str) -> Option<PathBuf> {
    match space.trim() {
        "" => None,
        OWN => Some(epic_folder(data_dir, epic_id)),
        path => Some(PathBuf::from(path)),
    }
}

/// The folder a task works in (or works on a copy of, for a git
/// repository): its epic's space, else its project's folder. `None` means
/// it gets a scratch folder. An epic's own folder is made here.
pub fn root_for(store: &Store, data_dir: &Path, task: &Task) -> Result<Option<PathBuf>> {
    if let Some(e) = task
        .epic_id
        .and_then(|id| store.get_epic(id).ok().flatten())
    {
        if let Some(dir) = epic_space(data_dir, e.id, &e.space) {
            if e.space.trim() == OWN {
                std::fs::create_dir_all(&dir)?;
            }
            return Ok(Some(dir));
        }
    }
    Ok(store
        .get_project(&task.project)?
        .and_then(|p| p.root)
        .map(PathBuf::from))
}

/// Read a space you picked: `own`, `project` (or empty) for the
/// project's folder, or a folder on this PC, which must exist.
pub fn parse_choice(choice: &str) -> Result<String> {
    let c = choice.trim();
    match c.to_lowercase().as_str() {
        "" | "project" => Ok(String::new()),
        OWN => Ok(OWN.to_string()),
        _ => {
            let p = Path::new(c);
            if !p.is_absolute() {
                anyhow::bail!("give the folder's full path, e.g. D:\\Work\\recipes");
            }
            if !p.is_dir() {
                anyhow::bail!("there is no folder {c} on this PC; make it first, or pick another");
            }
            Ok(c.to_string())
        }
    }
}

/// What kind of folder a task is in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A folder only this task sees, in Forge's data folder.
    Scratch,
    /// A folder every step of the epic shares.
    Epic,
    /// Its own copy of a git repository, on a branch.
    Branch,
    /// A folder on this PC, changed in place.
    Folder,
}

pub fn kind_of(data_dir: &Path, task: &Task, path: &Path, branch: Option<&str>) -> Kind {
    if branch.is_some() {
        Kind::Branch
    } else if path.starts_with(scratch_root(data_dir)) {
        Kind::Scratch
    } else if task.epic_id.is_some() {
        Kind::Epic
    } else {
        Kind::Folder
    }
}

/// What a task is told about its folder, so it knows whether later steps
/// and the person will see what it writes, and when to ask for space.
pub fn note(kind: &Kind, task: &Task, branch: Option<&str>, may_ask: bool) -> String {
    let ask = if may_ask {
        " If you are making files that later steps or the person need (data, code, a site, \
         documents), call ask_for_space before you write them."
    } else {
        ""
    };
    match kind {
        Kind::Scratch if task.epic_id.is_some() => format!(
            "Your folder is a scratch folder only this step can see: later steps of the epic \
             cannot open it, and the person does not look in it. Hand on what matters in your \
             answer.{ask}"
        ),
        Kind::Scratch => format!(
            "Your folder is a scratch folder Forge keeps for this task; the person does not \
             look in it.{ask}"
        ),
        Kind::Epic => format!(
            "Your folder is shared by every step of epic #{}: files earlier steps wrote are \
             here, and later steps see what you write. Say in your answer which files you \
             made or changed.",
            task.epic_id.unwrap_or_default()
        ),
        Kind::Branch => format!(
            "Your folder is your own copy of the project's git repository, on branch {}. \
             Commit your work there.",
            branch.unwrap_or("of its own")
        ),
        Kind::Folder => {
            "Your folder is a real folder on the person's PC. Change only what the task needs."
                .to_string()
        }
    }
}

/// The question `ask_for_space` puts to the person.
pub fn question(reason: &str, epic_id: Option<i64>) -> Asked {
    let own = match epic_id {
        Some(e) => format!(
            "Forge makes a folder in its data folder that every step of epic #{e} shares, \
             with one Python container"
        ),
        None => "Forge makes a folder in its data folder for this task".to_string(),
    };
    Asked {
        intro: ASK_INTRO.to_string(),
        questions: vec![Item {
            question: "Where should it keep its work?".to_string(),
            why: reason.trim().to_string(),
            options: vec![
                Choice {
                    answer: ANSWER_OWN.to_string(),
                    leads_to: own,
                },
                Choice {
                    answer: ANSWER_FOLDER.to_string(),
                    leads_to: "type the folder's full path after it, e.g. D:\\Work\\recipes"
                        .to_string(),
                },
                Choice {
                    answer: ANSWER_KEEP.to_string(),
                    leads_to: "the step hands its work on in its answer".to_string(),
                },
            ],
            recommended: Some(0),
            recommended_why: "later steps can see what this one makes".to_string(),
        }],
        handoff: None,
    }
}

/// What the person's answer asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    Own,
    Folder(PathBuf),
    Keep,
    /// "Use this folder:" with no folder after it.
    NoFolder,
}

/// Read the person's answer: a folder path wins, then "keep", then "own".
pub fn parse_answer(answer: &str) -> Wanted {
    if let Some(p) = find_path(answer) {
        return Wanted::Folder(p);
    }
    let low = answer.to_lowercase();
    if low.contains(&ANSWER_FOLDER.to_lowercase()) {
        return Wanted::NoFolder;
    }
    if low.contains("scratch") || low.trim_start().starts_with("no") {
        return Wanted::Keep;
    }
    Wanted::Own
}

fn find_path(text: &str) -> Option<PathBuf> {
    let clean = |s: &str| {
        s.trim()
            .trim_matches(|c| c == '"' || c == '\'' || c == '`')
            .trim_end_matches(['.', ','])
            .to_string()
    };
    for line in text.lines() {
        let line = match line.find(':').filter(|_| {
            line.to_lowercase()
                .starts_with(&ANSWER_FOLDER.to_lowercase())
        }) {
            Some(i) => &line[i + 1..],
            None => line,
        };
        let b = line.as_bytes();
        // A Windows drive path, C:\ or C:/.
        for i in 0..b.len().saturating_sub(2) {
            if b[i].is_ascii_alphabetic()
                && b[i + 1] == b':'
                && (b[i + 2] == b'\\' || b[i + 2] == b'/')
                && (i == 0 || !b[i - 1].is_ascii_alphanumeric())
            {
                let p = clean(&line[i..]);
                if p.len() > 3 {
                    return Some(PathBuf::from(p));
                }
            }
        }
        // A network share or an absolute path elsewhere.
        let t = line.trim();
        if t.starts_with("\\\\") || (t.starts_with('/') && t.len() > 1) {
            return Some(PathBuf::from(clean(t)));
        }
    }
    None
}

/// Settle an answered `ask_for_space` question before the task runs
/// again: give the epic (or the task) the folder picked, and copy what the
/// scratch folder already holds into it. Returns what was done, also kept
/// as a note on the task; `None` if there was nothing to settle.
pub fn settle(store: &Store, data_dir: &Path, task: &Task) -> Result<Option<String>> {
    let notes = store.list_notes(task.id)?;
    let Some(q) = notes
        .iter()
        .rposition(|n| n.kind == "question" && n.body.starts_with(ASK_INTRO))
    else {
        return Ok(None);
    };
    let after = &notes[q + 1..];
    if after.iter().any(|n| n.kind == "space") {
        return Ok(None);
    }
    let answer: Vec<&str> = after
        .iter()
        .filter(|n| {
            n.author == "you" && matches!(n.kind.as_str(), "answer" | "message" | "correction")
        })
        .map(|n| n.body.trim())
        .collect();
    // It only runs again before you answer when you press Run without
    // answering: that goes with the recommended answer, as the card says.
    let (wanted, before) = if answer.is_empty() {
        (
            Wanted::Own,
            "You carried on without answering, so it went with a folder of its own. ",
        )
    } else {
        (parse_answer(&answer.join("\n")), "")
    };
    let said = |text: String| -> Result<Option<String>> {
        let text = format!("{before}{text}");
        store.add_note(task.id, "forge", "space", &text)?;
        Ok(Some(text))
    };
    let target = match wanted {
        Wanted::Keep => return said("Kept in its scratch folder, as you said.".into()),
        Wanted::NoFolder => {
            return said(
                "No folder was named after \"Use this folder:\", so it stays in its scratch \
                 folder. Ask it again with the folder's full path."
                    .into(),
            )
        }
        Wanted::Folder(p) if !p.is_dir() => {
            return said(format!(
                "There is no folder {} on this PC, so it stays in its scratch folder. Make the \
                 folder, or name one that exists, and ask it again.",
                p.display()
            ))
        }
        Wanted::Folder(p) => p,
        Wanted::Own => match task.epic_id {
            Some(e) => epic_folder(data_dir, e),
            None => task_folder(data_dir, task.id),
        },
    };
    std::fs::create_dir_all(&target)?;
    // Keep what it already made.
    let copied = match task.workspace.as_deref().map(Path::new) {
        Some(old) if old.starts_with(scratch_root(data_dir)) && old.is_dir() => {
            copy_missing(old, &target)?
        }
        _ => 0,
    };
    let own = target.starts_with(data_dir);
    match task.epic_id {
        Some(e) => {
            let space = if target == epic_folder(data_dir, e) {
                OWN.to_string()
            } else {
                target.to_string_lossy().to_string()
            };
            store.set_epic_space(e, &space)?;
            store.add_epic_log(
                e,
                "space",
                &format!(
                    "Step #{} asked for space; every step now works in {}.",
                    task.id,
                    target.display()
                ),
            )?;
            // It starts again in the epic's folder.
            store.clear_task_workspace(task.id)?;
        }
        None => store.set_task_workspace(task.id, &target.to_string_lossy(), None)?,
    }
    let mut text = format!(
        "Now works in {}{}.",
        target.display(),
        match (task.epic_id, own) {
            (Some(_), true) => ", a folder of the epic's own that every step shares",
            (Some(_), false) => ", which every step of the epic shares",
            (None, true) => ", a folder of its own",
            (None, false) => "",
        }
    );
    if copied > 0 {
        text.push_str(&format!(
            " {copied} file(s) from its scratch folder were copied there."
        ));
    }
    said(text)
}

/// Copy files from `from` into `to`, leaving any that are already there.
/// Returns how many were copied.
fn copy_missing(from: &Path, to: &Path) -> Result<usize> {
    let mut n = 0;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let src = entry.path();
        let dst = to.join(entry.file_name());
        let ty = entry.file_type()?;
        if ty.is_dir() {
            std::fs::create_dir_all(&dst)?;
            n += copy_missing(&src, &dst)?;
        } else if ty.is_file() && !dst.exists() {
            std::fs::copy(&src, &dst)?;
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_read() {
        assert_eq!(parse_answer(ANSWER_OWN), Wanted::Own);
        assert_eq!(parse_answer(ANSWER_KEEP), Wanted::Keep);
        assert_eq!(parse_answer("Use this folder:"), Wanted::NoFolder);
        assert_eq!(
            parse_answer("Use this folder: D:\\Work\\recipes"),
            Wanted::Folder(PathBuf::from("D:\\Work\\recipes"))
        );
        assert_eq!(
            parse_answer("put it in D:/Data/x."),
            Wanted::Folder(PathBuf::from("D:/Data/x"))
        );
        assert_eq!(
            parse_answer("Use this folder: /home/me/work"),
            Wanted::Folder(PathBuf::from("/home/me/work"))
        );
    }

    #[test]
    fn carrying_on_without_an_answer_goes_with_a_folder_of_its_own() {
        let store = Store::open_in_memory().unwrap();
        let data = std::env::temp_dir().join(format!("forge-space-{}", std::process::id()));
        let epic = store.add_epic("p", "Goal", "", false).unwrap();
        store.set_epic_space(epic, "").unwrap();
        let t = store
            .add_task(&crate::store::NewTask {
                project: "p".into(),
                title: "Step".into(),
                epic_id: Some(epic),
                ..Default::default()
            })
            .unwrap();
        // Nothing asked yet: nothing to settle.
        assert_eq!(settle(&store, &data, &t).unwrap(), None);
        let q = question("files for later", Some(epic)).text();
        store.add_note(t.id, "m", "question", &q).unwrap();
        let done = settle(&store, &data, &t).unwrap().unwrap();
        assert!(
            done.starts_with("You carried on without answering"),
            "{done}"
        );
        assert_eq!(store.get_epic(epic).unwrap().unwrap().space, OWN);
        assert!(epic_folder(&data, epic).is_dir());
        // Settled once only.
        assert_eq!(settle(&store, &data, &t).unwrap(), None);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn the_question_recommends_a_folder_of_its_own() {
        let q = question("200 recipe files for the search step", Some(4));
        assert!(q.text().starts_with(ASK_INTRO));
        assert_eq!(q.questions[0].default_answer(), Some(ANSWER_OWN));
        assert!(q.text().contains("epic #4"));
    }
}
