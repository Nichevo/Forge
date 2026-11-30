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
}
