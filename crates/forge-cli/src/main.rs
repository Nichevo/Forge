//! `forge`: the command-line front end for Forge.

mod commands;
mod memory_cmd;
mod models_cmd;
mod phase2;
mod phase3;
mod top;
mod update;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use forge_core::backend::{Backend, ForgeConfig};
use forge_core::config;
use forge_core::monitor::Monitor;
use forge_core::runner::{run_task, Outcome, RunOptions};
use forge_core::store::{NewTask, Store};

#[derive(Parser)]
#[command(
    name = "forge",
    version,
    about = "Run local AI models on tasks, with tools, permissions and a record of everything they did"
)]
struct Cli {
    /// Which backend to use, by its name in forge.toml (see `forge backends`)
    #[arg(long, short, global = true, env = "FORGE_BACKEND")]
    backend: Option<String>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show this PC's GPU, VRAM and RAM, the models a backend has loaded, and the queue
    Status,
    /// List a backend's models, or manage models on every PC (see `forge models overview`)
    Models {
        #[command(subcommand)]
        action: Option<models_cmd::ModelsCmd>,
    },
    /// Check that a model asks for clarification when it should, and only then
    CheckAsking {
        /// Model to check; defaults to default_model
        #[arg(long)]
        model: Option<String>,
    },
    /// List the configured backends and whether each can be reached
    Backends {
        /// Print an example forge.toml instead
        #[arg(long)]
        example: bool,
    },
    /// Create, list and show tasks
    #[command(subcommand)]
    Task(TaskCommand),
    /// Set a project's folder and check command
    #[command(subcommand)]
    Project(ProjectCommand),
    /// Run a task now in this terminal; approvals are asked here
    Run {
        /// Task id (see `forge task list`)
        id: i64,
        #[command(flatten)]
        model: ModelArgs,
        /// Carry on from the task's last run instead of starting fresh
        #[arg(long)]
        resume: bool,
        /// Hand the task to this role first (see `forge roles`)
        #[arg(long)]
        role: Option<String>,
    },
    /// Create a task from a prompt and run it straight away
    Ask {
        /// What you want done
        prompt: String,
        /// Project to file the task under
        #[arg(long, short, default_value = "inbox")]
        project: String,
        /// Permission profile, e.g. research or coder (see `forge profiles`)
        #[arg(long)]
        profile: Option<String>,
        /// Files, folders or web links to share with the task
        #[arg(long = "attach", short = 'a')]
        attach: Vec<String>,
        #[command(flatten)]
        model: ModelArgs,
    },
    /// Add a message, correction or answer to a task's conversation
    Say {
        task: i64,
        text: String,
        /// This corrects the task: it overrides the task text
        #[arg(long)]
        correction: bool,
    },
    /// Answer a question a task asked; the task carries on
    Answer { task: i64, text: String },
    /// Share a file, folder or web link with a task
    Attach { task: i64, what: String },
    /// Show a run's event log: every message, tool call, decision and check
    Events {
        run: i64,
        /// Show full message text
        #[arg(long)]
        full: bool,
    },
    /// Rewind a run to one of its events and carry on from there with a correction
    Fork {
        run: i64,
        /// Event number to rewind to (see `forge events`)
        #[arg(long)]
        at: i64,
        /// What to do differently from that point
        #[arg(long)]
        say: String,
        #[command(flatten)]
        model: ModelArgs,
    },
    /// Mark a task assigned to you as done
    Done {
        task: i64,
        /// What you did or decided
        #[arg(default_value = "")]
        result: String,
    },
    /// Queue a task for the background service to run
    Queue { task: i64 },
    /// Stop a task the background service is running
    Stop { task: i64 },
    /// List actions waiting for your approval
    Approvals {
        /// Show decided ones too
        #[arg(long)]
        all: bool,
    },
    /// Allow a waiting action
    Approve {
        id: i64,
        #[arg(long)]
        note: Option<String>,
    },
    /// Refuse a waiting action
    Deny {
        id: i64,
        /// Tell the model why, or what to do instead
        #[arg(long)]
        note: Option<String>,
    },
    /// Run the background service (queue, schedules, approvals, API)
    Serve,
    /// Rules every task follows, for one project or all of them
    #[command(subcommand)]
    Rules(RulesCommand),
    /// Reference docs tasks can search, such as the Python guide
    #[command(subcommand)]
    Docs(DocsCommand),
    /// Read a file the way tasks do (Word, Excel, PDF, scans, pictures,
    /// recordings) and print its text and how it was read
    Read {
        file: Option<std::path::PathBuf>,
        /// Set up speech to text first: whisper.cpp and a Whisper model
        #[arg(long)]
        setup_speech: bool,
        /// Fetch Forge's OCR models now rather than on first use
        #[arg(long)]
        setup_ocr: bool,
    },
    /// Pair, list and revoke devices that can reach this PC's Forge
    #[command(subcommand)]
    Devices(DeviceCommand),
    /// Create tasks on a timetable
    #[command(subcommand)]
    Schedule(ScheduleCommand),
    /// List permission profiles and check them for rules that are too broad
    Profiles,
    /// Check the secrets Forge is set up to use (values are never shown)
    #[command(subcommand)]
    Secrets(SecretsCommand),
    /// List past runs, newest first
    Runs {
        /// Only runs of this task
        #[arg(long)]
        task: Option<i64>,
        /// How many to show
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Print where Forge keeps its database and settings
    Where,
    /// What Forge remembers: add, approve, search, export for Claude, tidy, serve to other tools
    #[command(subcommand)]
    Memory(memory_cmd::MemoryCommand),
    /// Show what a run did: the model, its steps, checks, pictures and answer
    Walkthrough {
        task: i64,
        /// A particular run (default: the latest)
        #[arg(long)]
        run: Option<i64>,
        /// Open it in your Markdown viewer or editor
        #[arg(long)]
        open: bool,
    },
    /// Have the Designer make a mockup for you to look at before anything is built
    Mockup {
        /// What to mock up, e.g. "A settings page with dark mode"
        brief: String,
        #[arg(long, short, default_value = "inbox")]
        project: String,
        #[arg(long = "on")]
        on: Option<String>,
    },
    /// Make pictures with ComfyUI
    Image {
        /// What the picture shows; leave out with --templates
        prompt: Option<String>,
        /// concept, icon, sketch or one of your own
        #[arg(long, short, default_value = "concept")]
        template: String,
        /// How many variations (1 to 4)
        #[arg(long, short = 'n', default_value_t = 1)]
        count: u32,
        /// Reuse a seed to make a variation of an earlier image
        #[arg(long)]
        seed: Option<u64>,
        /// What to avoid
        #[arg(long)]
        negative: Option<String>,
        /// Folder to save in (default: images in the data folder)
        #[arg(long, short)]
        out: Option<String>,
        /// List the templates instead
        #[arg(long)]
        templates: bool,
    },
    /// Run on a second PC to report its GPU to the main PC
    #[command(subcommand)]
    Agent(AgentCommand),
    /// The roles a task can be handed to
    Roles,
    /// Run a saved process of roles, e.g. new-feature or bug-fix
    #[command(subcommand)]
    Playbook(PlaybookCommand),
    /// How each model has done on each kind of work
    Scores {
        /// Only this kind or role
        #[arg(long)]
        kind: Option<String>,
    },
    /// Send yourself a notification (tray, window and phone), or run a
    /// command and get one when it ends: `forge notify -- cargo build`
    Notify {
        /// What to say; with a command, it replaces the usual "finished" line
        message: Option<String>,
        #[arg(long)]
        title: Option<String>,
        /// Mark it as a success or a failure (with a command, its exit code decides)
        #[arg(long, conflicts_with = "failed")]
        done: bool,
        #[arg(long)]
        failed: bool,
        /// The command to run, after `--`
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Undo what a task changed in a folder without git (Forge kept copies)
    Undo { task: i64 },
    /// Serve Forge to Claude Code and other MCP clients over stdin/stdout,
    /// so they can hand it jobs: `claude mcp add forge -- forge mcp`
    Mcp,
    /// Your Claude Code and Codex sessions on this PC, and what they would
    /// cost at API prices
    Sessions {
        /// How many days back
        #[arg(long, default_value_t = 7)]
        days: i64,
    },
    /// Rate a run's result; ratings count in the scorecards
    Rate {
        run: i64,
        /// up or down
        verdict: String,
        #[arg(long)]
        note: Option<String>,
    },
    /// Show which model the router would pick for a task, and why
    Route { task: i64 },
    /// Score answers with a review model, and compare models by score, cost and speed
    #[command(subcommand)]
    Grade(GradeCommand),
    /// Run the same past tasks on several models to compare them
    Bakeoff {
        /// Kind or role of past tasks to use, e.g. code-edit
        #[arg(long)]
        kind: String,
        /// Models to compare, comma separated
        #[arg(long, value_delimiter = ',')]
        models: Vec<String>,
        /// How many recent finished tasks of that kind to use
        #[arg(long, default_value_t = 3)]
        tasks: usize,
    },
    /// Split a big goal into an epic of tasks; the background service plans and runs it
    Plan {
        /// What you want done, e.g. "A settings page with dark mode"
        goal: String,
        #[arg(long, short, default_value = "inbox")]
        project: String,
        /// More detail: constraints, what done looks like
        #[arg(long, default_value = "")]
        spec: String,
        /// Model that writes the plan; the router picks if unset
        #[arg(long)]
        model: Option<String>,
        /// Wait for you to approve the plan (`forge epic approve`) first
        #[arg(long)]
        review: bool,
    },
    /// Epics and which of their requirements are met
    #[command(subcommand)]
    Epic(EpicCommand),
    /// Forge's prompts to models, with every version kept
    #[command(subcommand)]
    Prompt(PromptCommand),
    /// Send a task to the cloud model now, within the spend caps
    Escalate {
        task: i64,
        /// Cloud backend to send it to, e.g. gemini; defaults to [cloud] backend
        #[arg(long)]
        to: Option<String>,
    },
    /// What cloud models have cost, against the caps
    Spend,
    /// Back up the database, settings and memory now (`--list` shows them)
    Backup {
        #[arg(long)]
        list: bool,
    },
    /// The morning report: what happened, what waits for you, epics and cost
    Report {
        /// Cover the last this many hours (default: since the last report, or a day)
        #[arg(long)]
        hours: Option<i64>,
    },
    /// Tokens, speed and cost per model, and what the cloud would have charged
    Costs {
        /// Cover the last this many days
        #[arg(long, default_value_t = 30)]
        days: i64,
        /// Show each run of one task instead
        #[arg(long)]
        task: Option<i64>,
    },
    /// Recent failures, with their causes and what was going on at the time
    Problems {
        /// Include problems already seen
        #[arg(long)]
        all: bool,
        /// Show the chain of causes and context for each
        #[arg(long, short)]
        verbose: bool,
    },
    /// Gather everything useful for working out a problem, with secrets,
    /// your user name and home folder taken out
    Diagnostics {
        /// Write it to this file instead of the screen
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
    /// Open the Forge window (starts the background service if needed)
    App,
    /// Live dashboard: GPUs, running tasks, approvals, scores
    Top,
    /// Install the latest version of Forge from its releases
    Update {
        /// Only say whether a newer version is out
        #[arg(long)]
        check: bool,
        /// Stop running tasks to update now; they run again afterwards
        #[arg(long)]
        now: bool,
    },
}

#[derive(Subcommand)]
enum TaskCommand {
    /// Add a task
    Add {
        /// Short title
        title: String,
        /// Longer description of what to do
        #[arg(long, default_value = "")]
        spec: String,
        #[arg(long, short, default_value = "inbox")]
        project: String,
        /// Kind of task, e.g. code-edit, plan, summarise, docs, research
        #[arg(long)]
        kind: Option<String>,
        /// Pin this task to a model
        #[arg(long, short)]
        model: Option<String>,
        /// Pin this task to a backend (a name from forge.toml; `you` for yourself)
        #[arg(long = "on")]
        on: Option<String>,
        /// Permission profile (see `forge profiles`)
        #[arg(long)]
        profile: Option<String>,
        /// Have this (different) model review the result against the spec
        #[arg(long = "review-with")]
        review_with: Option<String>,
        /// Hand the task to a role, e.g. researcher or tester (see `forge roles`)
        #[arg(long)]
        role: Option<String>,
        /// Files, folders or web links to share with the task
        #[arg(long = "attach", short = 'a')]
        attach: Vec<String>,
        /// Queue it for the background service straight away
        #[arg(long)]
        queue: bool,
    },
    /// List tasks
    List {
        #[arg(long, short)]
        project: Option<String>,
        /// Only tasks with this status, e.g. waiting
        #[arg(long)]
        status: Option<String>,
    },
    /// Show one task, its conversation and its runs
    Show { id: i64 },
}

#[derive(Subcommand)]
enum AgentCommand {
    /// Make the token the main PC uses (shown once; the old one stops working)
    Token,
    /// Report this PC's GPU until stopped
    Serve {
        /// This PC (127.0.0.1) or its Tailscale address
        #[arg(long, default_value = "127.0.0.1:7172")]
        listen: String,
    },
}

#[derive(Subcommand)]
pub enum GradeCommand {
    /// Score a task's latest answer now
    Task {
        id: i64,
        /// Review model to use instead of the one in Settings
        #[arg(long)]
        model: Option<String>,
        /// Backend the review model runs on
        #[arg(long)]
        on: Option<String>,
    },
    /// Each model's average score, time and cost per answer
    Compare {
        #[arg(long, default_value_t = 30)]
        days: i64,
        /// Only this kind of work, e.g. coding
        #[arg(long)]
        kind: Option<String>,
    },
    /// Queue unscored past answers for the background service to score
    Past {
        #[arg(long, default_value_t = 30)]
        days: i64,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Choose the review model (and a second choice for its own answers)
    Use {
        model: String,
        #[arg(long)]
        on: Option<String>,
        #[arg(long)]
        second: Option<String>,
        #[arg(long)]
        second_on: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum PlaybookCommand {
    /// List playbooks and their steps
    List,
    /// Start a playbook: one task per step, each waiting for the one before
    Run {
        /// Playbook name, e.g. new-feature
        name: String,
        /// What it is for, e.g. "Add a dark mode"
        goal: String,
        #[arg(long, short, default_value = "inbox")]
        project: String,
        /// More detail for every step
        #[arg(long, default_value = "")]
        spec: String,
        /// Backend for the model steps
        #[arg(long = "on")]
        on: Option<String>,
    },
    /// Show the steps of a playbook run and where each is
    Show { batch: String },
}

#[derive(Subcommand)]
pub enum EpicCommand {
    /// List epics
    List,
    /// Show an epic's requirements and tasks
    Show { id: i64 },
    /// Approve the plan waiting on an epic
    Approve {
        id: i64,
        /// Your answer to each of the planner's questions, in order
        #[arg(long = "answer")]
        answers: Vec<String>,
    },
    /// Have the waiting plan written again, or re-plan the rest now
    Replan {
        id: i64,
        /// What to change
        #[arg(default_value = "")]
        note: String,
    },
    /// Stop an epic: nothing more of it starts
    Stop { id: i64 },
    /// Make an epic from a TASKS.md (a checklist of steps); its plan waits
    /// for your approval
    Import {
        file: std::path::PathBuf,
        #[arg(long, default_value = "inbox")]
        project: String,
        /// The epic's goal (default: the file's `# title`)
        #[arg(long)]
        goal: Option<String>,
    },
    /// Write an epic out as a TASKS.md
    Export {
        id: i64,
        /// Write to this file instead of the screen
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
}

#[derive(Subcommand)]
pub enum PromptCommand {
    /// List the prompts and the version in use
    List,
    /// Show a prompt (the version in use, or an older one)
    Show {
        name: String,
        #[arg(long)]
        version: Option<i64>,
    },
    /// Save a new version of a prompt from a text file
    Set {
        name: String,
        file: std::path::PathBuf,
        /// Why it changed
        #[arg(long, default_value = "")]
        note: String,
    },
    /// Go back to an earlier version (0 is Forge's own text)
    Restore { name: String, version: i64 },
    /// Test another version against the one in use on a share of runs, or
    /// see how the test is going
    Trial {
        name: String,
        /// The version to test (0 is Forge's own text); leave out to see
        /// how the test is going
        version: Option<i64>,
        /// Percent of runs that use it
        #[arg(long, default_value_t = 50)]
        share: u32,
        /// End the test; every run uses the version in use again
        #[arg(long)]
        stop: bool,
    },
}

#[derive(Subcommand)]
enum ProjectCommand {
    /// Set where a project's files are and how to check its work
    Set {
        name: String,
        /// Folder (usually a git repository) the project's tasks work in
        #[arg(long)]
        root: Option<String>,
        /// Command that checks a task's work, e.g. "cargo test"
        #[arg(long)]
        check: Option<String>,
        /// Which project's work starts first: high, normal or low
        #[arg(long)]
        priority: Option<String>,
    },
    /// List projects
    List,
    /// List Forge's task branches in a project, and delete old ones
    Branches {
        name: String,
        /// Delete the merged branches whose task is finished
        #[arg(long)]
        clean: bool,
        /// With --clean: also delete unmerged branches of finished tasks
        #[arg(long, requires = "clean")]
        all: bool,
    },
}

#[derive(Subcommand)]
enum DocsCommand {
    /// List doc packs, what each is used for, and the ready-made ones
    List,
    /// Add a pack from folders, files or links, and build it
    Add {
        /// The pack's name, e.g. "Our API notes"
        name: String,
        /// Folders, files or web links
        #[arg(required = true)]
        sources: Vec<String>,
        /// For a link: fetch the pages under it too, not just the one page
        #[arg(long)]
        site: bool,
        /// Most pages to fetch from a site
        #[arg(long)]
        pages: Option<usize>,
        #[arg(long, default_value = "")]
        description: String,
    },
    /// Add a ready-made pack (python, python-tutorial, pandas, numpy) and build it
    Get { slug: String },
    /// Build a pack again, e.g. after its folder changed
    Build { slug: String },
    /// Choose the work a pack is used for (replaces what was set)
    Use {
        slug: String,
        /// Every task
        #[arg(long)]
        all: bool,
        #[arg(long = "project")]
        projects: Vec<String>,
        #[arg(long = "role")]
        roles: Vec<String>,
    },
    /// Search packs as a task would
    Search {
        query: String,
        #[arg(long)]
        pack: Option<String>,
    },
    /// Remove a pack and its index
    Remove { slug: String },
}

#[derive(Subcommand)]
enum RulesCommand {
    /// List the rules
    List,
    /// Add a rule, for one project or (without --project) all of them
    Add {
        text: String,
        #[arg(long)]
        project: Option<String>,
    },
    /// Remove a rule
    Remove {
        text: String,
        #[arg(long)]
        project: Option<String>,
    },
}

#[derive(Subcommand)]
enum DeviceCommand {
    /// List paired devices
    List,
    /// Pair a new device; its token is shown once
    Pair { name: String },
    /// Stop a device from reaching Forge
    Revoke { name: String },
    /// Make a key that opens only /metrics, for Prometheus (shown once)
    MetricsKey { name: String },
}

#[derive(Subcommand)]
enum ScheduleCommand {
    /// Add a schedule
    Add {
        /// A name for the schedule
        name: String,
        /// When: plain words such as "every weekday at 7am", or cron form
        /// (minute hour day month weekday). "0 2 * * *" is 2am daily
        #[arg(long)]
        cron: String,
        /// Title of the task each run creates
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "")]
        spec: String,
        #[arg(long, short, default_value = "inbox")]
        project: String,
        #[arg(long)]
        profile: Option<String>,
        #[arg(long, short)]
        model: Option<String>,
        #[arg(long = "on")]
        on: Option<String>,
    },
    /// List schedules and when each runs next
    List,
    /// Pause a schedule
    Pause { name: String },
    /// Resume a paused schedule
    Resume { name: String },
    /// Delete a schedule
    Remove { name: String },
}

#[derive(Subcommand)]
enum SecretsCommand {
    /// List the secrets referenced in forge.toml and whether each can be found
    List,
    /// Look one secret up and say where it was found
    Test { name: String },
    /// Save a secret in Windows Credential Manager on this PC
    Set { name: String },
    /// Forget cached values (memory and Windows Credential Manager)
    Forget,
}

#[derive(clap::Args)]
struct ModelArgs {
    /// Model to use (default: the task's model, then default_model, then FORGE_MODEL)
    #[arg(long, short)]
    model: Option<String>,
    /// Context window in tokens, e.g. 32768
    #[arg(long)]
    ctx: Option<u32>,
}

#[tokio::main]
async fn main() {
    if let Err(e) = real_main().await {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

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

async fn status(backend: &Backend) -> Result<()> {
    let mut monitor = Monitor::new();
    let gpus = monitor.gpus();
    if gpus.is_empty() {
        let why = monitor
            .gpu_unavailable_reason()
            .unwrap_or("no NVIDIA GPU found");
        println!("GPU    not available ({why})");
    }
    for g in &gpus {
        println!("GPU {}  {}", g.index, g.name);
        println!(
            "  VRAM   {} {} / {}",
            bar(g.vram_used_mb, g.vram_total_mb, 24),
            gb(g.vram_used_mb),
            gb(g.vram_total_mb)
        );
        let mut extra = Vec::new();
        if let Some(u) = g.util_percent {
            extra.push(format!("busy {u}%"));
        }
        if let Some(t) = g.temperature_c {
            extra.push(format!("{t}°C"));
        }
        if let Some(p) = g.power_w {
            extra.push(format!("{p:.0} W"));
        }
        if !extra.is_empty() {
            println!("  {}", extra.join("   "));
        }
    }
    // Give the CPU reading a moment so it is not zero.
    std::thread::sleep(std::time::Duration::from_millis(250));
    let sys = monitor.system();
    println!(
        "RAM      {} {} / {}   CPU {:.0}%",
        bar(sys.ram_used_mb, sys.ram_total_mb, 24),
        gb(sys.ram_used_mb),
        gb(sys.ram_total_mb),
        sys.cpu_percent
    );

    println!();
    let label = format!("Backend {} ({})", backend.name(), backend.url());
    match backend.loaded_models().await {
        Ok(None) => match backend.list_models().await {
            Ok(ms) => println!(
                "{label}: reachable, {} available (this kind of server doesn't report what is loaded)",
                plural(ms.len(), "model")
            ),
            Err(e) => println!("{label}: {e}. Is it running?"),
        },
        Ok(Some(models)) if models.is_empty() => {
            println!("{label}: running, no models loaded")
        }
        Ok(Some(models)) => {
            println!("{label}: {} loaded", plural(models.len(), "model"));
            for m in models {
                let place = if m.is_spilled() {
                    format!(
                        "{:.0}% GPU, {} spilled to RAM (slow)",
                        m.gpu_fraction() * 100.0,
                        gb_bytes(m.size - m.size_vram)
                    )
                } else {
                    "100% GPU".to_string()
                };
                let ctx = m
                    .context_length
                    .map(|c| format!("  ctx {c}"))
                    .unwrap_or_default();
                println!("  {:<28} {:>9}  {place}{ctx}", m.name, gb_bytes(m.size));
            }
        }
        Err(e) => println!("{label}: {e}. Is it running?"),
    }
    Ok(())
}

async fn models(backend: &Backend) -> Result<()> {
    let mut models = backend.list_models().await?;
    if models.is_empty() {
        println!("No models on backend {}.", backend.name());
        return Ok(());
    }
    models.sort_by(|a, b| a.name.cmp(&b.name));
    println!(
        "{:<34} {:>9}  {:<8} {:<8}",
        "MODEL", "SIZE", "PARAMS", "QUANT"
    );
    for m in models {
        println!(
            "{:<34} {:>9}  {:<8} {:<8}",
            m.name,
            m.size_bytes.map(gb_bytes).unwrap_or_else(|| "-".into()),
            m.parameter_size.unwrap_or_default(),
            m.quantization.unwrap_or_default()
        );
    }
    Ok(())
}

const EXAMPLE_CONFIG: &str = r#"# forge.toml: the places Forge can send work.
# Run `forge where` to see where this file lives.

default_backend = "main-pc"

# Ollama on this PC.
[[backends]]
name = "main-pc"
kind = "ollama"
url = "http://127.0.0.1:11434"
vram_gb = 32
note = "RTX 5090"

# Ollama on a second PC. On that PC, set OLLAMA_HOST=0.0.0.0 so it listens on the network.
[[backends]]
name = "office-pc"
kind = "ollama"
url = "http://192.168.1.50:11434"
vram_gb = 8
note = "RTX 2080"
# Run `forge agent serve` on that PC to report its GPU here (see `forge agent token`).
# agent_url = "http://office-pc.your-tailnet.ts.net:7172"
# agent_token = "secret:office-agent"

# Let both PCs work at once: a task that names no backend goes to the
# first of these with room and a model for it. Off by default.
# [placement]
# auto = true
# workers = ["main-pc", "office-pc"]

# Any OpenAI-compatible server: llama.cpp, LM Studio, vLLM, LocalAI.
[[backends]]
name = "lmstudio"
kind = "openai"
url = "http://127.0.0.1:1234/v1"

# Claude, through Anthropic's own API. The key is a secret reference:
# Forge looks it up in Bitwarden (item "anthropic" in your "Forge" folder)
# or Windows Credential Manager. Keys are never stored in this file.
[[backends]]
name = "claude"
kind = "anthropic"
api_key = "secret:anthropic"
cloud = true
effort = "high"             # low, medium, high, xhigh or max

# Gemini, through Google's OpenAI-compatible endpoint. Forge knows the
# current Gemini prices, so the spend caps count it. Uses gemini-3.5-flash
# unless a task names a model; send a task here with its "Send to gemini"
# button or `forge escalate <task> --to gemini`.
[[backends]]
name = "gemini"
kind = "openai"
url = "https://generativelanguage.googleapis.com/v1beta/openai"
api_key = "secret:gemini"
cloud = true

# You are always a backend too, named "you": `forge task add ... --on you`.

# Model used when a task does not name one.
# default_model = "qwen3:30b"

# Profile used when a task does not name one (see `forge profiles`).
# default_profile = "chat"

# Your time zone, for the date and time models are given. Unset: the one
# Windows is set to.
# timezone = "Pacific/Auckland"

[search]
provider = "brave"
api_key = "secret:brave"

[secrets]
bitwarden = true            # read keys with the `bw` CLI (run `bw unlock`, set BW_SESSION)
bitwarden_folder = "Forge"  # only items in this folder are read
secrets_manager = false     # Bitwarden Secrets Manager via `bws` (BWS_ACCESS_TOKEN)
cache = true                # keep fetched keys in Windows Credential Manager

[daemon]
listen = "127.0.0.1:7171"   # share with your devices: `tailscale serve 7171`
# ntfy_url = "https://ntfy.sh/your-secret-topic"

[limits]                    # so Forge never overloads this PC; the window's This PC page shows them
max_running = 1             # tasks running at once
vram_reserve_mb = 1024      # VRAM always left free for Windows and other apps
allow_cpu_offload = false   # a model too big for VRAM waits instead of spilling into RAM
min_free_ram_mb = 4096      # start no task when less RAM than this is free
max_cpu_percent = 90        # or when the CPU is busier than this
max_gpu_temp_c = 83         # or when the GPU is hotter than this
min_free_disk_mb = 5120     # or when the data folder's disk has less free
max_task_minutes = 60       # stop a task that works longer (waiting for you does not count)
max_web_mb_per_task = 200   # most a task may download
min_schedule_minutes = 5    # schedules never fire more often
max_log_mb = 10             # start the service log afresh past this size
keep_worktrees_days = 7     # remove finished tasks' worktree folders after this (branches stay)
step_aside = true           # pause for full-screen games and apps, and for busy programs
# step_aside_for = ["Resolve.exe"]  # always pause while these run (also in the window)
max_other_cpu_percent = 60  # pause while other programs use more of the CPU than this
max_other_vram_mb = 4096    # or hold more VRAM than this
max_other_gpu_percent = 50  # or keep the GPU busier than this while Forge is not using it
unload_when_stepping_aside = true  # free the VRAM of Forge's models while it waits
lower_model_priority = true # run the model server at below-normal priority
step_aside_on_battery = true  # on a laptop, wait for mains power
away_minutes = 10           # "When I'm away" tasks start after this long without keyboard or mouse

[cloud]                     # paid models: off until you name a backend
# backend = "claude"        # where tasks go after repeated hand-backs, or with `forge escalate`
# model = "claude-opus-5-5" # the default on a Claude backend
escalate_after_handbacks = 2  # 0: only when you ask
monthly_usd = 20            # no cloud run starts, and running ones stop, past this each month
task_usd = 2                # or past this for one task
# [[cloud.prices]]          # for models Forge does not know, per million tokens
# model = "gemini-x"
# input_per_mtok = 1.25
# output_per_mtok = 10

[report]
cron = "0 7 * * *"          # the morning report, local time; "" turns it off

[costs]                     # what runs cost; the window's Settings page can change these
electricity_per_kwh = 0.30  # in your currency
currency = "USD"            # e.g. "NZD"
per_usd = 1.0               # how much of your currency one US dollar buys
compare = ["claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"]  # cloud models to price every run against

[sessions]                  # your Claude Code and Codex sessions, on the Models page and in `forge sessions`
# claude_dirs = ['\\wsl.localhost\Ubuntu\home\you\.claude']  # more places, e.g. inside WSL
# codex_dirs = []
# off = true                # leave them out

[models]                    # managing the models on each PC (the Models page)
trials = true               # try new models overnight on a few past tasks
trial_hours = "1-6"         # local hours; "22-5" runs over midnight
unused_days = 30            # suggest removing a model unused this long
context = 16384             # context window for local runs, in tokens; counted in the GPU fit

[sandbox]                   # Python in Docker; the Containers page can change most of this
enabled = true
default_profile = "python"  # or "data", or one of yours
idle_minutes = 10           # stop the shared container after this long unused
cpus = 2.0
memory_mb = 4096
timeout_seconds = 120       # per run of a model's code

# A container profile of your own:
# [[sandbox.profiles]]
# name = "web"
# packages = ["requests", "beautifulsoup4"]   # installed when the image is built; containers have no internet

[update]
check = true                # the service looks once a day and tells you; it never installs by itself
# repo = "owner/name"       # only needed for a copy you built yourself

[router]
enabled = true              # pick models from their measured results (`forge scores`)
explore = 0.2               # share of runs that try a well-regarded runner-up
prefer_loaded_within = 0.05 # take a model already in memory if it scores this close

[memory]
# dir = "D:/private/forge-memory"   # anywhere private; never inside a project folder
approve_tool_writes = true  # facts added by models wait for `forge memory approve`
tidy_cron = "0 3 * * 0"     # a local model tidies and summarises the memory weekly ("" = off)
recall = 6                  # facts put in each task's prompt

[images]
url = "http://127.0.0.1:8188"           # ComfyUI
checkpoint = "sd_xl_base_1.0.safetensors"
free_gpu = true             # unload Ollama models before making images

# A role of your own (see `forge roles` for the built-in ones):
# [[roles]]
# name = "translator"
# description = "Translates documents"
# method = "Read the file, translate it, keep the formatting."
# profile = "writer"
# output = ["Translation", "Notes"]

# A playbook: roles in order; `you` waits for your sign-off.
# [[playbooks]]
# name = "translate"
# steps = [
#   { role = "translator", title = "Translate {goal}" },
#   { role = "you", title = "Check the translation of {goal}" },
# ]

# A profile of your own:
# [[profiles]]
# name = "notes"
# read_files = "allow"
# write_files = "allow"
# folders = ["~/Documents/notes"]
"#;

async fn backends(cfg: &ForgeConfig) -> Result<()> {
    let default = cfg.pick(None)?.name.clone();
    println!(
        "{:<14} {:<7} {:<34} {:>6}  STATUS",
        "NAME", "KIND", "URL", "VRAM"
    );
    for b in &cfg.backends {
        if b.kind == forge_core::backend::BackendKind::Human {
            println!(
                "{:<14} {:<7} {:<34} {:>6}  tasks wait in your list",
                b.name, "human", "-", "-"
            );
            continue;
        }
        let state = match Backend::connect(b)?.list_models().await {
            Ok(ms) => format!("ok, {}", plural(ms.len(), "model")),
            Err(_) => "not reachable".to_string(),
        };
        let mut tags = Vec::new();
        if b.name == default {
            tags.push("default");
        }
        if b.cloud {
            tags.push("cloud");
        }
        let tags = if tags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", tags.join(", "))
        };
        println!(
            "{:<14} {:<7} {:<34} {:>6}  {state}{tags}{}",
            truncate(&b.name, 14),
            b.kind.as_str(),
            truncate(&b.url, 34),
            b.vram_gb
                .map(|v| format!("{v:.0} GB"))
                .unwrap_or_else(|| "-".into()),
            b.note
                .as_deref()
                .map(|n| format!("  {n}"))
                .unwrap_or_default()
        );
    }
    if !config::config_path()?.exists() {
        println!("\nNo forge.toml yet, so only the local Ollama is set up.");
        println!(
            "See `forge backends --example` for adding a second PC, LM Studio or a cloud API."
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run(
    store: &mut Store,
    cfg: &ForgeConfig,
    wanted_backend: Option<&str>,
    id: i64,
    args: &ModelArgs,
    resume_from: Option<(i64, Option<i64>)>,
    correction: Option<String>,
) -> Result<()> {
    let task = store
        .get_task(id)?
        .with_context(|| format!("no task with id {id}"))?;
    // The task's own pin wins, then --backend, then the default.
    let backend_cfg = cfg.pick(task.backend.as_deref().or(wanted_backend))?;
    let env = commands::env(cfg)?;
    let backend = Backend::connect_with(backend_cfg, Some(&env.secrets))?;
    if backend.is_human() {
        bail!("task {id} is assigned to you; mark it done with `forge done {id} \"what you did\"`");
    }
    let env = commands::env(cfg)?;
    let (model, why) = match args.model.as_deref().filter(|m| !m.trim().is_empty()) {
        Some(m) if task.model.is_none() => (m.to_string(), "given with --model".to_string()),
        _ => match forge_core::router::pick_model(store, &env, &backend, &task).await? {
            Some(c) => (c.model, c.why),
            None => {
                let hint = match backend.list_models().await {
                    Ok(ms) if !ms.is_empty() => {
                        let names: Vec<_> = ms.iter().take(6).map(|m| m.name.as_str()).collect();
                        format!(" Available on {}: {}", backend.name(), names.join(", "))
                    }
                    _ => String::new(),
                };
                bail!("no model chosen. Pass --model, pin one on the task, or set default_model in forge.toml.{hint}");
            }
        },
    };

    let mut opts = RunOptions::new(&model);
    opts.why_model = Some(why.clone());
    opts.num_ctx = args.ctx;
    opts.resume_from = resume_from;
    opts.correction = correction;
    let profile = env.profile_for(&task)?;
    eprintln!(
        "Running task {} on {model} via {} (profile: {}{})...\n  model: {why}\n",
        task.id,
        backend.name(),
        profile.name,
        task.role
            .as_deref()
            .map(|r| format!(", role: {r}"))
            .unwrap_or_default()
    );
    store.set_task_resume(task.id, None)?;
    let mut hooks = commands::TerminalHooks::new();
    let report = run_task(store, &env, &backend, task.id, &opts, &mut hooks).await?;
    println!();

    let mut parts = vec![format!("Run {} stored", report.run_id)];
    if report.steps > 1 {
        parts.push(format!("{} turns", report.steps));
    }
    if let Some(s) = &report.stats {
        parts.push(format!("{} tokens", s.completion_tokens));
        if let Some(tps) = s.tokens_per_second() {
            parts.push(format!("{tps:.1} tok/s"));
        }
        if s.load_ns > 500_000_000 {
            parts.push(format!("load {:.1} s", s.load_ns as f64 / 1e9));
        }
    }
    if let Some(v) = report.resources.peak_vram_mb {
        parts.push(format!("peak VRAM {}", gb(v)));
    }
    if report.resources.samples > 0 {
        parts.push(format!("peak RAM {}", gb(report.resources.peak_ram_mb)));
    }
    eprintln!("\n{}.", parts.join(" · "));
    if let Some(c) = &report.check {
        eprintln!(
            "Check `{}`: {}",
            c.command,
            if c.passed { "passed" } else { "failed" }
        );
    }
    if let Some(v) = &report.review {
        eprintln!(
            "Review: {}",
            if v.accept { "accepted" } else { "handed back" }
        );
    }
    if let Some(g) = &report.git {
        eprintln!("Git: {g}");
    }
    if report.walkthrough.is_some() {
        eprintln!("Walkthrough: forge walkthrough {} --open", task.id);
    }
    match report.outcome {
        Outcome::Done => Ok(()),
        Outcome::Waiting(why) => {
            store.set_task_resume(task.id, Some(report.run_id))?;
            eprintln!("Task {} is waiting for you: {why}", task.id);
            eprintln!(
                "Answer with `forge answer {} \"...\"`, then `forge run {}` to carry on.",
                task.id, task.id
            );
            Ok(())
        }
        Outcome::Split(why) => {
            eprintln!(
                "Task {} was {why}. `forge serve` runs them, then this one again.",
                task.id
            );
            Ok(())
        }
        Outcome::HandedBack(why) => {
            eprintln!("Handed back: {why}");
            eprintln!("Run it again with `forge run {}`, or add a correction with `forge say {} --correction \"...\"`.", task.id, task.id);
            Ok(())
        }
        Outcome::Failed(e) => bail!("run {} failed: {e}", report.run_id),
    }
}

fn runs(store: &Store, task: Option<i64>, limit: usize) -> Result<()> {
    let runs = store.list_runs(task)?;
    if runs.is_empty() {
        println!("No runs yet.");
        return Ok(());
    }
    println!(
        "{:>5}  {:>5}  {:<10} {:<12} {:<24} {:>8} {:>9}  STARTED",
        "RUN", "TASK", "STATUS", "BACKEND", "MODEL", "TOK/S", "TOKENS"
    );
    for r in runs.into_iter().take(limit) {
        println!(
            "{:>5}  {:>5}  {:<10} {:<12} {:<24} {:>8} {:>9}  {}",
            r.id,
            r.task_id,
            r.status.as_str(),
            truncate(r.backend.as_deref().unwrap_or("-"), 12),
            truncate(&r.model, 24),
            r.tokens_per_second
                .map(|t| format!("{t:.1}"))
                .unwrap_or_else(|| "-".into()),
            r.completion_tokens
                .map(|t| t.to_string())
                .unwrap_or_else(|| "-".into()),
            r.started_at
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
        );
    }
    Ok(())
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
