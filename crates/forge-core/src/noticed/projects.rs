//! What Forge notices in your projects' folders and git.

use super::*;

/// Uncommitted changes left for days, many TODO notes, and the last
/// task's checks failing, in each project folder.
pub fn from_projects(store: &Store, now: DateTime<Utc>) -> Result<(Vec<Candidate>, Checked)> {
    let mut checked = Checked::new("projects");
    let mut out = Vec::new();
    let tasks = store.list_tasks(None)?;
    for p in store.list_projects()? {
        let Some(root) = p.root.as_deref().map(PathBuf::from) else {
            continue;
        };
        if !root.join(".git").exists() {
            continue;
        }
        checked
            .looked_at
            .push(format!("{} ({})", p.name, root.display()));
        // Changes nobody committed.
        if let Some(status) = git(&root, &["status", "--porcelain"]) {
            let files: Vec<&str> = status
                .lines()
                .filter_map(|l| l.get(3..))
                .filter(|f| !f.is_empty())
                .collect();
            let changed: Vec<(&str, &str, Option<DateTime<Utc>>)> = status
                .lines()
                .filter(|l| l.len() > 3)
                .map(|l| {
                    let file = &l[3..];
                    let at = std::fs::metadata(root.join(file.trim_matches('"')))
                        .and_then(|m| m.modified())
                        .ok()
                        .map(DateTime::<Utc>::from);
                    (l[..2].trim(), file, at)
                })
                .collect();
            let newest = changed.iter().filter_map(|c| c.2).max();
            if let Some(newest) = newest {
                let age = now - newest;
                if files.len() >= 3 && age > Duration::days(3) {
                    let mut evidence: Vec<Evidence> = changed
                        .iter()
                        .take(10)
                        .map(|(code, file, at)| {
                            let what = match *code {
                                "??" => "new, never committed",
                                "D" => "deleted",
                                "A" => "added",
                                "R" => "renamed",
                                _ => "changed",
                            };
                            let e = Evidence::new(format!("{file}: {what}"));
                            match at {
                                Some(t) => e.at(*t),
                                None => e,
                            }
                        })
                        .collect();
                    if changed.len() > 10 {
                        evidence.push(Evidence::new(format!("and {} more", changed.len() - 10)));
                    }
                    out.push(Candidate {
                        key: format!("projects:uncommitted:{}", p.name),
                        source: "projects".into(),
                        kind: "uncommitted".into(),
                        title: format!("{}: {} files changed and not committed for {} days", p.name, files.len(), age.num_days()),
                        detail: "Work left half done, or forgotten? A task can sort the changes into commits for you to check.".into(),
                        fix: format!(
                            "In {}, look at the uncommitted changes. Group them into sensible commits and suggest a message for each; point out anything that looks unfinished or accidental. Do not commit or discard anything.",
                            root.display()
                        ),
                        project: Some(p.name.clone()),
                        estimate: "About 5 min".into(),
                        weight: 0.45,
                        evidence,
                        outcome: format!(
                            "Starts a task in {} that reads the uncommitted changes, groups them into sensible commits with a message for each, and points out anything that looks unfinished or accidental. It commits nothing and discards nothing; you get the list to act on.",
                            p.name
                        ),
                        ..Default::default()
                    });
                }
            }
        }
        // TODO notes.
        if let Some(todos) = git(&root, &["grep", "-I", "-n", "-E", r"\b(TODO|FIXME)\b"]) {
            let n = todos.lines().count();
            if n >= 5 {
                let mut evidence: Vec<Evidence> = todos
                    .lines()
                    .take(10)
                    .map(|l| {
                        // file:line:text
                        let mut parts = l.splitn(3, ':');
                        let (f, n, text) = (
                            parts.next().unwrap_or_default(),
                            parts.next().unwrap_or_default(),
                            parts.next().unwrap_or_default().trim(),
                        );
                        let text: String = text.chars().take(100).collect();
                        Evidence::new(format!("{f}:{n}: {text}"))
                    })
                    .collect();
                if n > 10 {
                    evidence.push(Evidence::new(format!("and {} more", n - 10)));
                }
                out.push(Candidate {
                    key: format!("projects:todo:{}", p.name),
                    source: "projects".into(),
                    kind: "todos".into(),
                    title: format!("{}: {n} TODO notes", p.name),
                    detail: "Some are probably quick. A task can fix the small ones on a new branch and list the rest.".into(),
                    fix: format!(
                        "Go through the TODO and FIXME notes in {}. Fix the small, clear ones on a new branch, run the checks, and list the rest with a line on what each needs.",
                        root.display()
                    ),
                    project: Some(p.name.clone()),
                    estimate: "About 15 min · on a branch, nothing merged".into(),
                    weight: 0.35,
                    evidence,
                    outcome: format!(
                        "Starts a task in {} that fixes the small, clear TODO notes on a new branch and runs the project's checks. Nothing is merged: you review the changes, and it lists the bigger ones with what each needs.",
                        p.name
                    ),
                    ..Default::default()
                });
            }
        }
        // The project's last checked task.
        let last = tasks
            .iter()
            .filter(|t| t.project == p.name)
            .filter_map(|t| {
                store
                    .list_runs(Some(t.id))
                    .ok()
                    .and_then(|r| r.into_iter().last())
                    .map(|r| (t, r))
            })
            .filter(|(_, r)| matches!(store.run_checks(r.id), Ok((Some(_), _))))
            .max_by_key(|(_, r)| r.started_at);
        if let Some((t, r)) = last {
            if let Ok((Some(false), _)) = store.run_checks(r.id) {
                if !matches!(
                    t.status,
                    TaskStatus::Running | TaskStatus::Queued | TaskStatus::HandedBack
                ) {
                    let mut evidence = vec![Evidence::new(format!(
                        "#{} {}: checks failed on its last run",
                        t.id, t.title
                    ))
                    .link(format!("#/tasks/{}", t.id))
                    .at(r.started_at)];
                    if let Some(c) = &p.check_cmd {
                        evidence.push(Evidence::new(format!("The check: {c}")));
                    }
                    let since = tasks
                        .iter()
                        .filter(|x| x.project == p.name && x.id > t.id)
                        .count();
                    if since == 0 {
                        evidence.push(Evidence::new("No newer task in this project yet"));
                    }
                    out.push(Candidate {
                        key: format!("projects:checks:{}", p.name),
                        source: "projects".into(),
                        kind: "failing-checks".into(),
                        title: format!("{}: checks fail since task #{}", p.name, t.id),
                        detail: format!(
                            "The project's check{} failed on the last checked run ({}). Fix it on a new branch; you review the diff.",
                            p.check_cmd.as_deref().map(|c| format!(" ({c})")).unwrap_or_default(),
                            t.title
                        ),
                        fix: format!(
                            "The checks{} fail in {} since task #{} \"{}\". Find out why and fix them on a new branch. Change only what the fix needs.",
                            p.check_cmd.as_deref().map(|c| format!(" ({c})")).unwrap_or_default(),
                            root.display(),
                            t.id,
                            t.title
                        ),
                        project: Some(p.name.clone()),
                        estimate: "About 15 min · on a branch, nothing merged".into(),
                        weight: 0.75,
                        evidence,
                        outcome: format!(
                            "Starts a task in {} that runs the checks, finds why they fail and fixes only that, on a new branch. Nothing is merged: you get the diff to review on the task page.",
                            p.name
                        ),
                        ..Default::default()
                    });
                }
            }
        }
    }
    if checked.looked_at.is_empty() {
        checked.note = Some("no project has a git folder set".into());
    }
    checked.found = out.len();
    Ok((out, checked))
}
