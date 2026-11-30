//! Commands added in Phase 3: planning epics, versioned prompts, cloud
//! escalation and spend, the morning report, and the failure log.

use anyhow::{anyhow, bail, Context, Result};
use chrono::{Duration, Utc};
use forge_core::backend::ForgeConfig;
use forge_core::store::{Store, TaskStatus};

use crate::{truncate, EpicCommand, PromptCommand};

#[allow(clippy::too_many_arguments)]
pub fn plan(
    store: &Store,
    cfg: &ForgeConfig,
    goal: &str,
    project: &str,
    spec: &str,
    backend: Option<&str>,
    model: Option<String>,
    review: bool,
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
        review,
    )?;
    println!(
        "Epic {} started. Planning is task {} in the queue.",
        epic.id, task.id
    );
    if review {
        println!("The background service writes the plan and checks it covers every requirement; approve it with `forge epic approve {}`.", epic.id);
    } else {
        println!("The background service writes the plan, checks it covers every requirement, runs the steps and checks the result.");
    }
    println!(
        "Follow it with `forge epic show {}` or in the Forge window.",
        epic.id
    );
    Ok(())
}

pub fn epic(store: &Store, cfg: &ForgeConfig, cmd: EpicCommand) -> Result<()> {
    match cmd {
        EpicCommand::Approve { id, answers } => {
            let tasks = forge_core::epics::approve(store, &cfg.roles, id, &answers, None)?;
            println!("Approved. {} steps are queued.", tasks.len());
        }
        EpicCommand::Replan { id, note } => {
            let epic = store
                .get_epic(id)?
                .ok_or_else(|| anyhow!("there is no epic {id}"))?;
            if epic.proposal.as_ref().is_some_and(|p| p.kind == "plan") {
                let t = forge_core::epics::ask_again(store, id, &note)?;
                println!("The plan will be written again (task {t}).");
            } else {
                let t = forge_core::epics::replan_now(store, &cfg.roles, id, &note)?;
                println!("Re-planning the rest of the work (task {}).", t.id);
            }
        }
        EpicCommand::Stop { id } => {
            let n = forge_core::epics::stop(store, id)?;
            println!("Stopped epic {id}; {n} steps cancelled.");
        }
        EpicCommand::Import {
            file,
            project,
            goal,
        } => {
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("reading {}", file.display()))?;
            let e =
                forge_core::tasks_md::import(store, &cfg.roles, &project, goal.as_deref(), &text)?;
            let steps = e.proposal.as_ref().map_or(0, |p| p.plan.tasks.len());
            println!(
                "Epic {}: {} ({steps} steps). Check it with `forge epic show {}` and start it with `forge epic approve {}`.",
                e.id, e.goal, e.id, e.id
            );
        }
        EpicCommand::Export { id, out } => {
            let md = forge_core::tasks_md::export(store, id)?;
            match out {
                Some(p) => {
                    std::fs::write(&p, md).with_context(|| format!("writing {}", p.display()))?;
                    println!("Wrote {}", p.display());
                }
                None => print!("{md}"),
            }
        }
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
            if let Some(p) = &c.epic.proposal {
                println!(
                    "\nA {} is waiting for you: {} steps. `forge epic approve {}` or `forge epic replan {} \"what to change\"`.",
                    if p.kind == "replan" { "re-plan" } else { "plan" },
                    p.plan.tasks.len(),
                    c.epic.id,
                    c.epic.id
                );
                for (i, q) in p.plan.questions.iter().enumerate() {
                    println!("  Q{}: {}  (assumed: {})", i + 1, q.q, q.assume);
                }
            }
            let log = store.epic_log(id)?;
            if !log.is_empty() {
                println!("\nLog:");
                for l in log.iter().rev().take(8).rev() {
                    println!("  {}  {}", l.at.format("%d %b %H:%M"), l.text);
                }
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
        PromptCommand::Trial {
            name,
            version,
            share,
            stop,
        } => {
            if stop {
                prompts::stop_trial(store, &name)?;
                println!("Test ended; every run uses the {name} prompt in use.");
            } else if let Some(v) = version {
                let t = prompts::start_trial(store, &name, v, share)?;
                println!(
                    "Testing {name} version {v} on {}% of runs. See how it goes with `forge prompt trial {name}`.",
                    t.share
                );
            } else {
                let now = prompts::current(store, &name)?;
                match prompts::trial(store, &name)? {
                    None => println!("No test running on {name}. Start one with `forge prompt trial {name} <version>`."),
                    Some(t) => {
                        let results = store.prompt_results(&name)?;
                        let of = |v: i64| {
                            results.iter().find(|r| r.version == v).cloned().unwrap_or(
                                forge_core::store::PromptResult {
                                    version: v,
                                    ..Default::default()
                                },
                            )
                        };
                        println!(
                            "Testing version {} on {}% of runs against version {}.\n{}",
                            t.version,
                            t.share,
                            now.version,
                            prompts::verdict(&of(now.version), &of(t.version))
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

pub fn escalate(store: &Store, cfg: &ForgeConfig, task: i64, to: Option<&str>) -> Result<()> {
    let t = store
        .get_task(task)?
        .ok_or_else(|| anyhow!("there is no task {task}"))?;
    if matches!(t.status, TaskStatus::Running | TaskStatus::Checking) {
        bail!("task {task} is running; stop it first with `forge stop {task}`");
    }
    let (to, model) =
        forge_core::cloud::escalation_to(cfg, store, &t, to).map_err(|e| anyhow!(e))?;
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

pub fn costs(store: &Store, cfg: &ForgeConfig, days: i64, task: Option<i64>) -> Result<()> {
    use forge_core::costs;
    let money = |v: Option<f64>| match v {
        Some(v) if v.abs() >= 1.0 => format!("{v:.2}"),
        Some(v) if v.abs() >= 0.01 => format!("{v:.3}"),
        Some(v) => format!("{v:.5}"),
        None => "-".into(),
    };
    if let Some(id) = task {
        let settings = costs::effective(store, &cfg.costs)?;
        let list = costs::runs(store, cfg, chrono::DateTime::<Utc>::MIN_UTC, Some(id))?;
        if list.is_empty() {
            println!("Task {id} has no finished runs.");
        }
        for r in list {
            println!(
                "run {:<5} {:<24} {:>9} in {:>8} out  {:>6.0} s  {}  {} {}",
                r.run_id,
                truncate(&r.model, 24),
                r.prompt_tokens,
                r.completion_tokens,
                r.model_seconds,
                r.energy_wh
                    .map(|w| format!("{w:.2} Wh"))
                    .unwrap_or_else(|| "power not measured".into()),
                settings.currency,
                money(r.cost)
            );
            for (m, c) in &r.would_cost {
                println!(
                    "          on {m}: {} {}",
                    settings.currency,
                    money(Some(*c))
                );
            }
        }
        return Ok(());
    }
    let r = costs::report(store, cfg, Utc::now() - Duration::days(days.clamp(1, 3650)))?;
    let cur = &r.settings.currency;
    println!(
        "The last {days} days. Electricity at {cur} {:.2} per kWh; cloud prices at {cur} {:.2} per US dollar.\n",
        r.settings.electricity_per_kwh, r.settings.per_usd
    );
    if r.total.runs == 0 {
        println!("No finished runs.");
        return Ok(());
    }
    println!(
        "{:<28} {:>5} {:>12} {:>11} {:>8} {:>10} {:>10}",
        "Model", "Runs", "Tokens in", "Tokens out", "Tok/s", "Energy", "Cost"
    );
    for m in r.models.iter().chain(std::iter::once(&r.total)) {
        println!(
            "{:<28} {:>5} {:>12} {:>11} {:>8} {:>10} {:>10}",
            truncate(&m.model, 28),
            m.runs,
            m.prompt_tokens,
            m.completion_tokens,
            m.tokens_per_second
                .map(|s| format!("{s:.1}"))
                .unwrap_or_else(|| "-".into()),
            format!("{:.1} Wh", m.energy_wh),
            money(Some(m.cost))
        );
    }
    println!();
    for (m, c) in &r.total.would_cost {
        println!(
            "On {m} the same tokens would cost {cur} {}; running here saved {cur} {}.",
            money(Some(*c)),
            money(r.saved.get(m).copied())
        );
    }
    if !r.unpriced.is_empty() {
        println!(
            "No price known for {}; add one under [cloud] prices.",
            r.unpriced.join(", ")
        );
    }
    println!("Only the GPU's power is counted, so the electricity cost is a floor.");
    Ok(())
}
