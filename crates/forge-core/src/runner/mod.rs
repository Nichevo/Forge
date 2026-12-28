//! Runs one task: the model works with its tools until it is done, asks you
//! something, hands the task back, or runs out of steps. Then the project's
//! checks and the alignment review decide whether the task is done.
//!
//! Every message, decision and result is appended to the run's event log,
//! so a run can be replayed, and a task can be rewound to any step and
//! forked with a correction.

use crate::Locked;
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
mod repeats;
mod textcalls;
mod wrapup;
pub use finish::*;
mod window;
pub use window::*;
mod done;
mod setup;
use done::{alignment_review, commit_work, final_check};
use setup::{set_up_tools, Setup};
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
    /// Out of model turns: why, and what it wrote up with its tools taken
    /// away.
    OutOfTurns(String, String),
}

/// Run a task once. See the module docs for what happens.
///
/// Model and tool errors are recorded on the run and returned in the
/// report rather than as `Err`; `Err` means Forge itself could not proceed
/// (for example, the database failed).
#[allow(clippy::too_many_lines)] // the task run loop; split it when it next changes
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
                // A mixture-of-experts model bigger than the GPU runs
                // partly from RAM: its window counts this PC's RAM too.
                let moe = rec
                    .as_ref()
                    .is_some_and(|m| crate::models::is_moe(&m.name, m.family.as_deref()));
                crate::models::auto_context_spill(
                    moe,
                    rec.as_ref().and_then(|m| m.size_mb),
                    rec.as_ref().and_then(|m| m.kv_per_token),
                    max,
                    crate::router::vram_mb(backend),
                    (moe && backend.config().is_local())
                        .then(crate::models::ram_total_mb)
                        .flatten(),
                    mc.context,
                    mc.max_context,
                )
            } else {
                crate::models::context_for(mc.context, max)
            }
        })
    });
    // Small-window mode: you held this model to a smaller window.
    let num_ctx = num_ctx.map(|n| crate::tuning::capped(store, &opts.model, n));
    // A model server of your own (SGLang, vLLM) runs with a fixed window
    // and refuses anything longer, so fold older steps before it fills.
    let num_ctx = match num_ctx {
        Some(n) => Some(n),
        None => server_window(backend, &opts.model).await,
    };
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
    if let Some(w) = ws.as_ref().filter(|w| w.fresh) {
        project_setup(store, &task, w, run_id).await?;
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
        // Old tests put back for a check that was cut short go away first.
        crate::checks::kept::recover(&w.path);
        if let Some(why) = crate::history::before_run(&env.data_dir, &w.path, &step_meta).await {
            store.add_event(run_id, "note", &json!({ "history": why }))?;
        }
    }

    let Setup {
        mut toolbox,
        space_kind,
        bench,
        fb,
        planning,
        schedule_kind,
        stronger,
        cloud,
        no_sandbox,
    } = set_up_tools(
        store,
        env,
        backend,
        &task,
        opts,
        &profile,
        ws.as_ref(),
        &ws_path,
        run_id,
    )
    .await?;
    // Every task gets the everyday tools (date and time, calculator, …),
    // unless the model is known not to take tools at all.
    let model_takes_tools = store
        .list_models(Some(backend.name()))?
        .iter()
        .find(|m| m.name == opts.model)
        .is_none_or(|m| m.can_use_tools());
    // How this model is asked: its sampling and whether its thinking is
    // kept between turns. A bench round of a tuning trial asks its way.
    let tuning = match crate::bench::tuning_for(store, &task)? {
        Some(t) => t,
        None => crate::tuning::get(store, &opts.model)?,
    };
    let mut specs = if model_takes_tools {
        toolbox.specs()
    } else {
        Vec::new()
    };
    // Freehand: a strong model gets a short prompt, the shell only and a
    // meter, when the bench (or you) found it does better that way.
    let merging = matches!(task.minds, 1 | crate::pair::ON) && !earlier.is_empty();
    let freehand = !merging
        && crate::freehand::applies(
            tuning.freehand,
            cloud,
            &crate::freehand::load(store)?,
            &task.kind,
            specs.iter().any(|s| s.name == "run_command"),
        );
    // my_context: the model sees and manages its own history and budget
    // (freehand runs, and models whose tuning turns it on).
    let self_view = !specs.is_empty()
        && !PLANNING_KINDS.contains(&task.kind.as_str())
        && (freehand || tuning.own_context);
    if self_view {
        specs.push(crate::selfview::spec());
    }
    if freehand {
        specs.retain(|s| crate::freehand::TOOLS.contains(&s.name.as_str()));
    }
    // Planning and checking only read: they never add schedules or facts.
    // The steps they plan do that.
    if PLANNING_KINDS.contains(&task.kind.as_str()) {
        specs.retain(|s| !ACTING_TOOLS.contains(&s.name.as_str()));
    }
    // Lean tools: the step sees the tools it needs; the rest are one
    // more_tools call (or a call by name) away.
    // Your say per tool: Never takes it out, Always and pins add it.
    let lean_settings = crate::lean::load(store)?;
    let places = crate::lean::places(store, &task);
    lean_settings.remove_never(&mut specs, &places);
    let mut all_specs = specs.clone();
    let lean_on = !specs.is_empty()
        && !freehand
        && !PLANNING_KINDS.contains(&task.kind.as_str())
        && lean_settings.on;
    let own_tools: Vec<String> = toolbox
        .mcp
        .as_ref()
        .map(|m| m.tools.iter().map(|t| t.spec.name.clone()).collect())
        .unwrap_or_default();
    let mut offered_why = crate::lean::starting_why(&task, &notes, &all_specs, &own_tools);
    lean_settings.add_chosen(&mut offered_why, &all_specs, &places);
    let mut tools_on: std::collections::BTreeSet<String> = offered_why.keys().cloned().collect();
    if self_view {
        tools_on.insert(crate::selfview::TOOL.into());
    }
    if lean_on {
        specs = crate::lean::shown(&all_specs, &tools_on);
    }

    let means = Means {
        tools: uses_tools,
        files: toolbox.reader.is_some(),
        sees: toolbox.vision,
    };
    // Opening messages: fresh, or carried over from an earlier run.
    let mut messages = match opts.resume_from {
        Some((from, upto)) => {
            let mut m = store.messages_until(from, upto)?;
            drop_empty_turns(&mut m);
            if m.is_empty() {
                m = build_messages(
                    &task,
                    &notes,
                    ws.as_ref().map(|w| w.path.as_path()),
                    means,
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
                means,
                role.as_ref(),
                &earlier,
                &prompts,
            );
            let names: Vec<&str> = specs.iter().map(|s| s.name.as_str()).collect();
            // Folders Docker could not see last time are not promised.
            let seen_reads: Vec<(std::path::PathBuf, String)> = toolbox
                .sandbox
                .as_ref()
                .map(|p| {
                    let skipped = crate::sandbox::skipped_reads(&p.data_dir, &p.container);
                    p.reads
                        .iter()
                        .filter(|(h, _)| !skipped.contains(&h.display().to_string()))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            let conn_brief = names
                .contains(&"read_connection")
                .then(|| crate::connections::brief(&toolbox.connections))
                .flatten();
            for brief in [
                environment(
                    &names,
                    no_sandbox.as_deref(),
                    toolbox.contain_all,
                    &seen_reads,
                ),
                conn_brief,
            ]
            .into_iter()
            .flatten()
            {
                if let Some(sys) = m.iter_mut().find(|x| x.role == "system") {
                    sys.content.push_str("\n\n");
                    sys.content.push_str(&brief);
                }
            }
            for r in attach_readings(&toolbox, &notes, &mut m).await {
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
    // A schedule shown as a Report: write the answer as one issue.
    if let Some(name) = crate::reports::schedule_of(task.batch.as_deref()) {
        if crate::reports::report_names(store).is_ok_and(|r| r.contains(name)) && !planning {
            about.push_str("\n\n");
            about.push_str(crate::reports::WRITE_GUIDE);
        }
    }
    if let Some(rules) = crate::rules::paragraph(store, &task.project) {
        about.push_str("\n\n");
        about.push_str(&rules);
    }
    if let (Some(d), true) = (toolbox.docs.as_ref(), !specs.is_empty()) {
        about.push_str("\n\n");
        about.push_str(&d.note());
    }
    // Your saved commands for the project: the usual way to build, test
    // or run things there, so the model uses the same ones.
    if ws.is_some() && !specs.is_empty() {
        let root = store
            .get_project(&task.project)
            .ok()
            .flatten()
            .and_then(|p| p.root);
        let saved = crate::commands::project_with_files(store, &task.project, root.as_deref())
            .unwrap_or_default();
        if let Some(note) = crate::commands::note_for_model(&saved) {
            about.push_str("\n\n");
            about.push_str(&note);
        }
    }
    // The file the person has open on the Code page in this project, and
    // what they selected, so "this function" means something.
    if !planning {
        if let Some(note) = crate::editor::focus_note(&task.project) {
            about.push_str("\n\n");
            about.push_str(&note);
        }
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
            .or_else(|| crate::guardrails::command_in(&w.path))
            .or_else(|| {
                fb.guess_check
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
    if freehand {
        specs.retain(|s| crate::freehand::TOOLS.contains(&s.name.as_str()));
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
    // Freehand: the short prompt replaces the instructions, keeping the
    // workspace, the time and your rules.
    if freehand && opts.resume_from.is_none() {
        let rules = crate::rules::paragraph(store, &task.project);
        if let Some(sys) = messages.iter_mut().find(|m| m.role == "system") {
            sys.content = crate::freehand::system(
                ws.as_ref().map(|w| w.path.as_path()),
                &crate::everyday::now_line(toolbox.timezone),
                rules.as_deref(),
            );
        }
    }
    // The brief: what memory, past tasks, the docs and git history say
    // about this task, numbered so the model can cite it (a fresh start).
    let mut brief_sources: Vec<crate::brief::Source> = Vec::new();
    if opts.resume_from.is_none() && env.config.brief.on && !freehand {
        let inputs = crate::brief::Inputs {
            store,
            task: &task,
            memory: toolbox.memory.as_ref(),
            facts: env.config.memory.recall,
            docs: toolbox.docs.as_ref(),
            repo_folder: ws
                .as_ref()
                .filter(|w| w.repo.is_some())
                .map(|w| w.path.as_path()),
            cloud,
        };
        brief_sources = crate::brief::gather(&env.config.brief, &inputs);
        if let (false, Some(first_user)) = (
            brief_sources.is_empty(),
            messages.iter_mut().find(|m| m.role == "user"),
        ) {
            first_user
                .content
                .push_str(&crate::brief::prompt_text(&brief_sources));
        }
    } else if opts.resume_from.is_none() && !freehand {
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
    // The thinking level picked for this task (think.rs): one line on how
    // long to think, on a fresh start only (a resumed run has it already).
    let think_level = crate::think::for_task(store, task.id)?;
    if opts.resume_from.is_none() {
        if let (Some(line), Some(sys)) = (
            think_level.and_then(|l| l.instruction()),
            messages.iter_mut().find(|m| m.role == "system"),
        ) {
            sys.content.push_str("\n\n");
            sys.content.push_str(line);
        }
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
    if freehand {
        store.add_event(run_id, "note", &json!({"freehand": true}))?;
    }
    let mut meter = crate::freehand::Meter::new(
        &crate::costs::effective(store, &env.config.costs)
            .map(|c| c.currency)
            .unwrap_or_else(|_| "USD".into()),
        opts.max_steps,
        num_ctx,
    );
    meter.epic = task
        .epic_id
        .and_then(|e| crate::freehand::epic_line(store, &env.config, e));
    // The tools it was offered, for the health report's feature use.
    store.add_event(
        run_id,
        "offered",
        &json!({
            "tools": specs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            "why": specs.iter().filter_map(|s| offered_why.get(&s.name).map(|w| (s.name.clone(), w.clone()))).collect::<std::collections::BTreeMap<_, _>>(),
        }),
    )?;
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
    let sampling = tuning.profile(&opts.model);
    let mut chat_opts = ChatOptions {
        num_ctx,
        // A research pair's drafter runs as creative as Settings ask.
        temperature: opts
            .temperature
            .or_else(|| crate::pair::turn_temperature(store, &task))
            .or(sampling.temperature),
        top_p: sampling.top_p,
        top_k: sampling.top_k,
        min_p: sampling.min_p,
        keep_alive: (on_ollama && backend.config().is_local()).then(|| KEEP_LOADED.to_string()),
        // A level picked for the task wins; unset, a thinking model thinks
        // hard on plans and retries. Ollama refuses `think` for a model
        // that can't think, so it only goes to one that can.
        think: match think_level {
            Some(l) if thinks || !on_ollama => Some(l.thinks()),
            _ => (thinks && (planning || task.handbacks > 0)).then_some(true),
        },
        think_level: think_level
            .filter(|l| l.thinks())
            .map(|l| l.as_str().to_string()),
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
    // Told once to wait for or stop its background commands before finishing.
    let mut background_nudged = false;
    let mut check_back: Option<(chrono::DateTime<chrono::Utc>, String)> = None;
    let mut tool_errors: std::collections::HashMap<String, usize> = Default::default();
    let mut repeats = repeats::Repeats::default();
    let mut gaps_noted: std::collections::HashSet<String> = Default::default();
    // Tokens in use after the last turn, to shorten older steps in time.
    let mut last_used = 0u64;
    // Turns that filled the whole window before any answer came out (a
    // thinking model thinks until the window is full): each one folds
    // older steps and leaves half the window for thinking and the answer.
    let mut out_of_room = 0usize;
    let mut fold_now = false;
    // The most of the window the conversation may take, once known.
    let mut room_budget: Option<u64> = None;
    // Steps folded into a summary, kept whole for recall_steps; what the
    // model read on its last turn; sources the run drew on.
    let mut folded = crate::recall::Folded::default();
    let mut last_prompt = 0u64;
    let mut sources_seen: std::collections::HashSet<(String, String)> = Default::default();
    for src in &brief_sources {
        sources_seen.insert((src.kind.clone(), src.label.clone()));
        store.add_event(run_id, "source", &json!({"from": "brief", "source": src}))?;
    }
    let mut nudged_split = false;
    // What Forge looks at itself when the model says it is done. Bench and
    // trial runs are left alone, so their rounds stay comparable.
    let mut shown = crate::shown::Shown::new(
        &fb,
        !planning && !crate::bench::is_bench(&task) && !crate::grading::is_test_batch(&task),
        &messages,
    );
    // How often older steps were cut to fit: each cut makes the server
    // read the conversation afresh (it can't reuse its prompt cache).
    let mut trims = 0usize;

    // Tool calls left without results by an earlier run (a question or an
    // approval that was waiting) are handled first.
    let mut pending: Vec<ToolCall> = unanswered_calls(&messages);
    // Forge stopped while the run before was going (an update, a restart,
    // a crash): calls that change things may already have happened, so
    // they are not run again blindly, and the model is told.
    if let Some((from, _)) = opts.resume_from {
        if store.stopped_midway(from)? {
            let (redo, answered) = after_stop(std::mem::take(&mut pending));
            for m in answered {
                store.add_event(run_id, "message", &serde_json::to_value(&m)?)?;
                messages.push(m);
            }
            pending = redo;
            if pending.is_empty() {
                let m = ChatMessage::user(CARRY_ON_AFTER_STOP);
                store.add_event(run_id, "message", &serde_json::to_value(&m)?)?;
                messages.push(m);
            }
            store.add_event(run_id, "note", &json!({"carried_on_after_stop": from}))?;
            hooks.event("resumed", &json!({"after_stop": from}));
        }
    }

    // Messages you send while it works are passed on at its next step.
    let mut last_note = store
        .list_notes(task.id)?
        .iter()
        .map(|n| n.id)
        .max()
        .unwrap_or(0);
    // Files you attached that it has been given already: the opening
    // messages, and those of a run carried on, name each one.
    let mut given: std::collections::HashSet<i64> = store
        .list_notes(task.id)?
        .iter()
        .filter(|n| n.kind == "attachment")
        .filter(|n| messages.iter().any(|m| m.content.contains(n.body.trim())))
        .map(|n| n.id)
        .collect();
    let end: LoopEnd = 'run: loop {
        // Calls carried over from the run before (a question, an approval
        // or a hand-back you have since replied to) are answered first.
        let carried_over = !pending.is_empty();
        let calls: Vec<ToolCall> = if !pending.is_empty() {
            std::mem::take(&mut pending)
        } else {
            if steps >= opts.max_steps {
                // One last turn without tools to write up what it has,
                // rather than end with nothing to show.
                if let Some((ask, reply)) =
                    wrapup::write_up(backend, &opts.model, &messages, &chat_opts).await
                {
                    stats.add(&reply.stats);
                    got_stats = true;
                    store.add_event(run_id, "message", &serde_json::to_value(&ask)?)?;
                    let msg = ChatMessage::assistant(reply.content.clone(), Vec::new());
                    store.add_event(run_id, "message", &serde_json::to_value(&msg)?)?;
                    store.add_event(run_id, "note", &json!({"out_of_turns": "wrote up"}))?;
                    break LoopEnd::OutOfTurns(
                        wrapup::stopped(opts.max_steps, true),
                        visible(&reply.content).trim().to_string(),
                    );
                }
                break LoopEnd::Failed(wrapup::stopped(opts.max_steps, false));
            }
            // A few turns before the last: say so, and to write up.
            if wrapup::should_warn(steps, opts.max_steps) {
                let m = ChatMessage::user(wrapup::warning(opts.max_steps - steps, opts.max_steps));
                store.add_event(run_id, "message", &serde_json::to_value(&m)?)?;
                store.add_event(run_id, "nudge", &json!({"why": "turns nearly used"}))?;
                hooks.event("nudge", &json!({"why": "turns nearly used"}));
                messages.push(m);
            }
            // Step aside while something important uses the PC.
            if let Some(flag) = &opts.step_aside {
                let why = flag.locked().clone();
                if let Some(why) = why {
                    store.add_event(run_id, "paused", &json!({"why": why}))?;
                    hooks.paused(Some(&why));
                    while flag.locked().is_some() {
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
                if fold_now || last_used.max(estimate) * 4 >= window as u64 * 3 {
                    fold_now = false;
                    if let Some(cut) = compact_range(&messages) {
                        folded.keep(&messages[cut.clone()]);
                        if !all_specs.iter().any(|s| s.name == "recall_steps") {
                            let sp = crate::tools::spec(
                                "recall_steps",
                                crate::recall::TOOL_NOTE,
                                json!({"type":"object","properties":{"query":{"type":"string","description":"Words to look for: a file name, a function, an error, a number."}},"required":["query"]}),
                            );
                            all_specs.push(sp.clone());
                            tools_on.insert("recall_steps".into());
                            if lean_on {
                                specs = crate::lean::shown(&all_specs, &tools_on);
                            } else {
                                specs.push(sp);
                            }
                        }
                        let summary = summarise_steps(
                            backend,
                            &opts.model,
                            &messages[cut.clone()],
                            &chat_opts,
                        )
                        .await;
                        let n = cut.len();
                        let note = ChatMessage::user(compaction_note(
                            n,
                            &summary,
                            &messages[cut.clone()],
                            last_checklist.as_ref(),
                            ws.as_ref().map(|w| w.path.as_path()),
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
                let budget = room_for_prompt(window, out_of_room)
                    .saturating_sub(crate::lean::spec_tokens(&specs))
                    .max(window as u64 / 4);
                room_budget = Some(budget);
                let shortened = fit_to_window(&mut messages, budget);
                if shortened > 0 {
                    trims += 1;
                    store.add_event(
                        run_id,
                        "note",
                        &json!({"shortened": shortened, "window": window}),
                    )?;
                    hooks.event("shortened", &json!({"messages": shortened}));
                }
            }
            let notes = store.list_notes(task.id)?;
            let files: Vec<Note> = notes
                .iter()
                .filter(|n| n.kind == "attachment" && n.author == "you" && given.insert(n.id))
                .cloned()
                .collect();
            if !files.is_empty() {
                let (m, read) = hand_over(&toolbox, &files).await;
                for r in read {
                    store.add_event(run_id, "read", &r)?;
                }
                store.add_event(run_id, "message", &serde_json::to_value(&m)?)?;
                hooks.event("message", &json!({"from": "you"}));
                messages.push(m);
            }
            for n in notes {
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
            // Background commands that ended since the last turn: their
            // output comes back without being asked for.
            for job in crate::background::take_ended(Some(task.id)) {
                let m = ChatMessage::user(format!("[Forge: {}]", job.report()));
                store.add_event(run_id, "message", &serde_json::to_value(&m)?)?;
                store.add_event(
                    run_id,
                    "note",
                    &json!({"background_ended": {"id": job.id, "command": job.command, "state": job.state, "seconds": job.seconds()}}),
                )?;
                hooks.event("background", &json!({"id": job.id, "state": job.state}));
                messages.push(m);
            }
            // Folded steps that match what the model is doing now come
            // back on their own, a few at a time.
            // Not when they would overfill the window again: a turn that
            // starts full has no room left to answer.
            if let Some(back) = folded
                .bring_back(&crate::recall::now_query(&messages))
                .filter(|back| {
                    room_budget.is_none_or(|b| {
                        estimate_tokens(&messages) + (back.chars().count() / 3) as u64 <= b
                    })
                })
            {
                let m = ChatMessage::user(back);
                store.add_event(run_id, "message", &serde_json::to_value(&m)?)?;
                store.add_event(run_id, "note", &json!({"recalled": folded.recalled}))?;
                hooks.event("recalled", &json!({"pieces": folded.recalled}));
                messages.push(m);
            }
            // Counted the same way as the whole task below, so the two
            // compare (a server's own count can leave out its cache).
            last_prompt = estimate_tokens(&messages);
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
            // The model server could not read the tool call the model
            // wrote (Ollama: "expected element type <function> but have
            // <parameter>"): ask again, then once more with a word on it,
            // rather than fail the whole run on one garbled turn.
            let mut garbled = 0;
            while garbled < 2
                && result
                    .as_ref()
                    .is_err_and(|e| garbled_call(&format!("{e:#}")))
            {
                garbled += 1;
                store.add_event(run_id, "note", &json!({"garbled_tool_call": garbled}))?;
                let mut again = messages.clone();
                if garbled == 2 {
                    again.push(ChatMessage::user(GARBLED_NUDGE));
                }
                result = backend
                    .chat(&opts.model, &again, &specs, &chat_opts, |t| hooks.token(t))
                    .await;
            }
            let mut reply = match result {
                Ok(r) => r,
                Err(e) => {
                    // The work was finished and Forge only asked for a fix:
                    // the answer stands, with what Forge saw under it.
                    if let Some(answer) = shown.stands_without(&messages) {
                        store.add_event(
                            run_id,
                            "note",
                            &json!({"fix_not_made": format!("{e:#}")}),
                        )?;
                        break LoopEnd::Finished(answer);
                    }
                    break LoopEnd::Failed(format!("{e:#}"));
                }
            };
            // A call written into the answer as text is run as a call.
            if reply.tool_calls.is_empty() && !specs.is_empty() {
                let offered: Vec<&str> = specs.iter().map(|s| s.name.as_str()).collect();
                let (calls, rest) = textcalls::rescue(&reply.content, &offered);
                if !calls.is_empty() {
                    store.add_event(
                        run_id,
                        "note",
                        &json!({"text_tool_calls": calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>()}),
                    )?;
                    reply.tool_calls = calls;
                    reply.content = rest;
                    reply.raw = None;
                }
            }
            stats.add(&reply.stats);
            got_stats = true;
            // How full the context window is, for the live view.
            if let Some(window) = num_ctx {
                let used = reply.stats.prompt_tokens + reply.stats.completion_tokens;
                if used > 0 {
                    last_used = used;
                    let reading = json!({"used": used, "window": window});
                    store.add_event(run_id, "context", &reading)?;
                    hooks.event("context", &reading);
                }
            }
            meter.tokens += reply.stats.prompt_tokens + reply.stats.completion_tokens;
            meter.in_context = last_used;
            meter.turns = steps;
            if cloud {
                let usd = env
                    .config
                    .cloud
                    .cost(&opts.model, &reply.stats)
                    .unwrap_or(0.0);
                meter.cost += usd
                    * crate::costs::effective(store, &env.config.costs)
                        .map(|c| c.per_usd)
                        .unwrap_or(1.0);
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
            // A thinking model's thinking goes back with its turn only when
            // its tuning keeps it; other raw parts (Claude's) always do.
            msg.raw = reply
                .raw
                .clone()
                .filter(|raw| tuning.keep_thinking || raw.get("thinking").is_none());
            store.add_event(run_id, "message", &serde_json::to_value(&msg)?)?;
            messages.push(msg);
            // The whole window filled before any answer came out: asking it
            // to carry on with the same conversation fills it again. Fold
            // older steps, leave half the window for the answer, and the
            // second time turn its thinking off.
            if reply.tool_calls.is_empty()
                && visible(&reply.content).is_empty()
                && out_of_room < MAX_ROOM_RETRIES
                && num_ctx.is_some_and(|w| {
                    filled_window(reply.stats.prompt_tokens + reply.stats.completion_tokens, w)
                })
            {
                out_of_room += 1;
                fold_now = true;
                messages.pop();
                let think_off = out_of_room >= 2 && thinks && can_turn_off_thinking(&opts.model);
                if think_off {
                    chat_opts.think = Some(false);
                }
                let why = json!({"why": "ran out of room before answering", "round": out_of_room, "thinking_off": think_off});
                store.add_event(run_id, "nudge", &why)?;
                hooks.event("nudge", &why);
                let ask = ChatMessage::user(ROOM_NUDGE.to_string());
                store.add_event(run_id, "message", &serde_json::to_value(&ask)?)?;
                messages.push(ask);
                continue;
            }
            if reply.tool_calls.is_empty() {
                // Small models often stop with nothing, only thinking, or
                // "Let me check…" and no tool call. Ask them to carry on.
                if let Some(why) = unfinished(&reply.content, !specs.is_empty())
                    .filter(|_| !crate::moments::says_it_kept(&messages, &reply.content))
                {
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
                        break LoopEnd::HandBack(if out_of_room > 0 {
                            format!(
                                "the model ran out of room in its {}k context window before it could answer, \
                                 even after Forge folded older steps to make room",
                                num_ctx.unwrap_or(0) / 1024
                            )
                        } else {
                            format!(
                                "the model stopped without an answer, even after being asked {MAX_NUDGES} times to carry on"
                            )
                        });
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
                    let passed_already = shown.words_only && checked_in_run.is_some();
                    if fix_rounds < MAX_FIX_ROUNDS && tried && !passed_already {
                        hooks.event("check", &json!({"command": cmd, "in_run": true}));
                        let c = Box::pin(crate::checks::run_where(&toolbox, &w.path, cmd)).await;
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
                // Forge looks at the result itself: quotations and links, the
                // page it built, the documents it wrote.
                let request = asked_for(&task, &store.list_notes(task.id)?);
                let place = crate::shown::Place {
                    backend,
                    model: &opts.model,
                    task: &task,
                    toolbox: &toolbox,
                    folder: &ws_path,
                    data_dir: &env.data_dir,
                    run_id,
                    started: run_started,
                    request: &request,
                };
                let (fix, used) = Box::pin(shown.look(
                    &place,
                    &visible(&reply.content),
                    steps + 2 < opts.max_steps,
                ))
                .await?;
                if used.prompt_tokens > 0 {
                    stats.add(&used);
                    meter.tokens += used.prompt_tokens + used.completion_tokens;
                    if cloud {
                        let model = task.reviewer.as_deref().unwrap_or(&opts.model);
                        let usd = env.config.cloud.cost(model, &used).unwrap_or(0.0);
                        store.add_spend(
                            Some(task.id),
                            Some(run_id),
                            backend.name(),
                            model,
                            used.prompt_tokens,
                            used.completion_tokens,
                            usd,
                        )?;
                    }
                }
                if let Some(fix) = fix {
                    store.add_event(
                        run_id,
                        "nudge",
                        &json!({"why": "Forge looked at the result", "saw": shown.report}),
                    )?;
                    hooks.event("nudge", &json!({"why": "Forge looked at the result"}));
                    let ask = ChatMessage::user(fix);
                    store.add_event(run_id, "message", &serde_json::to_value(&ask)?)?;
                    messages.push(ask);
                    continue;
                }
                // Finishing with commands still running in the background:
                // say so once, so it can wait for their result.
                if !background_nudged && crate::background::running_for(Some(task.id)) > 0 {
                    background_nudged = true;
                    let running: Vec<String> = crate::background::for_task(task.id)
                        .into_iter()
                        .filter(|j| j.state == crate::background::State::Running)
                        .map(|j| format!("#{} `{}`", j.id, j.command))
                        .collect();
                    store.add_event(
                        run_id,
                        "nudge",
                        &json!({"why": "background commands running"}),
                    )?;
                    hooks.event("nudge", &json!({"why": "background commands running"}));
                    let ask = ChatMessage::user(format!(
                        "[Forge: still running in the background: {}. They are stopped when you finish. \
                         If your answer depends on them, wait with check_command; otherwise finish again.]",
                        running.join(", ")
                    ));
                    store.add_event(run_id, "message", &serde_json::to_value(&ask)?)?;
                    messages.push(ask);
                    continue;
                }
                break LoopEnd::Finished(shown.whole_answer(reply.content));
            }
            reply.tool_calls
        };

        for mut call in calls {
            // Small slips put right first: another kit's tool name, a list
            // sent as text, an argument under a near name.
            let repaired = crate::tools::repair::fix(&mut call, &all_specs);
            if !repaired.is_empty() {
                store.add_event(
                    run_id,
                    "repaired",
                    &json!({"name": call.name, "was": repaired.was, "fixes": repaired.fixes}),
                )?;
            }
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
                store.add_event(
                    run_id,
                    "offered",
                    &json!({"tools": [call.name], "why": {call.name.clone(): "the model called it by name"}}),
                )?;
            }
            let result: String = if lean_on && call.name == crate::lean::MORE_TOOLS {
                let (mut text, turned) =
                    crate::lean::answer(&all_specs, &mut tools_on, &call.arguments);
                specs = crate::lean::shown(&all_specs, &tools_on);
                store.add_event(run_id, "note", &json!({"tools_on": turned}))?;
                if !turned.is_empty() {
                    let why: std::collections::BTreeMap<&String, &str> = turned
                        .iter()
                        .map(|t| (t, "the model turned it on with more_tools"))
                        .collect();
                    store.add_event(run_id, "offered", &json!({"tools": turned, "why": why}))?;
                }
                if turned.iter().any(|t| t == "create_schedule") {
                    text.push_str("\n\n");
                    text.push_str(crate::schedule_plan::GUIDE);
                }
                text
            } else if call.name == crate::selfview::TOOL && self_view {
                self_view_answer(
                    store,
                    env,
                    &task,
                    run_id,
                    hooks,
                    &call,
                    &meter,
                    &mut messages,
                    &mut folded,
                    &mut specs,
                    &mut all_specs,
                    &mut tools_on,
                )?
            } else if call.name == "recall_steps" {
                let q = call
                    .arguments
                    .get("query")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                folded.answer(q)
            } else if call.name == "run_check" && loop_check.is_some() {
                let cmd = loop_check.clone().unwrap_or_default();
                match ws.as_ref() {
                    Some(w) => {
                        hooks.event("check", &json!({"command": cmd, "asked": true}));
                        let c = Box::pin(crate::checks::run_where(&toolbox, &w.path, &cmd)).await;
                        format!(
                            "`{cmd}` {}:\n{}",
                            if c.passed { "passed" } else { "failed" },
                            crate::tools::truncate_middle(c.output.trim(), 6_000)
                        )
                    }
                    None => "Error: this task has no folder to check".to_string(),
                }
            } else {
                match toolbox.plan(&call) {
                    Err(e) => format!("Error: {e:#}"),
                    // A turn that may not ask (a research pair's) and asked
                    // anyway, in text say: it goes on with its own pick.
                    Ok(Plan::AskHuman(asked)) if !toolbox.may_ask_human => {
                        let picks = asked.recommended_reply().unwrap_or_default();
                        format!("{NO_ASKING}\n{picks}").trim_end().to_string()
                    }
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
                            // What it wrote with the question, and the files it
                            // refers to, so you can judge what it asks about.
                            let said = messages
                                .iter()
                                .rev()
                                .find(|m| m.role == "assistant")
                                .map(|m| {
                                    crate::variety::strip_thinking(&m.content)
                                        .trim()
                                        .to_string()
                                })
                                .filter(|t| !t.is_empty() && t.trim() != q.trim())
                                .map(|t| crate::tools::truncate_middle(&t, 6_000))
                                .unwrap_or_default();
                            let named: Vec<String> = call.arguments["show"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|v| v.as_str().map(String::from))
                                .collect();
                            let shown =
                                crate::question::shown_files(&ws_path, &named, &[&said, &q]);
                            let mut asked_v = serde_json::to_value(&asked)?;
                            if !said.is_empty() {
                                asked_v["said"] = json!(said);
                            }
                            if !shown.is_empty() {
                                asked_v["shown"] = json!(shown);
                            }
                            let data = json!({"question": q, "asked": asked_v});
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
                    // Handed back on the run before: your reply (or Run
                    // pressed again) answers it, so the model carries on
                    // instead of handing back again before it reads it.
                    Ok(Plan::HandBack(..)) if carried_over => {
                        let told = reply_after_hand_back(&notes);
                        store.add_event(
                            run_id,
                            "note",
                            &json!({"hand_back_answered": told.is_some()}),
                        )?;
                        told.unwrap_or_else(|| RUN_AGAIN_AFTER_HAND_BACK.to_string())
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
                                // What Forge read in the code it runs, so the
                                // check model judges the script, not just its name.
                                let read = crate::explain::details(
                                    &actions,
                                    toolbox.guard.workspace(),
                                    toolbox.undo(),
                                );
                                match crate::screen::look(
                                    &env.config,
                                    &env.secrets,
                                    &crate::screen::Asked::of(store, &task),
                                    &with_code_note(&desc, &read.script),
                                    &format!(
                                        "your rules would let it run without asking ({})",
                                        rule.label()
                                    ),
                                )
                                .await
                                {
                                    crate::screen::Look::Said(o, model)
                                        if o.verdict == "suspicious" =>
                                    {
                                        flagged = Some(o.line(&model));
                                        decision = Decision::Ask(format!(
                                        "your rules would let it run without asking ({}), but the second opinion flagged it",
                                        rule.label()
                                    ));
                                    }
                                    // No answer is never a yes.
                                    crate::screen::Look::NoAnswer(why) if !rule.stands_alone() => {
                                        decision = Decision::Ask(format!(
                                            "your rules would let it run without asking ({}), but the check model gave no answer ({why})",
                                            rule.label()
                                        ));
                                    }
                                    crate::screen::Look::Said(o, m) => {
                                        auto = Some((rule, o.line(&m)));
                                    }
                                    crate::screen::Look::Off | crate::screen::Look::NoAnswer(_) => {
                                        auto = Some((rule, String::new()));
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
                            if let crate::screen::Look::Said(o, model) = crate::screen::look(
                            &env.config,
                            &env.secrets,
                            &crate::screen::Asked::of(store, &task),
                            &desc,
                            "Forge can't tell what this command does, so your rules let the check model decide",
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
                                crate::log_err!(
                                    "could not log a command that ran without asking: {e:#}"
                                );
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
                                    &crate::screen::Asked::of(store, &task),
                                    &with_code_note(&desc, &details.script),
                                    &why,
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
                            Ok(()) if call.name == "create_schedule" => add_schedule_from_call(
                                store,
                                &task,
                                &opts.model,
                                &call,
                                env.config.default_profile.as_deref(),
                                crate::schedule_plan::own_folder(
                                    store,
                                    &task.project,
                                    &ws_path,
                                    &env.data_dir,
                                ),
                            )
                            .unwrap_or_else(|e| format!("Error: {e:#}")),
                            Ok(()) if call.name == "update_checklist" => {
                                match checklist_from_call(&call) {
                                    Ok(items) => {
                                        // The list before, from this or an earlier run.
                                        let before: Option<Value> = store
                                            .list_notes(task.id)?
                                            .into_iter()
                                            .rev()
                                            .find(|n| n.kind == "checklist")
                                            .and_then(|n| serde_json::from_str(&n.body).ok());
                                        store.add_note(
                                            task.id,
                                            &opts.model,
                                            "checklist",
                                            &items.to_string(),
                                        )?;
                                        let own = crate::stepnotes::note_of(&call.arguments);
                                        for n in crate::stepnotes::from_checklist(
                                            before.as_ref(),
                                            &items,
                                            own.as_ref().map(|(k, t)| (k.as_str(), t.as_str())),
                                        ) {
                                            store.add_note(
                                                task.id,
                                                &opts.model,
                                                crate::stepnotes::NOTE,
                                                &n.to_string(),
                                            )?;
                                        }
                                        hooks.event("checklist", &items);
                                        if let Some(p) = crate::eta::said_progress(&call.arguments)
                                        {
                                            hooks.event("progress", &p);
                                        }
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
                            Ok(()) if call.name == crate::moments::TOOL => {
                                crate::moments::from_call(store, &task, &call.arguments)
                                    .unwrap_or_else(|e| format!("Error: {e:#}"))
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
                                let out = Box::pin(toolbox.execute(&call)).await;
                                images = out.images;
                                let spent: Vec<_> = toolbox.spent.locked().drain(..).collect();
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
                                let read: Vec<_> = toolbox.readings.locked().drain(..).collect();
                                for r in &read {
                                    store.add_event(run_id, "read", r)?;
                                }
                                let found: Vec<_> = toolbox.docs_found.locked().drain(..).collect();
                                for f in &found {
                                    store.add_event(run_id, "note", &json!({"docs_search": f}))?;
                                }
                                // Helpers' work: logged for the folded step,
                                // and their tokens count to this task.
                                let helped: Vec<_> =
                                    toolbox.helper_runs.locked().drain(..).collect();
                                for h in &helped {
                                    stats.add(&h.stats);
                                    meter.tokens += h.tokens;
                                    store.add_event(run_id, "helper", &json!(h))?;
                                    hooks.event("helper", &json!({"model": h.model, "calls": h.calls.len(), "secs": h.secs}));
                                }
                                let used: Vec<_> =
                                    toolbox.connection_log.locked().drain(..).collect();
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
            let result = if repaired.is_empty() {
                result
            } else {
                format!("{result}\n\n{}", repaired.note())
            };
            hooks.event(
                "tool-result",
                &json!({"name": call.name, "args": crate::tools::truncate_middle(&call.arguments.to_string(), 200), "result": crate::tools::truncate_middle(&result, 400)}),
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
            // What it read, for the sources under its answer.
            if !result.starts_with("Error") {
                if let Some(src) = crate::brief::used(&call.name, &call.arguments) {
                    if sources_seen.insert((src.kind.clone(), src.label.clone())) {
                        store.add_event(
                            run_id,
                            "source",
                            &json!({"from": "used", "source": src}),
                        )?;
                    }
                }
            }
            shown.note(&call.name, &call.arguments, &result);
            // The same call with the same result, again and again: stuck.
            let mut result = result;
            let same = repeats.note(&call.name, &call.arguments, &result);
            let stuck = same >= repeats::STOP_AT;
            if same == repeats::NUDGE_AT {
                store.add_event(
                    run_id,
                    "nudge",
                    &json!({"why": "the same call again", "tool": call.name}),
                )?;
                result.push_str("\n\n");
                result.push_str(repeats::NUDGE);
            }
            if freehand {
                result.push_str("\n\n");
                result.push_str(&meter.line());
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
            // The container would not start: nothing the model tries will
            // help, so stop here and say what to do.
            if let Some(why) = toolbox.container_down.take() {
                break 'run LoopEnd::Waiting(container_down_ask(&why));
            }
            if stuck {
                break 'run LoopEnd::HandBack(format!(
                    "it made the same {} call {} times and got the same result each time, so it stopped \
                     instead of going round in circles",
                    call.name,
                    repeats::STOP_AT
                ));
            }
        }
    };
    // Background commands end with the run that started them.
    let stopped = crate::background::stop_task(Some(task.id), "the task's run ended");
    if stopped > 0 {
        store.add_event(run_id, "note", &json!({"background_stopped": stopped}))?;
    }

    // What the model saw: how much of the task it read on its last turn,
    // against the whole task, and what recall and the brief added.
    store.add_event(
        run_id,
        "seen",
        &json!({
            "read": last_prompt,
            "total": folded.tokens + estimate_tokens(&messages),
            "folded": !folded.is_empty(),
            "recalled": folded.recalled,
            "brief": brief_sources.len(),
            "trims": trims,
        }),
    )?;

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
        LoopEnd::OutOfTurns(e, partial) => (
            RunStatus::Failed,
            partial,
            Some(e.clone()),
            Outcome::Failed(e),
        ),
        LoopEnd::Waiting(why) => (
            RunStatus::Succeeded,
            String::new(),
            None,
            Outcome::Waiting(why),
        ),
        // A re-run that tests a model (a trial, a bake-off) has nobody
        // waiting on its answer: handing back is how that model did on
        // it, so it counts as failed rather than wait for you.
        LoopEnd::HandBack(reason) if crate::grading::is_test_batch(&task) => {
            let why = format!("the model handed it back: {reason}");
            (
                RunStatus::Failed,
                String::new(),
                Some(why.clone()),
                Outcome::Failed(why),
            )
        }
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
                    Ok(crate::planner::Accepted::Dropped) => {
                        store.add_event(run_id, "plan", &json!({"dropped": true}))?;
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
            // What Forge saw of the result itself. A page that does not
            // open, or a document nobody can, is not done.
            if !shown.report.is_empty() {
                store.add_event(
                    run_id,
                    crate::shown::EVENT,
                    &serde_json::to_value(&shown.report)?,
                )?;
                hand_back_unshown(store, &task, &shown.report, &mut outcome)?;
            }
            // The answers to the reviewer's earlier points.
            if fb.answer_points && outcome == Outcome::Done {
                done::settle_points(store, &env.data_dir, &task, ws.as_ref(), run_id, &content)
                    .await?;
            }
            // 1. The project's own check, 2. the alignment review by a
            // different model, 3. commit, merge and push as far as allowed.
            check = Box::pin(final_check(
                store,
                &env.data_dir,
                &task,
                ws.as_ref(),
                &fb,
                planning,
                &toolbox,
                hooks,
                run_id,
                checked_in_run.take(),
                &mut outcome,
            ))
            .await?;
            verdict = alignment_review(
                store,
                backend,
                &task,
                &opts.model,
                ws.as_ref(),
                &notes,
                &content,
                &prompts.review.text,
                fb.answer_points,
                hooks,
                run_id,
                &mut outcome,
            )
            .await?;
            git_summary = commit_work(
                store,
                &task,
                ws.as_ref(),
                &profile,
                check.as_ref(),
                &outcome,
                run_id,
            )
            .await?;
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

/// Times a run makes room after a turn filled the whole window.
pub const MAX_ROOM_RETRIES: usize = 2;

/// Said after a turn that filled the window before it answered.
const ROOM_NUDGE: &str = "[Forge: your last turn ran out of room in your context window before you answered, \
so nothing came out. Older steps are folded into a summary now to make room. Think briefly, then call the \
one tool you need or give your final answer from what you have. If something cannot be checked, say so in \
the answer rather than look further.]";

/// Did a turn that used `used` tokens fill a window of `window`?
pub fn filled_window(used: u64, window: u32) -> bool {
    used > 0 && used + 32 >= u64::from(window)
}

/// The most of the window the conversation may take: three quarters
/// usually, half once a turn has run out of room before answering.
pub fn room_for_prompt(window: u32, out_of_room: usize) -> u64 {
    if out_of_room > 0 {
        u64::from(window) / 2
    } else {
        prompt_budget(window)
    }
}

/// Models whose thinking can be switched off with `think: false`
/// (gpt-oss only takes levels).
fn can_turn_off_thinking(model: &str) -> bool {
    !model.to_ascii_lowercase().contains("gpt-oss")
}

/// Said to a model whose tool call the model server could not read twice.
const GARBLED_NUDGE: &str = "Your last reply had a tool call the model server could not read. \
Write the tool call again in the usual tool call format, with each argument once.";

/// Is this model server error a tool call it could not read? Those come
/// from the model's own output, so asking again usually goes through.
fn garbled_call(error: &str) -> bool {
    let e = error.to_ascii_lowercase();
    e.contains("expected element type")
        || e.contains("error parsing tool call")
        || e.contains("failed to parse tool call")
        || (e.contains("tool call") && e.contains("unexpected"))
}

/// How long Ollama keeps a task's model loaded after its last request.
pub const KEEP_LOADED: &str = "30m";

/// Times a run hands a failing check back to the model to fix, before the
/// task is handed back.
pub const MAX_FIX_ROUNDS: usize = 3;

/// Everything you asked of a task: its title and ask, and what you wrote
/// to it since.
fn asked_for(task: &Task, notes: &[Note]) -> String {
    let mut out = format!("{}\n{}", task.title.trim(), task.spec.trim());
    for n in notes.iter().filter(|n| {
        n.author == "you" && matches!(n.kind.as_str(), "correction" | "answer" | "message")
    }) {
        out.push_str(&format!("\n\nLater: {}", n.body.trim()));
    }
    out
}

/// Hand the task back when what Forge saw says it is not done. Once: a
/// second try with the same fault is left to you, with a note saying so.
fn hand_back_unshown(
    store: &Store,
    task: &Task,
    report: &crate::shown::Report,
    outcome: &mut Outcome,
) -> Result<()> {
    let Some(why) = report.stops().filter(|_| *outcome == Outcome::Done) else {
        return Ok(());
    };
    let before = store
        .list_notes(task.id)?
        .iter()
        .any(|n| n.kind == "hand-back" && n.body.starts_with(crate::shown::HANDED));
    if before {
        store.add_note(
            task.id,
            "forge",
            "message",
            &format!("Still the same after another try. {why}"),
        )?;
    } else {
        *outcome = Outcome::HandedBack(why);
    }
    Ok(())
}

/// The action for the check model, with what Forge read in its code.
fn with_code_note(desc: &str, script: &str) -> String {
    if script.is_empty() {
        desc.to_string()
    } else {
        format!("{desc}\nWhat Forge read in the code it runs: {script}")
    }
}

/// The answer to a my_context call: view, fold, drop or budget.
#[allow(clippy::too_many_arguments)]
fn self_view_answer<H: RunHooks>(
    store: &Store,
    env: &Env,
    task: &Task,
    run_id: i64,
    hooks: &mut H,
    call: &ToolCall,
    meter: &crate::freehand::Meter,
    messages: &mut Vec<ChatMessage>,
    folded: &mut crate::recall::Folded,
    specs: &mut Vec<crate::chat::ToolSpec>,
    all_specs: &mut Vec<crate::chat::ToolSpec>,
    tools_on: &mut std::collections::BTreeSet<String>,
) -> Result<String> {
    let (action, from, to, summary) = crate::selfview::args(&call.arguments);
    Ok(match action.as_str() {
        "budget" => {
            let mut text = meter.line();
            if let Some(st) = task
                .epic_id
                .and_then(|e| crate::epic_budget::standing(store, &env.config, e).ok())
                .filter(|st| st.budget.is_set())
            {
                text.push_str(&format!(
                    "\nEpic budget: {}",
                    json!({"limits": st.budget, "used": st.spent, "share": st.share})
                ));
            }
            text
        }
        "fold" | "drop" => {
            let (Some(f), Some(t)) = (from, to) else {
                return Ok("Error: give from and to, message numbers from view".into());
            };
            let summary = (action == "fold").then(|| summary.unwrap_or_default());
            match crate::selfview::cut(messages, f, t, summary.as_deref()) {
                Ok((taken, said)) => {
                    folded.keep(&taken);
                    if !specs.iter().any(|s| s.name == "recall_steps") {
                        let sp = crate::tools::spec(
                            "recall_steps",
                            crate::recall::TOOL_NOTE,
                            json!({"type":"object","properties":{"query":{"type":"string","description":"Words to look for: a file name, a function, an error, a number."}},"required":["query"]}),
                        );
                        all_specs.push(sp.clone());
                        tools_on.insert("recall_steps".into());
                        specs.push(sp);
                    }
                    store.add_event(
                        run_id,
                        "note",
                        &json!({"self_view": action, "messages": taken.len()}),
                    )?;
                    hooks.event(
                        "compacted",
                        &json!({"messages": taken.len(), "by": "model"}),
                    );
                    said
                }
                Err(e) => format!("Error: {e}"),
            }
        }
        _ => crate::selfview::view(messages),
    })
}

/// The project's setup script, run once in a task's new folder before the
/// model starts. A failure is noted on the task and the run goes on: the
/// model reads the note and can fix what is missing.
async fn project_setup(store: &mut Store, task: &Task, w: &Workspace, run_id: i64) -> Result<()> {
    let Some(cmd) = store
        .get_project(&task.project)?
        .and_then(|p| p.defaults.setup)
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
    else {
        return Ok(());
    };
    let (ok, text) = match workspace::run_setup(w, task.id, &cmd).await {
        Ok(r) => (r.passed, r.output),
        Err(e) => (false, format!("{e:#}")),
    };
    store.add_event(
        run_id,
        "note",
        &json!({ "setup": cmd, "passed": ok, "output": crate::tools::truncate_middle(&text, 2_000) }),
    )?;
    if !ok {
        store.add_note(
            task.id,
            "forge",
            "message",
            &format!(
                "The project's setup script ({cmd}) failed in this task's new folder, so something it \
                 sets up may be missing. What it printed:\n{}",
                crate::tools::truncate_middle(text.trim(), 1_500)
            ),
        )?;
    }
    Ok(())
}
