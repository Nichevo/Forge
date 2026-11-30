//! Steps that split into child steps, and the outline numbers (1, 1.2,
//! 1.2.1) that show an epic as a tree.
//!
//! A step that turns out bigger than one model can finish in one go can be
//! split, by the model (the `split_task` tool) or by you. The children run
//! in order in the same folder and branch as their parent; the parent waits
//! for them, then runs again with what they handed back, to finish up.

use std::collections::{BTreeMap, HashMap};

use anyhow::{bail, Result};

use crate::store::{NewTask, Store, Task};

/// Fewest and most children one split makes.
pub const MIN_CHILDREN: usize = 2;
pub const MAX_CHILDREN: usize = 6;
/// How deep splits go: a child may split once more, no further.
pub const MAX_DEPTH: usize = 2;

/// How many splits above this task: 0 for a step nobody split.
pub fn depth(store: &Store, task: &Task) -> Result<usize> {
    let mut d = 0;
    let mut parent = task.parent_id;
    while let Some(p) = parent {
        d += 1;
        if d > 10 {
            break;
        }
        parent = store.get_task(p)?.and_then(|t| t.parent_id);
    }
    Ok(d)
}

/// Whether a task may still be split.
pub fn may_split(store: &Store, task: &Task) -> bool {
    !matches!(task.kind.as_str(), "plan" | "replan" | "verify")
        && depth(store, task).is_ok_and(|d| d < MAX_DEPTH)
        && store.children_of(task.id).is_ok_and(|c| c.is_empty())
}

/// Split `parent` into child steps, given as (title, what to do). They run
/// one after another in the parent's folder; the parent waits for them all.
pub fn split(
    store: &Store,
    parent: &Task,
    steps: &[(String, String)],
    by: &str,
) -> Result<Vec<Task>> {
    // As stored now: a run may have set its folder since it was read.
    let parent = &store.get_task(parent.id)?.unwrap_or_else(|| parent.clone());
    let steps: Vec<(String, String)> = steps
        .iter()
        .map(|(t, s)| (t.trim().to_string(), s.trim().to_string()))
        .filter(|(t, _)| !t.is_empty())
        .collect();
    if steps.len() < MIN_CHILDREN || steps.len() > MAX_CHILDREN {
        bail!("split into {MIN_CHILDREN} to {MAX_CHILDREN} steps, each with a title");
    }
    if matches!(parent.kind.as_str(), "plan" | "replan" | "verify") {
        bail!("a planning or checking step cannot be split");
    }
    if depth(store, parent)? >= MAX_DEPTH {
        bail!("this step is already part of a split step, and splits go only {MAX_DEPTH} deep; do it here, or hand it back");
    }
    if !store.children_of(parent.id)?.is_empty() {
        bail!("this step was split already");
    }
    let mut made: Vec<Task> = Vec::new();
    for (title, spec) in &steps {
        let spec = format!(
            "{}{}This is one part of a bigger step, \"{}\": do only this part. The other parts are done separately.",
            spec,
            if spec.is_empty() { "" } else { "\n\n" },
            parent.title.trim()
        );
        let child = store.add_task(&NewTask {
            project: parent.project.clone(),
            title: title.clone(),
            spec,
            kind: Some(parent.kind.clone()),
            backend: parent.backend.clone(),
            profile: parent.profile.clone(),
            reviewer: parent.reviewer.clone(),
            queued: true,
            role: parent.role.clone(),
            epic_id: parent.epic_id,
            covers: parent.covers.clone(),
            sandbox: parent.sandbox.clone(),
            wait_for: made.last().map(|t| vec![t.id]).unwrap_or_default(),
            milestone: parent.milestone,
            ..Default::default()
        })?;
        store.set_parent(child.id, parent.id)?;
        // Same folder and branch, so each part builds on the one before.
        if let Some(ws) = parent.workspace.as_deref() {
            store.set_task_workspace(child.id, ws, parent.branch.as_deref())?;
        }
        made.push(store.get_task(child.id)?.unwrap_or(child));
    }
    let mut wait: Vec<i64> = parent.wait_for.clone();
    wait.extend(made.iter().map(|t| t.id));
    store.set_wait_for(parent.id, &wait)?;
    let list: Vec<String> = made
        .iter()
        .map(|t| format!("#{} {}", t.id, t.title))
        .collect();
    store.add_note(
        parent.id,
        by,
        "message",
        &format!(
            "Split into {} child steps: {}. This step runs again once they are done, to put their work together.",
            made.len(),
            list.join("; ")
        ),
    )?;
    Ok(made)
}

/// Outline numbers for an epic's steps: milestones are 1, 2…; their steps
/// 1.1, 1.2…; child steps 1.2.1. Without milestones, steps are 1, 2… and
/// their children 2.1. Planning and checking steps get no number.
pub fn outline(tasks: &[Task], milestones: usize) -> BTreeMap<i64, String> {
    let mut tasks: Vec<&Task> = tasks.iter().collect();
    tasks.sort_by_key(|t| t.id);
    let helper = |t: &Task| matches!(t.kind.as_str(), "plan" | "replan" | "verify");
    let mut children: HashMap<i64, Vec<&Task>> = HashMap::new();
    for t in &tasks {
        if let Some(p) = t.parent_id {
            children.entry(p).or_default().push(t);
        }
    }
    let mut out = BTreeMap::new();
    fn number_children(
        id: i64,
        prefix: &str,
        children: &HashMap<i64, Vec<&Task>>,
        out: &mut BTreeMap<i64, String>,
    ) {
        if let Some(kids) = children.get(&id) {
            for (i, c) in kids.iter().enumerate() {
                let n = format!("{prefix}.{}", i + 1);
                number_children(c.id, &n, children, out);
                out.insert(c.id, n);
            }
        }
    }
    let top: Vec<&Task> = tasks
        .iter()
        .copied()
        .filter(|t| t.parent_id.is_none() && !helper(t))
        .collect();
    let mut counter = 0;
    if milestones > 0 {
        for m in 0..milestones {
            let mut k = 0;
            for t in top.iter().filter(|t| t.milestone == Some(m as i64)) {
                k += 1;
                let n = format!("{}.{k}", m + 1);
                number_children(t.id, &n, &children, &mut out);
                out.insert(t.id, n);
            }
        }
        counter = milestones;
    }
    for t in top.iter().filter(|t| {
        milestones == 0
            || t.milestone
                .map_or(true, |m| m < 0 || m as usize >= milestones)
    }) {
        counter += 1;
        let n = counter.to_string();
        number_children(t.id, &n, &children, &mut out);
        out.insert(t.id, n);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::TaskStatus;

    fn task(store: &Store, title: &str, milestone: Option<i64>, kind: Option<&str>) -> Task {
        store
            .add_task(&NewTask {
                project: "p".into(),
                title: title.into(),
                kind: kind.map(str::to_string),
                epic_id: None,
                milestone,
                ..Default::default()
            })
            .unwrap()
    }

    #[test]
    fn steps_split_into_children_that_run_in_order() {
        let store = Store::open_in_memory().unwrap();
        let parent = task(&store, "Build the settings page", None, None);
        store
            .set_task_workspace(parent.id, "/tmp/ws", Some("forge/task-1"))
            .unwrap();
        let parent = store.get_task(parent.id).unwrap().unwrap();
        let steps = vec![
            (
                "Add the form".to_string(),
                "Fields for name and email".to_string(),
            ),
            ("Save it".to_string(), String::new()),
            ("Add tests".to_string(), String::new()),
        ];
        let kids = split(&store, &parent, &steps, "qwen3").unwrap();
        assert_eq!(kids.len(), 3);
        assert!(kids.iter().all(|k| k.parent_id == Some(parent.id)));
        assert_eq!(kids[1].wait_for, vec![kids[0].id]);
        assert_eq!(kids[2].workspace.as_deref(), Some("/tmp/ws"));
        assert_eq!(kids[2].status, TaskStatus::Queued);
        assert!(kids[0].spec.contains("one part of a bigger step"));
        let parent = store.get_task(parent.id).unwrap().unwrap();
        assert_eq!(
            parent.wait_for,
            kids.iter().map(|k| k.id).collect::<Vec<_>>()
        );
        // Splitting again, too few steps, and splitting too deep are refused.
        assert!(split(&store, &parent, &steps, "x").is_err());
        assert!(split(&store, &kids[0], &steps[..1], "x").is_err());
        let grandkids = split(&store, &kids[0], &steps[..2], "x").unwrap();
        assert_eq!(depth(&store, &grandkids[0]).unwrap(), 2);
        assert!(!may_split(&store, &grandkids[0]));
        assert!(split(&store, &grandkids[0], &steps[..2], "x").is_err());
    }

    #[test]
    fn epics_are_numbered_as_an_outline() {
        let store = Store::open_in_memory().unwrap();
        let plan = task(&store, "plan", None, Some("plan"));
        let a = task(&store, "a", Some(0), None);
        let b = task(&store, "b", Some(0), None);
        let c = task(&store, "c", Some(1), None);
        let loose = task(&store, "loose", None, None);
        let kids = split(
            &store,
            &b,
            &[("b1".into(), String::new()), ("b2".into(), String::new())],
            "x",
        )
        .unwrap();
        let tasks = store.list_tasks(None).unwrap();
        let n = outline(&tasks, 2);
        assert_eq!(n.get(&plan.id), None);
        assert_eq!(n[&a.id], "1.1");
        assert_eq!(n[&b.id], "1.2");
        assert_eq!(n[&kids[0].id], "1.2.1");
        assert_eq!(n[&kids[1].id], "1.2.2");
        assert_eq!(n[&c.id], "2.1");
        assert_eq!(n[&loose.id], "3");
        let flat = outline(&tasks, 0);
        assert_eq!(flat[&a.id], "1");
        assert_eq!(flat[&kids[1].id], "2.2");
    }
}
