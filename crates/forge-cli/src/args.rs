//! What `forge` takes on the command line: every command and its options.

use super::*;

#[derive(Parser)]
#[command(
    name = "forge",
    version,
    about = "Run local AI models on tasks, with tools, permissions and a record of everything they did"
)]
pub(super) struct Cli {
    /// Which backend to use, by its name in forge.toml (see `forge backends`)
    #[arg(long, short, global = true, env = "FORGE_BACKEND")]
    pub(crate) backend: Option<String>,

    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Subcommand)]
pub(super) enum Command {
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
    /// Tell Forge an outside tool is working, waiting for you or done, so
    /// it shows on Home: `forge outside waiting --tool "My script" --note "Pick a file"`
    Outside {
        /// working, waiting or done
        state: String,
        /// The tool's name, e.g. "Claude Code"
        #[arg(long)]
        tool: String,
        /// What it is doing or asking, in a line
        #[arg(long)]
        note: Option<String>,
        /// The folder it works in (left out: the current folder)
        #[arg(long)]
        folder: Option<String>,
        /// Tells two sessions of the same tool apart
        #[arg(long)]
        session: Option<String>,
        /// Read a Claude Code hook's JSON from stdin (session, folder,
        /// message); never fails the hook
        #[arg(long)]
        stdin: bool,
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
    /// Find a ready-made tool or one of your saved commands by plain
    /// words, and run it here (e.g. `forge tool container logs`)
    Tool {
        /// What you want to do, in your words; leave out to list them all
        words: Vec<String>,
        /// Run this one from the list
        #[arg(long)]
        run: Option<usize>,
        /// A value it needs, as Name=value (repeat for more)
        #[arg(long = "set")]
        set: Vec<String>,
    },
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
pub(super) enum TaskCommand {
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
pub(super) enum AgentCommand {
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
pub(super) enum ProjectCommand {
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
pub(super) enum DocsCommand {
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
pub(super) enum RulesCommand {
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
pub(super) enum DeviceCommand {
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
pub(super) enum ScheduleCommand {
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
pub(super) enum SecretsCommand {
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
pub(super) struct ModelArgs {
    /// Model to use (default: the task's model, then default_model, then FORGE_MODEL)
    #[arg(long, short)]
    pub(crate) model: Option<String>,
    /// Context window in tokens, e.g. 32768
    #[arg(long)]
    pub(crate) ctx: Option<u32>,
}
