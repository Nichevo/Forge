//! Steps only you can do at a terminal: a sign-in, a password or a phone
//! code, admin rights, or something on your screen.
//!
//! A model calls `hand_to_you` with the exact command, why it's needed and
//! how it will check it worked. The task waits (its run slot is free for
//! other work), and you get a card with the command: copy it, open it in a
//! terminal window of its own, or run it in the window's Terminal panel.
//! When you say it's done, with what it printed if you like, the model
//! checks and carries on. Forge never sees what you type there.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::question::{Asked, Choice, Item};

/// The line every hand-off question starts with.
pub const INTRO: &str = "A step only you can do, at a terminal.";
pub const ANSWER_DONE: &str = "I've done it";
pub const ANSWER_SKIP: &str = "Skip this step";

/// What the card needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handoff {
    /// The command to run, exactly.
    pub command: String,
    /// Why only you can do it.
    #[serde(default)]
    pub why: String,
    /// How the model will check it worked.
    #[serde(default)]
    pub check: String,
    /// The folder to run it in, on this PC.
    #[serde(default)]
    pub folder: String,
}

/// The `hand_to_you` question, from the model's arguments.
pub fn question(a: &Value, folder: &std::path::Path) -> Result<Asked> {
    let get = |k: &str| {
        a.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let command = get("command");
    if command.is_empty() {
        bail!("hand_to_you needs the exact \"command\" for the person to run");
    }
    if command.chars().count() > 2_000 {
        bail!("the command is too long to hand over; give the one line the person must run");
    }
    let why = get("why");
    let check = get("check");
    let h = Handoff {
        command: command.clone(),
        why: why.clone(),
        check: check.clone(),
        folder: folder.display().to_string(),
    };
    Ok(Asked {
        intro: INTRO.to_string(),
        questions: vec![Item {
            question: format!(
                "Please run this yourself in {}, then say when it's done:\n{command}",
                h.folder
            ),
            why,
            options: vec![
                Choice {
                    answer: ANSWER_DONE.to_string(),
                    leads_to: if check.is_empty() {
                        "it checks it worked, then carries on".to_string()
                    } else {
                        format!("it checks: {check}, then carries on")
                    },
                },
                Choice {
                    answer: ANSWER_SKIP.to_string(),
                    leads_to: "it carries on without this step, or hands the task back".to_string(),
                },
            ],
            recommended: None,
            recommended_why: String::new(),
        }],
        handoff: Some(h),
    })
}

/// The tool's definition.
pub fn spec() -> crate::chat::ToolSpec {
    crate::tools::spec(
        "hand_to_you",
        "Hand a command to the person to run themselves, when only they can: it asks for a password, \
         a sign-in or a code from their phone (docker login, gh auth login, az login), needs admin \
         rights (installing a driver, a Windows feature, a WSL update), or needs their hands or eyes \
         (plugging something in, a window on their screen). Give the exact command. The task waits \
         until they say it's done; their reply may include what it printed. Then check it worked \
         before going on. Don't use it for commands you can run yourself.",
        serde_json::json!({"type":"object","properties":{
            "command":{"type":"string","description":"The exact command line for the person to run, or a short instruction if it isn't a command."},
            "why":{"type":"string","description":"Why only the person can do it, in one plain sentence."},
            "check":{"type":"string","description":"How you'll check it worked afterwards, e.g. `docker info` shows a username."}},
            "required":["command","why"]}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_hand_off_asks_with_the_command() {
        let a = json!({"command": "docker login ghcr.io", "why": "it asks for a password", "check": "docker info"});
        let q = question(&a, std::path::Path::new("/work")).unwrap();
        let text = q.text();
        assert!(text.starts_with(INTRO));
        assert!(text.contains("docker login ghcr.io"));
        assert!(text.contains(ANSWER_DONE));
        let h = q.handoff.unwrap();
        assert_eq!(h.check, "docker info");
        assert_eq!(h.folder, "/work");
        assert!(question(&json!({"why": "x"}), std::path::Path::new("/w")).is_err());
    }
}
