//! Race a task: the same ask goes to one or two more workers (another model
//! or a coding agent), each in its own folder and branch, so their changes
//! never touch. You compare what each did and keep one; the rest are thrown
//! away. The racers share the batch `race-<first task>`.

use crate::carry_on::Taker;
use crate::store::Task;

/// The batch name the racers of a task share.
pub fn batch(root: i64) -> String {
    format!("race-{root}")
}

/// The task a race started from, if this task is one of its racers.
pub fn root_of(task: &Task) -> Option<i64> {
    task.batch
        .as_deref()
        .and_then(|b| b.strip_prefix("race-"))
        .and_then(|n| n.parse().ok())
}

/// The most racers besides the first task.
pub const MAX_RACERS: usize = 3;

/// The ask a racer gets: the first ask, and that it works alone.
pub fn race_ask(first: &Task, taker: &Taker) -> String {
    let ask = if first.spec.trim().is_empty() {
        first.title.trim()
    } else {
        first.spec.trim()
    };
    let mut out = format!(
        "{ask}\n\n(Several workers are trying this same ask, each in its own folder, and the \
         best result is kept: task #{} is another attempt. Do the whole job yourself in your \
         own folder, the way you think is best, and check it works.",
        first.id
    );
    if let Taker::Agent(name) = taker {
        out.push_str(&format!(
            " Do the work by handing it to the coding agent {} with the delegate tool \
             (agent \"{name}\"), then read what it changed and run the checks.",
            crate::tools::delegate_label(name)
        ));
    }
    out.push(')');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{NewTask, Store};

    #[test]
    fn racers_know_their_race() {
        let store = Store::open_in_memory().unwrap();
        let first = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Add a dark theme".into(),
                spec: "Add a dark theme to the settings page".into(),
                ..Default::default()
            })
            .unwrap();
        let a = race_ask(&first, &Taker::Model("m".into()));
        assert!(a.starts_with("Add a dark theme to the settings page"));
        assert!(a.contains(&format!("task #{} is another attempt", first.id)));
        assert!(!a.contains("delegate"));
        let b = race_ask(&first, &Taker::Agent("codex".into()));
        assert!(b.contains("Codex") && b.contains("agent \"codex\""));
        let r = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "x".into(),
                batch: Some(batch(first.id)),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(root_of(&r), Some(first.id));
        assert_eq!(root_of(&first), None);
    }
}
