//! The planner: splits a big goal into an epic of small tasks.
//!
//! Planning is itself a task (kind `plan`), so it waits for room on the PC
//! like any other work and uses whichever model the router picks. Its answer
//! is a list of requirements, the tasks that meet them, any questions it
//! had (with the answer it assumed), and optional milestones. Forge checks
//! that every requirement is covered by at least one task; if not, the plan
//! is handed back with what is missing.
//!
//! An epic that asks for review keeps the plan as a proposal until you
//! approve it. Then its steps run: one after another, or side by side in
//! lanes when a step says which earlier steps it needs. The supervisor in
//! [`crate::epics`] retries, re-plans and checks the finished work.

use std::collections::HashSet;

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::roles::{all_roles, Role};
use crate::store::{NewTask, Store, Task, TaskStatus};

/// Most tasks one plan may make.
pub const MAX_TASKS: usize = 25;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Requirement {
    pub id: String,
    pub text: String,
}

/// Something the planner was unsure of, and the answer it assumed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Question {
    #[serde(alias = "question")]
    pub q: String,
    #[serde(default, alias = "assumption")]
    pub assume: String,
    /// Your answer, once you give one.
    #[serde(default)]
    pub answer: Option<String>,
    /// What the answer changes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// Likely answers to pick from, with what each leads to.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "choices"
    )]
    pub options: Vec<crate::question::Choice>,
}

/// Options as `{"answer", "leads_to"}` objects or plain strings; anything
/// else is dropped rather than failing the whole plan.
fn choices<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<crate::question::Choice>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    let mut out = Vec::new();
    for o in v.as_array().into_iter().flatten() {
        let (answer, leads_to) = match o {
            serde_json::Value::String(t) => (t.trim().to_string(), String::new()),
            _ => (
                o.get("answer")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                o.get("leads_to")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string(),
            ),
        };
        if !answer.is_empty() && out.len() < crate::question::MAX_OPTIONS {
            out.push(crate::question::Choice { answer, leads_to });
        }
    }
    Ok(out)
}

impl Question {
    /// The answer the work goes ahead on.
    pub fn decided(&self) -> &str {
        self.answer
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .unwrap_or(self.assume.trim())
    }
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
    /// Files the task must leave behind, relative to its folder; checked
    /// when it says it is done.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Milestone number, from 1.
    #[serde(default)]
    pub milestone: Option<usize>,
    /// Numbers (from 1) of the earlier tasks this one needs. Left out, it
    /// needs the task before it; an empty list lets it start with the
    /// first task of its milestone, in its own lane.
    #[serde(default)]
    pub after: Option<Vec<usize>>,
    /// The permission profile you picked for it before approving; left
    /// out, it uses its role's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub requirements: Vec<Requirement>,
    pub tasks: Vec<PlannedTask>,
    #[serde(default)]
    pub questions: Vec<Question>,
    #[serde(default)]
    pub milestones: Vec<String>,
    /// After you changed or added to the goal: planned steps (by task id)
    /// that no longer fit and go. Every other planned step stays.
    #[serde(
        default,
        deserialize_with = "step_ids",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub drop: Vec<i64>,
}

/// Step ids as numbers or text such as "#12".
fn step_ids<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<i64>, D::Error> {
    let v = match serde_json::Value::deserialize(d)? {
        serde_json::Value::Array(v) => v,
        one => vec![one],
    };
    Ok(v.iter()
        .filter_map(|x| match x {
            serde_json::Value::Number(n) => n.as_i64(),
            serde_json::Value::String(t) => t.trim().trim_start_matches('#').trim().parse().ok(),
            _ => None,
        })
        .collect())
}

/// A plan or re-plan waiting for you to approve it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    /// `plan` or `replan`.
    pub kind: String,
    pub plan: Plan,
    /// Why a re-plan was made.
    #[serde(default)]
    pub reason: String,
    /// Steps a re-plan would replace (those not done yet).
    #[serde(default)]
    pub replaces: Vec<i64>,
    /// The planning task that wrote it; none for a plan imported from a
    /// TASKS.md.
    pub from_task: Option<i64>,
    /// A re-plan after you changed the goal: it may change the
    /// requirements, and always waits for your OK.
    #[serde(default)]
    pub goal_change: bool,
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
    /// `planning`, `review`, `running`, `checking`, `stuck` or `done`.
    pub stage: String,
    /// Wait for you to approve the plan (and any re-plan) first.
    pub review: bool,
    pub proposal: Option<Proposal>,
    /// Re-plans so far.
    pub rounds: i64,
    pub milestones: Vec<String>,
    /// The planner's questions and the answers the work goes ahead on.
    pub assumptions: Vec<Question>,
    /// Where it works: empty for its project's folder, `own` for a folder
    /// of its own that every step shares, or a folder on this PC.
    pub space: String,
    /// The container profile its steps share: empty for the default,
    /// `off` for no Python.
    pub python: String,
    /// Archived: hidden from the epics list.
    pub archived: bool,
    /// The models its steps may use (empty: any).
    #[serde(default)]
    pub models: crate::variety::ModelLock,
}

/// The plan's shape as a JSON schema, for a model server that can keep a
/// reply to it.
pub fn plan_schema() -> serde_json::Value {
    let strings = serde_json::json!({"type": "array", "items": {"type": "string"}});
    serde_json::json!({
        "type": "object",
        "properties": {
            "questions": {"type": "array", "items": {"type": "object", "properties": {
                "q": {"type": "string"}, "why": {"type": "string"}, "assume": {"type": "string"},
                "options": {"type": "array", "items": {"type": "object", "properties": {
                    "answer": {"type": "string"}, "leads_to": {"type": "string"}},
                    "required": ["answer"]}}},
                "required": ["q", "assume"]}},
            "milestones": strings,
            "requirements": {"type": "array", "items": {"type": "object", "properties": {
                "id": {"type": "string"}, "text": {"type": "string"}}, "required": ["id", "text"]}},
            "tasks": {"type": "array", "items": {"type": "object", "properties": {
                "title": {"type": "string"}, "spec": {"type": "string"}, "role": {"type": "string"},
                "covers": strings, "files": strings, "milestone": {"type": "integer"},
                "after": {"type": "array", "items": {"type": "integer"}}},
                "required": ["title", "spec"]}}
        },
        "required": ["requirements", "tasks"]
    })
}

/// Read the planner's JSON answer. Small models often get the shape
/// slightly wrong in ways that are easy to read anyway (a milestone by its
/// name, step numbers counted from 0 or written as text, one requirement
/// as a string), so those are put right before the plan is read. What is
/// still wrong is said in plain words, for the planner to fix.
pub fn parse_plan(reply: &str) -> Result<Plan> {
    let start = reply
        .find('{')
        .ok_or_else(|| anyhow!("the answer has no JSON object"))?;
    let end = reply
        .rfind('}')
        .ok_or_else(|| anyhow!("the answer has no JSON object"))?;
    let mut v: Value = serde_json::from_str(&reply[start..=end])
        .map_err(|e| anyhow!("the plan is not valid JSON ({e})"))?;
    tidy_plan_json(&mut v);
    serde_json::from_value(v).map_err(|e| anyhow!("{}", plan_shape_problem(&e)))
}

/// Put right the shape mistakes [`parse_plan`] can read past.
fn tidy_plan_json(v: &mut Value) {
    let milestones: Vec<String> = v["milestones"]
        .as_array()
        .map(|a| a.iter().map(|m| text_of(m).to_lowercase()).collect())
        .unwrap_or_default();
    let Some(tasks) = v.get_mut("tasks").and_then(Value::as_array_mut) else {
        return;
    };
    let titles: Vec<String> = tasks
        .iter()
        .map(|t| text_of(&t["title"]).trim().to_lowercase())
        .collect();
    // "after" counted from 0: a 0 anywhere gives it away.
    let from_zero = tasks.iter().any(|t| match &t["after"] {
        Value::Array(a) => a.iter().any(|x| written_number(x) == Some(0)),
        x => written_number(x) == Some(0),
    });
    for t in tasks.iter_mut() {
        let Some(t) = t.as_object_mut() else { continue };
        for (wrong, right) in [
            ("name", "title"),
            ("description", "spec"),
            ("depends_on", "after"),
        ] {
            if !t.contains_key(right) {
                if let Some(x) = t.remove(wrong) {
                    t.insert(right.into(), x);
                }
            }
        }
        if let Some(m) = t.get_mut("milestone") {
            *m = match &*m {
                Value::String(s) => s
                    .trim()
                    .trim_start_matches(|c: char| !c.is_ascii_digit())
                    .parse::<usize>()
                    .ok()
                    .or_else(|| {
                        let s = s.trim().to_lowercase();
                        milestones.iter().position(|m| *m == s).map(|i| i + 1)
                    })
                    .map_or(Value::Null, Value::from),
                other => other.clone(),
            };
        }
        // A null "after" was left out: the step waits for the one before.
        if let Some(a) = t.get_mut("after").filter(|a| !a.is_null()) {
            let items = match a.take() {
                Value::Array(items) => items,
                one => vec![one],
            };
            let numbers: Vec<Value> = items
                .iter()
                .filter_map(|x| match written_number(x) {
                    Some(n) => Some(if from_zero { n + 1 } else { n }),
                    None => step_by_title(x, &titles),
                })
                .map(Value::from)
                .collect();
            // It named steps, but none that exist: waiting for the step
            // before is safer than starting beside it.
            *a = if numbers.is_empty() && !items.is_empty() {
                Value::Null
            } else {
                Value::Array(numbers)
            };
        }
        if let Some(c) = t.get_mut("covers") {
            if let Value::String(s) = &*c {
                *c = Value::Array(
                    s.split(',')
                        .map(|x| Value::from(x.trim()))
                        .filter(|x| x.as_str() != Some(""))
                        .collect(),
                );
            }
        }
    }
}

/// A step number as the planner wrote it: 3, "3" or "task 3".
fn written_number(x: &Value) -> Option<usize> {
    match x {
        Value::Number(n) => n.as_u64().map(|n| n as usize),
        Value::String(s) => s
            .trim()
            .trim_start_matches(|c: char| !c.is_ascii_digit())
            .parse()
            .ok(),
        _ => None,
    }
}

/// A step named by its title, as its number from 1.
fn step_by_title(x: &Value, titles: &[String]) -> Option<usize> {
    let s = x.as_str()?.trim().to_lowercase();
    titles.iter().position(|t| *t == s).map(|i| i + 1)
}

fn text_of(v: &Value) -> String {
    v.as_str().map(str::to_string).unwrap_or_default()
}

/// A serde error about the plan's shape, in words a person (or a small
/// model) can act on.
fn plan_shape_problem(e: &serde_json::Error) -> String {
    let msg = e.to_string();
    if msg.contains("missing field `tasks`") {
        return "the plan has no \"tasks\" list; give the steps as \"tasks\": [{\"title\": ..., \"spec\": ...}]".into();
    }
    if msg.contains("missing field `title`") {
        return "a step has no \"title\"; every step needs a short title and a spec".into();
    }
    if let Some(field) = msg
        .split('`')
        .nth(1)
        .filter(|_| msg.starts_with("missing field"))
    {
        return format!("the plan is missing \"{field}\"");
    }
    format!("the plan is not in the JSON shape asked for: {msg}")
}

/// Words that mark a step as a decision for you rather than work only you
/// can do.
const DECISION_WORDS: &[&str] = &[
    "sign off",
    "sign-off",
    "signoff",
    "confirm",
    "decide",
    "decision",
    "approve",
    "approval",
    "choose",
    "pick ",
    "agree",
    "review the plan",
    "check the plan",
    "okay the",
    "ok the",
];

/// True if a step for you is only a decision or a sign-off.
pub fn is_decision_step(t: &PlannedTask) -> bool {
    if t.role.as_deref().map(str::trim) != Some("you") {
        return false;
    }
    let text = format!("{} {}", t.title, t.spec).to_lowercase();
    DECISION_WORDS.iter().any(|w| text.contains(w))
}

/// Turn steps that only ask you to decide or sign off into questions with
/// the answer assumed, so the epic does not stop for them.
/// The requirements such a step covered
/// pass to the step after it (or before it, if it was last), and steps that
/// came after it wait for what it waited for. Returns how many were folded.
pub fn fold_decision_steps(plan: &mut Plan) -> usize {
    let mut folded = 0;
    while plan.tasks.len() > 1 {
        let Some(r) = plan.tasks.iter().position(is_decision_step) else {
            break;
        };
        let step = plan.tasks.remove(r);
        // r is 0-based; its number in "after" lists is r + 1.
        let num = r + 1;
        let its_deps: Vec<usize> = match &step.after {
            Some(list) => list.clone(),
            None if num > 1 => vec![num - 1],
            None => Vec::new(),
        };
        for t in plan.tasks.iter_mut() {
            if let Some(list) = t.after.as_mut() {
                let mut out: Vec<usize> = Vec::new();
                for a in list.iter() {
                    let mapped: Vec<usize> = if *a == num {
                        its_deps.clone()
                    } else {
                        vec![*a]
                    };
                    for m in mapped {
                        let m = if m > num { m - 1 } else { m };
                        if !out.contains(&m) {
                            out.push(m);
                        }
                    }
                }
                *list = out;
            }
        }
        let heir = if r < plan.tasks.len() { r } else { r - 1 };
        for c in &step.covers {
            if !plan.tasks[heir].covers.contains(c) {
                plan.tasks[heir].covers.push(c.clone());
            }
        }
        let mut q = step.title.trim().to_string();
        let spec = step.spec.trim();
        if !spec.is_empty() {
            q.push_str(": ");
            q.extend(spec.chars().take(400));
        }
        plan.questions.push(Question {
            q,
            assume: "Go ahead with the defaults stated in the plan.".into(),
            answer: None,
            why: String::new(),
            options: Vec::new(),
        });
        folded += 1;
    }
    folded
}

/// What is wrong with a plan, if anything.
pub fn problems(plan: &Plan, roles: &[Role]) -> Vec<String> {
    let all: Vec<String> = plan.requirements.iter().map(|r| r.id.clone()).collect();
    problems_covering(plan, roles, &all)
}

/// [`problems`], where only the requirements in `must` need a task (a
/// re-plan covers what is still open).
pub fn problems_covering(plan: &Plan, roles: &[Role], must: &[String]) -> Vec<String> {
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
    for q in &plan.questions {
        if q.q.trim().is_empty() || q.assume.trim().is_empty() {
            out.push("every question needs the question and the answer you assume".into());
            break;
        }
    }
    let mut covered = HashSet::new();
    let mut last_milestone = 0;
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
        if let Some(m) = t.milestone {
            if m == 0 || m > plan.milestones.len() {
                out.push(format!(
                    "task {n} ({}) is in milestone {m}, but there are {} milestones",
                    t.title,
                    plan.milestones.len()
                ));
            } else if m < last_milestone {
                out.push(format!(
                    "task {n} ({}) is in milestone {m} after a task in milestone {last_milestone}; list tasks milestone by milestone",
                    t.title
                ));
            } else {
                last_milestone = m;
            }
        } else if !plan.milestones.is_empty() {
            out.push(format!("task {n} ({}) has no milestone", t.title));
        }
        for a in t.after.iter().flatten() {
            if *a == 0 || *a >= n {
                out.push(format!(
                    "task {n} ({}) comes after task {a}; it can only come after earlier tasks",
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
        let id = r.id.trim();
        if !id.is_empty() && must.iter().any(|m| m == id) && !covered.contains(id) {
            out.push(format!("no task covers {} ({})", r.id, r.text));
        }
    }
    out.dedup();
    out
}

/// Start planning a goal: creates the epic and its planning task. With
/// `review`, the plan waits for you to approve it.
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
    review: bool,
) -> Result<(Epic, Task)> {
    let goal = goal.trim();
    if goal.is_empty() {
        bail!("say what the goal is, e.g. \"A settings page with dark mode\"");
    }
    let epic_id = store.add_epic(project, goal, spec.trim(), review)?;
    let roles = all_roles(custom_roles);
    let mut task_spec = format!("Goal: {goal}");
    if !spec.trim().is_empty() {
        task_spec.push_str("\n\nNotes:\n");
        task_spec.push_str(spec.trim());
    }
    task_spec.push_str(&roles_list(&roles));
    task_spec.push_str(&specialists_note(store));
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

/// The specialists steps can call, for the planner: so a step that needs
/// a hard website or a picture read can say so.
pub(crate) fn specialists_note(store: &Store) -> String {
    let note = crate::modelcards::on_hand_note(store);
    if note.is_empty() {
        return note;
    }
    format!("\n\n{note}. A step that needs one can say so in its details; steps call them with use_specialist.")
}

pub(crate) fn roles_list(roles: &[Role]) -> String {
    let mut out = String::from("\n\nRoles you can give tasks:");
    for r in roles {
        out.push_str(&format!("\n- {}: {}", r.name, r.description.trim()));
    }
    out.push_str("\n- you: the person, only for a step a model cannot do at all (never a decision or a sign-off)");
    out
}

/// What became of a planner's answer.
#[derive(Debug)]
pub enum Accepted {
    /// The steps were made and run now.
    Started(Vec<Task>),
    /// The plan waits for you to approve it.
    Proposed,
    /// You stopped the epic while the plan was being written: not used.
    Dropped,
}

/// Turn a planning (or re-planning) task's answer into the epic's tasks, or
/// a proposal to approve. `Err` lists what to fix, and the task is handed
/// back with it.
pub fn accept(
    store: &Store,
    custom_roles: &[Role],
    plan_task: &Task,
    answer: &str,
) -> Result<Accepted, String> {
    let epic_id = plan_task
        .epic_id
        .ok_or_else(|| "this planning task belongs to no epic".to_string())?;
    let epic = store
        .get_epic(epic_id)
        .map_err(|e| format!("{e:#}"))?
        .ok_or_else(|| format!("epic {epic_id} is gone"))?;
    if epic.stage == "stopped" {
        return Ok(Accepted::Dropped);
    }
    let mut plan =
        parse_plan(answer).map_err(|e| format!("{e:#}. Reply with only the JSON object."))?;
    fold_decision_steps(&mut plan);
    let roles = all_roles(custom_roles);
    let replan = plan_task.kind == "replan";
    let goal_change = crate::epics::is_goal_replan(plan_task);
    let (wrong, replaces, reason) = if replan && goal_change {
        // You changed or added to the goal: the plan grows. Steps planned
        // and not done stay, unless the planner drops them as no longer
        // fitting; the new steps cover what nothing kept covers.
        let c = coverage(store, epic_id).map_err(|e| format!("{e:#}"))?;
        if plan.requirements.is_empty() {
            plan.requirements = epic.requirements.clone();
        }
        let pending: Vec<&Task> = steps(&c.tasks)
            .filter(|t| {
                !matches!(
                    t.status,
                    TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled
                )
            })
            .collect();
        plan.drop.retain(|id| pending.iter().any(|t| t.id == *id));
        // A step for requirements that all went goes too.
        for t in &pending {
            let gone = !t.covers.is_empty()
                && t.covers
                    .iter()
                    .all(|x| !plan.requirements.iter().any(|r| &r.id == x));
            if gone && !plan.drop.contains(&t.id) {
                plan.drop.push(t.id);
            }
        }
        let kept: Vec<&&Task> = pending
            .iter()
            .filter(|t| !plan.drop.contains(&t.id))
            .collect();
        let open: Vec<String> = plan
            .requirements
            .iter()
            .filter(|r| {
                let reworded = epic
                    .requirements
                    .iter()
                    .find(|o| o.id == r.id)
                    .is_none_or(|o| o.text.trim() != r.text.trim());
                let by_kept = kept.iter().any(|t| t.covers.iter().any(|x| x == &r.id));
                let by_done = steps(&c.tasks)
                    .any(|t| t.status == TaskStatus::Done && t.covers.iter().any(|x| x == &r.id));
                !by_kept && (!by_done || reworded)
            })
            .map(|r| r.id.clone())
            .collect();
        let mut wrong = problems_covering(&plan, &roles, &open);
        if open.is_empty() {
            // Nothing new to cover: keeping the plan as it is, is fine.
            wrong.retain(|w| w != "there are no tasks");
        }
        (wrong, plan.drop.clone(), reason_of(plan_task))
    } else if replan {
        let c = coverage(store, epic_id).map_err(|e| format!("{e:#}"))?;
        let open: Vec<String> = {
            // A re-plan keeps the epic's requirements and covers the open ones.
            plan.requirements = epic.requirements.clone();
            crate::epics::open_of(plan_task).unwrap_or_else(|| {
                c.requirements
                    .iter()
                    .filter(|r| !r.met)
                    .map(|r| r.id.clone())
                    .collect()
            })
        };
        let replaces: Vec<i64> = steps(&c.tasks)
            .filter(|t| t.status != TaskStatus::Done)
            .map(|t| t.id)
            .collect();
        (
            problems_covering(&plan, &roles, &open),
            replaces,
            reason_of(plan_task),
        )
    } else {
        (problems(&plan, &roles), Vec::new(), String::new())
    };
    if !wrong.is_empty() {
        return Err(format!("the plan needs fixing: {}", wrong.join("; ")));
    }
    let proposal = Proposal {
        kind: if replan { "replan" } else { "plan" }.into(),
        plan,
        reason,
        replaces,
        from_task: Some(plan_task.id),
        goal_change,
    };
    let run = |e: anyhow::Error| format!("{e:#}");
    if epic.review || goal_change {
        store
            .set_epic_proposal(epic_id, Some(&proposal))
            .map_err(run)?;
        store.set_epic_stage(epic_id, "review").map_err(run)?;
        let what = if goal_change {
            "A new plan for the new goal is ready: approve it to change the steps."
        } else if replan {
            "A new plan for the rest of the work is ready for you to approve."
        } else if proposal.plan.questions.is_empty() {
            "The plan is ready for you to approve."
        } else {
            "The plan is ready for you to approve, with questions to answer."
        };
        store.add_epic_log(epic_id, "review", what).map_err(run)?;
        return Ok(Accepted::Proposed);
    }
    if !proposal.plan.questions.is_empty() {
        let list: Vec<String> = proposal
            .plan
            .questions
            .iter()
            .map(|q| format!("{} {}", q.q.trim(), q.assume.trim()))
            .collect();
        store
            .add_epic_log(
                epic_id,
                "plan",
                &format!("Going ahead on these assumptions: {}", list.join(" / ")),
            )
            .map_err(run)?;
    }
    apply(store, &roles, &epic, &proposal, Some(plan_task.id))
        .map(Accepted::Started)
        .map_err(run)
}

/// Why a re-plan task was made: the first line of its spec after "Why:".
fn reason_of(t: &Task) -> String {
    t.spec
        .lines()
        .find_map(|l| l.strip_prefix("Why: "))
        .unwrap_or("")
        .trim()
        .to_string()
}

/// The epic's own steps: not the planning, re-planning, checking or
/// replaced tasks, nor the turns of a step that is a research pair (the
/// pair retries those itself, and carries on without one that failed).
pub fn steps(tasks: &[Task]) -> impl Iterator<Item = &Task> {
    tasks.iter().filter(|t| is_step(t))
}

pub fn is_step(t: &Task) -> bool {
    !matches!(t.kind.as_str(), "plan" | "replan" | "verify" | "replaced")
        && !crate::pair::is_turn(t)
}

/// Make the proposal's steps, replacing any it replaces. `first_after` is
/// the task the first steps wait for (the planning task), if any.
pub fn apply(
    store: &Store,
    roles: &[Role],
    epic: &Epic,
    proposal: &Proposal,
    first_after: Option<i64>,
) -> Result<Vec<Task>> {
    let plan = &proposal.plan;
    let replan = proposal.kind == "replan";
    if replan {
        for id in &proposal.replaces {
            store.replace_task(*id)?;
        }
    }
    if !replan || proposal.goal_change {
        store.set_epic_requirements(epic.id, &plan.requirements)?;
    }
    // A re-plan's milestones follow the ones before it.
    let offset = if replan { epic.milestones.len() } else { 0 };
    let mut milestones = if replan {
        epic.milestones.clone()
    } else {
        Vec::new()
    };
    milestones.extend(plan.milestones.iter().map(|m| m.trim().to_string()));
    let new_round = replan && plan.milestones.is_empty() && !epic.milestones.is_empty();
    if new_round {
        milestones.push(format!("Re-plan {}", epic.rounds));
    }
    let mut assumptions = epic.assumptions.clone();
    if !replan {
        assumptions = plan.questions.clone();
    } else {
        assumptions.extend(plan.questions.iter().cloned());
    }
    store.set_epic_plan_info(epic.id, &milestones, &assumptions)?;
    let epic = store
        .get_epic(epic.id)?
        .ok_or_else(|| anyhow!("epic {} vanished", epic.id))?;
    let tasks = create_tasks(
        store,
        roles,
        &epic,
        plan,
        first_after.filter(|_| !replan),
        offset,
        new_round.then(|| milestones.len() - 1),
    )?;
    store.set_epic_proposal(epic.id, None)?;
    store.set_epic_stage(epic.id, "running")?;
    let lanes = tasks.iter().filter(|t| t.after_task.is_none()).count();
    store.add_epic_log(
        epic.id,
        if replan { "replan" } else { "plan" },
        &format!(
            "{} {} step{}{}.",
            if replan {
                "Re-planned the rest of the work:"
            } else {
                "Started"
            },
            tasks.len(),
            if tasks.len() == 1 { "" } else { "s" },
            if lanes > 1 && replan {
                format!(", {lanes} side by side")
            } else {
                String::new()
            }
        ),
    )?;
    Ok(tasks)
}

fn create_tasks(
    store: &Store,
    roles: &[Role],
    epic: &Epic,
    plan: &Plan,
    first_after: Option<i64>,
    milestone_offset: usize,
    all_in_milestone: Option<usize>,
) -> Result<Vec<Task>> {
    let epic_id = epic.id;
    let batch = format!("epic-{epic_id}");
    let text = |id: &str| {
        epic.requirements
            .iter()
            .find(|r| r.id == id)
            .map(|r| format!("{id}: {}", r.text))
            .unwrap_or_else(|| id.to_string())
    };
    let decisions: Vec<String> = epic
        .assumptions
        .iter()
        .map(|q| format!("- {} {}", q.q.trim(), q.decided()))
        .collect();
    let mut tasks: Vec<Task> = Vec::new();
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
        let milestone = p
            .milestone
            .map(|m| (m - 1 + milestone_offset) as i64)
            .or(all_in_milestone.map(|m| m as i64));
        // What this step waits for.
        let mut deps: Vec<i64> = match &p.after {
            Some(list) => list
                .iter()
                .filter_map(|n| tasks.get(n.wrapping_sub(1)).map(|t| t.id))
                .collect(),
            None => tasks.last().map(|t| t.id).into_iter().collect(),
        };
        // A step that starts a milestone waits for all of the one before.
        if let Some(m) = milestone {
            let in_same = deps
                .iter()
                .any(|d| tasks.iter().any(|t| t.id == *d && t.milestone == Some(m)));
            let before = tasks
                .iter()
                .filter_map(|t| t.milestone)
                .filter(|x| *x < m)
                .max();
            if !in_same {
                if let Some(b) = before {
                    deps = tasks
                        .iter()
                        .filter(|t| t.milestone == Some(b))
                        .map(|t| t.id)
                        .collect();
                }
            }
        }
        if deps.is_empty() {
            deps.extend(first_after);
        }
        let mut spec = format!(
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
        let files: Vec<&str> = p
            .files
            .iter()
            .map(|f| f.trim())
            .filter(|f| !f.is_empty() && !f.contains(','))
            .collect();
        if !files.is_empty() && !human {
            spec.push_str(&format!(
                "\n{} {}",
                crate::checks::EXPECTED,
                files.join(", ")
            ));
        }
        if !decisions.is_empty() {
            spec.push_str("\n\nDecided for this epic:\n");
            spec.push_str(&decisions.join("\n"));
        }
        let t = store.add_task(&NewTask {
            project: epic.project.clone(),
            title: p.title.trim().to_string(),
            spec,
            kind: Some(if human {
                "sign-off".into()
            } else {
                role.clone().unwrap_or_else(|| "general".into())
            }),
            backend: if human { Some("you".into()) } else { None },
            profile: if human {
                None
            } else {
                p.profile.clone().filter(|x| !x.trim().is_empty())
            },
            role: if human { None } else { role },
            after_task: deps.first().copied(),
            wait_for: deps.iter().skip(1).copied().collect(),
            milestone,
            batch: Some(batch.clone()),
            epic_id: Some(epic_id),
            covers: p.covers.iter().map(|c| c.trim().to_string()).collect(),
            queued: true,
            ..Default::default()
        })?;
        tasks.push(t);
    }
    Ok(tasks)
}

/// How far an epic has got, by requirement.
#[derive(Debug, Clone, Serialize)]
pub struct Coverage {
    pub epic: Epic,
    /// `planning`, `review`, `running`, `waiting`, `checking`, `stuck`,
    /// `done`, `paused` or `failed`.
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
    let (steps, helpers): (Vec<Task>, Vec<Task>) = all.into_iter().partition(is_step);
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
    let live = |t: &&Task| t.kind != "replaced";
    let any = |s: &[TaskStatus]| {
        steps
            .iter()
            .chain(helpers.iter())
            .filter(live)
            .any(|t| s.contains(&t.status))
    };
    let needs_you = [TaskStatus::Waiting, TaskStatus::NeedsReview];
    let status = match epic.stage.as_str() {
        "review" | "checking" | "stuck" | "done" | "stopped" | "paused" => epic.stage.clone(),
        "planning" if any(&[TaskStatus::Failed, TaskStatus::Cancelled]) => "failed".into(),
        "planning" if any(&needs_you) => "waiting".into(),
        "planning" => "planning".into(),
        _ if any(&needs_you) => "waiting".into(),
        _ => "running".into(),
    };
    let total = steps.len();
    let mut tasks: Vec<Task> = helpers.into_iter().chain(steps).collect();
    tasks.sort_by_key(|t| t.id);
    Ok(Coverage {
        epic,
        status,
        requirements,
        total,
        done,
        tasks,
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
  {"title": "Buy the domain name", "spec": "Buy app.example from a registrar.", "role": "you", "covers": ["R1"]},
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
    fn sign_off_steps_become_questions() {
        let mut plan = parse_plan(
            r#"{"requirements": [{"id": "R1", "text": "a"}, {"id": "R2", "text": "b"}],
 "questions": [{"q": "What time?", "assume": "8am"}],
 "tasks": [
  {"title": "Set up the schedule", "spec": "x", "covers": ["R1"]},
  {"title": "Sign off on the defaults", "spec": "Confirm the time and topics.", "role": "you", "covers": ["R2"]},
  {"title": "Write the questions", "spec": "x", "covers": ["R1"]},
  {"title": "Test it", "spec": "x", "covers": ["R1"], "after": [2, 3]},
  {"title": "Buy a domain", "spec": "Buy one.", "role": "you", "covers": ["R1"]}
 ]}"#,
        )
        .unwrap();
        assert_eq!(fold_decision_steps(&mut plan), 1);
        let titles: Vec<&str> = plan.tasks.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Set up the schedule",
                "Write the questions",
                "Test it",
                "Buy a domain"
            ]
        );
        // R2 passes to the step after, so the plan still covers it.
        assert!(plan.tasks[1].covers.contains(&"R2".to_string()));
        // "after 2" (the sign-off) now means what it waited for: step 1.
        assert_eq!(plan.tasks[2].after, Some(vec![1, 2]));
        assert_eq!(plan.questions.len(), 2);
        assert!(plan.questions[1].q.starts_with("Sign off on the defaults"));
        assert!(problems(&plan, &all_roles(&[])).is_empty());
        // A plan of only a sign-off keeps it.
        let mut one = parse_plan(
            r#"{"requirements": [{"id": "R1", "text": "a"}],
 "tasks": [{"title": "Approve it", "spec": "x", "role": "you", "covers": ["R1"]}]}"#,
        )
        .unwrap();
        assert_eq!(fold_decision_steps(&mut one), 0);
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
            false,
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
        let Accepted::Started(tasks) = accept(&store, &[], &plan_task, ANSWER).unwrap() else {
            panic!("no review asked for, so the steps start")
        };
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
        assert!(c.requirements.iter().all(|r| r.met));
        // Every step done: the supervisor has the result checked.
        crate::epics::supervise(&store, &[], epic.id).unwrap();
        let c = coverage(&store, epic.id).unwrap();
        assert_eq!(c.status, "checking");
        let check = c.tasks.iter().find(|t| t.kind == "verify").unwrap();
        assert!(check.spec.contains("R2: Dark mode"), "{}", check.spec);
        assert!(
            crate::epics::on_verify(&store, &[], check, "{\"met\": [\"R1\"]}")
                .unwrap_err()
                .contains("missing: R2")
        );
        crate::epics::on_verify(
            &store,
            &[],
            check,
            "{\"met\": [\"R1\", \"R2\"], \"unmet\": []}",
        )
        .unwrap();
        assert_eq!(coverage(&store, epic.id).unwrap().status, "done");
    }

    const LANES: &str = r#"{"questions": [{"q": "Which colours?", "assume": "The brand orange", "why": "Sets the look",
   "options": [{"answer": "The brand orange", "leads_to": "Matches the logo"}, "Dark grey", {"bad": 1}]}],
 "milestones": ["Design", "Build"],
 "requirements": [{"id": "R1", "text": "A page"}, {"id": "R2", "text": "A switch"}],
 "tasks": [
  {"title": "Mock up the page", "spec": "x", "covers": ["R1"], "milestone": 1},
  {"title": "Mock up the switch", "spec": "x", "covers": ["R2"], "milestone": 1, "after": []},
  {"title": "Build the page", "spec": "x", "covers": ["R1"], "milestone": 2},
  {"title": "Build the switch", "spec": "x", "covers": ["R2"], "milestone": 2, "after": [2]},
  {"title": "Tie them together", "spec": "x", "covers": ["R1", "R2"], "milestone": 2, "after": [3, 4]}
 ]}"#;

    #[test]
    fn a_reviewed_plan_waits_then_runs_in_lanes_and_milestones() {
        let store = Store::open_in_memory().unwrap();
        let (epic, plan_task) =
            start(&store, &[], "app", "Settings", "", None, None, true, true).unwrap();
        assert!(matches!(
            accept(&store, &[], &plan_task, LANES).unwrap(),
            Accepted::Proposed
        ));
        let c = coverage(&store, epic.id).unwrap();
        assert_eq!(c.status, "review");
        assert_eq!(c.total, 0, "nothing runs before you approve");
        let p = c.epic.proposal.unwrap();
        assert_eq!(p.plan.questions[0].assume, "The brand orange");
        assert_eq!(p.plan.questions[0].why, "Sets the look");
        let opts = &p.plan.questions[0].options;
        assert_eq!(opts.len(), 2, "{opts:?}");
        assert_eq!(opts[0].leads_to, "Matches the logo");
        assert_eq!(opts[1].answer, "Dark grey");
        // A project with no folder: the epic gets one of its own.
        assert_eq!(store.get_epic(epic.id).unwrap().unwrap().space, "own");
        // You pick a freedom for the second step before approving.
        let mut p2 = p.clone();
        p2.plan.tasks[1].profile = Some("read-only".into());
        store.set_epic_proposal(epic.id, Some(&p2)).unwrap();

        let tasks = crate::epics::approve(
            &store,
            &[],
            epic.id,
            &["Dark grey".into()],
            Some(vec![Requirement {
                id: "R1".into(),
                text: "A settings page".into(),
            }]),
        )
        .unwrap();
        assert_eq!(tasks.len(), 5);
        assert_eq!(tasks[1].profile.as_deref(), Some("read-only"));
        assert_eq!(tasks[0].profile, None, "the rest keep their role's");
        let e = store.get_epic(epic.id).unwrap().unwrap();
        assert_eq!((e.stage.as_str(), e.milestones.len()), ("running", 2));
        assert_eq!(e.requirements[0].text, "A settings page");
        assert_eq!(e.assumptions[0].decided(), "Dark grey");
        assert!(tasks[0].spec.contains("Which colours? Dark grey"));
        // Two lanes in milestone 1, both after the plan.
        assert_eq!(tasks[0].after_task, Some(plan_task.id));
        assert_eq!(tasks[1].after_task, Some(plan_task.id));
        // Milestone 2 starts when all of milestone 1 is done.
        assert_eq!(tasks[2].after_task, Some(tasks[0].id));
        assert_eq!(tasks[2].wait_for, vec![tasks[1].id]);
        // A step that only needs one from the milestone before still waits
        // for all of it.
        assert_eq!(tasks[3].after_task, Some(tasks[0].id));
        assert_eq!(tasks[3].wait_for, vec![tasks[1].id]);
        // And a step can join two lanes.
        assert_eq!(tasks[4].after_task, Some(tasks[2].id));
        assert_eq!(tasks[4].wait_for, vec![tasks[3].id]);
        assert_eq!(tasks[2].milestone, Some(1));

        let mut bad = parse_plan(LANES).unwrap();
        bad.tasks[1].after = Some(vec![2]);
        bad.tasks[0].milestone = Some(3);
        let p = problems(&bad, &all_roles(&[])).join("; ");
        assert!(p.contains("only come after earlier tasks"), "{p}");
        assert!(p.contains("there are 2 milestones"), "{p}");
    }

    #[test]
    fn small_slips_in_the_plan_shape_are_read_anyway() {
        let reply = r#"Plan:
        {"requirements": [{"id": "R1", "text": "a"}, {"id": "R2", "text": "b"}],
         "milestones": ["Build", "Check"],
         "tasks": [
           {"name": "Make it", "description": "do it", "covers": "R1", "milestone": "Build"},
           {"title": "Test it", "spec": "test", "covers": ["R2"], "milestone": "2", "after": [0]},
           {"title": "Ship it", "spec": "ship", "covers": ["R2"], "milestone": 2, "after": ["Test it"]}
         ]}"#;
        let plan = parse_plan(reply).unwrap();
        assert_eq!(plan.tasks[0].title, "Make it");
        assert_eq!(plan.tasks[0].spec, "do it");
        assert_eq!(plan.tasks[0].covers, vec!["R1"]);
        assert_eq!(plan.tasks[0].milestone, Some(1));
        assert_eq!(plan.tasks[1].milestone, Some(2));
        // Counted from 0: step 0 is the first step.
        assert_eq!(plan.tasks[1].after, Some(vec![1]));
        // By title: "Test it" is step 2, whatever the numbers count from.
        assert_eq!(plan.tasks[2].after, Some(vec![2]));
    }

    #[test]
    fn an_after_that_says_nothing_waits_for_the_step_before() {
        let reply = r#"{"requirements": [{"id": "R1", "text": "a"}], "tasks": [
           {"title": "One", "spec": "x", "covers": ["R1"], "after": []},
           {"title": "Two", "spec": "x", "after": null},
           {"title": "Three", "spec": "x", "after": ["No such step"]}
         ]}"#;
        let plan = parse_plan(reply).unwrap();
        assert_eq!(plan.tasks[0].after, Some(vec![]), "asked to start at once");
        assert_eq!(plan.tasks[1].after, None);
        assert_eq!(plan.tasks[2].after, None);
    }

    #[test]
    fn a_plan_with_no_steps_says_so_in_words() {
        let e = parse_plan(r#"{"requirements": []}"#)
            .unwrap_err()
            .to_string();
        assert!(e.contains("no \"tasks\" list"), "{e}");
        let e = parse_plan("I could not make a plan.")
            .unwrap_err()
            .to_string();
        assert!(e.contains("no JSON object"), "{e}");
    }
}
