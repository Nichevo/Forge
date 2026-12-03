//! Steps that split into child steps, and the outline numbers (1, 1.2,
//! 1.2.1) that show an epic as a tree.
//!
//! A step that turns out bigger than one model can finish in one go can be
//! split, by the model (the `split_task` tool) or by you. The parts run in
//! the same folder and branch as their parent, one after another unless a
//! part says it waits only for some of the others, so parts that do not
//! need each other run side by side. Each part may have its own role and
//! model. The parent waits for them, then runs again with what they handed
//! back, to finish up.
//!
//! What happens when a model wants to split is up to you (Settings ›
//! Tasks): `ask` (the default) shows its parts as a proposal to split,
//! edit, turn into an epic, or keep going as one; `auto` splits at once;
//! `never` keeps every step whole. Steps of an epic split at once under
//! `ask` too, since you approved the epic's plan and it runs unattended.

use std::collections::{BTreeMap, HashMap};

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::store::{NewTask, Store, Task, TaskStatus};

/// Fewest and most children one split makes.
pub const MIN_CHILDREN: usize = 2;
pub const MAX_CHILDREN: usize = 6;
/// How deep splits go: a child may split once more, no further.
pub const MAX_DEPTH: usize = 2;

/// Where the split setting is kept.
const MODE_KEY: &str = "split_mode";
/// Note kinds: a proposal waiting for you, what you decided, and "keep
/// this step whole".
pub const PROPOSAL_NOTE: &str = "split-proposal";
pub const DECISION_NOTE: &str = "split-decision";
pub const WHOLE_NOTE: &str = "no-split";

/// What happens when a model wants to split a step or make it an epic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SplitMode {
    /// Show the parts and wait for you (steps of an epic split at once).
    Ask,
    /// Split at once.
    Auto,
    /// Models never split; you still can.
    Never,
}

impl SplitMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ask" => Some(Self::Ask),
            "auto" => Some(Self::Auto),
            "never" => Some(Self::Never),
            _ => None,
        }
    }
}

/// The split setting.
pub fn mode(store: &Store) -> SplitMode {
    store
        .get_setting(MODE_KEY)
        .ok()
        .flatten()
        .and_then(|v| v.as_str().and_then(SplitMode::parse))
        .unwrap_or(SplitMode::Ask)
}

pub fn set_mode(store: &Store, mode: SplitMode) -> Result<()> {
    store.set_setting(MODE_KEY, &serde_json::to_value(mode)?)
}

/// One part of a split.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub title: String,
    /// What to do and how to tell it is done.
    #[serde(default)]
    pub spec: String,
    /// The parts (numbered from 1) this one waits for. Unset: the part
    /// before it. Empty: it can start straight away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Vec<usize>>,
    /// The role that does it. Unset: the parent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// The model that does it. Unset: Forge picks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl Part {
    pub fn new(title: &str, spec: &str) -> Self {
        Self {
            title: title.into(),
            spec: spec.into(),
            ..Default::default()
        }
    }

    /// A part as a model or the window gives it: a title, or an object.
    pub fn from_value(v: &Value) -> Self {
        let text = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        match v {
            Value::String(t) => Self::new(t, ""),
            _ => Self {
                title: text("title").unwrap_or_default(),
                spec: text("spec").unwrap_or_default(),
                after: v.get("after").and_then(Value::as_array).map(|a| {
                    a.iter()
                        .filter_map(|n| {
                            n.as_u64()
                                .or_else(|| n.as_str().and_then(|s| s.trim().parse().ok()))
                        })
                        .map(|n| n as usize)
                        .collect()
                }),
                role: text("role"),
                model: text("model"),
            },
        }
    }
}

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

/// Whether a task may still be split (by you or a model).
pub fn may_split(store: &Store, task: &Task) -> bool {
    task.minds == 0
        && !matches!(task.kind.as_str(), "plan" | "replan" | "verify")
        && depth(store, task).is_ok_and(|d| d < MAX_DEPTH)
        && store.children_of(task.id).is_ok_and(|c| c.is_empty())
}

/// You said to keep this step whole, or ran it again without deciding on
/// its proposal (so it is not offered the same split again).
fn kept_whole(store: &Store, task: &Task) -> bool {
    let Ok(notes) = store.list_notes(task.id) else {
        return false;
    };
    notes.iter().any(|n| n.kind == WHOLE_NOTE)
        || (task.status != TaskStatus::Waiting
            && notes
                .iter()
                .rev()
                .find(|n| n.kind == PROPOSAL_NOTE || n.kind == DECISION_NOTE)
                .is_some_and(|n| n.kind == PROPOSAL_NOTE))
}

/// Whether the model running this task is offered `split_task`.
pub fn model_may_split(store: &Store, task: &Task) -> bool {
    mode(store) != SplitMode::Never && may_split(store, task) && !kept_whole(store, task)
}

/// Whether the model running this task is offered `make_epic`: a task of
/// its own (not in an epic, not a part), that you did not keep whole.
pub fn model_may_make_epic(store: &Store, task: &Task) -> bool {
    mode(store) != SplitMode::Never
        && task.epic_id.is_none()
        && task.parent_id.is_none()
        && !matches!(task.kind.as_str(), "plan" | "replan" | "verify")
        && store.children_of(task.id).is_ok_and(|c| c.is_empty())
        && !kept_whole(store, task)
}

/// Whether a model's split waits for you.
pub fn asks_first(store: &Store, task: &Task) -> bool {
    mode(store) == SplitMode::Ask && task.epic_id.is_none()
}

/// Check a list of parts: count, titles, and that each waits only for
/// parts before it.
pub fn check_parts(parts: &[Part]) -> Result<()> {
    let n = parts.iter().filter(|p| !p.title.trim().is_empty()).count();
    if !(MIN_CHILDREN..=MAX_CHILDREN).contains(&n) || n != parts.len() {
        bail!("split into {MIN_CHILDREN} to {MAX_CHILDREN} steps, each with a title");
    }
    for (i, p) in parts.iter().enumerate() {
        for &a in p.after.iter().flatten() {
            if a == 0 || a > i {
                bail!(
                    "part {} can only wait for parts before it (1 to {}), not {a}",
                    i + 1,
                    i
                );
            }
        }
    }
    Ok(())
}

/// Split `parent` into child steps. They run in the parent's folder, each
/// after the parts it waits for; the parent waits for them all.
pub fn split(store: &Store, parent: &Task, parts: &[Part], by: &str) -> Result<Vec<Task>> {
    // As stored now: a run may have set its folder since it was read.
    let parent = &store.get_task(parent.id)?.unwrap_or_else(|| parent.clone());
    let parts: Vec<Part> = parts
        .iter()
        .map(|p| Part {
            title: p.title.trim().to_string(),
            spec: p.spec.trim().to_string(),
            ..p.clone()
        })
        .filter(|p| !p.title.is_empty())
        .collect();
    check_parts(&parts)?;
    if matches!(parent.kind.as_str(), "plan" | "replan" | "verify") {
        bail!("a planning or checking step cannot be split");
    }
    if depth(store, parent)? >= MAX_DEPTH {
        bail!("this step is already part of a split step, and splits go only {MAX_DEPTH} deep; do it here, or hand it back");
    }
    if !store.children_of(parent.id)?.is_empty() {
        bail!("this step was split already");
    }
    let side_by_side = parts.iter().any(|p| p.after.is_some());
    let mut made: Vec<Task> = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let others = if side_by_side {
            "The other parts are done separately, some at the same time as this one in the same folder: change only what this part needs."
        } else {
            "The other parts are done separately."
        };
        let spec = format!(
            "{}{}This is one part of a bigger step, \"{}\": do only this part. {others}",
            part.spec,
            if part.spec.is_empty() { "" } else { "\n\n" },
            parent.title.trim()
        );
        let wait_for = match &part.after {
            Some(after) => after.iter().map(|&a| made[a - 1].id).collect(),
            None if i > 0 => vec![made[i - 1].id],
            None => Vec::new(),
        };
        let child = store.add_task(&NewTask {
            project: parent.project.clone(),
            title: part.title.clone(),
            spec,
            kind: Some(parent.kind.clone()),
            model: part.model.clone(),
            backend: parent.backend.clone(),
            profile: parent.profile.clone(),
            reviewer: parent.reviewer.clone(),
            queued: true,
            role: part.role.clone().or_else(|| parent.role.clone()),
            epic_id: parent.epic_id,
            covers: parent.covers.clone(),
            sandbox: parent.sandbox.clone(),
            wait_for,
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

/// A split or an epic a model proposed, waiting for you.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    /// "split" or "epic".
    pub kind: String,
    /// The parts, for a split.
    #[serde(default)]
    pub parts: Vec<Part>,
    /// The goal, for an epic.
    #[serde(default)]
    pub goal: String,
    /// The model's reason.
    #[serde(default)]
    pub reason: String,
}

/// Keep a model's proposal on the task, for you to decide on.
pub fn propose(store: &Store, task: &Task, proposal: &Proposal, by: &str) -> Result<()> {
    if proposal.kind == "split" {
        check_parts(&proposal.parts)?;
    }
    store.add_note(
        task.id,
        by,
        PROPOSAL_NOTE,
        &serde_json::to_string(proposal)?,
    )?;
    Ok(())
}

/// The proposal a waiting task waits on, if it waits on one.
pub fn open_proposal(store: &Store, task: &Task) -> Result<Option<Proposal>> {
    if task.status != TaskStatus::Waiting {
        return Ok(None);
    }
    let notes = store.list_notes(task.id)?;
    let last = notes
        .iter()
        .rev()
        .find(|n| n.kind == PROPOSAL_NOTE || n.kind == DECISION_NOTE || n.author == "you");
    Ok(last
        .filter(|n| n.kind == PROPOSAL_NOTE)
        .and_then(|n| serde_json::from_str(&n.body).ok()))
}

/// The waiting reason for a proposal, in words.
pub fn waiting_reason(p: &Proposal) -> String {
    match p.kind.as_str() {
        "epic" => format!("wants to become an epic: {}", p.goal.trim()),
        _ => format!(
            "wants to split into {} parts: {}",
            p.parts.len(),
            p.parts
                .iter()
                .map(|x| x.title.as_str())
                .collect::<Vec<_>>()
                .join("; ")
        ),
    }
}

/// What you decided on a proposal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    /// Split it, into the proposed parts or the ones you edited.
    Split,
    /// Hand it to the planner as an epic.
    Epic,
    /// Keep going as one step, and stop offering to split it.
    One,
}

/// What became of a decision.
#[derive(Debug)]
pub enum Decided {
    Split(Vec<Task>),
    /// The epic's id.
    Epic(i64),
    One,
}

/// Act on your choice for a task: split it, make it an epic, or keep it
/// whole. Works with or without a model's proposal. The task is queued
/// again (a split parent waits for its parts; an epic's old task is done).
pub fn decide(
    store: &Store,
    custom_roles: &[crate::roles::Role],
    task: &Task,
    choice: Choice,
    parts: Option<Vec<Part>>,
    by: &str,
) -> Result<Decided> {
    let proposal = open_proposal(store, task)?;
    let out = match choice {
        Choice::Split => {
            let parts = match parts.filter(|p| !p.is_empty()) {
                Some(p) => p,
                None => match &proposal {
                    Some(p) if !p.parts.is_empty() => p.parts.clone(),
                    _ => bail!("say which parts to split it into"),
                },
            };
            let made = split(store, task, &parts, by)?;
            store.add_note(task.id, by, DECISION_NOTE, "Split it.")?;
            store.set_task_status(task.id, TaskStatus::Queued)?;
            Decided::Split(made)
        }
        Choice::Epic => {
            let goal = proposal
                .as_ref()
                .map(|p| p.goal.trim().to_string())
                .filter(|g| !g.is_empty())
                .unwrap_or_else(|| task.title.trim().to_string());
            let (epic, _) = to_epic(store, custom_roles, task, &goal, by)?;
            Decided::Epic(epic.id)
        }
        Choice::One => {
            store.add_note(
                task.id,
                by,
                WHOLE_NOTE,
                "Keep going as one step; do not split it or make it an epic.",
            )?;
            store.add_note(task.id, by, DECISION_NOTE, "Keep going as one.")?;
            store.set_task_status(task.id, TaskStatus::Queued)?;
            Decided::One
        }
    };
    Ok(out)
}

/// Hand a task to the planner as an epic: the epic's plan waits for your
/// approval, and the task ends, pointing at it.
pub fn to_epic(
    store: &Store,
    custom_roles: &[crate::roles::Role],
    task: &Task,
    goal: &str,
    by: &str,
) -> Result<(crate::planner::Epic, Task)> {
    if task.epic_id.is_some() {
        bail!("this task is already a step of an epic");
    }
    if !store.children_of(task.id)?.is_empty() {
        bail!("this task was split already");
    }
    let mut notes = task.spec.trim().to_string();
    let said: Vec<String> = store
        .list_notes(task.id)?
        .into_iter()
        .filter(|n| {
            n.author == "you" && matches!(n.kind.as_str(), "message" | "answer" | "correction")
        })
        .map(|n| format!("- {}", n.body.trim()))
        .collect();
    if !said.is_empty() {
        notes.push_str("\n\nThe person also said:\n");
        notes.push_str(&said.join("\n"));
    }
    if let Some(ws) = task.workspace.as_deref() {
        notes.push_str(&format!("\n\nIt started as task #{} in {ws}.", task.id));
    }
    let (epic, plan) = crate::planner::start(
        store,
        custom_roles,
        &task.project,
        goal,
        &notes,
        None,
        None,
        true,
        true,
    )?;
    store.add_note(
        task.id,
        by,
        "message",
        &format!(
            "Turned into epic #{} \"{}\". Its plan waits for your approval on the Epics page; this task ends here.",
            epic.id,
            epic.goal
        ),
    )?;
    store.add_note(task.id, by, DECISION_NOTE, "Made it an epic.")?;
    store.set_task_status(task.id, TaskStatus::Done)?;
    Ok((epic, plan))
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
    use serde_json::json;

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
            Part::new("Add the form", "Fields for name and email"),
            Part::new("Save it", ""),
            Part::new("Add tests", ""),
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
        let kids = split(&store, &b, &[Part::new("b1", ""), Part::new("b2", "")], "x").unwrap();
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

    #[test]
    fn parts_can_run_side_by_side_with_their_own_role_and_model() {
        let store = Store::open_in_memory().unwrap();
        let parent = task(&store, "Budget report", None, None);
        let parts: Vec<Part> = [
            json!({"title": "Read the statements"}),
            json!({"title": "Categorise", "after": [1], "model": "qwen3:8b"}),
            json!({"title": "Charts", "after": ["1"], "role": "designer"}),
            json!({"title": "Write up", "after": [2, 3], "role": "writer"}),
        ]
        .iter()
        .map(Part::from_value)
        .collect();
        let kids = split(&store, &parent, &parts, "qwen3").unwrap();
        assert!(kids[0].wait_for.is_empty());
        assert_eq!(kids[1].wait_for, vec![kids[0].id]);
        assert_eq!(kids[2].wait_for, vec![kids[0].id]);
        assert_eq!(kids[3].wait_for, vec![kids[1].id, kids[2].id]);
        assert_eq!(kids[1].model.as_deref(), Some("qwen3:8b"));
        assert_eq!(kids[2].role.as_deref(), Some("designer"));
        assert!(kids[1].spec.contains("at the same time"));
        // A part may only wait for parts before it.
        let other = task(&store, "Other", None, None);
        let bad = [json!({"title": "a", "after": [2]}), json!({"title": "b"})]
            .iter()
            .map(Part::from_value)
            .collect::<Vec<_>>();
        assert!(split(&store, &other, &bad, "x").is_err());
    }

    #[test]
    fn a_proposal_waits_for_you_then_splits_or_stays_whole() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(mode(&store), SplitMode::Ask);
        let t = task(&store, "Big job", None, None);
        assert!(asks_first(&store, &t));
        assert!(model_may_split(&store, &t) && model_may_make_epic(&store, &t));
        let p = Proposal {
            kind: "split".into(),
            parts: vec![Part::new("one", ""), Part::new("two", "")],
            goal: String::new(),
            reason: "two outputs".into(),
        };
        propose(&store, &t, &p, "qwen3").unwrap();
        store.set_task_status(t.id, TaskStatus::Waiting).unwrap();
        let t = store.get_task(t.id).unwrap().unwrap();
        assert_eq!(open_proposal(&store, &t).unwrap(), Some(p.clone()));
        assert!(waiting_reason(&p).contains("2 parts"));
        // Your own parts win over the proposal's.
        let mine = vec![Part::new("x", ""), Part::new("y", ""), Part::new("z", "")];
        match decide(&store, &[], &t, Choice::Split, Some(mine), "you").unwrap() {
            Decided::Split(kids) => assert_eq!(kids.len(), 3),
            other => panic!("{other:?}"),
        }
        let t = store.get_task(t.id).unwrap().unwrap();
        assert_eq!(t.status, TaskStatus::Queued);
        assert_eq!(open_proposal(&store, &t).unwrap(), None);

        // Keep going as one: no more offers to split.
        let u = task(&store, "Another", None, None);
        propose(&store, &u, &p, "qwen3").unwrap();
        store.set_task_status(u.id, TaskStatus::Waiting).unwrap();
        let u = store.get_task(u.id).unwrap().unwrap();
        decide(&store, &[], &u, Choice::One, None, "you").unwrap();
        let u = store.get_task(u.id).unwrap().unwrap();
        assert_eq!(u.status, TaskStatus::Queued);
        assert!(!model_may_split(&store, &u) && !model_may_make_epic(&store, &u));
        assert!(may_split(&store, &u), "you can still split it yourself");

        // Never: models are not offered either tool.
        set_mode(&store, SplitMode::Never).unwrap();
        let v = task(&store, "Third", None, None);
        assert!(!model_may_split(&store, &v) && !model_may_make_epic(&store, &v));
    }

    #[test]
    fn a_task_becomes_an_epic_whose_plan_waits() {
        let store = Store::open_in_memory().unwrap();
        let t = task(&store, "Family photo site", None, None);
        store
            .add_note(t.id, "you", "message", "Only family can see it")
            .unwrap();
        let (epic, plan) = to_epic(&store, &[], &t, "Family photo site", "you").unwrap();
        assert!(epic.review);
        assert_eq!(plan.kind, "plan");
        assert!(epic.spec.contains("Only family can see it"));
        let t = store.get_task(t.id).unwrap().unwrap();
        assert_eq!(t.status, TaskStatus::Done);
        // A step of an epic cannot become another epic.
        let step = store.get_task(plan.id).unwrap().unwrap();
        assert!(to_epic(&store, &[], &step, "x", "you").is_err());
        assert!(!model_may_make_epic(&store, &step));
    }
}
