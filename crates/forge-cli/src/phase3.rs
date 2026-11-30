//! Commands added in Phase 3: planning epics, versioned prompts, cloud
//! escalation and spend, the morning report, and the failure log.

use anyhow::{anyhow, bail, Result};
use chrono::{Duration, Utc};
use forge_core::backend::ForgeConfig;
use forge_core::store::{Store, TaskStatus};

use crate::{truncate, EpicCommand, PromptCommand};

pub fn plan(
    store: &Store,
    cfg: &ForgeConfig,
    goal: &str,
    project: &str,
    spec: &str,
    backend: Option<&str>,
    model: Option<String>,
) -> Result<()> {
    if let Some(b) = backend {
        cfg.pick(Some(b))?;
    }
    let (epic, task) = forge_core::planner::start(
        store,
        &cfg.roles,
        project,
        goal,
        spec,
        backend.map(str::to_string),
        model,
        true,
    )?;
    println!(
        "Epic {} started. Planning is task {} in the queue.",
        epic.id, task.id
    );
    println!("The background service writes the plan, checks it covers every requirement, then runs the steps in order.");
    println!(
        "Follow it with `forge epic show {}` or in the Forge window.",
        epic.id
    );
    Ok(())
}

pub fn epic(store: &Store, cmd: EpicCommand) -> Result<()> {
    match cmd {
        EpicCommand::List => {
            let epics = store.list_epics()?;
            if epics.is_empty() {
                println!("No epics yet. Start one with `forge plan \"<goal>\"`.");
            }
            for e in epics {
                let c = forge_core::planner::coverage(store, e.id)?;
                println!(
                    "{:>4}  {:<9} {:>2}/{:<2} tasks  {:>2}/{:<2} requirements  {}",
                    e.id,
                    c.status,
                    c.done,
                    c.total,
                    c.requirements.iter().filter(|r| r.met).count(),
                    c.requirements.len(),
                    truncate(&e.goal, 60)
                );
            }
        }
        EpicCommand::Show { id } => {
            let c = forge_core::planner::coverage(store, id)?;
            println!("Epic {}: {} ({})", c.epic.id, c.epic.goal, c.status);
            if !c.epic.spec.is_empty() {
                println!("{}", c.epic.spec);
            }
            println!("\nRequirements:");
            if c.requirements.is_empty() {
                println!("  (not planned yet)");
            }
            for r in &c.requirements {
                let by: Vec<String> = r.tasks.iter().map(|t| format!("#{t}")).collect();
                println!(
                    "  [{}] {}  {}  (by {})",
                    if r.met { "x" } else { " " },
                    r.id,
                    r.text,
                    by.join(", ")
                );
            }
            println!("\nTasks:");
            for t in &c.tasks {
                println!(
                    "  #{:<5} {:<12} {}{}",
                    t.id,
                    t.status.as_str(),
                    truncate(&t.title, 60),
                    if t.covers.is_empty() {
                        String::new()
                    } else {
                        format!("  [{}]", t.covers.join(", "))
                    }
                );
            }
        }
    }
    Ok(())
}

pub fn prompt(store: &Store, cmd: PromptCommand) -> Result<()> {
    use forge_core::prompts;
    match cmd {
        PromptCommand::List => {
            for (name, _, about) in prompts::BUILT_IN {
                let now = prompts::current(store, name)?;
                let v = if now.version == 0 {
                    "Forge's own".to_string()
                } else {
                    format!("version {}", now.version)
                };
                println!("{name:<8} {v:<12} {about}");
            }
            println!("\nChange one with `forge prompt set <name> <file>`; every version is kept.");
        }
        PromptCommand::Show { name, version } => match version {
            None => {
                let now = prompts::current(store, &name)?;
                println!("{} (version {})\n\n{}", now.name, now.version, now.text);
            }
            Some(0) => {
                let text = prompts::BUILT_IN
                    .iter()
                    .find(|(n, _, _)| *n == name)
                    .map(|(_, t, _)| *t)
                    .ok_or_else(|| anyhow!("there is no prompt called '{name}'"))?;
                println!("{name} (Forge's own)\n\n{text}");
            }
            Some(v) => {
                let found = store
                    .prompt_versions(&name)?
                    .into_iter()
                    .find(|p| p.version == v)
                    .ok_or_else(|| anyhow!("prompt '{name}' has no version {v}"))?;
                println!(
                    "{name} (version {v}, {}) {}\n\n{}",
                    found.created_at, found.note, found.body
                );
            }
        },
        PromptCommand::Set { name, file, note } => {
            let body = std::fs::read_to_string(&file)?;
            let v = prompts::save(store, &name, &body, &note)?;
            println!("Saved {name} version {v}. New runs use it.");
        }
        PromptCommand::Restore { name, version } => {
            let v = prompts::restore(store, &name, version)?;
            println!("{name} is back to version {version}, saved as version {v}.");
        }
    }
    Ok(())
}

pub fn escalate(store: &Store, cfg: &ForgeConfig, task: i64) -> Result<()> {
    let t = store
        .get_task(task)?
        .ok_or_else(|| anyhow!("there is no task {task}"))?;
    if matches!(t.status, TaskStatus::Running | TaskStatus::Checking) {
        bail!("task {task} is running; stop it first with `forge stop {task}`");
    }
    let (to, model) = forge_core::cloud::escalation(cfg, store, &t).map_err(|e| anyhow!(e))?;
    store.route_task(task, &to, &model)?;
    store.add_note(task, "you", "message", &format!("Sent to {model} on {to}."))?;
    store.set_task_status(task, TaskStatus::Queued)?;
    println!("Task {task} is queued for {model} on {to}.");
    Ok(())
}

pub fn spend(store: &Store, cfg: &ForgeConfig) -> Result<()> {
    let s = forge_core::cloud::summary(store, &cfg.cloud)?;
    println!("Cloud spend today:      ${:.2}", s.today_usd);
    println!(
        "Cloud spend this month: ${:.2} of ${:.2} ([cloud] monthly_usd)",
        s.month_usd, s.monthly_cap_usd
    );
    println!(
        "Most one task may spend: ${:.2} ([cloud] task_usd)",
        s.task_cap_usd
    );
    match &cfg.cloud.backend {
        Some(b) if cfg.cloud.escalate_after_handbacks > 0 => println!(
            "Tasks handed back {} times on this PC go to {} on {b}.",
            cfg.cloud.escalate_after_handbacks,
            cfg.cloud
                .model
                .as_deref()
                .unwrap_or(forge_core::cloud::DEFAULT_CLAUDE_MODEL)
        ),
        Some(b) => println!("Tasks only go to {b} when you run `forge escalate <task>`."),
        None => println!("No cloud backend is set, so nothing goes to the cloud. See [cloud] in `forge backends --example`."),
    }
    Ok(())
}

pub fn report(store: &Store, cfg: &ForgeConfig, hours: Option<i64>) -> Result<()> {
    let since = Utc::now() - Duration::hours(hours.unwrap_or(24).clamp(1, 24 * 31));
    let r = forge_core::report::gather(store, cfg, since)?;
    print!("{}", r.markdown());
    Ok(())
}

pub fn problems(store: &Store, all: bool, verbose: bool) -> Result<()> {
    let list = store.list_problems(if verbose { 20 } else { 50 }, all)?;
    if list.is_empty() {
        println!(
            "{}",
            if all {
                "No problems recorded."
            } else {
                "No new problems. `forge problems --all` shows earlier ones."
            }
        );
        return Ok(());
    }
    for p in &list {
        let when = p
            .last_at
            .with_timezone(&chrono::Local)
            .format("%a %e %b %H:%M");
        let times = if p.count > 1 {
            format!(" (×{})", p.count)
        } else {
            String::new()
        };
        let task = p.task_id.map(|t| format!(" task {t}")).unwrap_or_default();
        println!(
            "{:>4}  {when}  {:<7} {}{task}: {}{times}",
            p.id,
            p.level.as_str(),
            p.source,
            truncate(&p.summary, 100)
        );
        if verbose {
            if !p.detail.is_empty() && p.detail != p.summary {
                for line in p.detail.lines().take(40) {
                    println!("        {line}");
                }
            }
            if p.context != serde_json::json!({}) {
                println!("        context: {}", p.context);
            }
            println!();
        }
    }
    println!("\n`forge diagnostics --out forge-diagnostics.md` gathers these with settings and the log, with secrets and personal paths taken out.");
    Ok(())
}

pub fn diagnostics(
    store: &Store,
    cfg: &ForgeConfig,
    out: Option<std::path::PathBuf>,
) -> Result<()> {
    let env = crate::commands::env(cfg)?;
    let text = forge_core::problems::diagnostics(store, &env, serde_json::Value::Null)?;
    match out {
        Some(path) => {
            std::fs::write(&path, &text)?;
            println!(
                "Wrote {}. Secrets, your user name, home folder and email addresses are taken out; read it before sharing.",
                path.display()
            );
        }
        None => print!("{text}"),
    }
    Ok(())
}
