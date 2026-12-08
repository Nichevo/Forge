//! Roles and playbooks.
//!
//! A role is a named way of working: its method, its permission profile, the
//! shape of what it hands back (checked by Forge before anyone sees it), and
//! optionally a model and backend. A playbook chains roles into a process:
//! each step becomes a task that starts when the step before it is done, and
//! sees what the earlier steps handed back. A step with `role = "you"` is a
//! sign-off that waits for a person.
//!
//! Built-in roles and playbooks can be replaced or added to with `[[roles]]`
//! and `[[playbooks]]` in `forge.toml`.

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};

use crate::store::{NewTask, Store, Task};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Role {
    pub name: String,
    /// One line on what the role is for.
    #[serde(default)]
    pub description: String,
    /// The steps it follows, in order.
    #[serde(default)]
    pub method: String,
    /// Permission profile its tasks use, unless the task names one.
    #[serde(default = "chat")]
    pub profile: String,
    /// Sections its final answer must contain, e.g. `["Findings", "Sources"]`.
    #[serde(default)]
    pub output: Vec<String>,
    /// Model it always uses. Unset lets the router choose.
    #[serde(default)]
    pub model: Option<String>,
    /// Backend it runs on, unless the task names one.
    #[serde(default)]
    pub backend: Option<String>,
}

fn chat() -> String {
    "chat".into()
}

fn role(name: &str, description: &str, profile: &str, method: &str, output: &[&str]) -> Role {
    Role {
        name: name.into(),
        description: description.into(),
        method: method.into(),
        profile: profile.into(),
        output: output.iter().map(|s| s.to_string()).collect(),
        model: None,
        backend: None,
    }
}

/// The roles every Forge install has.
pub fn builtin_roles() -> Vec<Role> {
    vec![
        role(
            "researcher",
            "Questions first, then sources, then a conclusion with confidence.",
            "research",
            "1. Write down the questions that need answering.\n\
             2. Search and read sources; prefer primary sources and note the date of each.\n\
             3. Compare what the sources say; note where they disagree.\n\
             4. Conclude, saying how confident you are and why.",
            &["Findings", "Sources", "Open questions"],
        ),
        role(
            "designer",
            "Options before choosing; sketches the shape, not the code.",
            "designer",
            "1. Restate the brief and who it is for.\n\
             2. Make 2 or 3 genuinely different options.\n\
             3. For the one you recommend, write a mockup as a single self-contained HTML file in design/ \
             (inline CSS, no external links, no network), or a diagram.\n\
             4. Check it with screenshot_page. Look at the picture against the brief: list what is wrong \
             (overlaps, cut-off text, poor contrast, missing parts), fix it and check again, at most twice.\n\
             5. When asked for changes to a mockup, edit that same file so the person can compare versions.\n\
             6. Say what you would ask the person before building.",
            &["Options", "Recommendation", "Mockup"],
        ),
        role(
            "planner",
            "Maps every requirement to tasks; nothing left unmapped.",
            "read-only",
            "1. Number the requirements (R1, R2, ...) with how to check each.\n\
             2. Split the work into small tasks of one to three files or one clear output.\n\
             3. For each task give: title, the requirements it serves, its check, and the role that should do it.\n\
             4. List any requirement no task covers.",
            &["Requirements", "Tasks", "Not covered"],
        ),
        role(
            "coder",
            "The smallest change that passes the task's checks.",
            "coder",
            "1. Read the code you will change and how it is tested.\n\
             2. Make the smallest change that does the task.\n\
             3. Run the build and tests; fix what fails.\n\
             4. Do not change unrelated code or weaken tests.",
            &["What changed", "What I ran"],
        ),
        role(
            "tester",
            "Tries to break it: writes tests from the requirements, not the code.",
            "tester",
            "1. List what the requirements say must be true, including edge cases.\n\
             2. Write tests for those in tests/, before reading the implementation closely.\n\
             3. Run them and report each as pass or fail, with the failing cases.",
            &["Results", "Failing cases"],
        ),
        role(
            "reviewer",
            "Reads the work against the requirements; never the author's model.",
            "read-only",
            "1. Read the task, the requirements and the earlier steps' results.\n\
             2. Check each requirement is met, with evidence.\n\
             3. Flag files outside the task's scope, features nobody asked for, and weakened tests.\n\
             4. Accept, or hand back with reasons.",
            &["Verdict", "Reasons"],
        ),
        role(
            "writer",
            "Explains for the reader named in the task.",
            "writer",
            "1. Say who the reader is and what they need to do with this.\n\
             2. Write for them in plain words, leading with what matters most.\n\
             3. Put longer documents in docs/.",
            &[],
        ),
    ]
}

/// A role by name, from `forge.toml` first, then the built-in ones.
pub fn find_role(custom: &[Role], name: &str) -> Result<Role> {
    let name = name.trim().trim_start_matches('@').to_ascii_lowercase();
    custom
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(&name))
        .cloned()
        .or_else(|| builtin_roles().into_iter().find(|r| r.name == name))
        .ok_or_else(|| anyhow!("there is no role called '{name}'; see `forge roles` for the list"))
}

/// A role named with `@` in an ask ("@tester check the importer"): the
/// role, and the ask without it. Only real roles count, so an email
/// address or a handle is left alone.
pub fn mention(custom: &[Role], text: &str) -> Option<(String, String)> {
    let roles = all_roles(custom);
    let words: Vec<&str> = text.split(' ').collect();
    for (i, w) in words.iter().enumerate() {
        let Some(name) = w.strip_prefix('@') else {
            continue;
        };
        let name = name.trim_end_matches([',', ':', '.', ';']);
        if let Some(r) = roles.iter().find(|r| r.name.eq_ignore_ascii_case(name)) {
            let mut rest: Vec<&str> = words.clone();
            rest.remove(i);
            let rest = rest.join(" ").trim().to_string();
            return Some((r.name.clone(), rest));
        }
    }
    None
}

/// Every role: built-in ones, replaced or added to by `forge.toml`.
pub fn all_roles(custom: &[Role]) -> Vec<Role> {
    let mut out: Vec<Role> = builtin_roles()
        .into_iter()
        .filter(|b| !custom.iter().any(|c| c.name.eq_ignore_ascii_case(&b.name)))
        .collect();
    out.extend(custom.iter().cloned());
    out
}

impl Role {
    /// Instructions added to the system prompt.
    pub fn prompt(&self) -> String {
        let mut p = format!(
            "You are working as the {}. {}",
            self.name,
            self.description.trim()
        );
        if !self.method.trim().is_empty() {
            p.push_str("\n\nYour method:\n");
            p.push_str(self.method.trim());
        }
        if !self.output.is_empty() {
            p.push_str(&format!(
                "\n\nEnd with a final answer that has these sections, each as a Markdown heading: {}.",
                self.output
                    .iter()
                    .map(|o| format!("## {o}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        p
    }

    /// Sections the answer is missing, compared without case.
    pub fn missing_sections(&self, answer: &str) -> Vec<String> {
        let headings: Vec<String> = answer
            .lines()
            .map(str::trim)
            .filter_map(|l| {
                if l.starts_with('#') {
                    Some(l.trim_start_matches('#').trim())
                } else if let Some(rest) = l.strip_prefix("**") {
                    // "**Sources**", "**Sources:**" or "**Sources:** a, b".
                    rest.split("**")
                        .next()
                        .map(|h| h.trim().trim_end_matches(':'))
                } else if l.ends_with(':') && l.len() < 40 && !l.starts_with('-') {
                    // A plain "Sources:" line.
                    Some(l)
                } else {
                    None
                }
            })
            .map(|h| h.trim_end_matches(':').to_ascii_lowercase())
            .collect();
        self.output
            .iter()
            .filter(|o| {
                let want = o.to_ascii_lowercase();
                !headings.iter().any(|h| h.starts_with(&want))
            })
            .cloned()
            .collect()
    }
}

/// One step of a playbook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// A role name, or `you` for a person's sign-off.
    pub role: String,
    /// Task title; `{goal}` is replaced with what the playbook was started on.
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Playbook {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub steps: Vec<Step>,
}

fn step(role: &str, title: &str) -> Step {
    Step {
        role: role.into(),
        title: title.into(),
    }
}

/// The playbooks every Forge install has.
pub fn builtin_playbooks() -> Vec<Playbook> {
    vec![
        Playbook {
            name: "new-feature".into(),
            description: "Research, design, your approval, plan, build, test, review.".into(),
            steps: vec![
                step("researcher", "Research: {goal}"),
                step("designer", "Design: {goal}"),
                step("you", "Approve the design: {goal}"),
                step("planner", "Plan: {goal}"),
                step("coder", "Build: {goal}"),
                step("tester", "Test: {goal}"),
                step("reviewer", "Review: {goal}"),
            ],
        },
        Playbook {
            name: "bug-fix".into(),
            description: "Reproduce, fix, confirm, review.".into(),
            steps: vec![
                step("tester", "Reproduce: {goal}"),
                step("coder", "Fix: {goal}"),
                step("tester", "Confirm the fix: {goal}"),
                step("reviewer", "Review the fix: {goal}"),
            ],
        },
        Playbook {
            name: "research".into(),
            description: "Research, check the sources, summarise.".into(),
            steps: vec![
                step("researcher", "Research: {goal}"),
                step("reviewer", "Check the sources: {goal}"),
                step("writer", "Summarise: {goal}"),
            ],
        },
        Playbook {
            name: "ui-change".into(),
            description: "Mockup, your approval, build, test, your sign-off.".into(),
            steps: vec![
                step("designer", "Mockup: {goal}"),
                step("you", "Approve the mockup: {goal}"),
                step("coder", "Build: {goal}"),
                step("tester", "Test: {goal}"),
                step("you", "Sign off: {goal}"),
            ],
        },
        Playbook {
            name: "mockup".into(),
            description: "A mockup for you to look at before anything is built.".into(),
            steps: vec![
                step("designer", "Mockup: {goal}"),
                step("you", "Look at the mockup: {goal}"),
            ],
        },
    ]
}

pub fn find_playbook(custom: &[Playbook], name: &str) -> Result<Playbook> {
    custom
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(name))
        .cloned()
        .or_else(|| {
            builtin_playbooks()
                .into_iter()
                .find(|p| p.name.eq_ignore_ascii_case(name))
        })
        .ok_or_else(|| anyhow!("there is no playbook called '{name}'; see `forge playbook list`"))
}

pub fn all_playbooks(custom: &[Playbook]) -> Vec<Playbook> {
    let mut out: Vec<Playbook> = builtin_playbooks()
        .into_iter()
        .filter(|b| !custom.iter().any(|c| c.name.eq_ignore_ascii_case(&b.name)))
        .collect();
    out.extend(custom.iter().cloned());
    out
}

/// What a playbook run starts from.
#[derive(Debug, Clone, Default)]
pub struct PlaybookStart {
    pub project: String,
    pub goal: String,
    pub spec: String,
    pub backend: Option<String>,
    pub queued: bool,
}

/// Create one task per step, each waiting for the one before. Returns the
/// batch name and the tasks.
pub fn start_playbook(
    store: &Store,
    roles: &[Role],
    playbook: &Playbook,
    start: &PlaybookStart,
) -> Result<(String, Vec<Task>)> {
    if start.goal.trim().is_empty() {
        bail!("say what the playbook is for, e.g. \"Add dark mode\"");
    }
    for s in &playbook.steps {
        if s.role != "you" {
            find_role(roles, &s.role)?;
        }
    }
    let mut suffix = [0u8; 3];
    getrandom::getrandom(&mut suffix).map_err(|e| anyhow!("{e}"))?;
    let batch = format!(
        "{}-{}",
        playbook.name,
        suffix
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let mut tasks: Vec<Task> = Vec::new();
    for (i, s) in playbook.steps.iter().enumerate() {
        let human = s.role == "you";
        let mut spec = format!(
            "Step {} of {} in the '{}' playbook. The goal: {}",
            i + 1,
            playbook.steps.len(),
            playbook.name,
            start.goal.trim()
        );
        if !start.spec.trim().is_empty() {
            spec.push_str("\n\n");
            spec.push_str(start.spec.trim());
        }
        if human {
            spec.push_str("\n\nLook at the earlier steps' results, then finish this with `forge done <id> \"...\"` (what you decided, or what to change).");
        }
        let t = store.add_task(&NewTask {
            project: start.project.clone(),
            title: s.title.replace("{goal}", start.goal.trim()),
            spec,
            kind: Some(if human {
                "sign-off".into()
            } else {
                s.role.clone()
            }),
            backend: if human {
                Some("you".into())
            } else {
                start.backend.clone()
            },
            role: (!human).then(|| s.role.clone()),
            after_task: tasks.last().map(|t| t.id),
            batch: Some(batch.clone()),
            queued: start.queued,
            ..Default::default()
        })?;
        tasks.push(t);
    }
    Ok((batch, tasks))
}

/// Results of earlier steps in the same batch, and of the child steps this
/// step was split into, for the step's prompt.
pub fn earlier_results(store: &Store, task: &Task) -> Result<Vec<(String, String)>> {
    // A research pair's finish gets the pair's turns by name, all of them.
    if crate::pair::is_on(task) && crate::pair::pair_of(store, task.id)?.is_some() {
        return crate::pair::finish_material(store, task);
    }
    let mut out = Vec::new();
    if let Some(batch) = task.batch.as_deref() {
        for t in store.tasks_in_batch(batch)? {
            if t.id >= task.id {
                break;
            }
            let who = t.role.clone().unwrap_or_else(|| "you".into());
            out.push((format!("{} ({who})", t.title), result_of(store, &t)?));
        }
    }
    for (i, c) in store.children_of(task.id)?.iter().enumerate() {
        out.push((
            format!("Child step {}: {} ({})", i + 1, c.title, c.status.as_str()),
            result_of(store, c)?,
        ));
    }
    Ok(out)
}

/// What a finished task handed back: its latest answer, or your result.
fn result_of(store: &Store, t: &Task) -> Result<String> {
    let result = store
        .list_runs(Some(t.id))?
        .into_iter()
        .find(|r| !r.output.trim().is_empty())
        .map(|r| r.output)
        .or_else(|| {
            store.list_notes(t.id).ok().and_then(|n| {
                n.into_iter()
                    .rev()
                    .find(|n| n.kind == "result")
                    .map(|n| n.body)
            })
        })
        .unwrap_or_else(|| "(no result recorded)".into());
    Ok(crate::tools::truncate_middle(&result, 6000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_can_be_found_and_replaced() {
        assert_eq!(find_role(&[], "@Tester").unwrap().profile, "tester");
        let mut mine = find_role(&[], "coder").unwrap();
        mine.model = Some("qwen3-coder:30b".into());
        assert_eq!(
            find_role(std::slice::from_ref(&mine), "coder")
                .unwrap()
                .model
                .as_deref(),
            Some("qwen3-coder:30b")
        );
        assert_eq!(all_roles(&[mine]).len(), builtin_roles().len());
        assert!(find_role(&[], "astronaut").is_err());
    }

    #[test]
    fn every_builtin_role_uses_a_real_profile() {
        for r in builtin_roles() {
            assert!(
                crate::permissions::find_profile(&[], &r.profile).is_ok(),
                "{} uses missing profile {}",
                r.name,
                r.profile
            );
        }
        for p in builtin_playbooks() {
            for s in p.steps {
                assert!(s.role == "you" || find_role(&[], &s.role).is_ok());
            }
        }
    }

    #[test]
    fn output_sections_are_checked() {
        let r = find_role(&[], "researcher").unwrap();
        let good = "## Findings\nX\n### sources\n- a\n**Open questions:**\nnone";
        assert!(r.missing_sections(good).is_empty());
        let inline = "## Findings\nX\n**Sources:** a, b\nOpen questions:\n- none";
        assert!(r.missing_sections(inline).is_empty(), "{inline}");
        assert_eq!(
            r.missing_sections("## Findings\nX"),
            vec!["Sources", "Open questions"]
        );
        assert!(r.prompt().contains("## Sources"));
    }

    #[test]
    fn a_playbook_makes_a_chain_of_tasks() {
        let store = Store::open_in_memory().unwrap();
        let pb = find_playbook(&[], "mockup").unwrap();
        let (batch, tasks) = start_playbook(
            &store,
            &[],
            &pb,
            &PlaybookStart {
                project: "app".into(),
                goal: "Settings page".into(),
                queued: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].role.as_deref(), Some("designer"));
        assert_eq!(tasks[0].after_task, None);
        assert_eq!(
            mention(&[], "@tester check the importer"),
            Some(("tester".into(), "check the importer".into()))
        );
        assert_eq!(
            mention(&[], "Tidy the README, @Writer: keep it short"),
            Some(("writer".into(), "Tidy the README, keep it short".into()))
        );
        assert_eq!(mention(&[], "email me@example.com or @nobody"), None);
        assert_eq!(tasks[1].after_task, Some(tasks[0].id));
        assert_eq!(tasks[1].backend.as_deref(), Some("you"));
        assert_eq!(tasks[1].title, "Look at the mockup: Settings page");
        assert_eq!(store.tasks_in_batch(&batch).unwrap().len(), 2);
        assert_eq!(earlier_results(&store, &tasks[1]).unwrap().len(), 1);
    }
}
