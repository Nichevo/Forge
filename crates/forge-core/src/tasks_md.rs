//! Epics as Markdown: export an epic as a `TASKS.md` checklist, and import
//! one (written by you, or by another tool such as Claude Code or
//! opencode) as an epic whose plan waits for your approval.
//!
//! The shape, all parts optional but the steps:
//!
//! ```markdown
//! # A recipe app with search
//!
//! ## Requirements
//! - R1: Recipes can be searched by name
//!
//! ## Milestone 1: Design
//! - [ ] Sketch the search page (covers R1) @designer
//!   Two layouts; one card per recipe.
//! - [x] Something already done (skipped on import)
//! ```
//!
//! Every `##` heading other than Requirements and Decided is a milestone
//! (a single "Steps" or "Tasks" section means none). Without a
//! Requirements section, each step is its own requirement.

use anyhow::{anyhow, bail, Result};

use crate::planner::{self, Plan, PlannedTask, Proposal, Requirement};
use crate::roles::{all_roles, Role};
use crate::store::{Store, TaskStatus};

/// Read a TASKS.md. Returns the title (if it has one) and the plan.
pub fn parse(text: &str, custom_roles: &[Role]) -> Result<(Option<String>, Plan)> {
    let mut title = None;
    let mut requirements: Vec<Requirement> = Vec::new();
    let mut sections: Vec<String> = Vec::new();
    let mut tasks: Vec<(Option<usize>, PlannedTask)> = Vec::new();
    #[derive(PartialEq)]
    enum In {
        Nothing,
        Requirements,
        Skip,
        Steps,
    }
    let mut at = In::Nothing;
    // Whether the last line opened a step whose details may follow.
    let mut open_step = false;
    for raw in text.replace("\r\n", "\n").lines() {
        let line = raw.trim_end();
        let t = line.trim_start();
        if let Some(h) = t.strip_prefix("# ") {
            title.get_or_insert_with(|| h.trim().to_string());
            open_step = false;
            continue;
        }
        if let Some(h) = t.strip_prefix("## ").or_else(|| t.strip_prefix("### ")) {
            let h = h.trim();
            let lower = h.to_ascii_lowercase();
            open_step = false;
            at = if lower.starts_with("requirement") {
                In::Requirements
            } else if lower.starts_with("decided")
                || lower.starts_with("question")
                || lower.starts_with("notes")
            {
                In::Skip
            } else {
                // "Milestone 2: Build" -> "Build"
                let name = match h.split_once(':') {
                    Some((head, rest)) if head.to_ascii_lowercase().starts_with("milestone") => {
                        rest.trim()
                    }
                    _ => h,
                };
                sections.push(name.to_string());
                In::Steps
            };
            continue;
        }
        let item = t
            .strip_prefix("- ")
            .or_else(|| t.strip_prefix("* "))
            .or_else(|| {
                let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
                (digits > 0)
                    .then(|| t[digits..].strip_prefix(". "))
                    .flatten()
            });
        // Only the spaces in front count: a line may end in two (a Markdown
        // line break).
        let indented = raw.len() - raw.trim_start().len() >= 2;
        match (&at, item) {
            (In::Requirements, Some(r)) if !indented => {
                let r = r.trim();
                let (id, text) = match r.split_once(':') {
                    Some((id, text))
                        if id.trim().starts_with('R')
                            && id.trim()[1..].chars().all(|c| c.is_ascii_digit()) =>
                    {
                        (id.trim().to_string(), text.trim().to_string())
                    }
                    _ => (format!("R{}", requirements.len() + 1), r.to_string()),
                };
                requirements.push(Requirement { id, text });
            }
            (In::Steps | In::Nothing, Some(s)) if !indented || !open_step => {
                let s = s.trim();
                let (done, s) = if let Some(r) = s.strip_prefix("[ ]") {
                    (false, r)
                } else if let Some(r) = s.strip_prefix("[x]").or_else(|| s.strip_prefix("[X]")) {
                    (true, r)
                } else {
                    (false, s)
                };
                open_step = !done;
                if done {
                    continue;
                }
                let mut s = s.trim().to_string();
                let mut covers = Vec::new();
                if let Some(i) = s.find("(covers ") {
                    if let Some(j) = s[i..].find(')') {
                        covers = s[i + 8..i + j]
                            .split(',')
                            .map(|c| c.trim().to_string())
                            .filter(|c| !c.is_empty())
                            .collect();
                        s = format!("{}{}", &s[..i], &s[i + j + 1..]).trim().to_string();
                    }
                }
                let mut role = None;
                if let Some((r, rest)) = crate::roles::mention(custom_roles, &s) {
                    role = Some(r);
                    s = rest;
                } else if let Some(rest) =
                    s.strip_suffix("@you").or_else(|| s.strip_prefix("@you "))
                {
                    role = Some("you".to_string());
                    s = rest.trim().to_string();
                }
                if s.is_empty() {
                    continue;
                }
                let milestone = (at == In::Steps).then_some(sections.len());
                tasks.push((
                    milestone,
                    PlannedTask {
                        title: s,
                        spec: String::new(),
                        role,
                        covers,
                        files: Vec::new(),
                        milestone: None,
                        after: None,
                        profile: None,
                    },
                ));
            }
            _ if open_step && indented && !t.is_empty() => {
                if let Some((_, last)) = tasks.last_mut() {
                    if !last.spec.is_empty() {
                        last.spec.push('\n');
                    }
                    last.spec.push_str(t);
                }
            }
            _ => {
                if t.is_empty() {
                    continue;
                }
                open_step = false;
            }
        }
    }
    if tasks.is_empty() {
        bail!("there are no steps: list them as `- [ ] what to do`");
    }
    // Sections with steps in them are the milestones; one section, or a
    // single "Steps" heading, means none.
    let used: Vec<usize> = {
        let mut u: Vec<usize> = tasks.iter().filter_map(|(m, _)| *m).collect();
        u.dedup();
        u
    };
    let milestones: Vec<String> = if used.len() > 1 {
        used.iter().map(|i| sections[i - 1].clone()).collect()
    } else {
        Vec::new()
    };
    let mut plan_tasks: Vec<PlannedTask> = Vec::new();
    for (m, mut t) in tasks {
        if !milestones.is_empty() {
            t.milestone = m
                .and_then(|m| used.iter().position(|u| *u == m))
                .map(|p| p + 1);
        }
        if t.spec.trim().is_empty() {
            t.spec = t.title.clone();
        }
        plan_tasks.push(t);
    }
    if requirements.is_empty() {
        // Each step is its own requirement.
        for (i, t) in plan_tasks.iter_mut().enumerate() {
            let id = format!("R{}", i + 1);
            requirements.push(Requirement {
                id: id.clone(),
                text: t.title.clone(),
            });
            t.covers = vec![id];
        }
    }
    let plan = Plan {
        requirements,
        tasks: plan_tasks,
        questions: Vec::new(),
        milestones,
        drop: Vec::new(),
    };
    let wrong = planner::problems(&plan, &all_roles(custom_roles));
    if !wrong.is_empty() {
        bail!("the file needs fixing: {}", wrong.join("; "));
    }
    Ok((title, plan))
}

/// Make an epic from a TASKS.md; its plan waits for your approval.
pub fn import(
    store: &Store,
    custom_roles: &[Role],
    project: &str,
    goal: Option<&str>,
    text: &str,
) -> Result<planner::Epic> {
    let (title, plan) = parse(text, custom_roles)?;
    let goal = goal
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .map(str::to_string)
        .or(title)
        .ok_or_else(|| anyhow!("give the epic a goal, or start the file with a `# title`"))?;
    let epic_id = store.add_epic(project, &goal, "", true)?;
    let steps = plan.tasks.len();
    store.set_epic_proposal(
        epic_id,
        Some(&Proposal {
            kind: "plan".into(),
            plan,
            reason: String::new(),
            replaces: Vec::new(),
            from_task: None,
            goal_change: false,
        }),
    )?;
    store.set_epic_stage(epic_id, "review")?;
    store.add_epic_log(
        epic_id,
        "review",
        &format!("Imported {steps} steps from a TASKS.md; approve them to start."),
    )?;
    store
        .get_epic(epic_id)?
        .ok_or_else(|| anyhow!("epic {epic_id} vanished"))
}

/// An epic as a TASKS.md: requirements, decisions, and each step ticked
/// when done.
pub fn export(store: &Store, epic_id: i64) -> Result<String> {
    let c = planner::coverage(store, epic_id)?;
    let e = &c.epic;
    let mut out = format!("# {}\n", e.goal);
    if !e.spec.trim().is_empty() {
        out.push_str(&format!("\n{}\n", e.spec.trim()));
    }
    // A plan still waiting for approval is exported as it stands.
    let proposed = e.proposal.as_ref().filter(|p| p.kind == "plan");
    let reqs = proposed
        .map(|p| p.plan.requirements.clone())
        .unwrap_or_else(|| e.requirements.clone());
    if !reqs.is_empty() {
        out.push_str("\n## Requirements\n");
        for r in &reqs {
            out.push_str(&format!("- {}: {}\n", r.id, r.text));
        }
    }
    if !e.assumptions.is_empty() {
        out.push_str("\n## Decided\n");
        for q in &e.assumptions {
            out.push_str(&format!("- {} {}\n", q.q.trim(), q.decided()));
        }
    }
    let line = |done: bool, title: &str, covers: &[String], role: Option<&str>, spec: &str| {
        let mut l = format!("- [{}] {}", if done { "x" } else { " " }, title.trim());
        if !covers.is_empty() {
            l.push_str(&format!(" (covers {})", covers.join(", ")));
        }
        if let Some(r) = role {
            l.push_str(&format!(" @{r}"));
        }
        l.push('\n');
        // The step's own words, before Forge added the epic's context.
        let own = spec.split("\n\nStep ").next().unwrap_or("").trim();
        if !own.is_empty() && own != title.trim() {
            for s in own.lines() {
                l.push_str(&format!("  {s}\n"));
            }
        }
        l
    };
    if let Some(p) = proposed {
        let ms = &p.plan.milestones;
        for (i, m) in ms.iter().enumerate() {
            out.push_str(&format!("\n## Milestone {}: {m}\n", i + 1));
            for t in p.plan.tasks.iter().filter(|t| t.milestone == Some(i + 1)) {
                out.push_str(&line(
                    false,
                    &t.title,
                    &t.covers,
                    t.role.as_deref(),
                    &t.spec,
                ));
            }
        }
        if ms.is_empty() {
            out.push_str("\n## Steps\n");
            for t in &p.plan.tasks {
                out.push_str(&line(
                    false,
                    &t.title,
                    &t.covers,
                    t.role.as_deref(),
                    &t.spec,
                ));
            }
        }
        return Ok(out);
    }
    let steps: Vec<_> = planner::steps(&c.tasks).collect();
    let role_of = |t: &crate::store::Task| {
        if t.backend.as_deref() == Some("you") {
            Some("you".to_string())
        } else {
            t.role.clone()
        }
    };
    let section = |out: &mut String, list: Vec<&&crate::store::Task>| {
        for t in list {
            out.push_str(&line(
                t.status == TaskStatus::Done,
                &t.title,
                &t.covers,
                role_of(t).as_deref(),
                &t.spec,
            ));
        }
    };
    if e.milestones.is_empty() {
        out.push_str("\n## Steps\n");
        section(&mut out, steps.iter().collect());
    } else {
        for (i, m) in e.milestones.iter().enumerate() {
            out.push_str(&format!("\n## Milestone {}: {m}\n", i + 1));
            section(
                &mut out,
                steps
                    .iter()
                    .filter(|t| t.milestone == Some(i as i64))
                    .collect(),
            );
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "# Recipe app\n\n## Requirements\n- R1: Search by name\n- R2: A shopping list\n\n## Milestone 1: Design\n- [ ] Sketch search (covers R1) @designer\n  Two layouts.\n  One card per recipe.\n- [ ] Sketch the list (covers R2)\n\n## Milestone 2: Build\n- [x] Set up the repo (covers R1)\n- [ ] Build it all (covers R1, R2) @coder\n- [ ] Pick a look (covers R1) @you\n";

    #[test]
    fn a_tasks_file_becomes_an_epic_to_approve_and_goes_back_out() {
        let (title, plan) = parse(FILE, &[]).unwrap();
        assert_eq!(title.as_deref(), Some("Recipe app"));
        assert_eq!(plan.milestones, vec!["Design", "Build"]);
        assert_eq!(plan.tasks.len(), 4, "the done step is skipped");
        assert_eq!(plan.tasks[0].spec, "Two layouts.\nOne card per recipe.");
        assert_eq!(plan.tasks[0].role.as_deref(), Some("designer"));
        assert_eq!(plan.tasks[0].covers, vec!["R1"]);
        assert_eq!(plan.tasks[2].milestone, Some(2));
        assert_eq!(plan.tasks[3].role.as_deref(), Some("you"));

        // No requirements: each step is one.
        let (_, simple) = parse("- [ ] Write it\n- [ ] Test it\n", &[]).unwrap();
        assert_eq!(simple.requirements.len(), 2);
        assert!(simple.milestones.is_empty());
        assert!(parse("# Nothing here\n", &[]).is_err());
        assert!(parse(
            "## Requirements\n- R1: x\n## Steps\n- [ ] y (covers R9)\n",
            &[]
        )
        .unwrap_err()
        .to_string()
        .contains("R9"));

        // Two spaces at a line's end (a Markdown line break) change nothing.
        let (_, breaks) = parse(
            "## Requirements\n- R1: x  \n- R2: y  \n## Steps\n- [ ] a (covers R1)  \n- [ ] b (covers R2)  \n",
            &[],
        )
        .unwrap();
        assert_eq!((breaks.requirements.len(), breaks.tasks.len()), (2, 2));

        let store = Store::open_in_memory().unwrap();
        let epic = import(&store, &[], "p", None, FILE).unwrap();
        assert_eq!(
            (epic.goal.as_str(), epic.stage.as_str()),
            ("Recipe app", "review")
        );
        let waiting = export(&store, epic.id).unwrap();
        assert!(
            waiting.contains("## Milestone 2: Build\n- [ ] Build it all (covers R1, R2) @coder"),
            "{waiting}"
        );
        let steps = crate::epics::approve(&store, &[], epic.id, &[], None).unwrap();
        assert_eq!(
            steps[0].after_task, None,
            "an imported plan has no planning task"
        );
        store
            .set_task_status(steps[0].id, TaskStatus::Done)
            .unwrap();
        let out = export(&store, epic.id).unwrap();
        assert!(
            out.contains("- [x] Sketch search (covers R1) @designer\n  Two layouts."),
            "{out}"
        );
        assert!(out.contains("- [ ] Pick a look (covers R1) @you"), "{out}");
        // And it reads back in.
        let (_, again) = parse(&out, &[]).unwrap();
        assert_eq!(again.tasks.len(), 3);
        assert!(crate::epics::ask_again(&store, epic.id, "x").is_err());
    }
}
