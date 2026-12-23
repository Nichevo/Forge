//! Two minds: two models answer the same task, then a merge puts the best
//! of both into one answer.
//!
//! A task with Two minds on (`minds = 1`) does not run straight away. Forge
//! picks the best model for it as usual, then a partner that sits far from
//! it on the variety map and scores about as well on this kind of work
//! (`variety::partner`). Research on mixing models finds quality matters
//! more than variety, so when no model is close enough in quality the best
//! model answers twice instead, the second time asked to try another
//! approach.
//!
//! The two answers are child steps (`minds = 2`) that may read but not
//! change anything, so they never trip over each other. When both are done
//! the task runs again as the merge: it reads both answers critically,
//! keeps what is right, settles where they disagree, says where each part
//! came from, and then does the work (changing files, if the task does).

use anyhow::{bail, Result};

use crate::store::{NewTask, Store, Task};

/// Where the merge model setting is kept.
pub const SETTING: &str = "two_minds";

/// Kinds that plan or check an epic: their answer is applied as it comes,
/// so they are not split into two minds.
const NOT_FOR: &[&str] = &["plan", "replan", "verify"];

/// Title markers of the two answers; answer scores and the variety map
/// treat them as the same task.
pub const MARKS: [&str; 2] = ["[mind 1] ", "[mind 2] "];

/// Added to the merge run's instructions (after Mixture-of-Agents'
/// aggregator prompt: judge the answers, do not copy one).
pub const MERGE: &str = "Two models worked on this task separately; their answers are below as \
\"What the earlier steps handed back\". Treat them as drafts that may be wrong. Read both critically: \
check each claim, sum and piece of code yourself rather than trusting either one. Keep what is right \
in each, settle every point where they disagree (say which you kept and why), and fill anything both \
missed. Then do the task with the result: if it changes files, make the changes yourself now. \
End your answer with a short \"Where it came from\" list: for each main point, mind 1, mind 2, both, \
or you, and one line on any disagreement and how you settled it.";

/// Settings › Two minds.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The model that merges; unset: the best model for the task.
    pub merge_model: Option<String>,
}

pub fn load(store: &Store) -> Result<Settings> {
    Ok(store
        .get_setting(SETTING)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save(store: &Store, s: &Settings) -> Result<Settings> {
    let s = Settings {
        merge_model: s
            .merge_model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string),
    };
    store.set_setting(SETTING, &serde_json::to_value(&s)?)?;
    Ok(s)
}

/// May this task have Two minds?
pub fn allowed(task: &Task) -> bool {
    !NOT_FOR.contains(&task.kind.as_str()) && matches!(task.minds, 0 | 1)
}

/// Two minds on (for the task, or for every step of its epic), and the
/// two answers not made yet.
pub fn needs_split(store: &Store, task: &Task) -> Result<bool> {
    let on = task.minds == 1
        || (task.minds == 0
            && task.parent_id.is_none()
            && crate::variety::lock_for(store, task)?.minds);
    Ok(on && allowed(task) && store.children_of(task.id)?.is_empty())
}

/// The merge run: Two minds on and its two answers made.
pub fn is_merge(store: &Store, task: &Task) -> bool {
    task.minds == 1
        && store
            .children_of(task.id)
            .is_ok_and(|c| c.iter().any(|k| k.minds == 2))
}

/// Make the two answers as child steps of `parent`: `first` answers, then
/// `second` (or `first` again when it is `None`). Returns them.
pub fn split(
    store: &Store,
    parent: &Task,
    first: &str,
    second: Option<&str>,
    why: &str,
) -> Result<Vec<Task>> {
    if !allowed(parent) {
        bail!("a planning or checking step does not get Two minds");
    }
    if !store.children_of(parent.id)?.is_empty() {
        bail!("this task already has its two answers");
    }
    store.set_task_minds(parent.id, 1)?;
    let parent = store.get_task(parent.id)?.unwrap_or_else(|| parent.clone());
    let twice = second.is_none();
    let models = [first, second.unwrap_or(first)];
    let mut made = Vec::new();
    for (i, model) in models.iter().enumerate() {
        let mut spec = parent.spec.trim().to_string();
        if !spec.is_empty() {
            spec.push_str("\n\n");
        }
        spec.push_str(
            "Another model is working on this same task separately, and the two answers will be \
             combined. Give your own best, complete answer. Do not change any files or settings: \
             if the task needs changes, say exactly what you would change (with the code or text).",
        );
        if twice && i == 1 {
            spec.push_str(
                " Before answering, think of a different way to approach it than the most obvious \
                 one, and use it if it is as good or better.",
            );
        }
        let child = store.add_task(&NewTask {
            project: parent.project.clone(),
            title: format!("{}{}", MARKS[i], parent.title.trim()),
            spec,
            kind: Some(parent.kind.clone()),
            model: Some(model.to_string()),
            backend: parent.backend.clone(),
            profile: Some("read-only".into()),
            queued: true,
            role: parent.role.clone(),
            epic_id: parent.epic_id,
            sandbox: parent.sandbox.clone(),
            milestone: parent.milestone,
            ..Default::default()
        })?;
        store.set_parent(child.id, parent.id)?;
        store.set_task_minds(child.id, 2)?;
        if let Some(ws) = parent.workspace.as_deref() {
            store.set_task_workspace(child.id, ws, parent.branch.as_deref())?;
        }
        made.push(store.get_task(child.id)?.unwrap_or(child));
    }
    let mut wait = parent.wait_for.clone();
    wait.extend(made.iter().map(|t| t.id));
    store.set_wait_for(parent.id, &wait)?;
    let merger = load(store)?
        .merge_model
        .unwrap_or_else(|| "the best model for the task".into());
    let who = if twice {
        format!("{first} answers twice, the second time trying another approach")
    } else {
        format!("{first} and {} answer separately", models[1])
    };
    store.add_note(
        parent.id,
        "forge",
        "message",
        &format!(
            "Two minds: {who} ({why}). Then {merger} reads both answers, keeps what is right and finishes the task."
        ),
    )?;
    Ok(made)
}

/// The model for the merge run, when Settings name one.
pub fn merge_model(store: &Store, task: &Task) -> Option<String> {
    if !is_merge(store, task) {
        return None;
    }
    load(store).ok()?.merge_model
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(store: &Store, minds: i64, kind: &str) -> Task {
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Fix the upload".into(),
                spec: "It fails on big files.".into(),
                kind: Some(kind.into()),
                ..Default::default()
            })
            .unwrap();
        store.set_task_minds(t.id, minds).unwrap();
        store.get_task(t.id).unwrap().unwrap()
    }

    #[test]
    fn splits_into_two_read_only_answers_then_merges() {
        let store = Store::open_in_memory().unwrap();
        let t = task(&store, 1, "code");
        assert!(needs_split(&store, &t).unwrap());
        assert!(!is_merge(&store, &t));
        let kids = split(
            &store,
            &t,
            "qwen3-coder:30b",
            Some("gemma3:27b"),
            "far apart",
        )
        .unwrap();
        assert_eq!(kids.len(), 2);
        assert_eq!(kids[0].model.as_deref(), Some("qwen3-coder:30b"));
        assert_eq!(kids[1].model.as_deref(), Some("gemma3:27b"));
        assert!(kids
            .iter()
            .all(|k| k.minds == 2 && k.profile.as_deref() == Some("read-only")));
        assert!(kids[0].title.starts_with("[mind 1] "));
        let t = store.get_task(t.id).unwrap().unwrap();
        assert_eq!(t.wait_for, vec![kids[0].id, kids[1].id]);
        assert!(!needs_split(&store, &t).unwrap());
        assert!(is_merge(&store, &t));
        assert!(split(&store, &t, "a", None, "").is_err(), "only once");
        // The two answers count as the same task for scores and the map.
        assert_eq!(
            crate::grading::same_task_key(&kids[0]).0,
            crate::grading::same_task_key(&t).0
        );
    }

    #[test]
    fn best_twice_tries_another_approach() {
        let store = Store::open_in_memory().unwrap();
        let t = task(&store, 1, "chat");
        let kids = split(&store, &t, "qwen3:32b", None, "no partner").unwrap();
        assert!(kids.iter().all(|k| k.model.as_deref() == Some("qwen3:32b")));
        assert!(kids[1].spec.contains("different way"));
        assert!(!kids[0].spec.contains("different way"));
    }

    #[test]
    fn the_merge_run_is_told_to_judge_both() {
        let store = Store::open_in_memory().unwrap();
        let t = task(&store, 1, "chat");
        let kids = split(&store, &t, "a:1b", Some("b:1b"), "test").unwrap();
        let t = store.get_task(t.id).unwrap().unwrap();
        let earlier = vec![
            (kids[0].title.clone(), "Retry three times.".to_string()),
            (kids[1].title.clone(), "Check the size first.".to_string()),
        ];
        let prompts = crate::prompts::Prompts::built_in();
        let m = crate::runner::build_messages(
            &t,
            &[],
            None,
            Default::default(),
            None,
            &earlier,
            &prompts,
        );
        assert!(m[0].content.contains("Where it came from"));
        assert!(m[1].content.contains("Check the size first."));
        // An answer itself is not told to merge.
        let m = crate::runner::build_messages(
            &kids[0],
            &[],
            None,
            Default::default(),
            None,
            &[],
            &prompts,
        );
        assert!(!m[0].content.contains("Where it came from"));
    }

    #[test]
    fn an_epic_can_turn_it_on_for_its_steps() {
        let store = Store::open_in_memory().unwrap();
        let epic = store.add_epic("p", "Goal", "", false).unwrap();
        let lock = crate::variety::ModelLock {
            minds: true,
            ..Default::default()
        };
        store.set_epic_models(epic, &lock).unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Step".into(),
                epic_id: Some(epic),
                ..Default::default()
            })
            .unwrap();
        assert!(needs_split(&store, &t).unwrap());
        let kids = split(&store, &t, "a:1b", None, "x").unwrap();
        assert!(
            !needs_split(&store, &kids[0]).unwrap(),
            "an answer is not split again"
        );
        assert!(is_merge(&store, &store.get_task(t.id).unwrap().unwrap()));
    }

    #[test]
    fn planning_is_not_split() {
        let store = Store::open_in_memory().unwrap();
        let t = task(&store, 1, "plan");
        assert!(!needs_split(&store, &t).unwrap());
        assert!(split(&store, &t, "a", None, "").is_err());
    }
}
