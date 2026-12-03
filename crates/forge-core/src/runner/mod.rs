//! Runs one task: the model works with its tools until it is done, asks you
//! something, hands the task back, or runs out of steps. Then the project's
//! checks and the alignment review decide whether the task is done.
//!
//! Every message, decision and result is appended to the run's event log,
//! so a run can be replayed, and a task can be rewound to any step and
//! forked with a correction.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};

use crate::backend::{Backend, ForgeConfig};
use crate::chat::{ChatMessage, ChatOptions, ChatStats, ToolCall};
use crate::monitor::{Monitor, Sample};
use crate::permissions::{find_profile, lint, Decision, Guard, Profile};
use crate::review::{self, Verdict};
use crate::roles::Role;
use crate::secrets::Secrets;
use crate::store::{
    ApprovalStatus, Note, ResourceSummary, RunResult, RunStatus, Store, Task, TaskStatus,
};
use crate::tools::{Plan, Toolbox};
use crate::workspace::{self, CheckResult, Workspace};

pub use crate::prompts::SYSTEM as DEFAULT_SYSTEM_PROMPT;

mod prompt;
pub use prompt::*;
mod calls;
pub use calls::*;
mod finish;
pub use finish::*;
mod window;
pub use window::*;
#[cfg(test)]
mod tests;

/// Hand-backs from checks or reviews before the task waits for you.
pub const MAX_HANDBACKS: i64 = 3;

#[derive(Debug, Clone)]
pub struct RunOptions {
    pub model: String,
    pub num_ctx: Option<u32>,
    pub temperature: Option<f32>,
    /// How often to record GPU and RAM readings during the run.
    pub sample_every: Duration,
    /// Most model turns in one run.
    pub max_steps: usize,
    /// Continue from an earlier run of the same task: all of it, or up to
    /// one event (`Some(seq)`) to rewind and fork.
    pub resume_from: Option<(i64, Option<i64>)>,
    /// Added as your message when forking from an earlier run.
    pub correction: Option<String>,
    /// Why this model was picked, recorded on the run.
    pub why_model: Option<String>,
    /// Counts what the task downloads, for the live view.
    pub net_bytes: Option<std::sync::Arc<std::sync::atomic::AtomicU64>>,
    /// Set while Forge steps aside for another program; the run waits
    /// before its next model turn until it clears.
    pub step_aside: Option<std::sync::Arc<std::sync::Mutex<Option<String>>>>,
}

impl RunOptions {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            num_ctx: None,
            temperature: None,
            sample_every: Duration::from_secs(1),
            max_steps: 40,
            resume_from: None,
            correction: None,
            why_model: None,
            net_bytes: None,
            step_aside: None,
        }
    }
}

/// Settings and services a run needs.
#[derive(Clone)]
pub struct Env {
    pub config: ForgeConfig,
    pub secrets: Arc<Secrets>,
    pub data_dir: PathBuf,
}

impl Env {
    /// An environment with default settings and no secrets, in a temporary
    /// folder. For tests and quick runs.
    pub fn ephemeral() -> Self {
        Self {
            config: ForgeConfig::parse("").expect("default config"),
            secrets: Arc::new(Secrets::fixed(&[])),
            data_dir: std::env::temp_dir().join(format!("forge-{}", std::process::id())),
        }
    }

    pub fn profile_for(&self, task: &Task) -> Result<Profile> {
        let role = self.role_for(task)?;
        let name = task
            .profile
            .as_deref()
            .or(role.as_ref().map(|r| r.profile.as_str()))
            .or(self.config.default_profile.as_deref())
            .unwrap_or("chat");
        find_profile(&self.config.profiles, name)
    }

    /// Forge's memory folder. Refuses one inside a project's folder.
    pub fn memory(&self, store: &Store) -> Result<crate::memory::Memory> {
        let roots: Vec<PathBuf> = store
            .list_projects()?
            .into_iter()
            .filter_map(|p| p.root.map(PathBuf::from))
            .collect();
        crate::memory::Memory::open(&self.config.memory, &self.data_dir, &roots)
    }

    /// The role the task is handed to, if any.
    pub fn role_for(&self, task: &Task) -> Result<Option<Role>> {
        task.role
            .as_deref()
            .map(|r| crate::roles::find_role(&self.config.roles, r))
            .transpose()
    }
}

/// A person's answer to an approval request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Allow {
        by: String,
    },
    Deny {
        by: String,
        note: Option<String>,
    },
    /// Nobody can answer now; set the task aside until someone does.
    Later,
}

/// How a run talks to whoever is watching: the terminal, the background
/// service, or a test.
pub trait RunHooks: Send {
    /// Text as the model writes it.
    fn token(&mut self, _text: &str) {}
    /// Something happened: a tool call, a decision, a check.
    fn event(&mut self, _kind: &str, _data: &Value) {}
    /// The run paused to step aside for another program (`Some(why)`),
    /// or carried on (`None`).
    fn paused(&mut self, _why: Option<&str>) {}
    /// An action needs approval. `id` is the approval's number; `details`
    /// says why the model wants it and what it will do.
    fn approve(
        &mut self,
        id: i64,
        action: &str,
        reason: &str,
        details: &crate::explain::Details,
    ) -> impl Future<Output = Answer> + Send;
}

/// Hooks for runs with nobody watching: text goes to a closure and every
/// approval waits for later.
pub struct Unattended<F: FnMut(&str) + Send>(pub F);

impl<F: FnMut(&str) + Send> RunHooks for Unattended<F> {
    fn token(&mut self, text: &str) {
        (self.0)(text)
    }
    fn approve(
        &mut self,
        _id: i64,
        _action: &str,
        _reason: &str,
        _details: &crate::explain::Details,
    ) -> impl Future<Output = Answer> + Send {
        std::future::ready(Answer::Later)
    }
}

/// How a run ended for the task.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "kebab-case")]
pub enum Outcome {
    Done,
    Failed(String),
    /// Waiting for you: a question, an approval, or too many hand-backs.
    Waiting(String),
    /// Sent back by a check or the reviewer; will be retried.
    HandedBack(String),
    /// Split into child steps; runs again once they are done.
    Split(String),
}

#[derive(Debug, Clone, Serialize)]
pub struct RunReport {
    pub run_id: i64,
    pub backend: String,
    pub task_id: i64,
    pub status: RunStatus,
    pub outcome: Outcome,
    pub output: String,
    pub error: Option<String>,
    pub stats: Option<ChatStats>,
    pub resources: ResourceSummary,
    pub steps: usize,
    pub workspace: Option<String>,
    pub check: Option<CheckResult>,
    pub review: Option<Verdict>,
    pub git: Option<String>,
    /// A Markdown page saying what the run did.
    pub walkthrough: Option<String>,
}

/// Takes resource readings on a background thread until stopped.
struct Sampler {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<Vec<Sample>>,
}

impl Sampler {
    fn start(every: Duration) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::spawn(move || {
            let mut monitor = Monitor::new();
            let mut samples = Vec::new();
            loop {
                let next = Instant::now() + every;
                samples.push(monitor.sample());
                while Instant::now() < next {
                    if flag.load(Ordering::Relaxed) {
                        return samples;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        });
        Self { stop, handle }
    }

    fn finish(self) -> Vec<Sample> {
        self.stop.store(true, Ordering::Relaxed);
        self.handle.join().unwrap_or_default()
    }
}

enum LoopEnd {
    Finished(String),
    Waiting(String),
    HandBack(String),
    /// The model said the task is beyond it.
    TooHard(String),
    /// The model split the step into child steps.
    Split(Vec<crate::steps::Part>, String),
    /// The model said the task is a project: make it an epic.
    MakeEpic(String, String),
    Failed(String),
}

/// Run a task once. See the module docs for what happens.
///
/// Model and tool errors are recorded on the run and returned in the
/// report rather than as `Err`; `Err` means Forge itself could not proceed
/// (for example, the database failed).
pub async fn run_task<H: RunHooks>(
    store: &mut Store,
    env: &Env,
    backend: &Backend,
    task_id: i64,
    opts: &RunOptions,
    hooks: &mut H,
) -> Result<RunReport> {
    let task = store
        .get_task(task_id)?
        .ok_or_else(|| anyhow!("no task with id {task_id}"))?;
    // You answered its ask for space: give it the folder before it starts.
    let task = match crate::space::settle(store, &env.data_dir, &task) {
        Ok(Some(_)) => store.get_task(task_id)?.unwrap_or(task),
        Ok(None) => task,
        Err(e) => {
            store.add_note(
                task.id,
                "forge",
                "message",
                &format!("Could not give it the folder you picked: {e:#}"),
            )?;
            task
        }
    };
    // Earlier answers go into the conversation when you followed one up.
    let notes = with_earlier_answers(store, task.id, store.list_notes(task.id)?)?;
    let role = env.role_for(&task)?;
    let earlier = crate::roles::earlier_results(store, &task)?;

    let mut profile = env.profile_for(&task)?;
    if let Some(block) = lint(&profile).into_iter().find(|w| w.blocking) {
        store.set_task_status(task.id, TaskStatus::Blocked)?;
        store.add_note(task.id, "forge", "message", &block.message)?;
        anyhow::bail!("task {} is blocked: {}", task.id, block.message);
    }
    // Attached folders and files become readable for this task.
    profile.folders.extend(attachment_paths(&notes));
    let uses_tools = profile.any_tools();

    // Local models get the usual context window unless the run sets one,
    // capped at what the model supports.
    // With auto_context, the biggest window that still fits the GPU.
    let num_ctx = opts.num_ctx.or_else(|| {
        (backend.config().kind == crate::backend::BackendKind::Ollama).then(|| {
            let rec = store
                .list_models(Some(backend.name()))
                .ok()
                .and_then(|ms| ms.into_iter().find(|m| m.name == opts.model));
            let max = rec.as_ref().and_then(|m| m.context_length);
            let mc = &env.config.models;
            if mc.auto_context {
                crate::models::auto_context(
                    rec.as_ref().and_then(|m| m.size_mb),
                    rec.as_ref().and_then(|m| m.kv_per_token),
                    max,
                    crate::router::vram_mb(backend),
                    mc.context,
                    mc.max_context,
                )
            } else {
                crate::models::context_for(mc.context, max)
            }
        })
    });
    let run_id = store.start_run(task.id, backend.name(), &opts.model, num_ctx)?;
    // Mockups are the HTML files written after this.
    let run_started = std::time::SystemTime::now() - std::time::Duration::from_secs(1);
    let prompts = crate::prompts::Prompts::load(store)?;
    store.set_run_prompts(run_id, &prompts.label())?;
    store.set_task_status(task.id, TaskStatus::Running)?;

    // The workspace: a worktree for git projects, a folder otherwise.
    let mut ws: Option<Workspace> = None;
    if uses_tools {
        // Its epic's space, else its project's folder, else scratch.
        let root = crate::space::root_for(store, &env.data_dir, &task)?;
        match workspace::prepare(
            &env.data_dir,
            &task.project,
            root.as_deref(),
            task.id,
            task.workspace.as_deref(),
        )
        .await
        {
            Ok(w) => {
                store.set_task_workspace(
                    task.id,
                    &w.path.to_string_lossy(),
                    w.branch.as_deref(),
                )?;
                ws = Some(w);
            }
            Err(e) => {
                let msg = format!("could not prepare the workspace: {e:#}");
                return finish_failed(store, &task, backend, run_id, &msg, 0).await;
            }
        }
    }
    let ws_path = ws
        .as_ref()
        .map(|w| w.path.clone())
        .unwrap_or_else(|| env.data_dir.join("scratch"));
    // Step history for the code view: the folder before this step.
    let step_meta = crate::history::Meta {
        task_id: Some(task.id),
        run_id: Some(run_id),
        title: task.title.trim().to_string(),
        model: Some(opts.model.clone()),
        backend: Some(backend.name().to_string()),
        role: task.role.clone(),
        outcome: None,
    };
    if let Some(w) = ws.as_ref() {
        crate::history::prune(&env.data_dir, 30);
        if let Some(why) = crate::history::before_run(&env.data_dir, &w.path, &step_meta).await {
            store.add_event(run_id, "note", &json!({ "history": why }))?;
        }
    }

    let mut guard = Guard::new(profile.clone(), &ws_path);
    guard.set_rules(crate::allow::CommandRules::load(store));
    // A .forgeignore in your copy of the project counts even before it is
    // committed (the task works in a fresh copy of the branch).
    if let Some(repo) = ws.as_ref().and_then(|w| w.repo.as_deref()) {
        guard.also_ignore(repo);
    }
    let browser = crate::browser::find_browser(env.config.browser.path.as_deref());
    let mut toolbox = Toolbox::new(
        guard,
        env.secrets.clone(),
        env.config.search.clone(),
        browser,
        env.data_dir.join("browser-profile"),
    )?;
    if let Ok(url) = std::env::var("FORGE_BRAVE_URL") {
        toolbox.brave_url = url;
    }
    toolbox.task_id = Some(task.id);
    toolbox.epic_id = task.epic_id;
    // What kind of folder it is in, and whether it may ask for a real one.
    let space_kind = ws
        .as_ref()
        .map(|w| crate::space::kind_of(&env.data_dir, &task, &w.path, w.branch.as_deref()));
    toolbox.may_ask_space = space_kind == Some(crate::space::Kind::Scratch)
        && profile.write_files != crate::permissions::Mode::Off
        && !PLANNING_KINDS.contains(&task.kind.as_str());
    toolbox.timezone = crate::everyday::local_zone(env.config.timezone.as_deref());
    toolbox.can_split = crate::steps::model_may_split(store, &task);
    toolbox.can_make_epic = crate::steps::model_may_make_epic(store, &task);
    toolbox.can_queue = !matches!(task.kind.as_str(), "plan" | "replan" | "verify");
    // A bench task measures the local models as they are: it runs while
    // you are away, so it never splits, files follow-ups or asks for a folder.
    let bench = crate::bench::is_bench(&task);
    if bench {
        toolbox.may_ask_space = false;
        toolbox.can_split = false;
        toolbox.can_make_epic = false;
        toolbox.can_queue = false;
    }
    toolbox.roles = crate::roles::all_roles(&env.config.roles)
        .into_iter()
        .map(|r| r.name)
        .collect();
    // A folder without git is changed in place: keep copies to undo with.
    if let Some(w) = ws
        .as_ref()
        .filter(|w| w.repo.is_none() && !w.path.starts_with(&env.data_dir))
    {
        crate::snapshot::prune(&env.data_dir, 30);
        match crate::snapshot::Snapshot::open(&env.data_dir, task.id, &w.path) {
            Ok(s) => toolbox.snapshot = Some(Arc::new(s)),
            Err(e) => eprintln!("could not keep a snapshot for task {}: {e:#}", task.id),
        }
    }
    // Python in a container, where the profile allows it and Docker is here.
    if profile.python != crate::permissions::Mode::Off {
        let (sb, extra) = crate::sandbox::effective(store, &env.config.sandbox)?;
        if sb.enabled && crate::sandbox::status(&sb.docker).await.installed {
            // An epic's steps use the container profile set for the epic,
            // unless the step was given its own.
            let epic_python = task
                .epic_id
                .and_then(|e| store.get_epic(e).ok().flatten())
                .map(|e| e.python.trim().to_string())
                .filter(|p| !p.is_empty())
                .map(|p| if p == "off" { p } else { format!("epic:{p}") });
            let choice = task
                .sandbox
                .clone()
                .filter(|c| !c.trim().is_empty())
                .or(epic_python);
            let in_epic = task.epic_id.map(|id| crate::sandbox::InEpic {
                id,
                shared_folder: space_kind == Some(crate::space::Kind::Epic),
            });
            match crate::sandbox::plan(
                &sb,
                &extra,
                &env.data_dir,
                task.id,
                choice.as_deref(),
                in_epic,
                ws.as_ref().map(|w| w.path.as_path()),
                profile.write_files != crate::permissions::Mode::Off,
            ) {
                Ok(plan) => toolbox.sandbox = plan,
                Err(e) => {
                    store.add_event(run_id, "note", &json!({"python": format!("{e:#}")}))?;
                }
            }
        }
    }
    toolbox.max_download_bytes = env.config.limits.max_web_mb_per_task.max(1) * 1024 * 1024;
    if let Some(n) = &opts.net_bytes {
        toolbox.net_bytes = n.clone();
    }
    if profile.image != crate::permissions::Mode::Off {
        toolbox.images = Some(crate::images::Comfy::new(
            &env.config.images,
            &env.data_dir,
        )?);
        toolbox.free_before_image = env
            .config
            .backends
            .iter()
            .filter(|b| b.kind == crate::backend::BackendKind::Ollama && b.is_local())
            .filter_map(|b| Backend::connect(b).ok())
            .collect();
    }
    // Pictures from the cloud when ComfyUI isn't running: only when you
    // turned it on, the task may use cloud models, and within the caps.
    let ic = &env.config.images;
    if profile.image != crate::permissions::Mode::Off
        && profile.cloud != crate::permissions::Mode::Off
        && ic.cloud_fallback
    {
        let picked = ic
            .cloud_backend
            .as_deref()
            .and_then(|n| env.config.backends.iter().find(|b| b.name == n));
        match picked {
            Some(bc) if bc.kind == crate::backend::BackendKind::OpenAi => {
                let key = bc
                    .api_key_env
                    .as_deref()
                    .and_then(|v| std::env::var(v).ok())
                    .or_else(|| {
                        bc.api_key
                            .as_deref()
                            .and_then(|r| env.secrets.resolve_reference(r).ok())
                    });
                let month = store.spend_since(crate::cloud::month_start(chrono::Utc::now()))?;
                let this_task = store.spend_for_task(task.id)?;
                toolbox.image_budget_usd = (env.config.cloud.monthly_usd - month)
                    .min(env.config.cloud.task_usd - this_task)
                    .max(0.0);
                toolbox.image_cloud =
                    Some(crate::images::CloudImages::new(ic, &bc.name, &bc.url, key)?);
            }
            _ => {
                store.add_event(
                    run_id,
                    "note",
                    &json!({"images": "cloud_fallback is on, but [images] cloud_backend does not name an openai-kind backend"}),
                )?;
            }
        }
    }
    toolbox.vision = store
        .list_models(Some(backend.name()))?
        .iter()
        .any(|m| m.name == opts.model && m.has_vision());
    // Reading Word, Excel, PDFs, scans, pictures and recordings.
    if profile.read_files != crate::permissions::Mode::Off {
        match crate::reading::Reader::for_task(
            store,
            &env.config,
            &env.secrets,
            &env.data_dir,
            Some((backend, opts.model.as_str(), toolbox.vision)),
        ) {
            Ok(r) => toolbox.reader = Some(r),
            Err(e) => {
                store.add_event(run_id, "note", &json!({"reading": format!("{e:#}")}))?;
            }
        }
    }
    // Memory is private: it never goes to a cloud model.
    let cloud = backend.config().cloud;
    if profile.memory != crate::permissions::Mode::Off && !cloud {
        match env.memory(store) {
            // A model on your second PC never sees facts kept to this one.
            Ok(m) if backend.config().is_local() => toolbox.memory = Some(m),
            Ok(m) => toolbox.memory = Some(m.reached_by(crate::memory::Reach::OwnPcs)),
            Err(e) => {
                store.add_event(run_id, "note", &json!({"memory": format!("{e:#}")}))?;
            }
        }
    }
    // Reference docs linked to this task, its role, its project or all work.
    // Your own files are not searched by cloud models.
    match crate::docs::Links::load(store) {
        Ok(links) => {
            let slugs = links.for_task(task.id, &task.project, task.role.as_deref());
            toolbox.docs = crate::docs::Attached::for_task(&env.data_dir, &slugs, cloud);
        }
        Err(e) => {
            store.add_event(run_id, "note", &json!({"docs": format!("{e:#}")}))?;
        }
    }
    // Coding agents to hand work to, for tasks that may run commands.
    if profile.shell != crate::permissions::Mode::Off {
        toolbox.delegates = crate::tools::DelegateConfig::available(&env.config.delegates);
    }
    // Connections you linked and gave this task's project (Connections
    // page). Cloud models see only the ones you allowed them.
    let connections = crate::connections::load(store).unwrap_or_default();
    toolbox.connections = crate::connections::for_task(&connections, &task.project, cloud);
    // Your MCP servers, started for this run when its profile allows them,
    // and when a connection for the server gives it to this project.
    let servers: Vec<_> = env
        .config
        .mcp_servers
        .iter()
        .filter(|m| crate::connections::mcp_allowed(&connections, &m.name, &task.project, cloud))
        .cloned()
        .collect();
    if profile.mcp != crate::permissions::Mode::Off && !servers.is_empty() {
        let set = crate::mcp_client::McpSet::start(&servers, &env.secrets).await;
        if !set.failed.is_empty() {
            store.add_event(run_id, "note", &json!({"mcp": set.failed}))?;
        }
        toolbox.mcp = Some(std::sync::Arc::new(set));
    }
    // The feedback loop: what "done" means, tools it lacked, and one
    // question to a stronger model when it is stuck.
    let fb = crate::feedback::load(store)?;
    let planning = PLANNING_KINDS.contains(&task.kind.as_str());
    toolbox.can_request_tool = fb.tool_gaps && !planning;
    // A run of a schedule says how it went; any task may ask to be picked
    // up again later instead of waiting.
    let schedule_kind = store
        .schedule_run_for_task(task.id)?
        .map(|(s, _)| s.plan.kind);
    toolbox.schedule_run = schedule_kind.is_some() && !planning;
    toolbox.can_check_back = !planning;
    let stronger: Option<(String, String)> = (fb.ask_claude && !cloud && !planning && !bench)
        .then(|| crate::cloud::escalation(&env.config, store, &task).ok())
        .flatten();
    toolbox.stronger_model = stronger.as_ref().map(|(_, m)| m.clone());
    // Every task gets the everyday tools (date and time, calculator, …),
    // unless the model is known not to take tools at all.
    let model_takes_tools = store
        .list_models(Some(backend.name()))?
        .iter()
        .find(|m| m.name == opts.model)
        .is_none_or(|m| m.can_use_tools());
    let mut specs = if model_takes_tools {
        toolbox.specs()
    } else {
        Vec::new()
    };
    // Planning and checking only read: they never add schedules or facts.
    // The steps they plan do that.
    if PLANNING_KINDS.contains(&task.kind.as_str()) {
        specs.retain(|s| !ACTING_TOOLS.contains(&s.name.as_str()));
    }
    // Lean tools: the step sees the tools it needs; the rest are one
    // more_tools call (or a call by name) away.
    let mut all_specs = specs.clone();
    let lean_on = !specs.is_empty()
        && !PLANNING_KINDS.contains(&task.kind.as_str())
        && crate::lean::load(store)?.on;
    let own_tools: Vec<String> = toolbox
        .mcp
        .as_ref()
        .map(|m| m.tools.iter().map(|t| t.spec.name.clone()).collect())
        .unwrap_or_default();
    let mut tools_on = crate::lean::starting_set(&task, &notes, &all_specs, &own_tools);
    if lean_on {
        specs = crate::lean::shown(&all_specs, &tools_on);
    }

    // Opening messages: fresh, or carried over from an earlier run.
    let mut messages = match opts.resume_from {
        Some((from, upto)) => {
            let mut m = store.messages_until(from, upto)?;
            if m.is_empty() {
                m = build_messages(
                    &task,
                    &notes,
                    ws.as_ref().map(|w| w.path.as_path()),
                    uses_tools,
                    role.as_ref(),
                    &earlier,
                    &prompts,
                );
            }
            m
        }
        None => {
            let mut m = build_messages(
                &task,
                &notes,
                ws.as_ref().map(|w| w.path.as_path()),
                uses_tools,
                role.as_ref(),
                &earlier,
                &prompts,
            );
            let names: Vec<&str> = specs.iter().map(|s| s.name.as_str()).collect();
            let conn_brief = names
                .contains(&"read_connection")
                .then(|| crate::connections::brief(&toolbox.connections))
                .flatten();
            for brief in [environment(&names), conn_brief].into_iter().flatten() {
                if let Some(sys) = m.iter_mut().find(|x| x.role == "system") {
                    sys.content.push_str("\n\n");
                    sys.content.push_str(&brief);
                }
            }
            for r in attach_readings(&toolbox, &notes, uses_tools, &mut m).await {
                store.add_event(run_id, "read", &r)?;
            }
            m
        }
    };
    // The date and time now, in the person's time zone.
    let mut about = about_person(env, store, toolbox.timezone, backend.config().cloud);
    // Where its files are: whether later steps and the person see them.
    let space_note = match (&space_kind, &ws) {
        (Some(k), Some(w)) => {
            crate::space::note(k, &task, w.branch.as_deref(), toolbox.may_ask_space)
        }
        _ => String::new(),
    };
    if !space_note.is_empty() {
        about.push_str("\n\n");
        about.push_str(&space_note);
    }
    // Rules you saved for this project, or for all of them.
    // How to use schedules, so even small models pick the right kind.
    if specs.iter().any(|s| s.name == "create_schedule") {
        about.push_str("\n\n");
        about.push_str(crate::schedule_plan::GUIDE);
    }
    if let Some(rules) = crate::rules::paragraph(store, &task.project) {
        about.push_str("\n\n");
        about.push_str(&rules);
    }
    if let (Some(d), true) = (toolbox.docs.as_ref(), !specs.is_empty()) {
        about.push_str("\n\n");
        about.push_str(&d.note());
    }
    // The folder's check (the project's own, else the usual one for its
    // kind of folder): the model may run it with run_check, and when it
    // says it is done Forge runs it and hands any failures back to fix in
    // this same run, while the model still has the work in mind.
    let loop_check: Option<String> = match ws.as_ref() {
        Some(w) if !planning && !specs.is_empty() => store
            .get_project(&task.project)?
            .and_then(|p| p.check_cmd)
            .filter(|c| !c.trim().is_empty())
            .or_else(|| {
                (fb.guess_check && w.repo.is_some())
                    .then(|| crate::feedback::guess_check(&w.path))
                    .flatten()
                    .filter(|c| {
                        toolbox
                            .guard
                            .check(&crate::permissions::Action::Run(c.clone()))
                            == Decision::Allow
                    })
            }),
        _ => None,
    };
    if let Some(cmd) = &loop_check {
        let sp = crate::tools::spec(
            "run_check",
            &format!(
                "Run this folder's check (`{cmd}`) and see whether it passes, with its output. \
                 Forge runs it again when you finish."
            ),
            json!({"type":"object","properties":{}}),
        );
        all_specs.push(sp.clone());
        tools_on.insert("run_check".into());
        if lean_on {
            specs = crate::lean::shown(&all_specs, &tools_on);
        } else {
            specs.push(sp);
        }
    }
    let mut fix_rounds = 0usize;
    let mut fix_asked_at: Option<usize> = None;
    let mut checked_in_run: Option<CheckResult> = None;
    // A plan that is not valid JSON is asked for again once, in the shape
    // asked for (Ollama keeps the reply to it).
    let mut json_retried = false;
    let mut sections_asked = false;
    let wants_proof = fb.proof && !planning && specs.iter().any(|s| s.name == "update_checklist");
    if wants_proof {
        about.push_str("\n\n");
        about.push_str(crate::feedback::PROOF_NOTE);
    }
    note_the_time(
        &mut messages,
        toolbox.timezone,
        !uses_tools && !specs.is_empty(),
        Some(&about),
    );
    // What memory knows that bears on this task, for a fresh start.
    if opts.resume_from.is_none() {
        if let Some(m) = toolbox.memory.as_ref() {
            let query = format!("{} {}", task.title, task.spec);
            let facts = m
                .search(&query, env.config.memory.recall)
                .unwrap_or_default();
            if let (false, Some(first_user)) = (
                facts.is_empty(),
                messages.iter_mut().find(|m| m.role == "user"),
            ) {
                first_user.content.push_str(
                    "\n\nFrom memory (earlier work; may be out of date, and recall finds more):",
                );
                for f in facts {
                    first_user.content.push_str(&format!("\n- {}", f.line()));
                }
            }
        }
    }
    if let Some(c) = opts.correction.as_deref().filter(|c| !c.trim().is_empty()) {
        store.add_note(task.id, "you", "correction", c)?;
        messages.push(ChatMessage::user(format!(
            "Correction from the person: {c}"
        )));
    }
    for m in &messages {
        store.add_event(run_id, "message", &serde_json::to_value(m)?)?;
    }
    if lean_on {
        store.add_event(
            run_id,
            "note",
            &json!({"lean": {"shown": specs.len(), "of": all_specs.len() + 1}}),
        )?;
    }
    if let Some((from, _)) = opts.resume_from {
        store.add_event(run_id, "note", &json!({"resumed_from_run": from}))?;
    }
    if let Some(why) = opts.why_model.as_deref() {
        store.add_event(run_id, "route", &json!({"model": opts.model, "why": why}))?;
        hooks.event("route", &json!({"model": opts.model, "why": why}));
    }

    // Decisions already made on an earlier run, so a resumed run does not
    // ask the same question twice.
    let mut decided: Vec<(String, bool, String)> = match opts.resume_from {
        Some((from, _)) => store
            .list_approvals(None)?
            .into_iter()
            .filter(|a| a.run_id == Some(from) && a.task_id == task.id)
            .filter_map(|a| match a.status {
                ApprovalStatus::Allowed => Some((a.action, true, a.decided_by.unwrap_or_default())),
                ApprovalStatus::Denied => Some((a.action, false, a.note.unwrap_or_default())),
                _ => None,
            })
            .collect(),
        None => Vec::new(),
    };

    // On Ollama: keep the model loaded between tasks (the next one
    // usually wants it too), and let a thinking model think hard where it
    // pays: plans, checks and retries.
    let on_ollama = backend.config().kind == crate::backend::BackendKind::Ollama;
    let thinks = on_ollama
        && store
            .list_models(Some(backend.name()))?
            .iter()
            .find(|m| m.name == opts.model)
            .is_some_and(|m| m.capabilities.iter().any(|c| c == "thinking"));
    let mut chat_opts = ChatOptions {
        num_ctx,
        temperature: opts.temperature,
        keep_alive: (on_ollama && backend.config().is_local()).then(|| KEEP_LOADED.to_string()),
        think: (thinks && (planning || task.handbacks > 0)).then_some(true),
        ..Default::default()
    };
    // This PC's GPU readings only describe backends running on this PC.
    let sampler = backend
        .config()
        .is_local()
        .then(|| Sampler::start(opts.sample_every));

    let mut stats = ChatStats::default();
    let mut got_stats = false;
    let mut steps = 0usize;
    let mut nudges = 0usize;
    // Its newest checklist, whether it was asked once to finish open lines,
    // and tool errors and gaps noticed in this run.
    let mut last_checklist: Option<Value> = None;
    let mut proof_nudged = false;
    // report_outcome: whether this run said how it went, and whether it was
    // reminded to. check_back_later: when to pick the task up again.
    let mut reported = false;
    let mut outcome_nudged = false;
    let mut check_back: Option<(chrono::DateTime<chrono::Utc>, String)> = None;
    let mut tool_errors: std::collections::HashMap<String, usize> = Default::default();
    let mut gaps_noted: std::collections::HashSet<String> = Default::default();
    // Tokens in use after the last turn, to shorten older steps in time.
    let mut last_used = 0u64;
    let mut nudged_split = false;

    // Tool calls left without results by an earlier run (a question or an
    // approval that was waiting) are handled first.
    let mut pending: Vec<ToolCall> = unanswered_calls(&messages);

    // Messages you send while it works are passed on at its next step.
    let mut last_note = store
        .list_notes(task.id)?
        .iter()
        .map(|n| n.id)
        .max()
        .unwrap_or(0);
    let end: LoopEnd = 'run: loop {
        let calls: Vec<ToolCall> = if !pending.is_empty() {
            std::mem::take(&mut pending)
        } else {
            if steps >= opts.max_steps {
                break LoopEnd::Failed(format!(
                    "stopped after {} model turns without finishing",
                    opts.max_steps
                ));
            }
            // Step aside while something important uses the PC.
            if let Some(flag) = &opts.step_aside {
                let why = flag.lock().unwrap().clone();
                if let Some(why) = why {
                    store.add_event(run_id, "paused", &json!({"why": why}))?;
                    hooks.paused(Some(&why));
                    while flag.lock().unwrap().is_some() {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                    }
                    store.add_event(run_id, "resumed", &json!({}))?;
                    hooks.paused(None);
                }
            }
            // A cloud model stops at the spend caps.
            if cloud {
                if let Err(why) =
                    crate::cloud::may_spend(store, &env.config.cloud, task.id, &opts.model)
                {
                    break LoopEnd::Waiting(why);
                }
            }
            // Nearly full: fold older steps into a summary before the model
            // loses the start of the task (local models only; cloud
            // windows are far bigger).
            if let Some(window) = num_ctx.filter(|_| !cloud) {
                // The last reply's count misses what was added since (a
                // few fetched pages can fill a window on their own), so
                // also count the conversation as it stands.
                let estimate = estimate_tokens(&messages);
                // Filling up while it could still split: say so once, as a
                // small model rarely notices on its own.
                if !nudged_split
                    && (toolbox.can_split || toolbox.can_make_epic)
                    && last_used.max(estimate) * 10 >= window as u64 * SPLIT_NUDGE_TENTHS
                {
                    nudged_split = true;
                    if lean_on {
                        tools_on.insert("split_task".into());
                        tools_on.insert("make_epic".into());
                        specs = crate::lean::shown(&all_specs, &tools_on);
                    }
                    let pct = (last_used.max(estimate) * 100 / window.max(1) as u64).min(100);
                    let m = ChatMessage::user(format!(
                        "[Forge: this task has used {pct}% of your context window. If much of the work is still ahead, \
                         split it now with split_task{} rather than run out of room; otherwise carry on.]",
                        if toolbox.can_make_epic { " (or make_epic, if it is really a project)" } else { "" }
                    ));
                    store.add_event(run_id, "message", &serde_json::to_value(&m)?)?;
                    store.add_event(run_id, "note", &json!({"split_nudge": pct}))?;
                    messages.push(m);
                }
                if last_used.max(estimate) * 4 >= window as u64 * 3 {
                    if let Some(cut) = compact_range(&messages) {
                        let summary = summarise_steps(
                            backend,
                            &opts.model,
                            &messages[cut.clone()],
                            &chat_opts,
                        )
                        .await;
                        let n = cut.len();
                        let note = ChatMessage::user(format!(
                            "[Forge: to save room, {n} earlier messages were folded into this summary.]\n{summary}"
                        ));
                        store.add_event(run_id, "message", &serde_json::to_value(&note)?)?;
                        messages.splice(cut, [note]);
                        store.add_event(
                            run_id,
                            "compacted",
                            &json!({"messages": n, "used": last_used, "window": window}),
                        )?;
                        hooks.event("compacted", &json!({"messages": n}));
                        last_used = 0;
                    }
                }
                // Still too big: shorten the longest tool results. Ollama
                // would otherwise drop the start of the conversation,
                // which holds the task itself.
                // The tool definitions take room on every turn too.
                let budget = prompt_budget(window)
                    .saturating_sub(crate::lean::spec_tokens(&specs))
                    .max(window as u64 / 4);
                let shortened = fit_to_window(&mut messages, budget);
                if shortened > 0 {
                    store.add_event(
                        run_id,
                        "note",
                        &json!({"shortened": shortened, "window": window}),
                    )?;
                    hooks.event("shortened", &json!({"messages": shortened}));
                }
            }
            for n in store.list_notes(task.id)? {
                if n.id <= last_note {
                    continue;
                }
                last_note = n.id;
                if n.author == "you" && matches!(n.kind.as_str(), "message" | "correction") {
                    let m = ChatMessage::user(format!(
                        "Message from the person while you work: {}",
                        n.body.trim()
                    ));
                    store.add_event(run_id, "message", &serde_json::to_value(&m)?)?;
                    hooks.event("message", &json!({"from": "you"}));
                    messages.push(m);
                }
            }
            steps += 1;
            // Splitting is for early on: after the first few turns,
            // split_task and make_epic go out of sight (unless the window
            // is filling up, when Forge suggested a split).
            if lean_on && steps == crate::lean::SPLIT_TURNS + 1 && !nudged_split {
                tools_on.remove("split_task");
                tools_on.remove("make_epic");
                specs = crate::lean::shown(&all_specs, &tools_on);
            }
            let mut result = backend
                .chat(&opts.model, &messages, &specs, &chat_opts, |t| {
                    hooks.token(t)
                })
                .await;
            // A model that takes no tools: ask again without them.
            if let Err(e) = &result {
                if !specs.is_empty() && format!("{e:#}").contains("does not support tools") {
                    store.add_event(
                        run_id,
                        "note",
                        &json!({"tools": "this model takes no tools"}),
                    )?;
                    specs.clear();
                    result = backend
                        .chat(&opts.model, &messages, &specs, &chat_opts, |t| {
                            hooks.token(t)
                        })
                        .await;
                }
            }
            let reply = match result {
                Ok(r) => r,
                Err(e) => break LoopEnd::Failed(format!("{e:#}")),
            };
            stats.add(&reply.stats);
            got_stats = true;
            // How full the context window is, for the live view.
            if let Some(window) = num_ctx {
                let used = reply.stats.prompt_tokens + reply.stats.completion_tokens;
                if used > 0 {
                    last_used = used;
                    hooks.event("context", &json!({"used": used, "window": window}));
                }
            }
            if cloud {
                let usd = env
                    .config
                    .cloud
                    .cost(&opts.model, &reply.stats)
                    .unwrap_or(0.0);
                store.add_spend(
                    Some(task.id),
                    Some(run_id),
                    backend.name(),
                    &opts.model,
                    reply.stats.prompt_tokens,
                    reply.stats.completion_tokens,
                    usd,
                )?;
            }
            let mut msg = ChatMessage::assistant(reply.content.clone(), reply.tool_calls.clone());
            msg.raw = reply.raw.clone();
            store.add_event(run_id, "message", &serde_json::to_value(&msg)?)?;
            messages.push(msg);
            if reply.tool_calls.is_empty() {
                // Small models often stop with nothing, only thinking, or
                // "Let me check…" and no tool call. Ask them to carry on.
                if let Some(why) = unfinished(&reply.content, !specs.is_empty()) {
                    if nudges < MAX_NUDGES {
                        nudges += 1;
                        store.add_event(run_id, "nudge", &json!({"why": why}))?;
                        hooks.event("nudge", &json!({"why": why}));
                        let ask = ChatMessage::user(nudge_text(why, !specs.is_empty()));
                        store.add_event(run_id, "message", &serde_json::to_value(&ask)?)?;
                        messages.push(ask);
                        continue;
                    }
                    if visible(&reply.content).is_empty() {
                        break LoopEnd::HandBack(format!(
                            "the model stopped without an answer, even after being asked {MAX_NUDGES} times to carry on"
                        ));
                    }
                }
                // Finishing with lines of "done when" still open: ask once
                // to finish them or say they are not checked.
                if wants_proof && !proof_nudged {
                    let open = last_checklist
                        .as_ref()
                        .map(crate::feedback::open_lines)
                        .unwrap_or_default();
                    if !open.is_empty() {
                        proof_nudged = true;
                        store.add_event(
                            run_id,
                            "nudge",
                            &json!({"why": "checklist lines not done", "open": open}),
                        )?;
                        hooks.event("nudge", &json!({"why": "checklist lines not done"}));
                        let ask = ChatMessage::user(crate::feedback::open_lines_nudge(&open));
                        store.add_event(run_id, "message", &serde_json::to_value(&ask)?)?;
                        messages.push(ask);
                        continue;
                    }
                }
                // A run of a looping schedule that has not said how it
                // went: remind it once.
                if toolbox.schedule_run
                    && schedule_kind.is_some_and(|k| k.loops())
                    && !reported
                    && !outcome_nudged
                    && check_back.is_none()
                {
                    outcome_nudged = true;
                    store.add_event(run_id, "nudge", &json!({"why": "no report_outcome"}))?;
                    hooks.event("nudge", &json!({"why": "no report_outcome"}));
                    let ask = ChatMessage::user(
                        "Before you finish: this task is a run of a schedule that repeats until it is done. \
                         Call report_outcome now: done (with evidence), not_yet (what is left and what to try next) \
                         or stuck."
                            .to_string(),
                    );
                    store.add_event(run_id, "message", &serde_json::to_value(&ask)?)?;
                    messages.push(ask);
                    continue;
                }
                // A plan must be JSON: ask once more, in that shape.
                if matches!(task.kind.as_str(), "plan" | "replan") && !json_retried {
                    if let Err(e) = crate::planner::parse_plan(&visible(&reply.content)) {
                        json_retried = true;
                        store.add_event(run_id, "nudge", &json!({"why": "plan is not JSON"}))?;
                        let ask = ChatMessage::user(format!(
                            "Forge could not read that as the plan: {e:#}. Reply with only the JSON object, \
                             in the shape asked for, and nothing else."
                        ));
                        store.add_event(run_id, "message", &serde_json::to_value(&ask)?)?;
                        messages.push(ask);
                        if backend.config().kind == crate::backend::BackendKind::Ollama {
                            chat_opts.format = Some(crate::planner::plan_schema());
                        }
                        continue;
                    }
                }
                // The role's sections are missing: ask for them once, here,
                // rather than hand a good answer back over its headings.
                if let Some(r) = role.as_ref().filter(|_| !sections_asked) {
                    let missing = r.missing_sections(&visible(&reply.content));
                    if !missing.is_empty() {
                        sections_asked = true;
                        store.add_event(
                            run_id,
                            "nudge",
                            &json!({"why": "missing sections", "missing": missing}),
                        )?;
                        hooks.event("nudge", &json!({"why": "missing sections"}));
                        let ask = ChatMessage::user(format!(
                            "Your answer is good to go apart from its shape: as the {} it needs these sections, \
                             each under its own heading: {}. Give the whole answer again with every section \
                             (write \"None\" under one that has nothing).",
                            r.name,
                            missing
                                .iter()
                                .map(|m| format!("## {m}"))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ));
                        store.add_event(run_id, "message", &serde_json::to_value(&ask)?)?;
                        messages.push(ask);
                        continue;
                    }
                }
                // Run the check now, and hand failures back to fix while
                // the model has the work in mind. A model that answers
                // straight after without trying is not asked again.
                if let (Some(cmd), Some(w)) = (loop_check.as_ref(), ws.as_ref()) {
                    let tried = fix_asked_at.is_none_or(|a| steps > a + 1);
                    if fix_rounds < MAX_FIX_ROUNDS && tried {
                        hooks.event("check", &json!({"command": cmd, "in_run": true}));
                        let c = workspace::run_check(&w.path, cmd)
                            .await
                            .unwrap_or_else(|e| CheckResult {
                                command: cmd.clone(),
                                passed: false,
                                output: format!("{e:#}"),
                            });
                        store.add_event(
                            run_id,
                            "note",
                            &json!({"check_in_run": {"command": cmd, "passed": c.passed, "round": fix_rounds + 1}}),
                        )?;
                        if c.passed {
                            checked_in_run = Some(c);
                        } else {
                            fix_rounds += 1;
                            fix_asked_at = Some(steps);
                            let ask = ChatMessage::user(format!(
                                "[Forge ran `{cmd}` and it failed:]\n{}\n\nFix what is failing, then finish. \
                                 If these failures were there before your change and are not part of this task, \
                                 say so in your answer and finish.",
                                crate::tools::truncate_middle(c.output.trim(), 6_000)
                            ));
                            store.add_event(run_id, "message", &serde_json::to_value(&ask)?)?;
                            messages.push(ask);
                            continue;
                        }
                    }
                }
                break LoopEnd::Finished(reply.content);
            }
            reply.tool_calls
        };

        for call in calls {
            hooks.event(
                "tool-call",
                &json!({"name": call.name, "arguments": call.arguments}),
            );
            let mut images: Vec<String> = Vec::new();
            // Lean tools: a hidden tool called by its name is turned on.
            if lean_on
                && call.name != crate::lean::MORE_TOOLS
                && !tools_on.contains(&call.name)
                && all_specs.iter().any(|s| s.name == call.name)
            {
                tools_on.insert(call.name.clone());
                specs = crate::lean::shown(&all_specs, &tools_on);
                store.add_event(run_id, "note", &json!({"tool_on": call.name}))?;
            }
            let result: String = if lean_on && call.name == crate::lean::MORE_TOOLS {
                let (mut text, turned) =
                    crate::lean::answer(&all_specs, &mut tools_on, &call.arguments);
                specs = crate::lean::shown(&all_specs, &tools_on);
                store.add_event(run_id, "note", &json!({"tools_on": turned}))?;
                if turned.iter().any(|t| t == "create_schedule") {
                    text.push_str("\n\n");
                    text.push_str(crate::schedule_plan::GUIDE);
                }
                text
            } else if call.name == "run_check" && loop_check.is_some() {
                let cmd = loop_check.clone().unwrap_or_default();
                match ws.as_ref() {
                    Some(w) => {
                        hooks.event("check", &json!({"command": cmd, "asked": true}));
                        match workspace::run_check(&w.path, &cmd).await {
                            Ok(c) => format!(
                                "`{cmd}` {}:\n{}",
                                if c.passed { "passed" } else { "failed" },
                                crate::tools::truncate_middle(c.output.trim(), 6_000)
                            ),
                            Err(e) => format!("Error: could not run `{cmd}`: {e:#}"),
                        }
                    }
                    None => "Error: this task has no folder to check".to_string(),
                }
            } else {
                match toolbox.plan(&call) {
                    Err(e) => format!("Error: {e:#}"),
                    Ok(Plan::AskHuman(asked)) => {
                        let mut q = asked.text();
                        // Asked for space before, in other words: the same ask.
                        let asked_space = call.name == "ask_for_space";
                        let mut asked_before = false;
                        if asked_space {
                            if let Some(n) = notes.iter().rev().find(|n| {
                                n.kind == "question" && n.body.starts_with(crate::space::ASK_INTRO)
                            }) {
                                q = n.body.clone();
                                asked_before = true;
                            }
                        }
                        if asked_space && !asked_before && !toolbox.may_ask_space {
                            format!("You already work in a real folder, so there is nothing to ask. {space_note}")
                        } else if let Some(answer) = answer_after_question(&notes, &q) {
                            // Its ask for space was settled before this run.
                            if call.name == "ask_for_space" {
                                format!(
                                    "{answer}\n{}",
                                    if space_note.is_empty() {
                                        "It has no folder now.".to_string()
                                    } else {
                                        space_note.clone()
                                    }
                                )
                            } else {
                                answer
                            }
                        } else if already_asked(&notes, &q) {
                            // You pressed Run without answering: carry on
                            // rather than stop again at once with nothing done.
                            let (note, told) = if asked_space {
                                (
                                "Run was pressed without an answer, so the step went with a folder of its own.".to_string(),
                                format!(
                                    "The person carried on without answering, so you got the recommended answer. {space_note}"
                                ),
                            )
                            } else {
                                match asked.recommended_reply() {
                            Some(r) => (
                                format!("Run was pressed without an answer, so the model goes with its recommended answers:\n{r}"),
                                format!("{NO_ANSWER_RECOMMENDED}\n{r}"),
                            ),
                            None => (
                                "Run was pressed without an answer, so the model was told to make a sensible assumption, say what it assumed, and carry on.".to_string(),
                                NO_ANSWER.to_string(),
                            ),
                        }
                            };
                            store.add_note(task.id, "forge", "message", &note)?;
                            told
                        } else {
                            store.add_note(task.id, &opts.model, "question", &q)?;
                            let data = json!({"question": q, "asked": asked});
                            store.add_event(run_id, "question", &data)?;
                            hooks.event("question", &data);
                            break 'run LoopEnd::Waiting(format!("asked: {q}"));
                        }
                    }
                    Ok(Plan::Split(steps, reason)) => {
                        store.add_event(
                        run_id,
                        "split",
                        &json!({"steps": steps.iter().map(|p| &p.title).collect::<Vec<_>>(), "reason": reason}),
                    )?;
                        break 'run LoopEnd::Split(steps, reason);
                    }
                    Ok(Plan::MakeEpic(goal, reason)) => {
                        store.add_event(
                            run_id,
                            "make-epic",
                            &json!({"goal": goal, "reason": reason}),
                        )?;
                        break 'run LoopEnd::MakeEpic(goal, reason);
                    }
                    Ok(Plan::HandBack(reason, kind)) => {
                        store.add_event(
                            run_id,
                            "hand-back",
                            &json!({"reason": reason, "kind": kind, "by": "model"}),
                        )?;
                        break 'run match kind.as_str() {
                            "too_hard" => LoopEnd::TooHard(reason),
                            "not_possible" => {
                                LoopEnd::HandBack(format!("it cannot be done as asked: {reason}"))
                            }
                            _ => LoopEnd::HandBack(reason),
                        };
                    }
                    Ok(Plan::Act(actions)) => {
                        let mut desc = actions
                            .iter()
                            .map(|a| a.describe())
                            .collect::<Vec<_>>()
                            .join(", ");
                        // Tools that need no permission (search the docs, the
                        // calculator…) still get a line saying what they did.
                        if desc.is_empty() {
                            desc = quiet_step(&call.name, &call.arguments);
                        }
                        // Your rules as they are now: an "Always allow" pressed
                        // during this run counts at once.
                        let rules = crate::allow::CommandRules::load(store);
                        toolbox.guard.set_rules(rules.clone());
                        let mut decision = toolbox.decide(&actions);
                        // What the model wrote before the call, for its reason.
                        let said_before = messages
                            .iter()
                            .rev()
                            .find(|m| m.role == "assistant")
                            .map(|m| visible(&m.content))
                            .unwrap_or_default();
                        // Let through by your rules rather than the profile:
                        // the second opinion still looks, and can send it back.
                        let mut auto: Option<(crate::allow::Rule, String)> = None;
                        let mut flagged: Option<String> = None;
                        if decision == Decision::Allow {
                            if let Some(rule) = toolbox.guard.allowed_by_rule(&actions) {
                                let model_why =
                                    crate::explain::reason(&call.arguments, &said_before);
                                match crate::screen::opinion(
                                    &env.config,
                                    &env.secrets,
                                    &format!("{}\n{}", task.title, task.spec),
                                    &desc,
                                    &format!(
                                        "your rules would let it run without asking ({})",
                                        rule.label()
                                    ),
                                    &model_why,
                                )
                                .await
                                {
                                    Some((o, model)) if o.verdict == "suspicious" => {
                                        flagged = Some(o.line(&model));
                                        decision = Decision::Ask(format!(
                                        "your rules would let it run without asking ({}), but the second opinion flagged it",
                                        rule.label()
                                    ));
                                    }
                                    other => {
                                        auto = Some((
                                            rule,
                                            other.map(|(o, m)| o.line(&m)).unwrap_or_default(),
                                        ));
                                    }
                                }
                            }
                        }
                        // The grey middle: commands Forge can't read that stay
                        // in the folder. Your check model may let them through.
                        let only_profile = matches!(&decision, Decision::Ask(r)
                        if r.split("; ").all(|p| p == crate::permissions::ASK_FIRST));
                        let grey: Vec<&str> = actions
                            .iter()
                            .filter_map(|a| match a {
                                crate::permissions::Action::Run(c) => Some(c.as_str()),
                                _ => None,
                            })
                            .collect();
                        if only_profile
                            && grey.len() == actions.len()
                            && grey
                                .iter()
                                .all(|c| rules.for_model(c, toolbox.guard.workspace()))
                        {
                            let model_why = crate::explain::reason(&call.arguments, &said_before);
                            if let Some((o, model)) = crate::screen::opinion(
                            &env.config,
                            &env.secrets,
                            &format!("{}\n{}", task.title, task.spec),
                            &desc,
                            "Forge can't tell what this command does, so your rules let the check model decide",
                            &model_why,
                        )
                        .await
                        {
                            if o.verdict == "fits" {
                                decision = Decision::Allow;
                                auto = Some((crate::allow::Rule::Checked, o.line(&model)));
                            } else {
                                flagged = Some(o.line(&model));
                            }
                        }
                        }
                        store.add_event(run_id, "decision", &json!({
                        "tool": call.name, "action": desc,
                        "decision": match &decision { Decision::Allow => "allow", Decision::Ask(_) => "ask", Decision::Deny(_) => "deny" },
                        "reason": match &decision { Decision::Allow => auto.as_ref().map(|(r, _)| r.label()).unwrap_or(""), Decision::Ask(r) | Decision::Deny(r) => r.as_str() },
                        "rule": auto.as_ref().map(|(r, _)| *r),
                        "opinion": auto.as_ref().map(|(_, o)| o.as_str()).filter(|o| !o.is_empty()),
                    }))?;
                        if let Some((rule, opinion)) = &auto {
                            if let Err(e) = crate::allow::log(store, task.id, &desc, *rule, opinion)
                            {
                                eprintln!("could not log a command that ran without asking: {e:#}");
                            }
                        }
                        hooks.event(
                            "decision",
                            &json!({"action": desc, "decision": format!("{decision:?}")}),
                        );
                        let allowed = match decision {
                        Decision::Allow => Ok(()),
                        Decision::Deny(why) => Err(format!(
                            "Not allowed: {why}. Do not try to get around this; choose another way or call hand_back."
                        )),
                        Decision::Ask(why) => {
                            let earlier = decided.iter().position(|(a, _, _)| *a == desc);
                            let answer = if let Some(i) = earlier {
                                let (_, allow, who) = decided.remove(i);
                                if allow { Answer::Allow { by: who } } else { Answer::Deny { by: "you".into(), note: Some(who).filter(|s| !s.is_empty()) } }
                            } else {
                                // Why the model wants it, what it does and
                                // what happens next, for the card.
                                let mut details = crate::explain::details(
                                    &actions,
                                    toolbox.guard.workspace(),
                                    toolbox.undo(),
                                );
                                details.why = crate::explain::reason(&call.arguments, &said_before);
                                if call.name == "create_schedule" {
                                    if let Ok((plan, cron)) = crate::schedule_plan::plan_from_args(&call.arguments, chrono::Utc::now()) {
                                        let when = cron.as_deref().map(crate::schedule::describe);
                                        details.what = format!("{}: {}", plan.kind.label(), plan.describe(when.as_deref()));
                                    }
                                }
                                // A word on your dangerous list: say so, and
                                // never offer Always allow.
                                if let Some(w) = dangerous_word(&rules, &actions) {
                                    details.always.clear();
                                    details.always_why_not = format!("Can't be always allowed: it uses \"{w}\", which is on your dangerous list.");
                                    details.tags.insert(0, crate::explain::Tag { kind: crate::explain::Effect::System, label: format!("On your dangerous list: {w}") });
                                }
                                if !details.why.is_empty() {
                                    details.why_by = opts.model.clone();
                                }
                                // A local model's second opinion, shown on the card.
                                if let Some(o) = flagged.take() {
                                    details.opinion = o;
                                } else if let Some(o) = crate::screen::second_opinion(
                                    &env.config,
                                    &env.secrets,
                                    &format!("{}\n{}", task.title, task.spec),
                                    &desc,
                                    &why,
                                    &details.why,
                                )
                                .await
                                {
                                    details.opinion = o;
                                }
                                let id = store.create_approval(task.id, Some(run_id), &desc, &why, Some(&details))?;
                                store.add_event(run_id, "approval", &json!({"id": id, "action": desc, "reason": why, "details": details, "status": "pending"}))?;
                                let answer = hooks.approve(id, &desc, &why, &details).await;
                                let pending_still = store.get_approval(id)?.map(|a| a.status == ApprovalStatus::Pending).unwrap_or(false);
                                match &answer {
                                    Answer::Allow { by } if pending_still => { store.decide_approval(id, true, by, None)?; }
                                    Answer::Deny { by, note } if pending_still => { store.decide_approval(id, false, by, note.as_deref())?; }
                                    Answer::Later => {
                                        break 'run LoopEnd::Waiting(format!("waiting for approval #{id}: {desc}"));
                                    }
                                    _ => {}
                                }
                                store.add_event(run_id, "approval", &json!({"id": id, "status": match answer { Answer::Allow{..} => "allowed", _ => "denied" }}))?;
                                answer
                            };
                            match answer {
                                Answer::Allow { .. } => Ok(()),
                                Answer::Deny { note, .. } => Err(format!(
                                    "The person said no to: {desc}.{}",
                                    note.map(|n| format!(" They said: {n}")).unwrap_or_default()
                                )),
                                Answer::Later => unreachable!("handled above"),
                            }
                        }
                    };
                        // How well models use schedules: a schedule you added
                        // counts as the right kind, one you refused does not.
                        if call.name == "create_schedule" {
                            let said_no =
                                matches!(&allowed, Err(t) if t.starts_with("The person said no"));
                            if allowed.is_ok() || said_no {
                                let kind = call
                                    .arguments
                                    .get("kind")
                                    .and_then(Value::as_str)
                                    .unwrap_or("timetable");
                                store.add_tool_score(
                                    &opts.model,
                                    "kind",
                                    allowed.is_ok(),
                                    Some(task.id),
                                    "task",
                                    kind,
                                )?;
                            }
                        }
                        match allowed {
                            Ok(()) if call.name == "report_outcome" => {
                                match crate::schedule_plan::Report::from_args(&call.arguments) {
                                    Ok(r) => {
                                        reported = true;
                                        store.add_note(
                                            task.id,
                                            &opts.model,
                                            "outcome",
                                            &serde_json::to_string(&r)?,
                                        )?;
                                        hooks.event("outcome", &json!({"outcome": r.outcome}));
                                        format!(
                                        "Noted: {}. Forge decides from this, with any check and review score, whether the schedule runs again. Now finish your turn with a short summary.",
                                        r.outcome.replace('_', " ")
                                    )
                                    }
                                    Err(e) => format!("Error: {e:#}"),
                                }
                            }
                            Ok(()) if call.name == "check_back_later" => {
                                check_back_from_call(store, &task, run_id, &opts.model, &call)
                                    .map(|(at, note, text)| {
                                        check_back = Some((at, note));
                                        text
                                    })
                                    .unwrap_or_else(|e| format!("Error: {e:#}"))
                            }
                            Ok(()) if call.name == "create_schedule" => {
                                add_schedule_from_call(store, &task, &opts.model, &call)
                                    .unwrap_or_else(|e| format!("Error: {e:#}"))
                            }
                            Ok(()) if call.name == "update_checklist" => {
                                match checklist_from_call(&call) {
                                    Ok(items) => {
                                        store.add_note(
                                            task.id,
                                            &opts.model,
                                            "checklist",
                                            &items.to_string(),
                                        )?;
                                        hooks.event("checklist", &items);
                                        last_checklist = Some(items.clone());
                                        "Checklist updated; the person sees it live.".to_string()
                                    }
                                    Err(e) => format!("Error: {e:#}"),
                                }
                            }
                            Ok(()) if call.name == "request_tool" => {
                                let a = &call.arguments;
                                let name =
                                    crate::feedback::tool_key(a["name"].as_str().unwrap_or(""));
                                let detail = [a["what"].as_str(), a["why"].as_str()]
                                    .into_iter()
                                    .flatten()
                                    .filter(|t| !t.trim().is_empty())
                                    .collect::<Vec<_>>()
                                    .join(" · ");
                                store.add_tool_gap(
                                    Some(task.id),
                                    Some(run_id),
                                    &opts.model,
                                    "request",
                                    &name,
                                    &crate::tools::truncate_middle(&detail, 400),
                                )?;
                                crate::feedback::REQUEST_TOOL_REPLY.to_string()
                            }
                            Ok(()) if call.name == "ask_stronger_model" => {
                                ask_stronger(
                                    store,
                                    env,
                                    &task,
                                    run_id,
                                    stronger.as_ref(),
                                    &messages,
                                    &call,
                                )
                                .await
                            }
                            Ok(()) if call.name == "queue_task" => {
                                queue_task_from_call(store, &task, &opts.model, &call)
                                    .unwrap_or_else(|e| format!("Error: {e:#}"))
                            }
                            Ok(()) if call.name == "list_schedules" => store
                                .list_schedules()
                                .map(|l| crate::schedule::listing(&l))
                                .unwrap_or_else(|e| format!("Error: {e:#}")),
                            Ok(()) if call.name == "forge_activity" => {
                                let days = call
                                    .arguments
                                    .get("days")
                                    .and_then(Value::as_i64)
                                    .unwrap_or(7);
                                crate::costs::activity_text(store, &env.config, days)
                                    .unwrap_or_else(|e| format!("Error: {e:#}"))
                            }
                            Ok(()) if call.name == "update_schedule" => {
                                update_schedule_from_call(store, &call)
                                    .unwrap_or_else(|e| format!("Error: {e:#}"))
                            }
                            Ok(()) => {
                                // Sleeping or polling in a command where
                                // check_back_later fits.
                                if call.name == "run_command" {
                                    let cmd = call
                                        .arguments
                                        .get("command")
                                        .and_then(Value::as_str)
                                        .unwrap_or("");
                                    if crate::schedule_plan::waits_in_command(cmd) {
                                        store.add_tool_score(
                                            &opts.model,
                                            "wait",
                                            false,
                                            Some(task.id),
                                            "task",
                                            &crate::tools::truncate_middle(cmd, 200),
                                        )?;
                                    }
                                }
                                let out = toolbox.execute(&call).await;
                                images = out.images;
                                let spent: Vec<_> =
                                    toolbox.spent.lock().unwrap().drain(..).collect();
                                for (b, m, usd) in &spent {
                                    store.add_spend(
                                        Some(task.id),
                                        Some(run_id),
                                        b,
                                        m,
                                        0,
                                        0,
                                        *usd,
                                    )?;
                                }
                                // Keep the budget right after recording.
                                toolbox.image_budget_usd -= spent.iter().map(|s| s.2).sum::<f64>();
                                let read: Vec<_> =
                                    toolbox.readings.lock().unwrap().drain(..).collect();
                                for r in &read {
                                    store.add_event(run_id, "read", r)?;
                                }
                                let used: Vec<_> =
                                    toolbox.connection_log.lock().unwrap().drain(..).collect();
                                for (name, what, r) in used {
                                    let r = r.map_err(|e| anyhow::anyhow!(e));
                                    crate::connections::record(
                                        store,
                                        &name,
                                        &format!("task #{}", task.id),
                                        &what,
                                        &r,
                                    )?;
                                }
                                out.text
                            }
                            Err(text) => text,
                        }
                    }
                }
            };
            hooks.event(
                "tool-result",
                &json!({"name": call.name, "result": crate::tools::truncate_middle(&result, 400)}),
            );
            if fb.tool_gaps {
                note_gaps(
                    store,
                    env,
                    &task,
                    run_id,
                    &opts.model,
                    &call,
                    &result,
                    &specs,
                    &mut tool_errors,
                    &mut gaps_noted,
                )?;
            }
            let mut msg = ChatMessage::tool_result(&call, result);
            if !images.is_empty() {
                store.add_event(run_id, "image", &json!({"files": images}))?;
                if toolbox.vision {
                    msg.images = images;
                }
            }
            store.add_event(run_id, "message", &serde_json::to_value(&msg)?)?;
            messages.push(msg);
        }
    };

    // Keep each mockup the run wrote as a version for the mockup studio.
    if toolbox.guard.profile().write_files != crate::permissions::Mode::Off {
        let profile_dir = env.data_dir.join("browser-profile");
        let browser = toolbox.browser.clone();
        match crate::mockups::capture(
            store,
            &env.data_dir,
            task.id,
            run_id,
            &ws_path,
            run_started,
            browser.as_deref().map(|b| (b, profile_dir.as_path())),
        )
        .await
        {
            Ok(saved) if !saved.is_empty() => {
                let names: Vec<String> = saved
                    .iter()
                    .map(|m| format!("{} v{}", m.name, m.version))
                    .collect();
                store.add_event(run_id, "mockups", &json!({"saved": names}))?;
            }
            Ok(_) => {}
            Err(e) => {
                store.add_event(run_id, "note", &json!({"mockups": format!("{e:#}")}))?;
            }
        }
    }

    if let Some(m) = &toolbox.mcp {
        m.stop().await;
    }
    // A task's own container goes when its run ends.
    if let Some(p) = toolbox
        .sandbox
        .as_ref()
        .filter(|p| p.mode == crate::sandbox::Mode::Own)
    {
        let _ = crate::sandbox::remove(&p.docker, &p.container).await;
    }
    let samples = sampler.map(Sampler::finish).unwrap_or_default();
    store.add_samples(Some(run_id), &samples)?;
    let stats = got_stats.then_some(stats);

    // What the run produced, and what the checks and review make of it.
    let mut check: Option<CheckResult> = None;
    let mut verdict: Option<Verdict> = None;
    let mut git_summary: Option<String> = None;
    let (run_status, output, error, outcome) = match end {
        LoopEnd::Failed(e) => (
            RunStatus::Failed,
            String::new(),
            Some(e.clone()),
            Outcome::Failed(e),
        ),
        LoopEnd::Waiting(why) => (
            RunStatus::Succeeded,
            String::new(),
            None,
            Outcome::Waiting(why),
        ),
        LoopEnd::HandBack(reason) => (
            RunStatus::Succeeded,
            String::new(),
            None,
            Outcome::Waiting(format!("the model handed it back: {reason}")),
        ),
        LoopEnd::Split(steps, reason) if crate::steps::asks_first(store, &task) => {
            let proposal = crate::steps::Proposal {
                kind: "split".into(),
                parts: steps,
                goal: String::new(),
                reason,
            };
            let outcome = match crate::steps::propose(store, &task, &proposal, &opts.model) {
                Ok(()) => {
                    hooks.event("split-proposed", &json!({"parts": proposal.parts.len()}));
                    Outcome::Waiting(crate::steps::waiting_reason(&proposal))
                }
                Err(e) => Outcome::HandedBack(format!("could not split the step: {e:#}")),
            };
            (RunStatus::Succeeded, String::new(), None, outcome)
        }
        LoopEnd::MakeEpic(goal, reason) if crate::steps::asks_first(store, &task) => {
            let proposal = crate::steps::Proposal {
                kind: "epic".into(),
                parts: Vec::new(),
                goal,
                reason,
            };
            crate::steps::propose(store, &task, &proposal, &opts.model)?;
            hooks.event("epic-proposed", &json!({"goal": proposal.goal}));
            (
                RunStatus::Succeeded,
                String::new(),
                None,
                Outcome::Waiting(crate::steps::waiting_reason(&proposal)),
            )
        }
        LoopEnd::MakeEpic(goal, reason) => {
            match crate::steps::to_epic(store, &env.config.roles, &task, &goal, &opts.model) {
                Ok((epic, _)) => (
                    RunStatus::Succeeded,
                    format!(
                        "This is a project, so it became epic #{} \"{}\"{}. Its plan waits for your approval on the Epics page.",
                        epic.id,
                        epic.goal,
                        if reason.trim().is_empty() { String::new() } else { format!(" ({})", reason.trim()) }
                    ),
                    None,
                    Outcome::Done,
                ),
                Err(e) => (
                    RunStatus::Succeeded,
                    String::new(),
                    None,
                    Outcome::HandedBack(format!("could not make it an epic: {e:#}")),
                ),
            }
        }
        LoopEnd::Split(steps, reason) => {
            let outcome = match crate::steps::split(store, &task, &steps, &opts.model) {
                Ok(made) => {
                    let ids: Vec<i64> = made.iter().map(|t| t.id).collect();
                    hooks.event("split", &json!({"tasks": ids}));
                    Outcome::Split(format!(
                        "split into {} child steps{}",
                        made.len(),
                        if reason.trim().is_empty() {
                            String::new()
                        } else {
                            format!(": {}", reason.trim())
                        }
                    ))
                }
                Err(e) => Outcome::HandedBack(format!("could not split the step: {e:#}")),
            };
            (RunStatus::Succeeded, String::new(), None, outcome)
        }
        // Beyond this model: a stronger one takes it if the cloud is set up
        // and the caps allow; otherwise it waits for you, saying so.
        LoopEnd::TooHard(reason) => {
            let to_cloud = if bench {
                Err("bench tasks stay on this PC".to_string())
            } else {
                crate::cloud::escalation(&env.config, store, &task)
            };
            let outcome = match to_cloud {
                Ok((to, model)) => {
                    store.route_task(task.id, &to, &model)?;
                    store.add_note(
                        task.id,
                        "forge",
                        "message",
                        &format!("{} said this is beyond it ({reason}), so it goes to {model} on {to}, within the cloud spend caps.", opts.model),
                    )?;
                    Outcome::HandedBack(format!("too hard for {}: {reason}", opts.model))
                }
                Err(_) => Outcome::Waiting(format!(
                    "{} says this is beyond it: {reason}. Send it to a stronger model or Claude, or make it smaller",
                    opts.model
                )),
            };
            (RunStatus::Succeeded, String::new(), None, outcome)
        }
        LoopEnd::Finished(content) => {
            let mut outcome = Outcome::Done;
            // A plan becomes the epic's tasks once it covers every requirement.
            if task.kind == "plan" || task.kind == "replan" {
                match crate::planner::accept(store, &env.config.roles, &task, &content) {
                    Ok(crate::planner::Accepted::Started(made)) => {
                        let ids: Vec<i64> = made.iter().map(|t| t.id).collect();
                        store.add_event(run_id, "plan", &json!({"tasks": ids}))?;
                        hooks.event("plan", &json!({"tasks": ids}));
                    }
                    Ok(crate::planner::Accepted::Proposed) => {
                        store.add_event(run_id, "plan", &json!({"proposed": true}))?;
                        hooks.event("plan", &json!({"proposed": true}));
                    }
                    Err(why) => outcome = Outcome::HandedBack(why),
                }
            }
            // The final check of an epic: done, or re-plan what is unmet.
            if task.kind == "verify" {
                if let Err(why) = crate::epics::on_verify(store, &env.config.roles, &task, &content)
                {
                    outcome = Outcome::HandedBack(why);
                }
            }
            // 0. The role's output contract: the sections it must hand back.
            if let Some(r) = role.as_ref() {
                let missing = r.missing_sections(&content);
                if !missing.is_empty() {
                    store.add_event(
                        run_id,
                        "contract",
                        &json!({"role": r.name, "missing": missing}),
                    )?;
                    outcome = Outcome::HandedBack(format!(
                        "the answer is missing the {} role's sections: {}",
                        r.name,
                        missing.join(", ")
                    ));
                }
            }
            // What "done" meant and how much of it the run showed.
            if let Some(list) = last_checklist.as_ref().filter(|_| wants_proof) {
                let p = crate::feedback::proof(list, &messages);
                store.add_event(run_id, "proof", &serde_json::to_value(&p)?)?;
                hooks.event("proof", &json!({"summary": p.summary()}));
            }
            // 1. The project's own check command, run by Forge, or, when it
            // has none, the usual one for its folder where the task may run it.
            // (Skipped when the answer is already handed back.)
            let set_cmd = if outcome == Outcome::Done
                && !matches!(task.kind.as_str(), "plan" | "replan" | "verify")
            {
                store.get_project(&task.project)?.and_then(|p| p.check_cmd)
            } else {
                None
            };
            let guessed = match (&set_cmd, ws.as_ref()) {
                (None, Some(w))
                    if outcome == Outcome::Done
                        && fb.guess_check
                        && !planning
                        && w.repo.is_some() =>
                {
                    crate::feedback::guess_check(&w.path).filter(|c| {
                        toolbox
                            .guard
                            .check(&crate::permissions::Action::Run(c.clone()))
                            == Decision::Allow
                    })
                }
                _ => None,
            };
            let is_guess = set_cmd.is_none() && guessed.is_some();
            let check_cmd = set_cmd.or(guessed);
            if let (Some(w), Some(cmd)) = (ws.as_ref(), check_cmd) {
                hooks.event("check", &json!({"command": cmd, "guessed": is_guess}));
                // It passed just now, as the model finished: no need to run
                // it twice.
                let c = match checked_in_run.take().filter(|c| c.command == cmd) {
                    Some(c) => c,
                    None => workspace::run_check(&w.path, &cmd)
                        .await
                        .unwrap_or_else(|e| CheckResult {
                            command: cmd.clone(),
                            passed: false,
                            output: format!("{e:#}"),
                        }),
                };
                let mut data = serde_json::to_value(&c)?;
                data["guessed"] = json!(is_guess);
                store.add_event(run_id, "check", &data)?;
                // A guessed check may have failed before the task began:
                // it hands back once, then only says so.
                let handed_before = is_guess
                    && store
                        .list_notes(task.id)?
                        .iter()
                        .any(|n| n.kind == "hand-back" && n.body.contains(GUESSED_CHECK));
                if !c.passed && !handed_before {
                    outcome = Outcome::HandedBack(format!(
                        "the check `{}`{} failed:\n{}",
                        c.command,
                        if is_guess { GUESSED_CHECK } else { "" },
                        c.output
                    ));
                } else if !c.passed {
                    store.add_note(
                        task.id,
                        "forge",
                        "message",
                        &format!("`{}` still fails. It may have failed before this task began, so the task is not handed back again; look at the failures before relying on it.", c.command),
                    )?;
                }
                if is_guess {
                    // A guessed check does not count against the model.
                    check = None;
                } else {
                    check = Some(c);
                }
            }
            // 2. The alignment review, by a different model.
            if outcome == Outcome::Done {
                if let Some(reviewer) = task.reviewer.as_deref() {
                    let changes = match ws.as_ref() {
                        Some(w) if w.branch.is_some() => crate::tools::run_git(
                            &w.path,
                            &[
                                "diff".into(),
                                "HEAD".into(),
                                "--stat".into(),
                                "--patch".into(),
                            ],
                            Duration::from_secs(60),
                        )
                        .await
                        .ok(),
                        _ => None,
                    };
                    hooks.event("review", &json!({"reviewer": reviewer}));
                    match review::review(
                        backend,
                        reviewer,
                        &opts.model,
                        &task,
                        &notes,
                        &content,
                        changes.as_deref(),
                        &prompts.review.text,
                    )
                    .await
                    {
                        Ok(v) => {
                            store.add_event(run_id, "review", &serde_json::to_value(&v)?)?;
                            if !v.accept {
                                let mut why = v.reasons.join("; ");
                                if !v.unmet.is_empty() {
                                    why.push_str(&format!(" Not met: {}", v.unmet.join("; ")));
                                }
                                outcome = Outcome::HandedBack(format!(
                                    "the reviewer ({reviewer}) handed it back: {why}"
                                ));
                            }
                            verdict = Some(v);
                        }
                        Err(e) => {
                            store.add_event(
                                run_id,
                                "review",
                                &json!({"error": format!("{e:#}")}),
                            )?;
                            outcome = Outcome::Waiting(format!("the review could not run: {e:#}"));
                        }
                    }
                }
            }
            // 3. Commit, merge and push as far as the git freedom allows.
            if let Some(w) = ws.as_ref() {
                let message = format!("Forge task {}: {}", task.id, task.title.trim());
                let green = outcome == Outcome::Done;
                match workspace::finish(
                    w,
                    profile.git_freedom,
                    &message,
                    green && check.as_ref().map(|c| c.passed).unwrap_or(true),
                )
                .await
                {
                    Ok(o) => {
                        store.add_event(run_id, "git", &serde_json::to_value(&o)?)?;
                        git_summary = Some(o.summary);
                    }
                    Err(e) => git_summary = Some(format!("git step failed: {e:#}")),
                }
            }
            (RunStatus::Succeeded, content, None, outcome)
        }
    };

    // Step history: what this step changed.
    if let Some(w) = ws.as_ref() {
        let meta = crate::history::Meta {
            outcome: Some(outcome_name(&outcome).to_string()),
            ..step_meta.clone()
        };
        if let Some(why) = crate::history::after_run(&env.data_dir, &w.path, &meta).await {
            store.add_event(run_id, "note", &json!({ "history": why }))?;
        }
    }
    store.finish_run(
        run_id,
        run_status,
        &output,
        error.as_deref(),
        stats.as_ref(),
    )?;
    store.set_run_result(
        run_id,
        &RunResult {
            outcome: outcome_name(&outcome).into(),
            kind: task.kind.clone(),
            role: task.role.clone(),
            check_passed: check.as_ref().map(|c| c.passed),
            review_accepted: verdict.as_ref().map(|v| v.accept),
            skill: Some(skill_of(&task)),
        },
    )?;
    let walkthrough =
        crate::walkthrough::write(store, &env.data_dir, run_id, &outcome_text(&outcome))
            .ok()
            .map(|p| p.to_string_lossy().into_owned());
    // What this try did, for the next one to do differently.
    if let Outcome::HandedBack(why) = &outcome {
        if fb.last_try {
            let note =
                crate::feedback::last_try(&opts.model, why, &messages, last_checklist.as_ref());
            store.add_note(task.id, "forge", crate::feedback::LAST_TRY_NOTE, &note)?;
        }
    }
    let outcome = settle_task(store, env, &task, outcome)?;

    Ok(RunReport {
        run_id,
        backend: backend.name().to_string(),
        task_id: task.id,
        status: run_status,
        outcome,
        output,
        error,
        stats,
        resources: store.resource_summary(run_id)?,
        steps,
        workspace: ws.map(|w| w.path.to_string_lossy().into_owned()),
        check,
        review: verdict,
        git: git_summary,
        walkthrough,
    })
}

/// How many times a run asks a model to carry on after it stopped short.
pub const MAX_NUDGES: usize = 2;

/// How long Ollama keeps a task's model loaded after its last request.
pub const KEEP_LOADED: &str = "30m";

/// Times a run hands a failing check back to the model to fix, before the
/// task is handed back.
pub const MAX_FIX_ROUNDS: usize = 3;
