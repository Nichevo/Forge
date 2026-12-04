//! Rules: short instructions every task follows, for one project or for all
//! of them. A correction you make once ("use NZD", "never touch the
//! migrations folder") can be saved as a rule so you don't make it again.
//!
//! Unlike memory, which is searched for what bears on a task, every rule is
//! given to every task it covers.

use std::collections::BTreeMap;

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

use crate::store::Store;

const SETTING: &str = "rules";
/// Rules are kept short so they don't crowd out the task.
pub const MAX_CHARS: usize = 400;
pub const MAX_RULES: usize = 40;

/// Where the rules start in a model's instructions.
pub const HEAD: &str = "Rules from the person for this work (always follow them)";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    /// Rules for every project.
    pub all: Vec<String>,
    /// Rules for one project, by its name.
    pub projects: BTreeMap<String, Vec<String>>,
}

impl Rules {
    pub fn load(store: &Store) -> Result<Self> {
        Ok(store
            .get_setting(SETTING)?
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default())
    }

    pub fn save(&self, store: &Store) -> Result<()> {
        store.set_setting(SETTING, &serde_json::to_value(self)?)
    }

    /// The rules a task in `project` follows: everyone's first.
    pub fn for_project(&self, project: &str) -> Vec<String> {
        let mut out = self.all.clone();
        out.extend(self.projects.get(project).cloned().unwrap_or_default());
        out
    }

    fn list_mut(&mut self, project: Option<&str>) -> &mut Vec<String> {
        match project {
            Some(p) => self.projects.entry(p.to_string()).or_default(),
            None => &mut self.all,
        }
    }

    /// Add a rule; one already there is not added twice.
    pub fn add(&mut self, project: Option<&str>, text: &str) -> Result<String> {
        let text = tidy(text);
        if text.is_empty() {
            bail!("write the rule first");
        }
        if text.chars().count() > MAX_CHARS {
            bail!("keep a rule under {MAX_CHARS} characters; it is given to every task");
        }
        let list = self.list_mut(project);
        if !list.iter().any(|r| r.eq_ignore_ascii_case(&text)) {
            if list.len() >= MAX_RULES {
                bail!("there are already {MAX_RULES} rules here; remove one first");
            }
            list.push(text.clone());
        }
        Ok(text)
    }

    /// Remove a rule. True if it was there.
    pub fn remove(&mut self, project: Option<&str>, text: &str) -> bool {
        let text = tidy(text);
        let list = self.list_mut(project);
        let before = list.len();
        list.retain(|r| !r.eq_ignore_ascii_case(&text));
        let removed = list.len() != before;
        self.projects.retain(|_, v| !v.is_empty());
        removed
    }
}

/// One line, no leading bullet, spaces squeezed.
fn tidy(text: &str) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    one.trim_start_matches(['-', '*', '•', ' '])
        .trim()
        .to_string()
}

/// The rules paragraph for a task's instructions, if there are any.
pub fn paragraph(store: &Store, project: &str) -> Option<String> {
    let rules = Rules::load(store).ok()?.for_project(project);
    if rules.is_empty() {
        return None;
    }
    let lines: Vec<String> = rules.iter().map(|r| format!("- {r}")).collect();
    Some(format!("{HEAD}:\n{}", lines.join("\n")))
}

const DISMISSED: &str = "rule_suggestions_dismissed";
/// Corrections that say much the same thing this many times become a
/// suggested rule.
pub const SUGGEST_AFTER: usize = 2;

/// A rule Forge suggests because you made much the same correction on
/// more than one task.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Suggestion {
    /// The rule, worded from your latest correction.
    pub text: String,
    /// The project, when every correction was in the same one.
    pub project: Option<String>,
    /// The tasks you corrected, newest first.
    pub tasks: Vec<i64>,
    /// Your corrections, as you wrote them.
    pub said: Vec<String>,
}

/// The words that carry a correction's meaning.
fn key_words(text: &str) -> std::collections::BTreeSet<String> {
    const STOP: &[&str] = &[
        "the",
        "and",
        "for",
        "with",
        "that",
        "this",
        "are",
        "was",
        "from",
        "you",
        "your",
        "not",
        "but",
        "have",
        "has",
        "can",
        "will",
        "into",
        "about",
        "what",
        "when",
        "how",
        "use",
        "please",
        "should",
        "would",
        "could",
        "always",
        "never",
        "dont",
        "don't",
        "its",
        "it's",
        "all",
        "any",
        "them",
        "they",
        "then",
        "than",
        "instead",
        "again",
        "just",
        "also",
        "assumption",
        "wrong",
        "here",
        "there",
        "one",
    ];
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2 && !STOP.contains(w))
        .map(|w| w.trim_end_matches('s').to_string())
        .collect()
}

/// How alike two corrections are, from 0 to 1.
fn alike(a: &std::collections::BTreeSet<String>, b: &std::collections::BTreeSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let shared = a.intersection(b).count() as f64;
    shared / (a.len().min(b.len()) as f64)
}

/// How comments on a task's diff start when they are sent back together.
pub const COMMENTS_LEAD: &str = "Comments on your changes; fix each one:";
/// How bug hunt findings start when sent back. They are a model's words.
pub const BUGHUNT_LEAD: &str = "A bug hunt over your changes found these";

/// What a correction says, as one or more pieces: comments on a diff are
/// each their own ("- src/a.py, line 4 (`x = 1`): use a constant" gives
/// "use a constant"); bug hunt findings are not yours, so none.
fn pieces(body: &str) -> Vec<String> {
    let b = body.trim_start();
    if b.starts_with(BUGHUNT_LEAD) {
        return Vec::new();
    }
    if b.starts_with(COMMENTS_LEAD) {
        return b
            .lines()
            .skip(1)
            .filter_map(|l| l.trim().strip_prefix("- "))
            .filter_map(|l| l.split_once("): ").map(|(_, said)| tidy(said)))
            .filter(|said| !said.is_empty())
            .map(|said| said.chars().take(MAX_CHARS).collect())
            .collect();
    }
    vec![wording(body)]
}

/// The first line of a correction, without the "assumption is wrong" lead-in.
fn wording(body: &str) -> String {
    let first = body.lines().next().unwrap_or("").trim();
    let first = match first.split_once("\" is wrong: ") {
        Some((_, rest)) => rest,
        None => first,
    };
    tidy(first).chars().take(MAX_CHARS).collect()
}

/// Rules to suggest: corrections you made on two or more tasks that say
/// much the same thing, and are not rules or dismissed already.
pub fn suggestions(store: &Store) -> Result<Vec<Suggestion>> {
    let rules = Rules::load(store)?;
    let mut existing: Vec<std::collections::BTreeSet<String>> =
        rules.all.iter().map(|r| key_words(r)).collect();
    for list in rules.projects.values() {
        existing.extend(list.iter().map(|r| key_words(r)));
    }
    let dismissed: Vec<String> = store
        .get_setting(DISMISSED)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    // Each comment on a diff counts as a correction of its own.
    let notes: Vec<(i64, String)> = store
        .notes_of_kind("correction", 400)?
        .into_iter()
        .filter(|n| n.author == "you")
        .flat_map(|n| {
            let id = n.task_id;
            pieces(&n.body).into_iter().map(move |p| (id, p))
        })
        .collect();
    let words: Vec<_> = notes.iter().map(|(_, p)| key_words(p)).collect();
    let mut used = vec![false; notes.len()];
    let mut out = Vec::new();
    for i in 0..notes.len() {
        if used[i] || words[i].len() < 2 {
            continue;
        }
        let group: Vec<usize> = (i..notes.len())
            .filter(|&j| !used[j] && alike(&words[i], &words[j]) >= 0.6)
            .collect();
        let mut tasks: Vec<i64> = group.iter().map(|&j| notes[j].0).collect();
        tasks.dedup();
        let mut distinct = tasks.clone();
        distinct.sort_unstable();
        distinct.dedup();
        if distinct.len() < SUGGEST_AFTER {
            continue;
        }
        for &j in &group {
            used[j] = true;
        }
        let text = notes[i].1.clone();
        if existing.iter().any(|r| alike(r, &words[i]) >= 0.6)
            || dismissed.iter().any(|d| d.eq_ignore_ascii_case(&text))
        {
            continue;
        }
        let projects: Vec<String> = distinct
            .iter()
            .filter_map(|id| store.get_task(*id).ok().flatten().map(|t| t.project))
            .collect();
        let project = projects
            .first()
            .filter(|p| projects.iter().all(|q| q == *p))
            .cloned();
        out.push(Suggestion {
            text,
            project,
            tasks: distinct.into_iter().rev().collect(),
            said: group.iter().map(|&j| notes[j].1.clone()).collect(),
        });
    }
    Ok(out)
}

/// Stop suggesting a rule.
pub fn dismiss_suggestion(store: &Store, text: &str) -> Result<()> {
    let mut dismissed: Vec<String> = store
        .get_setting(DISMISSED)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let text = tidy(text);
    if !dismissed.iter().any(|d| d.eq_ignore_ascii_case(&text)) {
        dismissed.push(text);
    }
    if dismissed.len() > 200 {
        dismissed.remove(0);
    }
    store.set_setting(DISMISSED, &serde_json::to_value(dismissed)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_cover_their_project_and_everyone() {
        let store = Store::open_in_memory().unwrap();
        let mut r = Rules::load(&store).unwrap();
        r.add(None, "  - Show money in NZD ").unwrap();
        r.add(Some("forge"), "Never edit merged migrations")
            .unwrap();
        r.add(Some("forge"), "never edit merged   migrations")
            .unwrap();
        r.save(&store).unwrap();
        let r = Rules::load(&store).unwrap();
        assert_eq!(
            r.for_project("forge"),
            vec!["Show money in NZD", "Never edit merged migrations"]
        );
        assert_eq!(r.for_project("other"), vec!["Show money in NZD"]);
        let p = paragraph(&store, "forge").unwrap();
        assert!(p.starts_with(HEAD) && p.contains("- Never edit merged migrations"));
        assert!(paragraph(&Store::open_in_memory().unwrap(), "x").is_none());
    }

    #[test]
    fn rules_can_be_removed_and_must_be_short() {
        let mut r = Rules::default();
        r.add(Some("a"), "one").unwrap();
        assert!(r.remove(Some("a"), "ONE"));
        assert!(r.projects.is_empty());
        assert!(!r.remove(None, "missing"));
        assert!(r.add(None, " ").is_err());
        assert!(r.add(None, &"x".repeat(MAX_CHARS + 1)).is_err());
    }

    #[test]
    fn repeated_corrections_become_suggested_rules() {
        let store = Store::open_in_memory().unwrap();
        let t = |title: &str| {
            store
                .add_task(&crate::store::NewTask {
                    project: "shop".into(),
                    title: title.into(),
                    ..Default::default()
                })
                .unwrap()
                .id
        };
        let (a, b, c) = (t("a"), t("b"), t("c"));
        store
            .add_note(a, "you", "correction", "Show prices in NZD, not USD")
            .unwrap();
        store
            .add_note(
                b,
                "you",
                "correction",
                "The assumption \"prices are in USD\" is wrong: prices should show in NZD",
            )
            .unwrap();
        store
            .add_note(c, "you", "correction", "Use tabs for indentation")
            .unwrap();
        // A model's note never counts.
        store
            .add_note(c, "qwen3", "correction", "Show prices in NZD")
            .unwrap();
        let s = suggestions(&store).unwrap();
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(s[0].text, "prices should show in NZD");
        assert_eq!(s[0].project.as_deref(), Some("shop"));
        assert_eq!(s[0].tasks, vec![b, a]);
        // Once it is a rule, or dismissed, it is not suggested again.
        let mut r = Rules::load(&store).unwrap();
        r.add(None, "Prices in NZD").unwrap();
        r.save(&store).unwrap();
        assert!(suggestions(&store).unwrap().is_empty());
        Rules::default().save(&store).unwrap();
        dismiss_suggestion(&store, "prices should show in NZD").unwrap();
        assert!(suggestions(&store).unwrap().is_empty());
    }

    #[test]
    fn each_comment_on_a_diff_counts_on_its_own() {
        let store = Store::open_in_memory().unwrap();
        let t = |title: &str| {
            store
                .add_task(&crate::store::NewTask {
                    project: "shop".into(),
                    title: title.into(),
                    ..Default::default()
                })
                .unwrap()
                .id
        };
        let (a, b) = (t("a"), t("b"));
        store
            .add_note(
                a,
                "you",
                "correction",
                &format!("{COMMENTS_LEAD}\n- src/a.py, line 4 (`x = 100`): use a named constant for limits\n- src/a.py, line 9 (`print(x)`): log it instead"),
            )
            .unwrap();
        store
            .add_note(
                b,
                "you",
                "correction",
                &format!("{COMMENTS_LEAD}\n- src/b.py, line 2 (`max = 5`): use a named constant for these limits"),
            )
            .unwrap();
        // Bug hunt findings sent back are a model's words, not yours.
        store
            .add_note(
                b,
                "you",
                "correction",
                &format!("{BUGHUNT_LEAD}; check each one:\n- src/b.py:3 (low): log it instead"),
            )
            .unwrap();
        let s = suggestions(&store).unwrap();
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(s[0].text, "use a named constant for these limits");
        assert_eq!(s[0].said.len(), 2);
    }
}
