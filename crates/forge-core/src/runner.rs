//! Runs one task against one model and records everything about the run.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use serde::Serialize;

use crate::backend::Backend;
use crate::chat::{ChatMessage, ChatOptions, ChatStats};
use crate::monitor::{Monitor, Sample};
use crate::store::{ResourceSummary, RunStatus, Store, Task, TaskStatus};

pub const DEFAULT_SYSTEM_PROMPT: &str = "You are a careful assistant working on one task for Forge, \
a local job runner. Do exactly what the task asks. If something is ambiguous, say what you assumed. \
Keep the answer focused and complete.";

#[derive(Debug, Clone)]
pub struct RunOptions {
    pub model: String,
    pub num_ctx: Option<u32>,
    pub temperature: Option<f32>,
    /// How often to record GPU and RAM readings during the run.
    pub sample_every: Duration,
}

impl RunOptions {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            num_ctx: None,
            temperature: None,
            sample_every: Duration::from_secs(1),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RunReport {
    pub run_id: i64,
    pub backend: String,
    pub task_id: i64,
    pub status: RunStatus,
    pub output: String,
    pub error: Option<String>,
    pub stats: Option<ChatStats>,
    pub resources: ResourceSummary,
}

/// The messages sent to the model for a task.
pub fn build_messages(task: &Task) -> Vec<ChatMessage> {
    let mut user = format!("Task: {}", task.title.trim());
    if !task.spec.trim().is_empty() {
        user.push_str("\n\n");
        user.push_str(task.spec.trim());
    }
    vec![
        ChatMessage::system(DEFAULT_SYSTEM_PROMPT),
        ChatMessage::user(user),
    ]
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

/// Run a task once. `on_token` receives the reply as it streams in.
///
/// The run, its output, Ollama's stats and the resource readings are all
/// stored, and the task's status is set to `done` or `failed`. A model error
/// is recorded on the run and returned in the report rather than as `Err`.
pub async fn run_task(
    store: &mut Store,
    backend: &Backend,
    task_id: i64,
    opts: &RunOptions,
    on_token: impl FnMut(&str),
) -> Result<RunReport> {
    let task = store
        .get_task(task_id)?
        .ok_or_else(|| anyhow!("no task with id {task_id}"))?;

    let run_id = store.start_run(task.id, backend.name(), &opts.model, opts.num_ctx)?;
    store.set_task_status(task.id, TaskStatus::Running)?;

    let messages = build_messages(&task);
    let chat_opts = ChatOptions {
        num_ctx: opts.num_ctx,
        temperature: opts.temperature,
    };

    // This PC's GPU readings only describe backends running on this PC.
    // Remote machines will report their own readings once they run a Forge agent.
    let sampler = backend
        .config()
        .is_local()
        .then(|| Sampler::start(opts.sample_every));
    let result = backend
        .chat(&opts.model, &messages, &chat_opts, on_token)
        .await;
    let samples = sampler.map(Sampler::finish).unwrap_or_default();
    store.add_samples(Some(run_id), &samples)?;

    let (status, output, error, stats) = match result {
        Ok(r) => (RunStatus::Succeeded, r.content, None, Some(r.stats)),
        Err(e) => (
            RunStatus::Failed,
            String::new(),
            Some(format!("{e:#}")),
            None,
        ),
    };
    store.finish_run(run_id, status, &output, error.as_deref(), stats.as_ref())?;
    store.set_task_status(
        task.id,
        if status == RunStatus::Succeeded {
            TaskStatus::Done
        } else {
            TaskStatus::Failed
        },
    )?;

    Ok(RunReport {
        run_id,
        backend: backend.name().to_string(),
        task_id: task.id,
        status,
        output,
        error,
        stats,
        resources: store.resource_summary(run_id)?,
    })
}
