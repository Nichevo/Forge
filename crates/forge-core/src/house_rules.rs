//! House rules for every tool: your rules (the ones every Forge task
//! follows) and what you told Forge about yourself and how you like to
//! work, handed to Claude Code, Codex, Gemini CLI and any other tool that
//! starts a session with `forge mcp`, so they all work your way.
//!
//! Only facts you marked shared go out (never private or this-PC-only
//! ones), and only "About me" and "How I like to work". Facts about you
//! are private until you mark one shared, so out of the box only your rules
//! and how-you-work facts go. Settings key
//! `house_rules`: `{"on": bool, "about": bool}`, both on unless turned off.

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::memory::{Fact, Privacy, Status};
use crate::store::Store;

pub const SETTING: &str = "house_rules";
/// About-me facts handed over, at most.
pub const MAX_FACTS: usize = 25;
/// The whole text stays under this many characters.
pub const MAX_CHARS: usize = 6000;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Switches {
    #[serde(default = "yes")]
    pub on: bool,
    #[serde(default = "yes")]
    pub about: bool,
}

fn yes() -> bool {
    true
}

impl Default for Switches {
    fn default() -> Self {
        Self {
            on: true,
            about: true,
        }
    }
}

impl Switches {
    pub fn load(store: &Store) -> Self {
        store
            .get_setting(SETTING)
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, store: &Store) -> Result<()> {
        store.set_setting(SETTING, &serde_json::to_value(self)?)
    }
}

/// What goes out: the rules and the facts, each as lines.
#[derive(Debug, Clone, Default, Serialize)]
pub struct HouseRules {
    pub rules: Vec<String>,
    pub about: Vec<String>,
}

/// Facts fit to hand to another tool: shared, active, about you or how you
/// work, and for every project or this one.
pub fn about_facts(facts: &[Fact], project: &str) -> Vec<String> {
    facts
        .iter()
        .filter(|f| {
            f.status == Status::Active
                && f.privacy == Privacy::Shared
                && matches!(f.kind.as_str(), "user" | "preference")
                && (f.project.is_empty() || f.project == project)
        })
        .take(MAX_FACTS)
        .map(|f| f.body.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|b| !b.is_empty())
        .collect()
}

impl HouseRules {
    pub fn gather(store: &Store, facts: &[Fact], project: &str) -> Self {
        let sw = Switches::load(store);
        if !sw.on {
            return Self::default();
        }
        let rules = crate::rules::Rules::load(store)
            .map(|r| r.for_project(project))
            .unwrap_or_default();
        let about = if sw.about {
            about_facts(facts, project)
        } else {
            Vec::new()
        };
        Self { rules, about }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty() && self.about.is_empty()
    }

    /// As text for a tool's instructions; empty when there is nothing.
    pub fn text(&self) -> String {
        if self.is_empty() {
            return String::new();
        }
        let mut out = String::from(
            "House rules from the person you are working for (follow them in this session):",
        );
        if !self.rules.is_empty() {
            out.push_str("\n\nRules:\n");
            out.push_str(
                &self
                    .rules
                    .iter()
                    .map(|r| format!("- {r}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        if !self.about.is_empty() {
            out.push_str("\n\nAbout them and how they like to work:\n");
            out.push_str(
                &self
                    .about
                    .iter()
                    .map(|r| format!("- {r}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        if out.chars().count() > MAX_CHARS {
            out = out.chars().take(MAX_CHARS - 1).collect::<String>() + "…";
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(kind: &str, body: &str, privacy: Privacy, project: &str) -> Fact {
        let mut f = Fact::parse(&format!(
            "---\nid: x\ntype: {kind}\nsource: you\ndate: 2026-12-01\nconfidence: high\n---\n{body}\n"
        ))
        .unwrap();
        f.privacy = privacy;
        f.project = project.into();
        f
    }

    #[test]
    fn only_shared_facts_about_you_go_out() {
        let facts = vec![
            fact("user", "Uses Windows with WSL.", Privacy::Shared, ""),
            fact("preference", "Prefers plain words.", Privacy::Shared, ""),
            fact("user", "A private thing.", Privacy::Private, ""),
            fact("user", "Only on this PC.", Privacy::Local, ""),
            fact("reference", "Where the logs are.", Privacy::Shared, ""),
            fact("preference", "Tabs in this repo.", Privacy::Shared, "other"),
        ];
        let got = about_facts(&facts, "forge");
        assert_eq!(got, vec!["Uses Windows with WSL.", "Prefers plain words."]);
        let h = HouseRules {
            rules: vec!["Never push to main.".into()],
            about: got,
        };
        let t = h.text();
        assert!(t.contains("- Never push to main."));
        assert!(t.contains("- Prefers plain words."));
        assert!(!t.contains("private"));
        assert!(HouseRules::default().text().is_empty());
    }
}
