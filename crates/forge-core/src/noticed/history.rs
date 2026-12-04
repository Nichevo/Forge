//! What Forge notices in its own history: failures that repeat, slow tasks, errors of one shape.

use super::*;

pub(super) fn list_ids(ids: &[i64]) -> String {
    let names: Vec<String> = ids.iter().map(|i| format!("#{i}")).collect();
    match names.len() {
        0 => String::new(),
        1 => names[0].clone(),
        n => format!("{} and {}", names[..n - 1].join(", "), names[n - 1]),
    }
}

/// The part of an error that stays the same between tasks: numbers,
/// paths and quoted bits taken out.
pub fn error_shape(summary: &str) -> String {
    let line = summary.lines().next().unwrap_or_default();
    let numbers = regex::Regex::new(r"\d+").expect("regex");
    let line = numbers.replace_all(line, "N");
    let short: String = line.chars().take(120).collect();
    short.trim().to_lowercase()
}

pub(super) fn short_key(s: &str) -> String {
    use sha2::Digest;
    let d = sha2::Sha256::digest(s.as_bytes());
    d.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// Tasks that failed the same way, problems that keep coming back, tasks
/// waiting on you for days, and asks you repeat that could be a schedule.
pub fn from_history(
    store: &Store,
    now: DateTime<Utc>,
    zone: Tz,
) -> Result<(Vec<Candidate>, Checked)> {
    let mut checked = Checked::new("forge");
    let mut out = Vec::new();
    let week = now - Duration::days(7);
    let problems: Vec<_> = store
        .list_problems(500, true)?
        .into_iter()
        .filter(|p| p.last_at >= week)
        .collect();
    checked
        .looked_at
        .push(format!("{} problems from the last week", problems.len()));
    let tasks = store.list_tasks(None)?;
    let titles: HashMap<i64, &str> = tasks.iter().map(|t| (t.id, t.title.as_str())).collect();
    let task_line = |id: i64, what: &str| {
        let title = titles.get(&id).copied().unwrap_or("(task removed)");
        let title: String = title.chars().take(70).collect();
        Evidence::new(format!("#{id} {title}: {what}")).link(format!("#/tasks/{id}"))
    };
    // Tasks that stopped at the same error.
    type Failed = Vec<(i64, DateTime<Utc>)>;
    let mut by_shape: BTreeMap<String, (String, Failed)> = BTreeMap::new();
    for p in problems.iter().filter(|p| p.source == "task") {
        let Some(task) = p.task_id else { continue };
        let e = by_shape.entry(error_shape(&p.summary)).or_insert_with(|| {
            (
                p.summary.lines().next().unwrap_or_default().to_string(),
                vec![],
            )
        });
        match e.1.iter_mut().find(|x| x.0 == task) {
            Some(x) => x.1 = x.1.max(p.last_at),
            None => e.1.push((task, p.last_at)),
        }
    }
    for (shape, (summary, mut failed)) in by_shape {
        if failed.len() < 2 {
            continue;
        }
        failed.sort_unstable();
        let tasks: Vec<i64> = failed.iter().map(|x| x.0).collect();
        let summary: String = summary.chars().take(160).collect();
        let shown = list_ids(&tasks[..tasks.len().min(5)]);
        let mut evidence = vec![Evidence::new(format!("The error: {summary}")).link("#/problems")];
        evidence.extend(
            failed
                .iter()
                .take(8)
                .map(|(id, at)| task_line(*id, "stopped at this error").at(*at)),
        );
        out.push(Candidate {
            key: format!("forge:repeat:{}", short_key(&shape)),
            source: "forge".into(),
            kind: "repeat-failure".into(),
            title: format!("{} tasks failed the same way this week", tasks.len()),
            detail: format!("{shown} all stopped at \u{201c}{summary}\u{201d}."),
            fix: format!(
                "Tasks {shown} all failed this week with the same error:\n\n{summary}\n\nFind the cause. If it is in Forge's setup (for example a missing Python package in the shared container, a missing tool or a setting), fix that and say what you changed. Do not rerun the tasks; say which ones should be run again."
            ),
            link: Some("#/problems".into()),
            estimate: "About 5 min".into(),
            weight: 0.6 + 0.1 * (tasks.len().min(4) as f64),
            evidence,
            outcome: "Starts a task that works out why these tasks hit the same error. If the cause is in Forge's setup (a missing package in the shared container, a tool, a setting) it fixes that and tells you what it changed. It does not rerun your tasks; it tells you which ones to run again.".into(),
            ..Default::default()
        });
    }
    // The same problem outside tasks, again and again.
    for p in problems
        .iter()
        .filter(|p| p.source != "task" && p.count >= 5)
    {
        out.push(Candidate {
            key: format!("forge:again:{}:{}", p.source, short_key(&error_shape(&p.summary))),
            source: "forge".into(),
            kind: "repeat-problem".into(),
            title: format!("\u{201c}{}\u{201d} keeps going wrong", p.source),
            detail: format!(
                "It happened {} times since {}: {}",
                p.count,
                p.first_at.with_timezone(&zone).format("%a %-d %b"),
                p.summary.lines().next().unwrap_or_default()
            ),
            fix: format!(
                "Forge's {} keeps failing with this problem ({} times):\n\n{}\n\n{}\n\nWork out why and suggest a fix. Change nothing outside Forge's own settings without asking.",
                p.source, p.count, p.summary, p.detail
            ),
            link: Some("#/problems".into()),
            weight: 0.6,
            evidence: vec![
                Evidence::new(format!(
                    "{} times, first {}, last {}",
                    p.count,
                    p.first_at.with_timezone(&zone).format("%a %-d %b %H:%M"),
                    p.last_at.with_timezone(&zone).format("%a %-d %b %H:%M")
                ))
                .link("#/problems")
                .at(p.last_at),
                Evidence::new(format!(
                    "The problem: {}",
                    p.summary.lines().next().unwrap_or_default().chars().take(200).collect::<String>()
                )),
            ],
            outcome: format!(
                "Starts a task that reads this problem's log and works out why Forge's {} keeps failing. It suggests a fix and changes nothing outside Forge's own settings without asking you.",
                p.source
            ),
            ..Default::default()
        });
    }
    checked.looked_at.push(format!("{} tasks", tasks.len()));
    // Tasks waiting on you for days.
    let waiting: Vec<&crate::store::Task> = tasks
        .iter()
        .filter(|t| t.status == TaskStatus::Waiting && now - t.updated_at > Duration::days(2))
        .collect();
    let stuck: Vec<i64> = waiting.iter().map(|t| t.id).collect();
    if !stuck.is_empty() {
        out.push(Candidate {
            key: "forge:stuck".into(),
            source: "forge".into(),
            kind: "waiting-on-you".into(),
            title: if stuck.len() == 1 {
                format!("Task #{} has waited for you for days", stuck[0])
            } else {
                format!("{} tasks have waited for you for days", stuck.len())
            },
            detail: format!(
                "{} wait for an answer or a decision. Answer them on Home, or cancel the ones you no longer need.",
                list_ids(&stuck[..stuck.len().min(6)])
            ),
            link: Some("#/".into()),
            weight: 0.5,
            evidence: waiting
                .iter()
                .take(8)
                .map(|t| task_line(t.id, "waiting for you since").at(t.updated_at))
                .collect(),
            outcome: "Nothing to run. Show me opens Home, where these tasks wait for your answer; this card goes away once none has waited for days.".into(),
            ..Default::default()
        });
    }
    // Asks you make on several days that could be a schedule.
    let mut asks: BTreeMap<String, Vec<&crate::store::Task>> = BTreeMap::new();
    for t in tasks.iter().filter(|t| {
        t.batch.is_none()
            && t.parent_id.is_none()
            && t.epic_id.is_none()
            && now - t.created_at < Duration::days(14)
    }) {
        let words: Vec<String> = t
            .title
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 2)
            .take(6)
            .map(str::to_string)
            .collect();
        if words.len() >= 2 {
            asks.entry(words.join(" ")).or_default().push(t);
        }
    }
    for (words, list) in asks {
        let days: HashSet<NaiveDate> = list
            .iter()
            .map(|t| t.created_at.with_timezone(&zone).date_naive())
            .collect();
        if days.len() < 3 {
            continue;
        }
        let mut hours: Vec<u32> = list
            .iter()
            .map(|t| {
                use chrono::Timelike;
                t.created_at.with_timezone(&zone).hour()
            })
            .collect();
        hours.sort_unstable();
        let hour = hours[hours.len() / 2];
        let example = list[0];
        let evidence = list
            .iter()
            .take(8)
            .map(|t| task_line(t.id, "asked").at(t.created_at))
            .collect();
        out.push(Candidate {
            key: format!("forge:habit:{}", short_key(&words)),
            source: "forge".into(),
            kind: "habit".into(),
            title: format!("You asked for \u{201c}{}\u{201d} on {} days", example.title.trim(), days.len()),
            detail: format!(
                "Make it a schedule at {hour}:00 every day, so it is ready when you look?"
            ),
            fix: format!(
                "Make a schedule that runs this every day at {hour}:00, using the create_schedule tool:\n\n{}",
                example.spec.trim()
            ),
            project: Some(example.project.clone()),
            estimate: "About 1 min".into(),
            weight: 0.55,
            evidence,
            outcome: format!(
                "Makes a schedule in {} that runs this ask every day at {hour}:00, the way you last asked it. Nothing else changes; you can edit or stop it on the Schedules page.",
                example.project
            ),
            ..Default::default()
        });
    }
    checked.found = out.len();
    Ok((out, checked))
}

pub(super) fn git(root: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C").arg(root).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    let out = cmd.output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}
