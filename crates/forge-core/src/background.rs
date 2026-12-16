//! Commands a task runs in the background: a build, a test run or a dev
//! server the model starts with `run_command` and `background: true`.
//! The model keeps working while it runs; when it ends, its output comes
//! back to the same task at the model's next turn, without being asked.
//! `check_command` waits for one or reads how it is going, `stop_command`
//! ends one, and This PC › Running commands lists every task's commands
//! with a Stop button. A task's commands are stopped when its run ends.
//!
//! The list lives in the service's memory: a command is a child of the
//! service, so a restart ends it. The running ones are also written to a
//! file ([`set_save_path`]), so after a restart each task can be told
//! which of its commands the restart stopped ([`stopped_by_restart`]).

use std::future::Future;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::Locked;

/// Most a background command may run, unless the task says otherwise.
pub const DEFAULT_MINUTES: u64 = 60;
/// Most background commands one task may have running at once.
pub const MAX_PER_TASK: usize = 4;
/// Most of a finished command's output kept here.
const MAX_OUTPUT: usize = 60_000;
/// Ended commands are listed for this long.
const KEEP_ENDED_HOURS: i64 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Finished,
    Failed,
    Stopped,
}

/// One background command, as the window and the model see it.
#[derive(Debug, Clone, Serialize)]
pub struct Job {
    pub id: u64,
    pub task_id: Option<i64>,
    pub command: String,
    /// Runs in the task's container rather than on this PC.
    pub contained: bool,
    pub started: DateTime<Utc>,
    pub ended: Option<DateTime<Utc>>,
    pub state: State,
    /// What it printed, once it ended.
    pub output: String,
    /// Why it was stopped, when it was.
    pub stopped_why: Option<String>,
    /// The model has been given its result.
    #[serde(skip)]
    told: bool,
}

impl Job {
    pub fn seconds(&self) -> i64 {
        (self.ended.unwrap_or_else(Utc::now) - self.started)
            .num_seconds()
            .max(0)
    }

    /// The result in the words the model is given.
    pub fn report(&self) -> String {
        let took = self.seconds();
        match self.state {
            State::Running => format!(
                "Background command #{} (`{}`) is still running ({took}s so far).",
                self.id, self.command
            ),
            State::Stopped => format!(
                "Background command #{} (`{}`) was stopped after {took}s: {}.",
                self.id,
                self.command,
                self.stopped_why.as_deref().unwrap_or("stopped")
            ),
            State::Finished | State::Failed => format!(
                "Background command #{} (`{}`) {} after {took}s. What it printed:\n{}",
                self.id,
                self.command,
                if self.state == State::Failed {
                    "failed"
                } else {
                    "finished"
                },
                if self.output.trim().is_empty() {
                    "(no output)"
                } else {
                    self.output.trim()
                }
            ),
        }
    }
}

/// What stops a command beyond ending Forge's side of it (the container's
/// process group, for a command in a container).
pub type StopHook = Box<dyn Fn() + Send + Sync>;

struct Entry {
    job: Job,
    abort: Option<tokio::task::AbortHandle>,
    on_stop: Option<StopHook>,
}

#[derive(Default)]
struct Jobs {
    next: u64,
    list: Vec<Entry>,
}

static JOBS: LazyLock<Mutex<Jobs>> = LazyLock::new(Mutex::default);

/// Where the running commands are written down, once set.
static SAVE_TO: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

/// A running command as written down: enough to tell its task later.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct Saved {
    pub id: u64,
    pub task_id: Option<i64>,
    pub command: String,
}

/// Write the running commands to `path` from now on.
pub fn set_save_path(path: std::path::PathBuf) {
    *SAVE_TO.locked() = Some(path);
}

fn save(j: &Jobs) {
    let Some(path) = SAVE_TO.locked().clone() else {
        return;
    };
    let running: Vec<Saved> = j
        .list
        .iter()
        .filter(|e| e.job.state == State::Running)
        .map(|e| Saved {
            id: e.job.id,
            task_id: e.job.task_id,
            command: e.job.command.clone(),
        })
        .collect();
    if let Ok(text) = serde_json::to_string(&running) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&path, text);
    }
}

/// The commands that were running when the service last stopped (read
/// once: the file is cleared).
pub fn stopped_by_restart(path: &std::path::Path) -> Vec<Saved> {
    let list = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let _ = std::fs::remove_file(path);
    list
}

/// The note a task gets about its commands a restart stopped.
pub fn restart_note(stopped: &[Saved]) -> Option<String> {
    if stopped.is_empty() {
        return None;
    }
    let list: Vec<String> = stopped
        .iter()
        .map(|s| {
            format!(
                "#{} (`{}`)",
                s.id,
                crate::tools::truncate_middle(&s.command, 200)
            )
        })
        .collect();
    Some(format!(
        "Forge restarted, which stopped this task's background command{} {}. Start {} again if the task still needs {}.",
        if stopped.len() == 1 { "" } else { "s" },
        list.join(", "),
        if stopped.len() == 1 { "it" } else { "them" },
        if stopped.len() == 1 { "it" } else { "them" },
    ))
}

fn prune(j: &mut Jobs) {
    let cutoff = Utc::now() - chrono::Duration::hours(KEEP_ENDED_HOURS);
    j.list
        .retain(|e| e.job.state == State::Running || e.job.ended.is_some_and(|t| t > cutoff));
    while j.list.len() > 200 {
        let Some(i) = j.list.iter().position(|e| e.job.state != State::Running) else {
            break;
        };
        j.list.remove(i);
    }
}

/// The number the next command will get, so a container command can name
/// its process group before it starts.
pub fn reserve() -> u64 {
    let mut j = JOBS.locked();
    j.next += 1;
    j.next
}

/// How many commands a task has running.
pub fn running_for(task_id: Option<i64>) -> usize {
    JOBS.locked()
        .list
        .iter()
        .filter(|e| e.job.task_id == task_id && e.job.state == State::Running)
        .count()
}

/// Start `work` as background command `id` (from [`reserve`]).
pub fn start<F>(
    id: u64,
    task_id: Option<i64>,
    command: &str,
    contained: bool,
    on_stop: Option<StopHook>,
    work: F,
) where
    F: Future<Output = Result<String>> + Send + 'static,
{
    let job = Job {
        id,
        task_id,
        command: command.to_string(),
        contained,
        started: Utc::now(),
        ended: None,
        state: State::Running,
        output: String::new(),
        stopped_why: None,
        told: false,
    };
    let mut j = JOBS.locked();
    prune(&mut j);
    let handle = tokio::spawn(async move {
        let r = work.await;
        let mut j = JOBS.locked();
        if let Some(e) = j.list.iter_mut().find(|e| e.job.id == id) {
            if e.job.state != State::Running {
                return;
            }
            e.job.ended = Some(Utc::now());
            match r {
                Ok(text) => {
                    e.job.state = State::Finished;
                    e.job.output = crate::tools::truncate_middle(&text, MAX_OUTPUT);
                }
                Err(err) => {
                    e.job.state = State::Failed;
                    e.job.output = format!("Error: {err:#}");
                }
            }
            e.abort = None;
            e.on_stop = None;
        }
        save(&j);
    });
    j.list.push(Entry {
        job,
        abort: Some(handle.abort_handle()),
        on_stop,
    });
    save(&j);
}

pub fn get(id: u64) -> Option<Job> {
    JOBS.locked()
        .list
        .iter()
        .find(|e| e.job.id == id)
        .map(|e| e.job.clone())
}

/// Every command still running or ended in the last day, newest first.
pub fn list() -> Vec<Job> {
    let mut j = JOBS.locked();
    prune(&mut j);
    let mut out: Vec<Job> = j.list.iter().map(|e| e.job.clone()).collect();
    out.sort_by_key(|x| (x.state != State::Running, std::cmp::Reverse(x.id)));
    out
}

/// One task's commands, oldest first.
pub fn for_task(task_id: i64) -> Vec<Job> {
    JOBS.locked()
        .list
        .iter()
        .filter(|e| e.job.task_id == Some(task_id))
        .map(|e| e.job.clone())
        .collect()
}

/// Stop a running command. False when it is not running.
pub fn stop(id: u64, why: &str) -> bool {
    let (abort, hook) = {
        let mut j = JOBS.locked();
        let Some(e) = j
            .list
            .iter_mut()
            .find(|e| e.job.id == id && e.job.state == State::Running)
        else {
            return false;
        };
        e.job.state = State::Stopped;
        e.job.ended = Some(Utc::now());
        e.job.stopped_why = Some(why.to_string());
        let out = (e.abort.take(), e.on_stop.take());
        save(&j);
        out
    };
    // Dropping the command's future ends the program and the programs it
    // started (see `tools::process`); the hook ends a container's.
    if let Some(a) = abort {
        a.abort();
    }
    if let Some(h) = hook {
        h();
    }
    true
}

/// Stop every command a task still has running; how many were.
pub fn stop_task(task_id: Option<i64>, why: &str) -> usize {
    let ids: Vec<u64> = JOBS
        .locked()
        .list
        .iter()
        .filter(|e| e.job.task_id == task_id && e.job.state == State::Running)
        .map(|e| e.job.id)
        .collect();
    ids.into_iter().filter(|id| stop(*id, why)).count()
}

/// A task's commands that ended since the model was last told, marked as
/// told. A command the model already read with `check_command` is not
/// repeated.
pub fn take_ended(task_id: Option<i64>) -> Vec<Job> {
    let mut j = JOBS.locked();
    let mut out = Vec::new();
    for e in j.list.iter_mut() {
        if e.job.task_id == task_id && e.job.state != State::Running && !e.job.told {
            e.job.told = true;
            out.push(e.job.clone());
        }
    }
    out
}

/// Mark a command's result as given to the model.
pub fn mark_told(id: u64) {
    if let Some(e) = JOBS.locked().list.iter_mut().find(|e| e.job.id == id) {
        if e.job.state != State::Running {
            e.job.told = true;
        }
    }
}

/// Wait up to `wait` for a command to end; its state then.
pub async fn wait(id: u64, wait: Duration) -> Option<Job> {
    let until = tokio::time::Instant::now() + wait;
    loop {
        let job = get(id)?;
        if job.state != State::Running || tokio::time::Instant::now() >= until {
            return Some(job);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_notes_name_each_stopped_command() {
        assert_eq!(restart_note(&[]), None);
        let one = restart_note(&[Saved {
            id: 4,
            task_id: Some(1),
            command: "npm run dev".into(),
        }])
        .unwrap();
        assert!(one.contains("command #4 (`npm run dev`)") && one.contains("Start it again"));
        let path = std::env::temp_dir().join(format!("forge-bg-{}.json", std::process::id()));
        std::fs::write(&path, r#"[{"id":2,"task_id":7,"command":"pytest"}]"#).unwrap();
        let read = stopped_by_restart(&path);
        assert_eq!(read[0].task_id, Some(7));
        assert!(!path.exists(), "read once");
    }

    #[tokio::test]
    async fn a_command_ends_and_is_told_once() {
        let task = Some(-9_001);
        let id = reserve();
        start(id, task, "echo hi", false, None, async { Ok("hi".into()) });
        let job = wait(id, Duration::from_secs(5)).await.unwrap();
        assert_eq!(job.state, State::Finished);
        assert!(job.report().contains("hi"));
        let told = take_ended(task);
        assert_eq!(told.len(), 1);
        assert!(take_ended(task).is_empty(), "told only once");
    }

    #[tokio::test]
    async fn stop_ends_a_running_command_and_runs_its_hook() {
        let task = Some(-9_002);
        let hit = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let h = hit.clone();
        let id = reserve();
        start(
            id,
            task,
            "sleep 100",
            true,
            Some(Box::new(move || {
                h.store(true, std::sync::atomic::Ordering::SeqCst);
            })),
            async {
                tokio::time::sleep(Duration::from_secs(100)).await;
                Ok(String::new())
            },
        );
        assert_eq!(running_for(task), 1);
        assert_eq!(stop_task(task, "the task ended"), 1);
        let job = get(id).unwrap();
        assert_eq!(job.state, State::Stopped);
        assert!(job.report().contains("the task ended"));
        assert!(hit.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!stop(id, "again"), "already stopped");
        assert_eq!(running_for(task), 0);
    }
}
