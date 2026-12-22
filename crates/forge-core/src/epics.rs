//! The epic supervisor: keeps an epic going without you. It tries a failed
//! step once more, re-plans the rest of the work when a step still fails,
//! notes each milestone, and when every step is done has a model check the
//! results against each requirement. What the check finds unmet is
//! re-planned too, a limited number of times, before the epic asks you.

use anyhow::{anyhow, Result};
use serde::Deserialize;

use crate::planner::{self, Epic};
use crate::roles::{all_roles, Role};
use crate::store::{NewTask, Store, Task, TaskStatus};

/// Times a failed step is tried again before the rest is re-planned.
pub const MAX_RETRIES: i64 = 1;
/// Re-plans an epic makes on its own before it asks you.
pub const MAX_ROUNDS: i64 = 2;

/// Instructions for the final check.
pub const VERIFY: &str = "You check finished work for Forge. You are given a goal, its requirements and what each step reported. \
For each requirement, decide whether the results show it is met. A requirement that is only claimed, or that no result mentions, is unmet. \
Do not redo the work. Reply with only a JSON object: {\"met\": [\"R1\"], \"unmet\": [{\"id\": \"R2\", \"why\": \"what is missing\"}]}, \
listing every requirement id exactly once.";

/// Added to the planner's instructions for a re-plan.
pub const REPLAN: &str = "\n\nThis is a re-plan. Part of the work is done; plan only what is left, so that every open requirement \
is covered again. Keep the requirement ids given; do not add or change requirements (you may leave \"requirements\" out). \
Learn from what failed: do it a different way, split it smaller, or give the person a \"you\" step when only they can unblock it.";

/// A re-plan's spec carries this line when you changed the goal.
pub const GOAL_CHANGED: &str = "Goal changed: yes";

/// Added to the planner's instructions for a re-plan after you changed the
/// goal or its notes, in place of [`REPLAN`].
pub const REPLAN_GOAL: &str = "\n\nThis is a re-plan because the person changed the goal or added to it. Build on the plan \
that is there; do not start over. Part of the work may be done, and the steps under \"Planned, not done yet\" stay as they are \
(they have been told about the change). Read the new goal and notes, then give the full \"requirements\" list: keep the id and \
wording of each one that still applies, reword ones that changed, leave out ones that no longer apply, and add new ones with new \
ids (the next free R number). Then give only the NEW steps needed: for new or reworded requirements that no step covers, and to \
redo or undo anything done that no longer fits. Do not repeat a planned step. If a planned step no longer fits at all, list its \
number in \"drop\" (for example \"drop\": [12]); leave \"drop\" out when every planned step still fits. If nothing new is needed, \
give an empty \"tasks\" list.";

const ACTIVE: [TaskStatus; 2] = [TaskStatus::Running, TaskStatus::Checking];

fn finished(s: TaskStatus) -> bool {
    matches!(
        s,
        TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled
    )
}

/// Look after one epic: retry, re-plan, note milestones, check the end.
pub fn supervise(store: &Store, custom_roles: &[Role], epic_id: i64) -> Result<()> {
    let epic = store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("no epic {epic_id}"))?;
    let tasks = store.tasks_for_epic(epic_id)?;
    let latest = |kind: &str| tasks.iter().filter(|t| t.kind == kind).max_by_key(|t| t.id);
    match epic.stage.as_str() {
        "planning" => {
            // A re-plan that did not get written leaves the epic to you.
            if let Some(r) = latest("replan") {
                if matches!(r.status, TaskStatus::Failed | TaskStatus::Cancelled) {
                    stuck(
                        store,
                        &epic,
                        &format!("The re-plan (task #{}) did not finish.", r.id),
                    )?;
                }
            }
            return Ok(());
        }
        "checking" => {
            if let Some(v) = latest("verify") {
                if matches!(v.status, TaskStatus::Failed | TaskStatus::Cancelled) {
                    stuck(
                        store,
                        &epic,
                        &format!("The final check (task #{}) did not finish.", v.id),
                    )?;
                }
            }
            return Ok(());
        }
        "running" => {}
        _ => return Ok(()),
    }
    if tasks
        .iter()
        .any(|t| matches!(t.kind.as_str(), "replan" | "verify") && !finished(t.status))
    {
        return Ok(());
    }
    let steps: Vec<&Task> = planner::steps(&tasks).collect();
    // 1. A failed step gets one more try.
    for s in &steps {
        if s.status == TaskStatus::Failed && s.retries < MAX_RETRIES {
            let why = last_error(store, s.id)?.unwrap_or_else(|| "it failed".into());
            store.add_task_retry(s.id)?;
            store.add_note(
                s.id,
                "forge",
                "message",
                &format!("The last try failed ({}). Try again; if the same way fails, do it another way.", short(&why, 300)),
            )?;
            store.set_task_resume(s.id, None)?;
            store.set_task_status(s.id, TaskStatus::Queued)?;
            store.add_epic_log(
                epic.id,
                "retry",
                &format!("Step #{} {} failed; trying it once more.", s.id, s.title),
            )?;
        }
    }
    // 2. A step that still fails, or that was cancelled: re-plan the rest
    // once the other lanes have stopped.
    let lost: Vec<&&Task> = steps
        .iter()
        .filter(|s| {
            (s.status == TaskStatus::Failed && s.retries >= MAX_RETRIES)
                || s.status == TaskStatus::Cancelled
        })
        .collect();
    if !lost.is_empty() {
        // Wait for the other lanes (a research pair's turns too), and for
        // steps being tried again.
        if tasks.iter().any(|t| ACTIVE.contains(&t.status))
            || steps.iter().any(|s| s.retries > 0 && !finished(s.status))
        {
            return Ok(());
        }
        let why: Vec<String> = lost
            .iter()
            .map(|s| {
                let err = last_error(store, s.id).ok().flatten();
                match (s.status, err) {
                    (TaskStatus::Cancelled, _) => {
                        format!("step #{} {} was cancelled", s.id, s.title)
                    }
                    (_, Some(e)) => format!(
                        "step #{} {} failed twice: {}",
                        s.id,
                        s.title,
                        short(&e, 300)
                    ),
                    _ => format!("step #{} {} failed twice", s.id, s.title),
                }
            })
            .collect();
        let why = why.join("; ");
        if epic.rounds < MAX_ROUNDS {
            start_replan(store, custom_roles, &epic, &why, None)?;
        } else {
            stuck(
                store,
                &epic,
                &format!("{why}. It has re-planned {} times already.", epic.rounds),
            )?;
        }
        return Ok(());
    }
    // 3. Milestones reached.
    let log = store.epic_log(epic.id)?;
    for (m, name) in epic.milestones.iter().enumerate() {
        let mine: Vec<&&Task> = steps
            .iter()
            .filter(|s| s.milestone == Some(m as i64))
            .collect();
        let head = format!("Milestone {}:", m + 1);
        if !mine.is_empty()
            && mine.iter().all(|s| s.status == TaskStatus::Done)
            && !log
                .iter()
                .any(|l| l.kind == "milestone" && l.text.starts_with(&head))
        {
            store.add_epic_log(epic.id, "milestone", &format!("{head} {name} is done."))?;
        }
    }
    // 4. Every step done: check the results against the requirements.
    if !steps.is_empty() && steps.iter().all(|s| s.status == TaskStatus::Done) {
        start_verify(store, &epic, &steps)?;
    }
    Ok(())
}

fn stuck(store: &Store, epic: &Epic, why: &str) -> Result<()> {
    store.set_epic_stage(epic.id, "stuck")?;
    store.add_epic_log(
        epic.id,
        "stuck",
        &format!("{why} It needs you: re-plan it, or stop it."),
    )
}

fn short(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

fn last_error(store: &Store, task_id: i64) -> Result<Option<String>> {
    Ok(store
        .list_runs(Some(task_id))?
        .into_iter()
        .find_map(|r| r.error.filter(|e| !e.trim().is_empty())))
}

/// What a step reported: your result, or its last finished answer.
pub fn result_of(store: &Store, task_id: i64) -> Result<String> {
    if let Some(n) = store
        .list_notes(task_id)?
        .into_iter()
        .rev()
        .find(|n| n.kind == "result")
    {
        return Ok(n.body);
    }
    Ok(store
        .list_runs(Some(task_id))?
        .into_iter()
        .find(|r| r.outcome.as_deref() == Some("done"))
        .map(|r| r.output)
        .unwrap_or_default())
}

fn requirements_text(epic: &Epic, open: Option<&[String]>) -> String {
    epic.requirements
        .iter()
        .map(|r| match open {
            Some(o) => format!(
                "- {} ({}): {}",
                r.id,
                if o.contains(&r.id) { "open" } else { "met" },
                r.text
            ),
            None => format!("- {}: {}", r.id, r.text),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Ask the planner to plan what is left. `open` names the requirements to
/// cover; by default, those not met yet.
pub fn start_replan(
    store: &Store,
    custom_roles: &[Role],
    epic: &Epic,
    why: &str,
    open: Option<Vec<String>>,
) -> Result<Task> {
    replan_task(store, custom_roles, epic, why, open, false)
}

fn replan_task(
    store: &Store,
    custom_roles: &[Role],
    epic: &Epic,
    why: &str,
    open: Option<Vec<String>>,
    goal_changed: bool,
) -> Result<Task> {
    let c = planner::coverage(store, epic.id)?;
    let open = open.unwrap_or_else(|| {
        c.requirements
            .iter()
            .filter(|r| !r.met)
            .map(|r| r.id.clone())
            .collect()
    });
    // Your changes to the goal don't use up the re-plans it makes on its own.
    let round = if goal_changed {
        epic.rounds
    } else {
        store.add_epic_round(epic.id)?
    };
    let mut spec = format!("Goal: {}", epic.goal);
    if !epic.spec.trim().is_empty() {
        spec.push_str(&format!("\n\nNotes:\n{}", epic.spec.trim()));
    }
    spec.push_str(&format!("\n\nWhy: {}", why.replace('\n', " ")));
    spec.push_str(&format!("\nOpen requirements: {}", open.join(", ")));
    if goal_changed {
        spec.push_str(&format!("\n{GOAL_CHANGED}"));
        spec.push_str(&format!(
            "\n\nRequirements so far (keep the ids of those that still apply):\n{}",
            requirements_text(epic, Some(&open))
        ));
    } else {
        spec.push_str(&format!(
            "\n\nRequirements (keep these ids):\n{}",
            requirements_text(epic, Some(&open))
        ));
    }
    let mut done = Vec::new();
    let mut not_done = Vec::new();
    let mut gone = Vec::new();
    for t in planner::steps(&c.tasks) {
        if t.status == TaskStatus::Done {
            let r = result_of(store, t.id)?;
            done.push(format!("- #{} {}: {}", t.id, t.title, short(&r, 400)));
        } else {
            let err = last_error(store, t.id)?
                .map(|e| format!(": {}", short(&e, 300)))
                .unwrap_or_default();
            let line = format!(
                "- #{} {} ({}{}){err}",
                t.id,
                t.title,
                t.status.as_str(),
                if t.covers.is_empty() {
                    String::new()
                } else {
                    format!(", covers {}", t.covers.join(", "))
                }
            );
            if goal_changed && finished(t.status) {
                gone.push(line);
            } else {
                not_done.push(line);
            }
        }
    }
    if !gone.is_empty() {
        spec.push_str(&format!(
            "\n\nFailed or cancelled (not kept; cover their requirements again if they still apply):\n{}",
            gone.join("\n")
        ));
    }
    if !done.is_empty() {
        spec.push_str(&format!("\n\nDone so far:\n{}", done.join("\n")));
    }
    if !not_done.is_empty() && goal_changed {
        spec.push_str(&format!(
            "\n\nPlanned, not done yet (these stay; put a number in \"drop\" only if it no longer fits):\n{}",
            not_done.join("\n")
        ));
    } else if !not_done.is_empty() {
        spec.push_str(&format!(
            "\n\nNot done (your plan replaces these):\n{}",
            not_done.join("\n")
        ));
    }
    if !epic.assumptions.is_empty() {
        spec.push_str("\n\nDecided for this epic:");
        for q in &epic.assumptions {
            spec.push_str(&format!("\n- {} {}", q.q.trim(), q.decided()));
        }
    }
    spec.push_str(&planner::roles_list(&all_roles(custom_roles)));
    spec.push_str(&planner::specialists_note(store));
    let planner_task = epic
        .planner_task
        .and_then(|id| store.get_task(id).ok().flatten());
    let task = store.add_task(&NewTask {
        project: epic.project.clone(),
        title: if goal_changed {
            format!("Plan the change: {}", epic.goal)
        } else {
            format!("Re-plan {round}: {}", epic.goal)
        },
        spec,
        kind: Some("replan".into()),
        profile: Some("chat".into()),
        backend: planner_task.as_ref().and_then(|t| t.backend.clone()),
        queued: true,
        epic_id: Some(epic.id),
        batch: Some(format!("epic-{}", epic.id)),
        ..Default::default()
    })?;
    store.set_epic_stage(epic.id, "planning")?;
    store.add_epic_log(
        epic.id,
        "replan",
        &if goal_changed {
            format!("Planning steps for the change, keeping the plan there; you approve them before anything changes: {why}.")
        } else {
            format!("Re-planning the rest (round {round} of {MAX_ROUNDS}): {why}.")
        },
    )?;
    Ok(task)
}

/// True if this re-plan task was made because you changed the goal.
pub fn is_goal_replan(task: &Task) -> bool {
    task.kind == "replan" && task.spec.lines().any(|l| l.trim() == GOAL_CHANGED)
}

/// What changing an epic's goal did.
#[derive(Debug, Clone, serde::Serialize)]
pub struct GoalChange {
    /// `replan` (a new plan for the rest, waiting for your OK), `plan`
    /// (the first plan is written again), or `told` (its planner, still
    /// writing, was told).
    pub then: String,
    /// The planning or re-planning task.
    pub task: Option<i64>,
    /// Steps told about the change.
    pub told: Vec<i64>,
}

/// Change an epic's goal and notes. Steps still to finish are told at
/// their next step; the rest of the work is re-planned for the new goal,
/// and the new plan waits for your OK, with what it changes.
pub fn change_goal(
    store: &Store,
    custom_roles: &[Role],
    epic_id: i64,
    goal: &str,
    spec: &str,
) -> Result<GoalChange> {
    let epic = store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("there is no epic {epic_id}"))?;
    let (goal, spec) = (goal.trim(), spec.trim());
    if goal.is_empty() {
        anyhow::bail!("the goal can't be empty");
    }
    if goal == epic.goal.trim() && spec == epic.spec.trim() {
        anyhow::bail!("nothing changed: edit the goal or the notes first");
    }
    let what = match (goal != epic.goal.trim(), spec != epic.spec.trim()) {
        (true, true) => "the goal and its notes",
        (true, false) => "the goal",
        _ => "the notes",
    };
    store.set_epic_goal(epic_id, goal, spec)?;
    store.add_epic_log(epic_id, "goal", &format!("You changed {what}."))?;
    let mut message = format!("The epic's {what} changed. Goal now: {goal}");
    if !spec.is_empty() {
        message.push_str(&format!("\nNotes now:\n{spec}"));
    }
    retell(store, custom_roles, epic_id, what, &message)
}

/// The heading in an epic's notes above what you added after it started.
pub const ADDED_HEADING: &str = "Added later:";

/// Add something to an epic in a sentence ("also do X", "change Y"): it
/// goes into the notes under "Added later:", steps still to finish are
/// told, and new steps are planned for it, built on the plan there, for
/// you to approve. A stopped, finished or archived epic comes back to do it.
pub fn add_to(
    store: &Store,
    custom_roles: &[Role],
    epic_id: i64,
    text: &str,
) -> Result<GoalChange> {
    let epic = store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("there is no epic {epic_id}"))?;
    let text = text.trim();
    if text.is_empty() {
        anyhow::bail!("say what to add or change first");
    }
    let line = format!("- {}", text.replace('\n', " "));
    let mut spec = epic.spec.trim().to_string();
    if spec.lines().any(|l| l.trim() == ADDED_HEADING) {
        spec.push_str(&format!("\n{line}"));
    } else {
        if !spec.is_empty() {
            spec.push_str("\n\n");
        }
        spec.push_str(&format!("{ADDED_HEADING}\n{line}"));
    }
    store.set_epic_goal(epic_id, &epic.goal, &spec)?;
    store.add_epic_log(epic_id, "goal", &format!("You added: {text}"))?;
    let message = format!(
        "You added to the epic: {text}\nGoal: {}\nNotes now:\n{spec}",
        epic.goal.trim()
    );
    retell(store, custom_roles, epic_id, "the notes", &message)
}

/// After the goal or notes changed: steps still to finish are told, and the
/// planner writes the rest again for you to approve.
fn retell(
    store: &Store,
    custom_roles: &[Role],
    epic_id: i64,
    what: &str,
    message: &str,
) -> Result<GoalChange> {
    let message = message.to_string();
    let epic = store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("epic {epic_id} vanished"))?;
    // Changing an archived epic brings it back: it has work to do again.
    if epic.archived {
        store.set_epic_archived(epic_id, false)?;
    }
    let tasks = store.tasks_for_epic(epic_id)?;
    // Steps still to finish read it at their next step.
    let mut told = Vec::new();
    for t in planner::steps(&tasks).filter(|t| !finished(t.status)) {
        store.add_note(
            t.id,
            "you",
            "message",
            &format!("{message}\n\nFit what you do to it. If this step no longer makes sense, say so in your answer and stop."),
        )?;
        told.push(t.id);
    }
    // A planner still writing the plan is told too.
    let writing = tasks
        .iter()
        .filter(|t| matches!(t.kind.as_str(), "plan" | "replan") && !finished(t.status))
        .max_by_key(|t| t.id);
    if let Some(p) = writing {
        if p.kind == "replan" && !is_goal_replan(p) && !ACTIVE.contains(&p.status) {
            // An old re-plan that has not started: plan for the new goal instead.
            store.set_task_status(p.id, TaskStatus::Cancelled)?;
        } else {
            store.add_note(p.id, "you", "message", &message)?;
            return Ok(GoalChange {
                then: "told".into(),
                task: Some(p.id),
                told,
            });
        }
    }
    match &epic.proposal {
        // The first plan, waiting for you: write it again for the new goal.
        Some(p) if p.kind == "plan" && p.from_task.is_some() => {
            let from = ask_again(
                store,
                epic_id,
                &format!("The {what} changed; plan for this. {message}"),
            )?;
            Ok(GoalChange {
                then: "plan".into(),
                task: Some(from),
                told,
            })
        }
        _ => {
            store.set_epic_proposal(epic_id, None)?;
            let t = replan_task(
                store,
                custom_roles,
                &epic,
                &format!("you changed {what}"),
                Some(epic.requirements.iter().map(|r| r.id.clone()).collect()),
                true,
            )?;
            Ok(GoalChange {
                then: "replan".into(),
                task: Some(t.id),
                told,
            })
        }
    }
}

/// The requirements a re-plan must cover, from its task.
pub fn open_of(task: &Task) -> Option<Vec<String>> {
    task.spec
        .lines()
        .find_map(|l| l.strip_prefix("Open requirements: "))
        .map(|l| {
            l.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
}

fn start_verify(store: &Store, epic: &Epic, steps: &[&Task]) -> Result<Task> {
    let mut spec = format!("Goal: {}", epic.goal);
    if !epic.spec.trim().is_empty() {
        spec.push_str(&format!("\n\nNotes:\n{}", epic.spec.trim()));
    }
    spec.push_str(&format!(
        "\n\nRequirements:\n{}\n\nWhat each step reported:",
        requirements_text(epic, None)
    ));
    for s in steps {
        let r = result_of(store, s.id)?;
        spec.push_str(&format!(
            "\n\n## #{} {} (covers {})\n{}",
            s.id,
            s.title,
            s.covers.join(", "),
            short(
                if r.trim().is_empty() {
                    "(no report)"
                } else {
                    &r
                },
                2000
            )
        ));
    }
    let task = store.add_task(&NewTask {
        project: epic.project.clone(),
        title: format!("Check: {}", epic.goal),
        spec,
        kind: Some("verify".into()),
        profile: Some("chat".into()),
        queued: true,
        epic_id: Some(epic.id),
        batch: Some(format!("epic-{}", epic.id)),
        ..Default::default()
    })?;
    store.set_epic_stage(epic.id, "checking")?;
    store.add_epic_log(
        epic.id,
        "check",
        "Every step is done; checking the results against each requirement.",
    )?;
    Ok(task)
}

#[derive(Deserialize)]
struct Unmet {
    id: String,
    #[serde(default)]
    why: String,
}

#[derive(Deserialize)]
struct Verdict {
    #[serde(default)]
    met: Vec<String>,
    #[serde(default)]
    unmet: Vec<Unmet>,
}

/// Whether the epic is at its final check, or was when you paused it.
fn is_checking(store: &Store, epic: &Epic) -> Result<bool> {
    Ok(match epic.stage.as_str() {
        "checking" => true,
        "paused" => store
            .get_setting(&paused_from_key(epic.id))?
            .is_some_and(|v| v == "checking"),
        _ => false,
    })
}

/// Read the final check's answer. `Err` says what to fix, and the check is
/// handed back with it.
pub fn on_verify(
    store: &Store,
    custom_roles: &[Role],
    task: &Task,
    answer: &str,
) -> Result<(), String> {
    let epic_id = task.epic_id.ok_or("this check belongs to no epic")?;
    let epic = store
        .get_epic(epic_id)
        .map_err(|e| format!("{e:#}"))?
        .ok_or_else(|| format!("epic {epic_id} is gone"))?;
    // You stopped the epic, or went back a step, while it was checked: the
    // answer is about work that no longer stands.
    if !is_checking(store, &epic).map_err(|e| format!("{e:#}"))? {
        return Ok(());
    }
    let (Some(a), Some(b)) = (answer.find('{'), answer.rfind('}')) else {
        return Err("reply with only the JSON object asked for".into());
    };
    let v: Verdict = serde_json::from_str(&answer[a..=b])
        .map_err(|e| format!("the answer is not in the JSON shape asked for ({e})"))?;
    let named = |id: &str| {
        v.met.iter().any(|m| m.trim() == id) || v.unmet.iter().any(|u| u.id.trim() == id)
    };
    let missing: Vec<&str> = epic
        .requirements
        .iter()
        .map(|r| r.id.as_str())
        .filter(|id| !named(id))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "say whether each requirement is met; missing: {}",
            missing.join(", ")
        ));
    }
    let run = |e: anyhow::Error| format!("{e:#}");
    let unmet: Vec<&Unmet> = v
        .unmet
        .iter()
        .filter(|u| epic.requirements.iter().any(|r| r.id == u.id.trim()))
        .collect();
    if unmet.is_empty() {
        store.set_epic_stage(epic_id, "done").map_err(run)?;
        store
            .add_epic_log(
                epic_id,
                "done",
                &format!(
                    "Done: all {} requirements checked and met.",
                    epic.requirements.len()
                ),
            )
            .map_err(run)?;
        return Ok(());
    }
    let why = unmet
        .iter()
        .map(|u| {
            if u.why.trim().is_empty() {
                u.id.trim().to_string()
            } else {
                format!("{}: {}", u.id.trim(), u.why.trim())
            }
        })
        .collect::<Vec<_>>()
        .join("; ");
    store
        .add_epic_log(epic_id, "check", &format!("The check found unmet: {why}."))
        .map_err(run)?;
    if epic.rounds < MAX_ROUNDS {
        let open = unmet.iter().map(|u| u.id.trim().to_string()).collect();
        start_replan(
            store,
            custom_roles,
            &epic,
            &format!("the final check found requirements unmet ({why})"),
            Some(open),
        )
        .map_err(run)?;
    } else {
        stuck(store, &epic, "The final check found requirements unmet, and it has re-planned the most times it may.")
            .map_err(run)?;
    }
    Ok(())
}

/// Approve the plan or re-plan waiting on an epic. `answers` are your
/// answers to the planner's questions, in order (empty keeps what it
/// assumed); `requirements` are the requirements with your wording.
pub fn approve(
    store: &Store,
    custom_roles: &[Role],
    epic_id: i64,
    answers: &[String],
    requirements: Option<Vec<planner::Requirement>>,
) -> Result<Vec<Task>> {
    let epic = store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("there is no epic {epic_id}"))?;
    let Some(mut proposal) = epic.proposal.clone() else {
        anyhow::bail!("epic {epic_id} has no plan waiting for approval");
    };
    for (q, a) in proposal.plan.questions.iter_mut().zip(answers) {
        if !a.trim().is_empty() && a.trim() != q.assume.trim() {
            q.answer = Some(a.trim().to_string());
        }
    }
    if let Some(reqs) = requirements {
        // Only the wording changes: the ids are what the steps cover.
        for r in proposal.plan.requirements.iter_mut() {
            if let Some(new) = reqs.iter().find(|n| n.id == r.id) {
                if !new.text.trim().is_empty() {
                    r.text = new.text.trim().to_string();
                }
            }
        }
    }
    let answered = proposal
        .plan
        .questions
        .iter()
        .filter(|q| q.answer.is_some())
        .count();
    store.add_epic_log(
        epic_id,
        "approved",
        &if answered > 0 {
            format!("You approved the plan and answered {answered} question(s).")
        } else {
            "You approved the plan.".to_string()
        },
    )?;
    let roles = all_roles(custom_roles);
    planner::apply(store, &roles, &epic, &proposal, proposal.from_task)
}

/// Turn down the waiting plan and have it written again with your note.
pub fn ask_again(store: &Store, epic_id: i64, note: &str) -> Result<i64> {
    let epic = store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("there is no epic {epic_id}"))?;
    let Some(p) = epic.proposal else {
        anyhow::bail!("epic {epic_id} has no plan waiting for approval");
    };
    let Some(from) = p.from_task else {
        anyhow::bail!("this plan was imported: change the file and import it again");
    };
    if note.trim().is_empty() {
        anyhow::bail!("say what to change in the plan");
    }
    let mut body = format!("Write the plan again. {}", note.trim());
    let answered: Vec<String> = p
        .plan
        .questions
        .iter()
        .filter_map(|q| q.answer.as_ref().map(|a| format!("{} {a}", q.q.trim())))
        .collect();
    if !answered.is_empty() {
        body.push_str(&format!("\nAnswers: {}", answered.join(" / ")));
    }
    store.add_note(from, "you", "message", &body)?;
    store.set_epic_proposal(epic_id, None)?;
    store.set_epic_stage(epic_id, "planning")?;
    store.set_task_resume(from, None)?;
    store.set_task_status(from, TaskStatus::Queued)?;
    store.add_epic_log(
        epic_id,
        "plan",
        &format!("You asked for a new plan: {}", note.trim()),
    )?;
    Ok(from)
}

/// Re-plan a stuck (or any running) epic now, with your note.
pub fn replan_now(store: &Store, custom_roles: &[Role], epic_id: i64, note: &str) -> Result<Task> {
    let epic = store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("there is no epic {epic_id}"))?;
    let tasks = store.tasks_for_epic(epic_id)?;
    if tasks.iter().any(|t| ACTIVE.contains(&t.status)) {
        anyhow::bail!("a step is running; re-plan when it stops");
    }
    let why = if note.trim().is_empty() {
        "you asked for a re-plan".to_string()
    } else {
        format!("you asked for a re-plan: {}", note.trim())
    };
    store.set_epic_proposal(epic_id, None)?;
    start_replan(store, custom_roles, &epic, &why, None)
}

/// Stop an epic: steps not started yet are cancelled, and nothing more is
/// started for it. A step that is running finishes on its own.
pub fn stop(store: &Store, epic_id: i64) -> Result<usize> {
    store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("there is no epic {epic_id}"))?;
    let mut n = 0;
    for t in store.tasks_for_epic(epic_id)? {
        if !finished(t.status) && !ACTIVE.contains(&t.status) {
            store.set_task_status(t.id, TaskStatus::Cancelled)?;
            n += 1;
        }
    }
    store.set_epic_proposal(epic_id, None)?;
    store.set_epic_stage(epic_id, "stopped")?;
    store.add_epic_log(
        epic_id,
        "stopped",
        &format!("You stopped the epic; {n} step(s) cancelled."),
    )?;
    Ok(n)
}

/// Folders and drives on this PC an epic's container may read, but never
/// change: chosen at its setup, for work that has to look beyond its own
/// folder (a disk scan of C: and D:, say).
pub fn read_paths(store: &Store, epic_id: i64) -> Result<Vec<String>> {
    Ok(store
        .get_setting(&format!("epic_reads:{epic_id}"))?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Set the folders an epic's container may read. Each must be a folder
/// that exists on this PC, given in full (`C:\`, `D:\Media`).
pub fn set_read_paths(store: &Store, epic_id: i64, paths: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for p in paths.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
        // "D:" alone means the whole drive.
        let p = if p.len() == 2 && p.ends_with(':') {
            format!("{p}\\")
        } else {
            p.to_string()
        };
        let path = std::path::Path::new(&p);
        if !path.is_absolute() {
            anyhow::bail!("give the whole path of {p}, like C:\\ or D:\\Media");
        }
        if !path.is_dir() {
            anyhow::bail!("{p} is not a folder on this PC");
        }
        if !out.contains(&p) {
            out.push(p);
        }
    }
    store.set_setting(&format!("epic_reads:{epic_id}"), &serde_json::json!(out))?;
    Ok(out)
}

/// The setting that remembers what an epic was doing before you paused it.
fn paused_from_key(epic_id: i64) -> String {
    format!("epic_paused_from:{epic_id}")
}

/// Pause an epic: nothing new starts and its supervisor leaves it alone.
/// Steps waiting their turn are paused; returns the steps running now, for
/// the caller to pause (what they did so far is kept).
pub fn pause(store: &Store, epic_id: i64) -> Result<Vec<i64>> {
    let epic = store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("there is no epic {epic_id}"))?;
    if epic.stage == "paused" {
        return Ok(Vec::new());
    }
    if matches!(epic.stage.as_str(), "done" | "stopped") {
        anyhow::bail!("the epic is {}, so there is nothing to pause", epic.stage);
    }
    let mut running = Vec::new();
    let mut paused = 0;
    for t in store.tasks_for_epic(epic_id)? {
        if ACTIVE.contains(&t.status) {
            running.push(t.id);
        } else if matches!(
            t.status,
            TaskStatus::Queued | TaskStatus::HandedBack | TaskStatus::Ready | TaskStatus::Blocked
        ) {
            store.set_task_status(t.id, TaskStatus::Paused)?;
            paused += 1;
        }
    }
    store.set_setting(&paused_from_key(epic_id), &serde_json::json!(epic.stage))?;
    store.set_epic_stage(epic_id, "paused")?;
    store.add_epic_log(
        epic_id,
        "paused",
        &format!(
            "You paused the epic: {} step(s) held{}. Nothing starts until you resume it.",
            paused,
            if running.is_empty() {
                String::new()
            } else {
                format!(", {} running step(s) paused where they were", running.len())
            }
        ),
    )?;
    Ok(running)
}

/// Carry a paused epic on: its paused steps go back in the queue (each
/// still waits for the steps before it) and it does what it was doing.
pub fn resume(store: &Store, epic_id: i64) -> Result<usize> {
    let epic = store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("there is no epic {epic_id}"))?;
    if epic.stage != "paused" {
        anyhow::bail!("the epic is {}, not paused", epic.stage);
    }
    let mut n = 0;
    for t in store.tasks_for_epic(epic_id)? {
        if t.status == TaskStatus::Paused {
            store.set_task_status(t.id, TaskStatus::Queued)?;
            n += 1;
        }
    }
    let was = store
        .get_setting(&paused_from_key(epic_id))?
        .and_then(|v| v.as_str().map(str::to_string))
        .filter(|s| !s.is_empty() && s != "paused")
        .unwrap_or_else(|| "running".into());
    store.set_epic_stage(epic_id, &was)?;
    store.add_epic_log(
        epic_id,
        "resumed",
        &format!("You resumed the epic; {n} step(s) carry on."),
    )?;
    Ok(n)
}

/// Go back to a step: it and every step planned after it run again, in
/// order, each told why. Steps must not be running (pause the epic first).
/// Returns the steps that will run again, oldest first.
pub fn redo_from(store: &Store, epic_id: i64, step_id: i64, why: &str) -> Result<Vec<i64>> {
    let epic = store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("there is no epic {epic_id}"))?;
    let tasks = store.tasks_for_epic(epic_id)?;
    let steps: Vec<&Task> = planner::steps(&tasks)
        .filter(|t| t.status != TaskStatus::Cancelled)
        .collect();
    let Some(at) = steps.iter().position(|t| t.id == step_id) else {
        anyhow::bail!("task {step_id} is not a step of this epic");
    };
    let again: Vec<&Task> = steps[at..].to_vec();
    // A step that is a research pair runs through its turns.
    let runs = |t: &Task| {
        ACTIVE.contains(&t.status)
            || tasks.iter().any(|c| {
                c.parent_id == Some(t.id) && crate::pair::is_turn(c) && ACTIVE.contains(&c.status)
            })
    };
    if let Some(t) = again.iter().find(|t| runs(t)) {
        anyhow::bail!(
            "step #{} {} is running: pause the epic first, then go back",
            t.id,
            t.title
        );
    }
    let why = why.trim();
    let note = if why.is_empty() {
        "You sent the epic back to an earlier step, so this step runs again. Check the folder as it is now \
         and do the step again."
            .to_string()
    } else {
        format!(
            "You sent the epic back to an earlier step, so this step runs again: {why}. Check the folder as \
             it is now and do the step again."
        )
    };
    // While paused, the steps wait paused; otherwise they queue now.
    let status = if epic.stage == "paused" {
        TaskStatus::Paused
    } else {
        TaskStatus::Queued
    };
    for t in &again {
        store.add_note(t.id, "you", "message", &note)?;
        store.set_task_resume(t.id, None)?;
        store.clear_task_retries(t.id)?;
        store.set_task_status(t.id, status)?;
    }
    // A final check still to come was of the old work: the steps are
    // checked again once they are done.
    for t in tasks
        .iter()
        .filter(|t| t.kind == "verify" && !finished(t.status) && !ACTIVE.contains(&t.status))
    {
        store.set_task_status(t.id, TaskStatus::Cancelled)?;
    }
    if epic.stage == "paused" {
        store.set_setting(&paused_from_key(epic_id), &serde_json::json!("running"))?;
    }
    if matches!(
        epic.stage.as_str(),
        "done" | "checking" | "stuck" | "stopped"
    ) {
        store.set_epic_stage(epic_id, "running")?;
    }
    store.add_epic_log(
        epic_id,
        "back",
        &format!(
            "You went back to step #{} {}: {} step(s) run again{}.",
            again[0].id,
            again[0].title,
            again.len(),
            if why.is_empty() {
                String::new()
            } else {
                format!(" ({why})")
            }
        ),
    )?;
    Ok(again.iter().map(|t| t.id).collect())
}

/// What a re-plan changes: steps kept (done), dropped, and new; and, after
/// you changed the goal, the requirements it adds, rewords and drops.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PlanDiff {
    pub kept: Vec<String>,
    pub dropped: Vec<String>,
    pub added: Vec<String>,
    /// Steps still running that approving it stops.
    #[serde(default)]
    pub stops: Vec<String>,
    pub goal_change: bool,
    pub reqs_added: Vec<String>,
    pub reqs_changed: Vec<String>,
    pub reqs_dropped: Vec<String>,
}

pub fn diff(store: &Store, epic_id: i64) -> Result<Option<PlanDiff>> {
    let epic = store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("there is no epic {epic_id}"))?;
    let Some(p) = epic.proposal.filter(|p| p.kind == "replan") else {
        return Ok(None);
    };
    let tasks = store.tasks_for_epic(epic_id)?;
    let steps: Vec<&Task> = planner::steps(&tasks).collect();
    let (mut reqs_added, mut reqs_changed, mut reqs_dropped) = (Vec::new(), Vec::new(), Vec::new());
    if p.goal_change {
        for r in &p.plan.requirements {
            match epic.requirements.iter().find(|o| o.id == r.id) {
                None => reqs_added.push(format!("{}: {}", r.id, r.text)),
                Some(o) if o.text.trim() != r.text.trim() => {
                    reqs_changed.push(format!("{}: {} (was: {})", r.id, r.text, o.text))
                }
                _ => {}
            }
        }
        for o in &epic.requirements {
            if !p.plan.requirements.iter().any(|r| r.id == o.id) {
                reqs_dropped.push(format!("{}: {}", o.id, o.text));
            }
        }
    }
    Ok(Some(PlanDiff {
        stops: steps
            .iter()
            .filter(|t| p.replaces.contains(&t.id) && ACTIVE.contains(&t.status))
            .map(|t| format!("#{} {}", t.id, t.title))
            .collect(),
        goal_change: p.goal_change,
        reqs_added,
        reqs_changed,
        reqs_dropped,
        kept: steps
            .iter()
            .filter(|t| !p.replaces.contains(&t.id))
            .map(|t| format!("#{} {}", t.id, t.title))
            .collect(),
        dropped: steps
            .iter()
            .filter(|t| p.replaces.contains(&t.id))
            .map(|t| format!("#{} {}", t.id, t.title))
            .collect(),
        added: p
            .plan
            .tasks
            .iter()
            .map(|t| t.title.trim().to_string())
            .collect(),
    }))
}

#[cfg(test)]
mod tests {

    #[test]
    fn an_epic_may_read_folders_that_exist() {
        let store = Store::open_in_memory().unwrap();
        let here = std::env::temp_dir().display().to_string();
        let got = set_read_paths(&store, 4, &[here.clone(), here.clone(), " ".into()]).unwrap();
        assert_eq!(got, vec![here.clone()], "kept once, blanks dropped");
        assert_eq!(read_paths(&store, 4).unwrap(), vec![here]);
        assert!(set_read_paths(&store, 4, &["relative/folder".into()]).is_err());
        assert!(set_read_paths(&store, 4, &["/no/such/folder/here".into()]).is_err());
        assert!(read_paths(&store, 5).unwrap().is_empty());
    }

    use super::*;
    use crate::planner::{accept, coverage, start, Accepted};

    const PLAN: &str = r#"{"requirements": [{"id": "R1", "text": "A list"}, {"id": "R2", "text": "A total"}],
 "tasks": [
  {"title": "Make the list", "spec": "x", "covers": ["R1"]},
  {"title": "Add the total", "spec": "x", "covers": ["R2"]}
 ]}"#;

    #[test]
    fn a_failing_step_is_retried_then_re_planned_then_checked() {
        let store = Store::open_in_memory().unwrap();
        let (epic, plan) =
            start(&store, &[], "p", "Shopping", "", None, None, true, false).unwrap();
        let Accepted::Started(steps) = accept(&store, &[], &plan, PLAN).unwrap() else {
            panic!()
        };
        store.set_task_status(plan.id, TaskStatus::Done).unwrap();
        store
            .set_task_status(steps[0].id, TaskStatus::Done)
            .unwrap();
        store
            .set_task_status(steps[1].id, TaskStatus::Failed)
            .unwrap();

        // First failure: one more try.
        supervise(&store, &[], epic.id).unwrap();
        let t = store.get_task(steps[1].id).unwrap().unwrap();
        assert_eq!((t.status, t.retries), (TaskStatus::Queued, 1));

        // Second failure: the rest is re-planned.
        store
            .set_task_status(steps[1].id, TaskStatus::Failed)
            .unwrap();
        supervise(&store, &[], epic.id).unwrap();
        let e = store.get_epic(epic.id).unwrap().unwrap();
        assert_eq!((e.stage.as_str(), e.rounds), ("planning", 1));
        let tasks = store.tasks_for_epic(epic.id).unwrap();
        let replan = tasks.iter().find(|t| t.kind == "replan").unwrap();
        assert!(
            replan.spec.contains("Open requirements: R2"),
            "{}",
            replan.spec
        );
        assert!(replan.spec.contains("failed twice"), "{}", replan.spec);

        // The re-plan must cover R2; then it replaces the failed step.
        let only_r1 = r#"{"tasks": [{"title": "Again", "spec": "x", "covers": ["R1"]}]}"#;
        assert!(accept(&store, &[], replan, only_r1)
            .unwrap_err()
            .contains("no task covers R2"));
        let again =
            r#"{"tasks": [{"title": "Add the total, simpler", "spec": "x", "covers": ["R2"]}]}"#;
        let Accepted::Started(new) = accept(&store, &[], replan, again).unwrap() else {
            panic!()
        };
        store.set_task_status(replan.id, TaskStatus::Done).unwrap();
        assert_eq!(new[0].after_task, None, "the done steps need nothing more");
        let old = store.get_task(steps[1].id).unwrap().unwrap();
        assert_eq!(old.kind, "replaced");
        let c = coverage(&store, epic.id).unwrap();
        assert_eq!((c.status.as_str(), c.total, c.done), ("running", 2, 1));

        // Done: checked; the check finds R2 unmet, so it re-plans again.
        store.set_task_status(new[0].id, TaskStatus::Done).unwrap();
        supervise(&store, &[], epic.id).unwrap();
        let check = store
            .tasks_for_epic(epic.id)
            .unwrap()
            .into_iter()
            .find(|t| t.kind == "verify")
            .unwrap();
        on_verify(
            &store,
            &[],
            &check,
            r#"{"met": ["R1"], "unmet": [{"id": "R2", "why": "no total shown"}]}"#,
        )
        .unwrap();
        let e = store.get_epic(epic.id).unwrap().unwrap();
        assert_eq!((e.stage.as_str(), e.rounds), ("planning", 2));
        let log: Vec<String> = store
            .epic_log(epic.id)
            .unwrap()
            .into_iter()
            .map(|l| l.kind)
            .collect();
        assert!(
            log.contains(&"retry".to_string()) && log.contains(&"check".to_string()),
            "{log:?}"
        );

        // Out of rounds: a failure now leaves it to you.
        let second = store
            .tasks_for_epic(epic.id)
            .unwrap()
            .into_iter()
            .filter(|t| t.kind == "replan")
            .max_by_key(|t| t.id)
            .unwrap();
        assert!(second.spec.contains("Open requirements: R2"));
        store
            .set_task_status(second.id, TaskStatus::Failed)
            .unwrap();
        supervise(&store, &[], epic.id).unwrap();
        assert_eq!(store.get_epic(epic.id).unwrap().unwrap().stage, "stuck");
        // You can still re-plan it, or stop it.
        let t = replan_now(&store, &[], epic.id, "use a simpler total").unwrap();
        assert!(t.spec.contains("use a simpler total"));
        // The new re-plan and the check that never ran are cancelled.
        assert_eq!(stop(&store, epic.id).unwrap(), 2);
        assert_eq!(store.get_epic(epic.id).unwrap().unwrap().stage, "stopped");
    }

    #[test]
    fn a_re_plan_to_review_shows_what_it_changes() {
        let store = Store::open_in_memory().unwrap();
        let (epic, plan) = start(&store, &[], "p", "Shopping", "", None, None, true, true).unwrap();
        accept(&store, &[], &plan, PLAN).unwrap();
        let steps = approve(&store, &[], epic.id, &[], None).unwrap();
        store.set_task_status(plan.id, TaskStatus::Done).unwrap();
        store
            .set_task_status(steps[0].id, TaskStatus::Done)
            .unwrap();
        let e = store.get_epic(epic.id).unwrap().unwrap();
        let replan = start_replan(&store, &[], &e, "you asked", None).unwrap();
        let again = r#"{"tasks": [{"title": "Total in cents", "spec": "x", "covers": ["R2"]}]}"#;
        assert!(matches!(
            accept(&store, &[], &replan, again).unwrap(),
            Accepted::Proposed
        ));
        let d = diff(&store, epic.id).unwrap().unwrap();
        assert_eq!(d.kept, vec![format!("#{} Make the list", steps[0].id)]);
        assert_eq!(d.dropped, vec![format!("#{} Add the total", steps[1].id)]);
        assert_eq!(d.added, vec!["Total in cents"]);
        approve(&store, &[], epic.id, &[], None).unwrap();
        let e = store.get_epic(epic.id).unwrap().unwrap();
        assert_eq!(e.stage, "running");
        assert!(e.proposal.is_none());
    }

    #[test]
    fn changing_the_goal_tells_the_steps_and_re_plans_for_your_ok() {
        let store = Store::open_in_memory().unwrap();
        let (epic, plan) =
            start(&store, &[], "p", "Shopping", "", None, None, true, false).unwrap();
        let Accepted::Started(steps) = accept(&store, &[], &plan, PLAN).unwrap() else {
            panic!()
        };
        store.set_task_status(plan.id, TaskStatus::Done).unwrap();
        store
            .set_task_status(steps[0].id, TaskStatus::Done)
            .unwrap();
        store
            .set_task_status(steps[1].id, TaskStatus::Running)
            .unwrap();
        assert!(change_goal(&store, &[], epic.id, "Shopping", "").is_err());
        let c = change_goal(&store, &[], epic.id, "Shopping in euros", "Prices in EUR").unwrap();
        assert_eq!(c.then, "replan");
        assert_eq!(c.told, vec![steps[1].id]);
        let note = store.list_notes(steps[1].id).unwrap().pop().unwrap();
        assert!(
            note.body.contains("Goal now: Shopping in euros"),
            "{}",
            note.body
        );
        let e = store.get_epic(epic.id).unwrap().unwrap();
        assert_eq!(
            (e.goal.as_str(), e.spec.as_str(), e.rounds),
            ("Shopping in euros", "Prices in EUR", 0)
        );
        let replan = store.get_task(c.task.unwrap()).unwrap().unwrap();
        assert!(is_goal_replan(&replan));
        // The new plan rewords R1, drops R2 and adds R3; it waits for you
        // even though this epic doesn't ask for review.
        let again = r#"{"requirements": [{"id": "R1", "text": "A list in euros"}, {"id": "R3", "text": "A EUR total"}],
          "tasks": [{"title": "Redo the list in euros", "spec": "x", "covers": ["R1"]},
                    {"title": "Total in EUR", "spec": "x", "covers": ["R3"]}]}"#;
        assert!(matches!(
            accept(&store, &[], &replan, again).unwrap(),
            Accepted::Proposed
        ));
        let d = diff(&store, epic.id).unwrap().unwrap();
        assert!(d.goal_change);
        assert_eq!(d.reqs_added, vec!["R3: A EUR total"]);
        assert_eq!(d.reqs_changed, vec!["R1: A list in euros (was: A list)"]);
        assert_eq!(d.reqs_dropped, vec!["R2: A total"]);
        assert_eq!(d.stops, vec![format!("#{} Add the total", steps[1].id)]);
        // Approving (the window stops the running step first).
        store
            .set_task_status(steps[1].id, TaskStatus::Cancelled)
            .unwrap();
        let new = approve(&store, &[], epic.id, &[], None).unwrap();
        assert_eq!(new.len(), 2);
        let e = store.get_epic(epic.id).unwrap().unwrap();
        let ids: Vec<&str> = e.requirements.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["R1", "R3"]);
        assert_eq!(
            store.get_task(steps[1].id).unwrap().unwrap().kind,
            "replaced"
        );
    }

    #[test]
    fn adding_to_an_epic_keeps_the_plan_and_adds_steps() {
        let store = Store::open_in_memory().unwrap();
        let (epic, plan) =
            start(&store, &[], "p", "Shopping", "", None, None, false, false).unwrap();
        let Accepted::Started(steps) = accept(&store, &[], &plan, PLAN).unwrap() else {
            panic!()
        };
        store.set_task_status(plan.id, TaskStatus::Done).unwrap();
        store
            .set_task_status(steps[0].id, TaskStatus::Done)
            .unwrap();
        store.set_epic_archived(epic.id, true).unwrap();
        assert!(add_to(&store, &[], epic.id, "  ").is_err());
        let c = add_to(&store, &[], epic.id, "Also export it as CSV").unwrap();
        assert_eq!(c.then, "replan");
        assert_eq!(c.told, vec![steps[1].id]);
        let e = store.get_epic(epic.id).unwrap().unwrap();
        assert!(!e.archived);
        assert_eq!(e.spec, "Added later:\n- Also export it as CSV");
        add_to(&store, &[], epic.id, "Sort by aisle").ok();
        let e = store.get_epic(epic.id).unwrap().unwrap();
        assert_eq!(
            e.spec,
            "Added later:\n- Also export it as CSV\n- Sort by aisle"
        );
        let replan = store
            .tasks_for_epic(epic.id)
            .unwrap()
            .into_iter()
            .filter(|t| t.kind == "replan" && t.status == TaskStatus::Queued)
            .max_by_key(|t| t.id)
            .unwrap();
        assert!(is_goal_replan(&replan));
        assert!(
            replan.spec.contains("Planned, not done yet"),
            "{}",
            replan.spec
        );
        // The planner keeps R1 and R2 and adds only a step for R3.
        let more = r#"{"requirements": [{"id": "R1", "text": "A list"}, {"id": "R2", "text": "A total"}, {"id": "R3", "text": "A CSV export"}],
          "tasks": [{"title": "Export as CSV", "spec": "x", "covers": ["R3"]}]}"#;
        assert!(matches!(
            accept(&store, &[], &replan, more).unwrap(),
            Accepted::Proposed
        ));
        let d = diff(&store, epic.id).unwrap().unwrap();
        assert!(d.dropped.is_empty(), "{d:?}");
        assert_eq!(d.kept.len(), 2, "{d:?}");
        assert_eq!(d.added, vec!["Export as CSV"]);
        assert_eq!(d.reqs_added, vec!["R3: A CSV export"]);
        let new = approve(&store, &[], epic.id, &[], None).unwrap();
        assert_eq!(new.len(), 1);
        let t = store.get_task(steps[1].id).unwrap().unwrap();
        assert_ne!(t.kind, "replaced");
        // A plan that covers nothing new is not missing its steps; a planned
        // step can be dropped by number.
        add_to(&store, &[], epic.id, "Drop the total").unwrap();
        let replan = store
            .tasks_for_epic(epic.id)
            .unwrap()
            .into_iter()
            .filter(|t| t.kind == "replan" && t.status == TaskStatus::Queued)
            .max_by_key(|t| t.id)
            .unwrap();
        let fewer = format!(
            r##"{{"requirements": [{{"id": "R1", "text": "A list"}}, {{"id": "R3", "text": "A CSV export"}}], "tasks": [], "drop": ["#{}"]}}"##,
            steps[1].id
        );
        assert!(matches!(
            accept(&store, &[], &replan, &fewer).unwrap(),
            Accepted::Proposed
        ));
        let d = diff(&store, epic.id).unwrap().unwrap();
        assert_eq!(d.dropped, vec![format!("#{} Add the total", steps[1].id)]);
    }

    #[test]
    fn changing_the_goal_while_the_first_plan_waits_writes_it_again() {
        let store = Store::open_in_memory().unwrap();
        let (epic, plan) = start(&store, &[], "p", "Shopping", "", None, None, true, true).unwrap();
        accept(&store, &[], &plan, PLAN).unwrap();
        store.set_task_status(plan.id, TaskStatus::Done).unwrap();
        let c = change_goal(&store, &[], epic.id, "Groceries", "").unwrap();
        assert_eq!((c.then.as_str(), c.task), ("plan", Some(plan.id)));
        assert_eq!(
            store.get_task(plan.id).unwrap().unwrap().status,
            TaskStatus::Queued
        );
        assert!(store.get_epic(epic.id).unwrap().unwrap().proposal.is_none());
    }

    #[test]
    fn an_epic_pauses_resumes_and_goes_back_a_step() {
        let store = Store::open_in_memory().unwrap();
        let (epic, plan) =
            start(&store, &[], "p", "Shopping", "", None, None, true, false).unwrap();
        let Accepted::Started(steps) = accept(&store, &[], &plan, PLAN).unwrap() else {
            panic!()
        };
        store.set_task_status(plan.id, TaskStatus::Done).unwrap();
        store
            .set_task_status(steps[0].id, TaskStatus::Running)
            .unwrap();
        // Pausing holds what waits and hands back what runs.
        assert_eq!(pause(&store, epic.id).unwrap(), vec![steps[0].id]);
        let status = |id| store.get_task(id).unwrap().unwrap().status;
        assert_eq!(status(steps[1].id), TaskStatus::Paused);
        assert_eq!(store.get_epic(epic.id).unwrap().unwrap().stage, "paused");
        // Going back while a step runs is refused.
        assert!(redo_from(&store, epic.id, steps[0].id, "").is_err());
        store
            .set_task_status(steps[0].id, TaskStatus::Done)
            .unwrap();
        // Back to the first step: both run again, held while paused.
        let again = redo_from(&store, epic.id, steps[0].id, "use metric units").unwrap();
        assert_eq!(again, vec![steps[0].id, steps[1].id]);
        assert_eq!(status(steps[0].id), TaskStatus::Paused);
        let notes = store.list_notes(steps[0].id).unwrap();
        assert!(notes.iter().any(|n| n.body.contains("use metric units")));
        // Resuming queues them and the epic runs again.
        assert_eq!(resume(&store, epic.id).unwrap(), 2);
        assert_eq!(status(steps[0].id), TaskStatus::Queued);
        assert_eq!(store.get_epic(epic.id).unwrap().unwrap().stage, "running");
        // The supervisor leaves a paused epic alone.
        pause(&store, epic.id).unwrap();
        supervise(&store, &[], epic.id).unwrap();
        assert_eq!(status(steps[1].id), TaskStatus::Paused);
    }

    /// An epic with its two steps started.
    fn started(store: &Store) -> (i64, Vec<Task>) {
        let (epic, plan) = start(store, &[], "p", "Shopping", "", None, None, true, false).unwrap();
        let Accepted::Started(steps) = accept(store, &[], &plan, PLAN).unwrap() else {
            panic!()
        };
        store.set_task_status(plan.id, TaskStatus::Done).unwrap();
        (epic.id, steps)
    }

    /// The same, with both done and the final check made.
    fn checking(store: &Store) -> (i64, Vec<Task>, Task) {
        let (epic, steps) = started(store);
        for s in &steps {
            store.set_task_status(s.id, TaskStatus::Done).unwrap();
        }
        supervise(store, &[], epic).unwrap();
        let check = store
            .tasks_for_epic(epic)
            .unwrap()
            .into_iter()
            .find(|t| t.kind == "verify")
            .unwrap();
        (epic, steps, check)
    }

    fn stage(store: &Store, epic: i64) -> String {
        store.get_epic(epic).unwrap().unwrap().stage
    }

    const ALL_MET: &str = r#"{"met": ["R1", "R2"], "unmet": []}"#;
    const ONE_UNMET: &str = r#"{"met": ["R1"], "unmet": [{"id": "R2", "why": "no total"}]}"#;

    #[test]
    fn a_stopped_epic_stays_stopped() {
        // Its first plan arrives after you stopped it.
        let store = Store::open_in_memory().unwrap();
        let (epic, plan) =
            start(&store, &[], "p", "Shopping", "", None, None, true, false).unwrap();
        store.set_task_status(plan.id, TaskStatus::Running).unwrap();
        stop(&store, epic.id).unwrap();
        assert!(matches!(
            accept(&store, &[], &plan, PLAN).unwrap(),
            Accepted::Dropped
        ));
        assert_eq!(stage(&store, epic.id), "stopped");
        assert_eq!(store.tasks_for_epic(epic.id).unwrap().len(), 1);

        // Its final check answers after you stopped it.
        let (epic, _, check) = checking(&store);
        store
            .set_task_status(check.id, TaskStatus::Running)
            .unwrap();
        stop(&store, epic).unwrap();
        on_verify(&store, &[], &check, ONE_UNMET).unwrap();
        assert_eq!(stage(&store, epic), "stopped", "no re-plan");
        on_verify(&store, &[], &check, ALL_MET).unwrap();
        assert_eq!(stage(&store, epic), "stopped", "not done either");
    }

    #[test]
    fn going_back_sets_the_final_check_aside() {
        let store = Store::open_in_memory().unwrap();
        // The check is running: its answer no longer counts.
        let (epic, steps, check) = checking(&store);
        store
            .set_task_status(check.id, TaskStatus::Running)
            .unwrap();
        redo_from(&store, epic, steps[1].id, "").unwrap();
        on_verify(&store, &[], &check, ALL_MET).unwrap();
        assert_eq!(stage(&store, epic), "running");

        // Paused first: the held check is cancelled, and resuming runs the
        // step rather than the check.
        let (epic, steps, check) = checking(&store);
        pause(&store, epic).unwrap();
        redo_from(&store, epic, steps[1].id, "").unwrap();
        resume(&store, epic).unwrap();
        assert_eq!(stage(&store, epic), "running");
        let status = |id| store.get_task(id).unwrap().unwrap().status;
        assert_eq!(status(check.id), TaskStatus::Cancelled);
        assert_eq!(status(steps[1].id), TaskStatus::Queued);
    }

    #[test]
    fn a_step_you_send_back_gets_its_retry_again() {
        let store = Store::open_in_memory().unwrap();
        let (epic, steps) = started(&store);
        store.add_task_retry(steps[0].id).unwrap();
        store
            .set_task_status(steps[0].id, TaskStatus::Done)
            .unwrap();
        redo_from(&store, epic, steps[0].id, "").unwrap();
        store
            .set_task_status(steps[0].id, TaskStatus::Failed)
            .unwrap();
        supervise(&store, &[], epic).unwrap();
        let t = store.get_task(steps[0].id).unwrap().unwrap();
        assert_eq!((t.status, t.retries), (TaskStatus::Queued, 1));
        assert_eq!(stage(&store, epic), "running", "no re-plan yet");
    }

    #[test]
    fn a_research_pairs_failed_turn_is_the_pairs_to_handle() {
        use crate::pair;
        let store = Store::open_in_memory().unwrap();
        let (epic, steps) = started(&store);
        let step = store.get_task(steps[0].id).unwrap().unwrap();
        pair::start(&store, &step, "a", "b", "test").unwrap();
        let turn = |store: &Store| {
            store
                .tasks_for_epic(epic)
                .unwrap()
                .into_iter()
                .rfind(pair::is_turn)
                .unwrap()
        };
        let t = turn(&store);
        assert_eq!(t.parent_id, Some(step.id));
        // Running: the step can't be sent back under it.
        store.set_task_status(t.id, TaskStatus::Running).unwrap();
        assert!(redo_from(&store, epic, step.id, "").is_err());
        // Failed: no retry and no re-plan from the epic.
        store.set_task_status(t.id, TaskStatus::Failed).unwrap();
        supervise(&store, &[], epic).unwrap();
        assert_eq!(turn(&store).status, TaskStatus::Failed);
        assert_eq!(stage(&store, epic), "running");
        // The rest done: it goes to the final check all the same.
        for s in &steps {
            store.set_task_status(s.id, TaskStatus::Done).unwrap();
        }
        supervise(&store, &[], epic).unwrap();
        assert_eq!(stage(&store, epic), "checking");
    }
}
