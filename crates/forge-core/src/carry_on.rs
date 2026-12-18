//! Continue with another: hand a task that got stuck, or that you want a
//! second go at, to a different model or coding agent, carrying on in the
//! same folder and branch with what was done so far.
//!
//! The fresh task gets your first ask, the last answer or error, your
//! recent replies, and a line saying who had it before. With a coding agent
//! (Claude Code, Codex, Gemini CLI, aider, opencode) it is told to give the
//! work to that agent with the `delegate` tool and check what comes back.

use crate::store::{Note, Run, Task};
use crate::tools::truncate_middle;

/// Who takes over: a model, or a coding agent driven by the task's model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Taker {
    Model(String),
    Agent(String),
}

/// The ask the task that carries on gets.
pub fn carry_on_ask(
    task: &Task,
    runs: &[Run],
    notes: &[Note],
    taker: &Taker,
    note: &str,
) -> String {
    let first = if task.spec.trim().is_empty() {
        task.title.trim()
    } else {
        task.spec.trim()
    };
    let mut out = first.to_string();
    let before = runs
        .first()
        .map(|r| r.model.clone())
        .or_else(|| task.model.clone())
        .unwrap_or_else(|| "another model".into());
    out.push_str(&format!(
        "\n\n(Carrying on from task #{}, which {before} worked on. You are in the same folder, \
         with its changes so far: look at them before you change anything, keep what is right \
         and finish the job.",
        task.id
    ));
    // The newest run that said something: its answer, else its error.
    if let Some(r) = runs.iter().find(|r| !r.output.trim().is_empty()) {
        out.push_str(&format!(
            "\n\nWhere it got to:\n{}",
            truncate_middle(r.output.trim(), 2_500)
        ));
    }
    if let Some(err) = runs
        .first()
        .and_then(|r| r.error.as_deref())
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        out.push_str(&format!(
            "\n\nIts last try ended with: {}",
            truncate_middle(err, 600)
        ));
    }
    let replies: Vec<&Note> = notes
        .iter()
        .filter(|n| matches!(n.kind.as_str(), "message" | "correction" | "answer"))
        .filter(|n| n.author != "forge")
        .collect();
    let recent: Vec<String> = replies
        .iter()
        .rev()
        .take(4)
        .rev()
        .map(|n| format!("- {}", truncate_middle(n.body.trim(), 400)))
        .collect();
    if !recent.is_empty() {
        out.push_str(&format!(
            "\n\nWhat I said along the way:\n{}",
            recent.join("\n")
        ));
    }
    if !note.trim().is_empty() {
        out.push_str(&format!("\n\nWhy I'm handing it over: {}", note.trim()));
    }
    if let Taker::Agent(name) = taker {
        out.push_str(&format!(
            "\n\nDo the work by handing it to the coding agent {} with the delegate tool \
             (agent \"{name}\"): describe the change and how to tell it is done. Then read \
             what it changed and run the checks; hand it more if something is missing.",
            crate::tools::delegate_label(name)
        ));
    }
    out.push(')');
    out
}

/// The words for who takes over, for notes and the window.
pub fn taker_words(t: &Taker) -> String {
    match t {
        Taker::Model(m) => m.clone(),
        Taker::Agent(a) => crate::tools::delegate_label(a).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn note(author: &str, kind: &str, body: &str) -> Note {
        Note {
            id: 0,
            task_id: 1,
            at: Utc::now(),
            author: author.into(),
            kind: kind.into(),
            body: body.into(),
        }
    }

    #[test]
    fn the_ask_carries_the_work_so_far() {
        use crate::store::{NewTask, RunStatus, Store};
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Fix the login page".into(),
                spec: "Fix the login page so it remembers me".into(),
                ..Default::default()
            })
            .unwrap();
        let run = store.start_run(t.id, "local", "qwen-coder", None).unwrap();
        store
            .finish_run(
                run,
                RunStatus::Failed,
                "Changed login.py but the test still fails",
                Some("gave up after 40 turns"),
                None,
            )
            .unwrap();
        let task = store.get_task(t.id).unwrap().unwrap();
        let runs = store.list_runs(Some(t.id)).unwrap();
        let notes = vec![
            note("forge", "message", "a Forge note"),
            note("you", "message", "use the cookie, not the session"),
        ];
        let ask = carry_on_ask(
            &task,
            &runs,
            &notes,
            &Taker::Agent("claude-code".into()),
            "it went round in circles",
        );
        assert!(ask.starts_with("Fix the login page so it remembers me"));
        assert!(ask.contains(&format!("task #{}, which qwen-coder worked on", t.id)));
        assert!(ask.contains("Changed login.py"));
        assert!(ask.contains("gave up after 40 turns"));
        assert!(ask.contains("use the cookie"));
        assert!(!ask.contains("a Forge note"));
        assert!(ask.contains("went round in circles"));
        assert!(ask.contains("agent \"claude-code\""));
        assert!(ask.contains("Claude Code"));
        let plain = carry_on_ask(&task, &[], &[], &Taker::Model("big".into()), "");
        assert!(!plain.contains("delegate"));
        assert!(plain.ends_with(')'));
    }
}
