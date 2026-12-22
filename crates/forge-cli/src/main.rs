//! `forge`: the command-line front end for Forge.

mod commands;
mod memory_cmd;
mod models_cmd;
mod phase2;
mod phase3;
mod tool_cmd;
mod top;
mod update;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use forge_core::backend::{Backend, ForgeConfig};
use forge_core::config;
use forge_core::monitor::Monitor;
use forge_core::runner::{run_task, Outcome, RunOptions};
use forge_core::store::{NewTask, Store};

mod args;
mod show;
pub use args::*;
use show::*;

#[tokio::main]
async fn main() {
    // `forge --keep <folder>`: hold one of your shells while `forge serve`
    // runs the service (see keep.rs in forge-core).
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == forge_core::keep::ARG) {
        let dir = std::path::PathBuf::from(args.get(2).cloned().unwrap_or_default());
        std::process::exit(i32::from(forge_core::keep::run(&dir).is_err()));
    }
    if let Err(e) = real_main().await {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

#[allow(clippy::too_many_lines)] // the match over every command
async fn real_main() -> Result<()> {
    let cli = Cli::parse();
    let cfg = ForgeConfig::load(&config::config_path()?)?;
    let wanted = cli.backend.as_deref();

    match cli.command {
        Command::Status => {
            status(&Backend::connect(cfg.pick(wanted)?)?).await?;
            commands::daemon_summary(&cfg).await;
            Ok(())
        }
        Command::Models { action: Some(a) } => models_cmd::run(&cfg, wanted, a).await,
        Command::Models { action: None } => {
            let backend = Backend::connect(cfg.pick(wanted)?)?;
            models(&backend).await?;
            phase2::sync_models(&mut open_store()?, &backend).await
        }
        Command::CheckAsking { model } => {
            let env = commands::env(&cfg)?;
            let store = open_store()?;
            let backend = Backend::connect_with(cfg.pick(wanted)?, Some(&env.secrets))?;
            let Some(model) = model.or_else(|| cfg.default_model.clone()) else {
                anyhow::bail!("name a model with --model, or set default_model in forge.toml");
            };
            println!(
                "Checking {model} on {}: should it ask, or just answer?\n",
                backend.name()
            );
            let results = forge_core::clarify::check(&env, &store, &backend, &model).await?;
            for r in &results {
                let mark = if r.passed { "pass" } else { "FAIL" };
                let want = if r.should_ask {
                    "should ask"
                } else {
                    "should answer"
                };
                let got = match (&r.error, r.asked) {
                    (Some(e), _) => format!("error: {e}"),
                    (None, true) => format!("asked: {}", r.said),
                    (None, false) => format!("answered: {}", r.said.replace('\n', " ")),
                };
                println!("{mark}  {}  ({want})\n      {}", r.ask, truncate(&got, 150));
            }
            let passed = results.iter().filter(|r| r.passed).count();
            println!("\n{passed} of {} as expected.", results.len());
            Ok(())
        }
        Command::Backends { example } => {
            if example {
                print!("{EXAMPLE_CONFIG}");
                Ok(())
            } else {
                backends(&cfg).await
            }
        }
        Command::App => {
            let paths = forge_daemon::Paths::from_env()?;
            forge_daemon::desktop::open_window(&paths, &cfg).await?;
            println!("Opened the Forge window.");
            Ok(())
        }
        Command::Top => top::run(&cfg).await,
        Command::Tool { words, run, set } => {
            tool_cmd::run(&cfg, &open_store()?, &words, run, &set).await
        }
        Command::Update { check, now } => update::run(&cfg, check, now).await,
        Command::Memory(cmd) => memory_cmd::run(&open_store()?, &cfg, wanted, cmd).await,
        Command::Walkthrough { task, run, open } => {
            phase2::walkthrough(&open_store()?, task, run, open)
        }
        Command::Mockup { brief, project, on } => phase2::playbook(
            &open_store()?,
            &cfg,
            PlaybookCommand::Run {
                name: "mockup".into(),
                goal: brief,
                project,
                spec: String::new(),
                on,
            },
        ),
        Command::Image {
            prompt,
            template,
            count,
            seed,
            negative,
            out,
            templates,
        } => {
            phase2::image(
                &cfg,
                prompt,
                forge_core::images::ImageRequest {
                    prompt: String::new(),
                    negative: negative.unwrap_or_default(),
                    template,
                    seed,
                    count,
                },
                out,
                templates,
            )
            .await
        }
        Command::Agent(AgentCommand::Token) => {
            let token = forge_daemon::new_agent_token(&config::data_dir()?)?;
            println!("{token}\n");
            println!("This is shown once. On the main PC, save it as a secret (for example in Bitwarden's Forge folder as office-agent)");
            println!("and add to that PC's backend in forge.toml:\n  agent_url = \"http://<this-pc>.<tailnet>.ts.net:7172\"\n  agent_token = \"secret:office-agent\"");
            Ok(())
        }
        Command::Agent(AgentCommand::Serve { listen }) => {
            forge_daemon::serve_agent(&config::data_dir()?, &listen).await
        }
        Command::Plan {
            goal,
            project,
            spec,
            model,
            review,
        } => phase3::plan(
            &open_store()?,
            &cfg,
            &goal,
            &project,
            &spec,
            wanted,
            model,
            review,
        ),
        Command::Epic(cmd) => phase3::epic(&open_store()?, &cfg, cmd),
        Command::Prompt(cmd) => phase3::prompt(&open_store()?, cmd),
        Command::Escalate { task, to } => {
            phase3::escalate(&open_store()?, &cfg, task, to.as_deref())
        }
        Command::Spend => phase3::spend(&open_store()?, &cfg),
        Command::Backup { list } => memory_cmd::backup(&open_store()?, &cfg, list),
        Command::Report { hours } => phase3::report(&open_store()?, &cfg, hours),
        Command::Costs { days, task } => phase3::costs(&open_store()?, &cfg, days, task),
        Command::Problems { all, verbose } => phase3::problems(&open_store()?, all, verbose),
        Command::Diagnostics { out } => phase3::diagnostics(&open_store()?, &cfg, out),
        Command::Roles => phase2::roles(&cfg),
        Command::Playbook(cmd) => phase2::playbook(&open_store()?, &cfg, cmd),
        Command::Scores { kind } => phase2::scores(&open_store()?, kind.as_deref()),
        Command::Notify {
            message,
            title,
            done,
            failed,
            command,
        } => commands::notify(&cfg, message, title, done, failed, command).await,
        Command::Mcp => commands::mcp(&cfg).await,
        Command::Outside {
            state,
            tool,
            note,
            folder,
            session,
            stdin,
        } => commands::outside(&cfg, &state, &tool, note, folder, session, stdin).await,
        Command::Undo { task } => commands::undo(&cfg, task).await,
        Command::Sessions { days } => commands::sessions(&open_store()?, &cfg, days),
        Command::Rate { run, verdict, note } => {
            phase2::rate(&open_store()?, run, &verdict, note.as_deref())
        }
        Command::Route { task } => phase2::route(&mut open_store()?, &cfg, wanted, task).await,
        Command::Grade(cmd) => phase2::grade(&open_store()?, &config::db_path()?, &cfg, cmd).await,
        Command::Bakeoff {
            kind,
            models,
            tasks,
        } => phase2::bakeoff(&open_store()?, &cfg, &kind, &models, tasks),
        Command::Where => {
            println!("database  {}", config::db_path()?.display());
            let path = config::config_path()?;
            let note = if path.exists() {
                ""
            } else {
                "  (not created yet; defaults in use)"
            };
            println!("settings  {}{note}", path.display());
            println!("data      {}", config::data_dir()?.display());
            Ok(())
        }
        Command::Task(cmd) => {
            let store = open_store()?;
            match cmd {
                TaskCommand::Add {
                    title,
                    spec,
                    project,
                    kind,
                    model,
                    on,
                    profile,
                    review_with,
                    role,
                    attach,
                    queue,
                } => {
                    let mut role = role
                        .map(|r| forge_core::roles::find_role(&cfg.roles, &r).map(|r| r.name))
                        .transpose()?;
                    // "@tester check the importer" hands it to that role.
                    let mut title = title;
                    if role.is_none() {
                        if let Some((r, rest)) = forge_core::roles::mention(&cfg.roles, &title) {
                            role = Some(r);
                            if !rest.is_empty() {
                                title = rest;
                            }
                        }
                    }
                    if let Some(b) = &on {
                        cfg.pick(Some(b))?;
                    }
                    if let Some(p) = &profile {
                        forge_core::permissions::find_profile(&cfg.profiles, p)?;
                    }
                    if let (Some(r), Some(m)) = (&review_with, &model) {
                        if r == m {
                            bail!("the reviewer must be a different model from the task's model");
                        }
                    }
                    let t = store.add_task(&NewTask {
                        project,
                        title,
                        spec,
                        kind,
                        model,
                        backend: on,
                        profile,
                        reviewer: review_with,
                        queued: queue,
                        role,
                        ..Default::default()
                    })?;
                    for a in &attach {
                        commands::attach(&store, t.id, a)?;
                    }
                    println!("Added task {} to {}: {}", t.id, t.project, t.title);
                    if queue {
                        println!(
                            "Queued. `forge serve` runs it; `forge task show {}` follows it.",
                            t.id
                        );
                    }
                    Ok(())
                }
                TaskCommand::List { project, status } => {
                    commands::task_list(&store, project.as_deref(), status.as_deref())
                }
                TaskCommand::Show { id } => commands::task_show(&store, id),
            }
        }
        Command::Project(cmd) => {
            let store = open_store()?;
            match cmd {
                ProjectCommand::Set {
                    name,
                    root,
                    check,
                    priority,
                } => {
                    let root = root.map(|r| commands::local_path(&r)).transpose()?;
                    let priority = priority
                        .map(|p| {
                            forge_core::queue::parse_priority(&p)
                                .ok_or_else(|| anyhow::anyhow!("priority is high, normal or low"))
                        })
                        .transpose()?;
                    store.set_project(&name, root.as_deref(), check.as_deref())?;
                    let p = store.set_project_style(&name, None, priority, None)?;
                    println!(
                        "Project {}: folder {}, check {}, {} priority",
                        p.name,
                        p.root.as_deref().unwrap_or("(none)"),
                        p.check_cmd.as_deref().unwrap_or("(none)"),
                        forge_core::queue::priority_name(p.priority)
                    );
                    Ok(())
                }
                ProjectCommand::List => commands::project_list(&store),
                ProjectCommand::Branches { name, clean, all } => {
                    commands::project_branches(&store, &name, clean, all).await
                }
            }
        }
        Command::Run {
            id,
            model,
            resume,
            role,
        } => {
            let mut store = open_store()?;
            if let Some(r) = role {
                let r = forge_core::roles::find_role(&cfg.roles, &r)?;
                store.set_task_role(id, Some(&r.name))?;
            }
            let from = if resume {
                let last = store.list_runs(Some(id))?.into_iter().next();
                Some((
                    last.context("this task has no earlier run to resume")?.id,
                    None,
                ))
            } else {
                store
                    .get_task(id)?
                    .and_then(|t| t.resume_run)
                    .map(|r| (r, None))
            };
            run(&mut store, &cfg, wanted, id, &model, from, None).await
        }
        Command::Ask {
            prompt,
            project,
            profile,
            attach,
            model,
        } => {
            let mut store = open_store()?;
            let title: String = prompt
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(80)
                .collect();
            let spec = if title == prompt {
                String::new()
            } else {
                prompt.clone()
            };
            if let Some(p) = &profile {
                forge_core::permissions::find_profile(&cfg.profiles, p)?;
            }
            let t = store.add_task(&NewTask {
                project,
                title,
                spec,
                profile,
                ..Default::default()
            })?;
            for a in &attach {
                commands::attach(&store, t.id, a)?;
            }
            println!("Task {} created in {}.", t.id, t.project);
            run(&mut store, &cfg, wanted, t.id, &model, None, None).await
        }
        Command::Say {
            task,
            text,
            correction,
        } => commands::say(
            &open_store()?,
            task,
            if correction { "correction" } else { "message" },
            &text,
        ),
        Command::Answer { task, text } => commands::say(&open_store()?, task, "answer", &text),
        Command::Attach { task, what } => {
            let store = open_store()?;
            commands::attach(&store, task, &what)?;
            println!("Attached to task {task}.");
            Ok(())
        }
        Command::Events { run, full } => commands::events(&open_store()?, run, full),
        Command::Fork {
            run: from,
            at,
            say,
            model,
        } => {
            let mut store = open_store()?;
            let r = store
                .get_run(from)?
                .with_context(|| format!("no run {from}"))?;
            run(
                &mut store,
                &cfg,
                wanted,
                r.task_id,
                &model,
                Some((from, Some(at))),
                Some(say),
            )
            .await
        }
        Command::Done { task, result } => {
            let mut store = open_store()?;
            let t = store
                .get_task(task)?
                .with_context(|| format!("no task {task}"))?;
            let backend = t.backend.clone().unwrap_or_else(|| "you".into());
            forge_core::runner::complete_by_human(&mut store, task, &backend, &result)?;
            println!("Task {task} is done.");
            Ok(())
        }
        Command::Queue { task } => {
            let store = open_store()?;
            store
                .get_task(task)?
                .with_context(|| format!("no task {task}"))?;
            store.set_task_status(task, forge_core::store::TaskStatus::Queued)?;
            println!("Task {task} is queued.{}", commands::serve_hint(&cfg).await);
            Ok(())
        }
        Command::Stop { task } => {
            commands::api(
                &cfg,
                reqwest::Method::POST,
                &format!("/api/tasks/{task}/stop"),
                None,
            )
            .await?;
            println!("Stopped task {task}.");
            Ok(())
        }
        Command::Approvals { all } => commands::approvals(&open_store()?, all),
        Command::Approve { id, note } => commands::decide(&cfg, id, true, note).await,
        Command::Deny { id, note } => commands::decide(&cfg, id, false, note).await,
        Command::Serve => forge_daemon::serve(forge_daemon::Paths::from_env()?).await,
        Command::Rules(cmd) => commands::rules(&open_store()?, cmd),
        Command::Docs(cmd) => commands::docs(&cfg, &open_store()?, cmd).await,
        Command::Read {
            file,
            setup_speech,
            setup_ocr,
        } => commands::read(&cfg, &open_store()?, file, setup_speech, setup_ocr).await,
        Command::Devices(cmd) => commands::devices(&cfg, cmd).await,
        Command::Schedule(cmd) => commands::schedule(&open_store()?, &cfg, cmd),
        Command::Profiles => commands::profiles(&cfg),
        Command::Secrets(cmd) => commands::secrets(&cfg, cmd),
        Command::Runs { task, limit } => {
            let store = open_store()?;
            runs(&store, task, limit)
        }
    }
}

fn open_store() -> Result<Store> {
    Store::open(&config::db_path()?)
}

fn bar(used: u64, total: u64, width: usize) -> String {
    let filled = if total == 0 {
        0
    } else {
        ((used as f64 / total as f64) * width as f64).round() as usize
    }
    .min(width);
    format!("[{}{}]", "█".repeat(filled), "░".repeat(width - filled))
}

fn gb(mb: u64) -> String {
    format!("{:.1} GB", mb as f64 / 1024.0)
}

fn gb_bytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1024f64.powi(3))
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_are_clamped() {
        assert_eq!(bar(0, 0, 4), "[░░░░]");
        assert_eq!(bar(2, 4, 4), "[██░░]");
        assert_eq!(bar(9, 4, 4), "[████]");
    }

    #[test]
    fn truncates_on_char_boundaries() {
        assert_eq!(truncate("qwen3-coder:30b", 8), "qwen3-c…");
        assert_eq!(truncate("°C°C", 10), "°C°C");
    }

    #[test]
    fn the_example_config_is_valid() {
        let cfg = forge_core::ForgeConfig::parse(super::EXAMPLE_CONFIG).unwrap();
        assert_eq!(cfg.limits.max_running, 1);
        assert_eq!(cfg.limits.keep_worktrees_days, 7);
    }
}
