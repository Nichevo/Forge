//! The planner: splits a big goal into an epic of small tasks.
//!
//! Planning is itself a task (kind `plan`), so it waits for room on the PC
//! like any other work and uses whichever model the router picks. Its answer
//! is a list of requirements and the tasks that meet them. Forge checks that
//! every requirement is covered by at least one task before creating them;
//! if not, the plan is handed back with what is missing. The tasks then run
//! one after another, and the epic shows which requirements are met.

use std::collections::HashSet;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::roles::{all_roles, Role};
use crate::store::{NewTask, Store, Task, TaskStatus};

/// Most tasks one plan may make.
pub const MAX_TASKS: usize = 25;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Requirement {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlannedTask {
    pub title: String,
    #[serde(default)]
    pub spec: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub covers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub requirements: Vec<Requirement>,
    pub tasks: Vec<PlannedTask>,
}

/// An epic: a goal, its requirements and the tasks made for it.
#[derive(Debug, Clone, Serialize)]
pub struct Epic {
    pub id: i64,
    pub project: String,
    pub goal: String,
    pub spec: String,
    pub requirements: Vec<Requirement>,
    /// The planning task.
    pub planner_task: Option<i64>,
    pub created_at: String,
}

/// Read the planner's JSON answer.
pub fn parse_plan(reply: &str) -> Result<Plan> {
    let start = reply
        .find('{')
        .ok_or_else(|| anyhow!("the answer has no JSON"))?;
    let end = reply
        .rfind('}')
        .ok_or_else(|| anyhow!("the answer has no JSON"))?;
    serde_json::from_str(&reply[start..=end]).context("the plan is not in the JSON shape asked for")
}

/// What is wrong with a plan, if anything.
pub fn problems(plan: &Plan, roles: &[Role]) -> Vec<String> {
    let mut out = Vec::new();
    if plan.requirements.is_empty() {
        out.push("there are no requirements".into());
    }
    if plan.tasks.is_empty() {
        out.push("there are no tasks".into());
    }
    if plan.tasks.len() > MAX_TASKS {
        out.push(format!(
            "there are {} tasks; use at most {MAX_TASKS} by making each one do more",
            plan.tasks.len()
        ));
    }
    let mut ids = HashSet::new();
    for r in &plan.requirements {
        if r.id.trim().is_empty() || r.text.trim().is_empty() {
            out.push("every requirement needs an id and a text".into());
        } else if !ids.insert(r.id.trim()) {
            out.push(format!("requirement id {} is used twice", r.id));
        }
    }
    let mut covered = HashSet::new();
    for (i, t) in plan.tasks.iter().enumerate() {
        let n = i + 1;
        if t.title.trim().is_empty() {
            out.push(format!("task {n} has no title"));
        }
        if t.spec.trim().is_empty() {
            out.push(format!(
                "task {n} ({}) says nothing about what to do",
                t.title
            ));
        }
        if let Some(role) = t.role.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
            if role != "you" && !roles.iter().any(|r| r.name.eq_ignore_ascii_case(role)) {
                out.push(format!(
                    "task {n} ({}) names the role '{role}', which does not exist",
                    t.title
                ));
            }
        }
        if t.covers.is_empty() {
            out.push(format!("task {n} ({}) covers no requirement", t.title));
        }
        for c in &t.covers {
            if ids.contains(c.trim()) {
                covered.insert(c.trim().to_string());
            } else {
                out.push(format!(
                    "task {n} ({}) covers {c}, which is not a requirement",
                    t.title
                ));
            }
        }
    }
    for r in &plan.requirements {
        if !r.id.trim().is_empty() && !covered.contains(r.id.trim()) {
            out.push(format!("no task covers {} ({})", r.id, r.text));
        }
    }
    out.dedup();
    out
}

/// Start planning a goal: creates the epic and its planning task.
#[allow(clippy::too_many_arguments)]
pub fn start(
    store: &Store,
    custom_roles: &[Role],
    project: &str,
    goal: &str,
    spec: &str,
    backend: Option<String>,
    model: Option<String>,
    queued: bool,
) -> Result<(Epic, Task)> {
    let goal = goal.trim();
    if goal.is_empty() {
        bail!("say what the goal is, e.g. \"A settings page with dark mode\"");
    }
    let epic_id = store.add_epic(project, goal, spec.trim())?;
    let roles = all_roles(custom_roles);
    let mut task_spec = format!("Goal: {goal}");
    if !spec.trim().is_empty() {
        task_spec.push_str("\n\nNotes:\n");
        task_spec.push_str(spec.trim());
    }
    task_spec.push_str("\n\nRoles you can give tasks:");
    for r in &roles {
        task_spec.push_str(&format!("\n- {}: {}", r.name, r.description.trim()));
    }
    task_spec.push_str("\n- you: the person, for a decision or a step only they can do");
    let task = store.add_task(&NewTask {
        project: project.into(),
        title: format!("Plan: {goal}"),
        spec: task_spec,
        kind: Some("plan".into()),
        profile: Some("chat".into()),
        backend,
        model,
        queued,
        epic_id: Some(epic_id),
        batch: Some(format!("epic-{epic_id}")),
        ..Default::default()
    })?;
    let epic = store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("epic {epic_id} vanished"))?;
    Ok((epic, task))
}

/// Turn a planning task's answer into the epic's tasks. `Err` lists what to
/// fix, and the planning task is handed back with it.
pub fn accept(
    store: &Store,
    custom_roles: &[Role],
    plan_task: &Task,
    answer: &str,
) -> Result<Vec<Task>, String> {
    let epic_id = plan_task
        .epic_id
        .ok_or_else(|| "this planning task belongs to no epic".to_string())?;
    let plan =
        parse_plan(answer).map_err(|e| format!("{e:#}. Reply with only the JSON object."))?;
    let roles = all_roles(custom_roles);
    let wrong = problems(&plan, &roles);
    if !wrong.is_empty() {
        return Err(format!("the plan needs fixing: {}", wrong.join("; ")));
    }
    create_tasks(store, &roles, epic_id, plan_task, &plan).map_err(|e| format!("{e:#}"))
}

fn create_tasks(
    store: &Store,
    roles: &[Role],
    epic_id: i64,
    plan_task: &Task,
    plan: &Plan,
) -> Result<Vec<Task>> {
    store.set_epic_requirements(epic_id, &plan.requirements)?;
    let epic = store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("epic {epic_id} vanished"))?;
    let batch = format!("epic-{epic_id}");
    let text = |id: &str| {
        plan.requirements
            .iter()
            .find(|r| r.id == id)
            .map(|r| format!("{id}: {}", r.text))
            .unwrap_or_else(|| id.to_string())
    };
    let mut tasks: Vec<Task> = Vec::new();
    let mut after = plan_task.id;
    for (i, p) in plan.tasks.iter().enumerate() {
        let role = p
            .role
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(|r| {
                roles
                    .iter()
                    .find(|x| x.name.eq_ignore_ascii_case(r))
                    .map(|x| x.name.clone())
                    .unwrap_or_else(|| r.to_string())
            });
        let human = role.as_deref() == Some("you");
        let spec = format!(
            "{}\n\nStep {} of {} in epic #{epic_id}: {}\nThis step must meet:\n{}",
            p.spec.trim(),
            i + 1,
            plan.tasks.len(),
            epic.goal,
            p.covers
                .iter()
                .map(|c| format!("- {}", text(c)))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let t = store.add_task(&NewTask {
            project: plan_task.project.clone(),
            title: p.title.trim().to_string(),
            spec,
            kind: Some(if human {
                "sign-off".into()
            } else {
                role.clone().unwrap_or_else(|| "general".into())
            }),
            backend: if human { Some("you".into()) } else { None },
            role: if human { None } else { role },
            after_task: Some(after),
            batch: Some(batch.clone()),
            epic_id: Some(epic_id),
            covers: p.covers.iter().map(|c| c.trim().to_string()).collect(),
            queued: true,
            ..Default::default()
        })?;
        after = t.id;
        tasks.push(t);
    }
    Ok(tasks)
}

/// How far an epic has got, by requirement.
#[derive(Debug, Clone, Serialize)]
pub struct Coverage {
    pub epic: Epic,
    /// `planning`, `running`, `waiting`, `done` or `failed`.
    pub status: String,
    pub requirements: Vec<RequirementState>,
    pub tasks: Vec<Task>,
    pub done: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RequirementState {
    pub id: String,
    pub text: String,
    pub tasks: Vec<i64>,
    /// Every task that covers it is done.
    pub met: bool,
}

pub fn coverage(store: &Store, epic_id: i64) -> Result<Coverage> {
    let epic = store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("there is no epic {epic_id}"))?;
    let all = store.tasks_for_epic(epic_id)?;
    let (plan, steps): (Vec<Task>, Vec<Task>) = all.into_iter().partition(|t| t.kind == "plan");
    let requirements: Vec<RequirementState> = epic
        .requirements
        .iter()
        .map(|r| {
            let covering: Vec<&Task> = steps.iter().filter(|t| t.covers.contains(&r.id)).collect();
            RequirementState {
                id: r.id.clone(),
                text: r.text.clone(),
                tasks: covering.iter().map(|t| t.id).collect(),
                met: !covering.is_empty() && covering.iter().all(|t| t.status == TaskStatus::Done),
            }
        })
        .collect();
    let done = steps
        .iter()
        .filter(|t| t.status == TaskStatus::Done)
        .count();
    let any = |s: &[TaskStatus]| {
        steps
            .iter()
            .chain(plan.iter())
            .any(|t| s.contains(&t.status))
    };
    let status = if steps.is_empty() {
        if any(&[TaskStatus::Failed, TaskStatus::Cancelled]) {
            "failed"
        } else if any(&[TaskStatus::Waiting]) {
            "waiting"
        } else {
            "planning"
        }
    } else if done == steps.len() {
        "done"
    } else if any(&[TaskStatus::Failed, TaskStatus::Cancelled]) {
        "failed"
    } else if any(&[TaskStatus::Waiting]) {
        "waiting"
    } else {
        "running"
    };
    Ok(Coverage {
        epic,
        status: status.into(),
        requirements,
        total: steps.len(),
        done,
        tasks: plan.into_iter().chain(steps).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"Here is the plan:
```json
{"requirements": [
  {"id": "R1", "text": "A settings page lists the options"},
  {"id": "R2", "text": "Dark mode can be switched on and stays on"}
 ],
 "tasks": [
  {"title": "Mock up the page", "spec": "Make an HTML mockup.", "role": "designer", "covers": ["R1"]},
  {"title": "Pick the layout", "spec": "Choose one mockup.", "role": "you", "covers": ["R1"]},
  {"title": "Build it", "spec": "Build the page and the switch, with tests.", "role": "", "covers": ["R1", "R2"]}
 ]}
```"#;

    #[test]
    fn a_plan_must_cover_every_requirement() {
        let roles = all_roles(&[]);
        let plan = parse_plan(ANSWER).unwrap();
        assert!(
            problems(&plan, &roles).is_empty(),
            "{:?}",
            problems(&plan, &roles)
        );

        let mut gap = plan.clone();
        gap.tasks[2].covers = vec!["R1".into(), "R9".into()];
        let p = problems(&gap, &roles).join("; ");
        assert!(
            p.contains("no task covers R2") && p.contains("R9, which is not"),
            "{p}"
        );

        let mut bad_role = plan.clone();
        bad_role.tasks[0].role = Some("astronaut".into());
        assert!(problems(&bad_role, &roles)[0].contains("astronaut"));
    }

    #[test]
    fn an_accepted_plan_becomes_a_chain_of_tasks() {
        let store = Store::open_in_memory().unwrap();
        let (epic, plan_task) = start(
            &store,
            &[],
            "app",
            "Settings page",
            "Keep it simple",
            None,
            None,
            true,
        )
        .unwrap();
        assert_eq!(plan_task.kind, "plan");
        assert_eq!(plan_task.epic_id, Some(epic.id));
        assert!(plan_task.spec.contains("designer"));
        assert_eq!(coverage(&store, epic.id).unwrap().status, "planning");

        let e = accept(
            &store,
            &[],
            &plan_task,
            "{\"requirements\": [], \"tasks\": []}",
        )
        .unwrap_err();
        assert!(e.contains("no requirements"), "{e}");
        let tasks = accept(&store, &[], &plan_task, ANSWER).unwrap();
        assert_eq!(tasks.len(), 3);
        assert_eq!(tasks[0].after_task, Some(plan_task.id));
        assert_eq!(tasks[1].after_task, Some(tasks[0].id));
        assert_eq!(tasks[1].backend.as_deref(), Some("you"));
        assert_eq!(tasks[0].role.as_deref(), Some("designer"));
        assert_eq!(tasks[2].covers, vec!["R1", "R2"]);
        assert!(tasks[2].spec.contains("R2: Dark mode"));

        store
            .set_task_status(plan_task.id, TaskStatus::Done)
            .unwrap();
        store
            .set_task_status(tasks[0].id, TaskStatus::Done)
            .unwrap();
        store
            .set_task_status(tasks[1].id, TaskStatus::Done)
            .unwrap();
        let c = coverage(&store, epic.id).unwrap();
        assert_eq!((c.status.as_str(), c.done, c.total), ("running", 2, 3));
        assert!(!c.requirements[0].met, "R1 still needs the build step");
        store
            .set_task_status(tasks[2].id, TaskStatus::Done)
            .unwrap();
        let c = coverage(&store, epic.id).unwrap();
        assert_eq!(c.status, "done");
        assert!(c.requirements.iter().all(|r| r.met));
    }
}
