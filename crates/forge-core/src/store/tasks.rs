//! Tasks, their runs, events and notes.

/// The error a run gets when Forge stopped while it was going.
pub const STOPPED_MIDWAY: &str = "Forge stopped while this run was going";

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskStatus {
    Draft,
    Ready,
    Queued,
    Running,
    Checking,
    Done,
    Failed,
    NeedsReview,
    Blocked,
    /// Waiting for you: an answer, a decision, or work assigned to you.
    Waiting,
    /// Sent back by a check or a reviewer; will be retried.
    HandedBack,
    Cancelled,
    /// Paused by you: keeps what it has done, starts again when you resume.
    Paused,
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Ready => "ready",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Checking => "checking",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::NeedsReview => "needs-review",
            Self::Blocked => "blocked",
            Self::Waiting => "waiting",
            Self::HandedBack => "handed-back",
            Self::Cancelled => "cancelled",
            Self::Paused => "paused",
        }
    }

    /// True once nothing more will happen without someone acting.
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }
}

impl std::fmt::Display for TaskStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TaskStatus {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "draft" => Self::Draft,
            "ready" => Self::Ready,
            "queued" => Self::Queued,
            "running" => Self::Running,
            "checking" => Self::Checking,
            "done" => Self::Done,
            "failed" => Self::Failed,
            "needs-review" => Self::NeedsReview,
            "blocked" => Self::Blocked,
            "waiting" => Self::Waiting,
            "handed-back" => Self::HandedBack,
            "cancelled" => Self::Cancelled,
            "paused" => Self::Paused,
            other => bail!("unknown task status '{other}'"),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunStatus {
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

impl FromStr for RunStatus {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "running" => Self::Running,
            "succeeded" => Self::Succeeded,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            other => bail!("unknown run status '{other}'"),
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Task {
    pub id: i64,
    pub project: String,
    pub title: String,
    pub spec: String,
    pub kind: String,
    pub model: Option<String>,
    /// Backend the task is pinned to, if any.
    pub backend: Option<String>,
    /// Permission profile; `None` means the configured default.
    pub profile: Option<String>,
    /// Model that reviews the result against the spec, if any.
    pub reviewer: Option<String>,
    /// Times the task has been handed back by a check or review.
    pub handbacks: i64,
    /// Folder the task works in (a git worktree for code projects).
    pub workspace: Option<String>,
    pub branch: Option<String>,
    /// Run to continue from when the task next runs (after a question or
    /// approval was answered).
    pub resume_run: Option<i64>,
    /// Role the task is handed to, e.g. `tester` (see `forge roles`).
    pub role: Option<String>,
    /// Task that must be done before this one starts (a playbook step).
    pub after_task: Option<i64>,
    /// Playbook run or bake-off this task belongs to.
    pub batch: Option<String>,
    /// Epic the planner made this task for.
    pub epic_id: Option<i64>,
    /// The epic's requirements this task covers, e.g. `["R1", "R3"]`.
    pub covers: Vec<String>,
    /// How it runs Python (see `sandbox::parse_choice`).
    pub sandbox: Option<String>,
    /// Do not start before this time ("run later").
    pub not_before: Option<DateTime<Utc>>,
    /// Starts only when you have been away from the PC for a while.
    #[serde(default)]
    pub away: bool,
    /// The step this one was split from.
    #[serde(default)]
    pub parent_id: Option<i64>,
    /// Start this one next, ahead of the queue ("do this next").
    #[serde(default)]
    pub bump: bool,
    /// More tasks that must be done before this one starts, besides
    /// `after_task` (an epic step that joins several lanes).
    #[serde(default)]
    pub wait_for: Vec<i64>,
    /// The epic milestone this step belongs to, counted from 0.
    #[serde(default)]
    pub milestone: Option<i64>,
    /// Times an epic's supervisor has tried this step again.
    #[serde(default)]
    pub retries: i64,
    /// Two minds: 1 when two models answer and a merge puts their answers
    /// together, 2 for one of those two answers, else 0.
    #[serde(default)]
    pub minds: i64,
    pub status: TaskStatus,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default)]
pub struct NewTask {
    pub project: String,
    pub title: String,
    pub spec: String,
    pub kind: Option<String>,
    pub model: Option<String>,
    pub backend: Option<String>,
    pub profile: Option<String>,
    pub reviewer: Option<String>,
    /// Start queued for the background service instead of ready.
    pub queued: bool,
    pub role: Option<String>,
    pub after_task: Option<i64>,
    pub batch: Option<String>,
    pub epic_id: Option<i64>,
    pub covers: Vec<String>,
    pub sandbox: Option<String>,
    pub wait_for: Vec<i64>,
    pub milestone: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Run {
    pub id: i64,
    pub task_id: i64,
    pub attempt: i64,
    pub backend: Option<String>,
    pub model: String,
    pub num_ctx: Option<u32>,
    pub status: RunStatus,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub output: String,
    pub error: Option<String>,
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub tokens_per_second: Option<f64>,
    pub load_ms: Option<u64>,
    pub total_ms: Option<u64>,
    /// What the run came to for the task: `done`, `waiting`, `handed-back`
    /// or `failed`. `status` only says whether the run itself went through.
    pub outcome: Option<String>,
}

const RUN_COLUMNS: &str =
    "id, task_id, attempt, model, num_ctx, status, started_at, finished_at, output, error,
    prompt_tokens, completion_tokens, tokens_per_second, load_ms, total_ms, backend, outcome";

fn run_from_row(r: &Row<'_>) -> rusqlite::Result<Run> {
    let status: String = r.get(5)?;
    let started: String = r.get(6)?;
    let finished: Option<String> = r.get(7)?;
    Ok(Run {
        id: r.get(0)?,
        task_id: r.get(1)?,
        attempt: r.get(2)?,
        backend: r.get(15)?,
        model: r.get(3)?,
        num_ctx: r.get(4)?,
        status: status.parse().map_err(to_sql_err)?,
        started_at: parse_time(&started).map_err(to_sql_err)?,
        finished_at: finished
            .map(|f| parse_time(&f))
            .transpose()
            .map_err(to_sql_err)?,
        output: r.get(8)?,
        error: r.get(9)?,
        prompt_tokens: r.get::<_, Option<i64>>(10)?.map(|v| v as u64),
        completion_tokens: r.get::<_, Option<i64>>(11)?.map(|v| v as u64),
        tokens_per_second: r.get(12)?,
        load_ms: r.get::<_, Option<i64>>(13)?.map(|v| v as u64),
        total_ms: r.get::<_, Option<i64>>(14)?.map(|v| v as u64),
        outcome: r.get(16)?,
    })
}

/// A run in brief: task, project, started, finished and outcome.
pub type RunBrief = (
    i64,
    String,
    DateTime<Utc>,
    Option<DateTime<Utc>>,
    Option<String>,
);

/// Summary of the resource samples taken during a run.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ResourceSummary {
    pub samples: u64,
    pub peak_vram_mb: Option<u64>,
    pub peak_gpu_util: Option<u32>,
    pub peak_ram_mb: u64,
    pub peak_gpu_temp_c: Option<u32>,
}

/// One entry in a run's append-only event log.
/// How runs went with one version of a prompt.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PromptResult {
    pub version: i64,
    pub runs: i64,
    pub done: i64,
    pub failed: i64,
    pub handed_back: i64,
    pub checks_run: i64,
    pub checks_passed: i64,
    pub reviews_passed: i64,
    pub reviews_failed: i64,
    pub thumbs_up: i64,
    pub thumbs_down: i64,
    /// Runs a review model scored, and their average score out of 10.
    pub scored: i64,
    pub avg_score: Option<f64>,
    /// The models that ran with it, since a version used only by a weaker
    /// model can look worse than it is.
    pub models: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunEvent {
    pub run_id: i64,
    pub seq: i64,
    pub at: DateTime<Utc>,
    /// `message`, `decision`, `approval`, `tool-result`, `check`, `review`, `error` or `note`.
    pub kind: String,
    pub data: serde_json::Value,
}

/// A message in a task's conversation: your corrections and answers, its
/// questions, attachments and hand-backs.
#[derive(Debug, Clone, Serialize)]
pub struct Note {
    pub id: i64,
    pub task_id: i64,
    pub at: DateTime<Utc>,
    /// `you`, `forge`, a role name or a model name.
    pub author: String,
    /// `message`, `correction`, `attachment`, `question`, `answer`, `hand-back` or `result`.
    pub kind: String,
    pub body: String,
}

/// What a schedule creates each time it fires.
#[derive(Debug, Clone, Default, PartialEq, Serialize, serde::Deserialize)]
pub struct TaskTemplate {
    pub project: String,
    pub title: String,
    #[serde(default)]
    pub spec: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub backend: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
    /// The role each run is handed to (its profile follows the role's
    /// unless `profile` is set), as in the task that made the schedule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// A folder of the person's own that each run works in, when the
    /// project has none: the folder the task that made it worked in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

impl Store {
    pub fn add_task(&self, new: &NewTask) -> Result<Task> {
        if new.title.trim().is_empty() {
            bail!("task title cannot be empty");
        }
        let project_id = self.ensure_project(&new.project)?;
        let ts = now();
        self.conn.execute(
            "INSERT INTO tasks (project_id, title, spec, kind, model, status, created_at, updated_at, backend, profile, reviewer, role, after_task, batch, epic_id, covers, sandbox, wait_for, milestone)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
            params![
                project_id,
                new.title.trim(),
                new.spec,
                new.kind.as_deref().unwrap_or("general"),
                new.model,
                if new.queued { TaskStatus::Queued } else { TaskStatus::Ready }.as_str(),
                ts,
                new.backend,
                new.profile,
                new.reviewer,
                new.role,
                new.after_task,
                new.batch,
                new.epic_id,
                (!new.covers.is_empty()).then(|| new.covers.join(",")),
                new.sandbox,
                (!new.wait_for.is_empty()).then(|| serde_json::to_string(&new.wait_for).unwrap_or_default()),
                new.milestone,
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.get_task(id)?
            .ok_or_else(|| anyhow!("task {id} vanished after insert"))
    }

    pub(super) fn task_from_row(r: &Row<'_>) -> rusqlite::Result<Task> {
        let status: String = r.get(6)?;
        let created: String = r.get(7)?;
        let updated: String = r.get(8)?;
        Ok(Task {
            id: r.get(0)?,
            project: r.get(1)?,
            title: r.get(2)?,
            spec: r.get(3)?,
            kind: r.get(4)?,
            model: r.get(5)?,
            backend: r.get(9)?,
            profile: r.get(10)?,
            reviewer: r.get(11)?,
            handbacks: r.get(12)?,
            workspace: r.get(13)?,
            branch: r.get(14)?,
            resume_run: r.get(15)?,
            role: r.get(16)?,
            after_task: r.get(17)?,
            batch: r.get(18)?,
            epic_id: r.get(19)?,
            covers: r
                .get::<_, Option<String>>(20)?
                .map(|c| c.split(',').map(str::to_string).collect())
                .unwrap_or_default(),
            sandbox: r.get(21)?,
            not_before: opt_time(r.get(22)?)?,
            bump: r.get::<_, i64>(23)? != 0,
            wait_for: r
                .get::<_, Option<String>>(24)?
                .and_then(|w| serde_json::from_str(&w).ok())
                .unwrap_or_default(),
            milestone: r.get(25)?,
            retries: r.get(26)?,
            away: r.get::<_, i64>(27)? != 0,
            parent_id: r.get(28)?,
            minds: r.get(29)?,
            status: status.parse().map_err(to_sql_err)?,
            created_at: parse_time(&created).map_err(to_sql_err)?,
            updated_at: parse_time(&updated).map_err(to_sql_err)?,
        })
    }

    pub fn get_task(&self, id: i64) -> Result<Option<Task>> {
        let sql = format!(
            "SELECT {} FROM tasks t JOIN projects p ON p.id = t.project_id WHERE t.id = ?1",
            Self::TASK_COLUMNS
        );
        Ok(self
            .conn
            .query_row(&sql, params![id], Self::task_from_row)
            .optional()?)
    }

    /// Tasks, newest first, optionally for one project.
    pub fn list_tasks(&self, project: Option<&str>) -> Result<Vec<Task>> {
        let sql = format!(
            "SELECT {} FROM tasks t JOIN projects p ON p.id = t.project_id
             WHERE t.binned_at IS NULL AND (?1 IS NULL OR p.name = ?1) ORDER BY t.id DESC",
            Self::TASK_COLUMNS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![project], Self::task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Tasks made under one batch name (such as `schedule:NAME`), newest
    /// first, at most `limit`.
    pub fn latest_in_batch(&self, batch: &str, limit: usize) -> Result<Vec<Task>> {
        let sql = format!(
            "SELECT {} FROM tasks t JOIN projects p ON p.id = t.project_id
             WHERE t.binned_at IS NULL AND t.batch = ?1 ORDER BY t.id DESC LIMIT ?2",
            Self::TASK_COLUMNS
        );
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params![batch, limit as i64], Self::task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Hold a task until `at` (None: run as soon as there is room).
    /// Make `id` a child step of `parent`.
    pub fn set_parent(&self, id: i64, parent: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET parent_id = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, parent, now()],
        )?;
        Ok(())
    }

    /// The child steps a step was split into, in order.
    pub fn children_of(&self, parent: i64) -> Result<Vec<Task>> {
        let sql = format!(
            "SELECT {} FROM tasks t JOIN projects p ON p.id = t.project_id
             WHERE t.parent_id = ?1 ORDER BY t.id",
            Self::TASK_COLUMNS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![parent], Self::task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The tasks a task waits for, besides the one before it.
    pub fn set_wait_for(&self, id: i64, wait_for: &[i64]) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET wait_for = ?2, updated_at = ?3 WHERE id = ?1",
            params![
                id,
                (!wait_for.is_empty()).then(|| serde_json::to_string(wait_for).unwrap_or_default()),
                now()
            ],
        )?;
        Ok(())
    }

    /// Start the task only when you are away from the PC, or at any time.
    pub fn set_away(&self, id: i64, away: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET away = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, away as i64, now()],
        )?;
        Ok(())
    }

    pub fn set_not_before(&self, id: i64, at: Option<DateTime<Utc>>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET not_before = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, at.map(|t| t.to_rfc3339()), now()],
        )?;
        Ok(())
    }

    pub fn set_task_status(&self, id: i64, status: TaskStatus) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE tasks SET status = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, status.as_str(), now()],
        )?;
        if n == 0 {
            bail!("no task with id {id}");
        }
        Ok(())
    }

    /// Record the start of a run and return its id.
    pub fn start_run(
        &self,
        task_id: i64,
        backend: &str,
        model: &str,
        num_ctx: Option<u32>,
    ) -> Result<i64> {
        let attempt: i64 = self.conn.query_row(
            "SELECT COUNT(*) + 1 FROM runs WHERE task_id = ?1",
            params![task_id],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO runs (task_id, attempt, model, num_ctx, status, started_at, backend, forge_version)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                task_id,
                attempt,
                model,
                num_ctx,
                RunStatus::Running.as_str(),
                now(),
                backend,
                env!("CARGO_PKG_VERSION")
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn finish_run(
        &self,
        run_id: i64,
        status: RunStatus,
        output: &str,
        error: Option<&str>,
        stats: Option<&ChatStats>,
    ) -> Result<()> {
        let ns_to_ms = |ns: u64| (ns > 0).then_some((ns / 1_000_000) as i64);
        self.conn.execute(
            "UPDATE runs SET status = ?2, finished_at = ?3, output = ?4, error = ?5,
                 prompt_tokens = ?6, completion_tokens = ?7, tokens_per_second = ?8,
                 load_ms = ?9, total_ms = ?10
             WHERE id = ?1",
            params![
                run_id,
                status.as_str(),
                now(),
                output,
                error,
                stats.map(|s| s.prompt_tokens as i64),
                stats.map(|s| s.completion_tokens as i64),
                stats.and_then(|s| s.tokens_per_second()),
                stats.and_then(|s| ns_to_ms(s.load_ns)),
                stats.and_then(|s| ns_to_ms(s.total_ns)),
            ],
        )?;
        Ok(())
    }

    pub fn add_samples(&mut self, run_id: Option<i64>, samples: &[Sample]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO resource_samples (run_id, taken_at, gpu_name, gpu_util, vram_used_mb,
                     vram_total_mb, gpu_temp_c, power_w, ram_used_mb, ram_total_mb, cpu_percent)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            )?;
            for s in samples {
                let g = s.gpu.as_ref();
                stmt.execute(params![
                    run_id,
                    s.taken_at.to_rfc3339(),
                    g.map(|g| g.name.clone()),
                    g.and_then(|g| g.util_percent),
                    g.map(|g| g.vram_used_mb as i64),
                    g.map(|g| g.vram_total_mb as i64),
                    g.and_then(|g| g.temperature_c),
                    g.and_then(|g| g.power_w),
                    s.system.ram_used_mb as i64,
                    s.system.ram_total_mb as i64,
                    s.system.cpu_percent as f64,
                ])?;
            }
        }
        // The run's average power, kept on the run for costs.
        if let Some(id) = run_id {
            tx.execute(
                "UPDATE runs SET avg_power_w = (SELECT AVG(power_w) FROM resource_samples
                     WHERE run_id = ?1 AND power_w IS NOT NULL)
                 WHERE id = ?1",
                params![id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Forget PC readings taken before `before`, a few thousand rows at a
    /// time so other work isn't held up. How many were removed.
    pub fn prune_samples(&self, before: DateTime<Utc>) -> Result<usize> {
        let at = before.to_rfc3339();
        let mut gone = 0;
        loop {
            // Readings are added in time order, so the oldest come first by id.
            let n = self.conn.execute(
                "DELETE FROM resource_samples WHERE id IN (
                     SELECT id FROM resource_samples WHERE taken_at < ?1 ORDER BY id LIMIT 5000)",
                params![at],
            )?;
            gone += n;
            if n < 5000 {
                return Ok(gone);
            }
        }
    }

    pub fn resource_summary(&self, run_id: i64) -> Result<ResourceSummary> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*), MAX(vram_used_mb), MAX(gpu_util), COALESCE(MAX(ram_used_mb), 0), MAX(gpu_temp_c)
             FROM resource_samples WHERE run_id = ?1",
            params![run_id],
            |r| {
                Ok(ResourceSummary {
                    samples: r.get::<_, i64>(0)? as u64,
                    peak_vram_mb: r.get::<_, Option<i64>>(1)?.map(|v| v as u64),
                    peak_gpu_util: r.get(2)?,
                    peak_ram_mb: r.get::<_, i64>(3)? as u64,
                    peak_gpu_temp_c: r.get(4)?,
                })
            },
        )?)
    }

    /// Every run since a time, briefly, for the year calendar.
    pub fn runs_since(&self, since: DateTime<Utc>) -> Result<Vec<RunBrief>> {
        let mut stmt = self.conn.prepare(
            "SELECT r.task_id, COALESCE(p.name, ''), r.started_at, r.finished_at, r.outcome
             FROM runs r LEFT JOIN tasks t ON t.id = r.task_id
             LEFT JOIN projects p ON p.id = t.project_id
             WHERE r.started_at >= ?1 ORDER BY r.id",
        )?;
        let rows = stmt.query_map(params![since.to_rfc3339()], |r| {
            let started: String = r.get(2)?;
            let finished: Option<String> = r.get(3)?;
            Ok((
                r.get(0)?,
                r.get(1)?,
                parse_time(&started).map_err(to_sql_err)?,
                finished
                    .map(|f| parse_time(&f))
                    .transpose()
                    .map_err(to_sql_err)?,
                r.get(4)?,
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Runs, newest first, optionally for one task.
    pub fn list_runs(&self, task_id: Option<i64>) -> Result<Vec<Run>> {
        // Two queries rather than `?1 IS NULL OR task_id = ?1`, which
        // SQLite can't answer from the task index: it read every run for
        // each task asked about.
        let mut stmt = self.conn.prepare_cached(&if task_id.is_some() {
            format!("SELECT {RUN_COLUMNS} FROM runs WHERE task_id = ?1 ORDER BY id DESC")
        } else {
            format!("SELECT {RUN_COLUMNS} FROM runs WHERE ?1 IS NULL ORDER BY id DESC")
        })?;
        let rows = stmt.query_map(params![task_id], run_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// How long the latest runs that finished a task took, in seconds,
    /// newest first: tasks of this kind, on this model when one is given.
    /// Only runs that came to `done`, so a failed try doesn't count.
    pub fn done_run_secs(&self, kind: &str, model: Option<&str>, limit: i64) -> Result<Vec<f64>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT started_at, finished_at FROM runs
             WHERE kind = ?1 AND (?2 IS NULL OR model = ?2) AND status = 'succeeded'
               AND outcome = 'done' AND finished_at IS NOT NULL
             ORDER BY id DESC LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![kind, model, limit], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (a, b) = row?;
            if let (Ok(a), Ok(b)) = (parse_time(&a), parse_time(&b)) {
                let secs = (b - a).num_milliseconds() as f64 / 1000.0;
                if secs > 0.0 {
                    out.push(secs);
                }
            }
        }
        Ok(out)
    }

    /// Runs that finished after `since`, the first to finish first.
    pub fn runs_finished_since(&self, since: DateTime<Utc>, limit: i64) -> Result<Vec<Run>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM runs WHERE finished_at > ?1 ORDER BY finished_at, id LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![since.to_rfc3339(), limit], run_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// "Do this next": the task starts ahead of the queue.
    pub fn set_task_bump(&self, id: i64, on: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET bump = ?2 WHERE id = ?1",
            params![id, on as i64],
        )?;
        Ok(())
    }

    pub fn set_task_sandbox(&self, id: i64, choice: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET sandbox = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, choice, now()],
        )?;
        Ok(())
    }

    pub fn set_task_workspace(&self, id: i64, workspace: &str, branch: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET workspace = ?2, branch = ?3, updated_at = ?4 WHERE id = ?1",
            params![id, workspace, branch, now()],
        )?;
        Ok(())
    }

    /// Forget a task's folder, so its next run gets a fresh one.
    pub fn clear_task_workspace(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET workspace = NULL, branch = NULL, updated_at = ?2 WHERE id = ?1",
            params![id, now()],
        )?;
        Ok(())
    }

    pub fn set_task_resume(&self, id: i64, run_id: Option<i64>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET resume_run = ?2 WHERE id = ?1",
            params![id, run_id],
        )?;
        Ok(())
    }

    /// Move a task's creation time; for tests of things that look at
    /// when tasks were made.
    #[doc(hidden)]
    pub fn set_task_created_at(&self, id: i64, at: DateTime<Utc>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET created_at = ?2 WHERE id = ?1",
            params![id, at.to_rfc3339()],
        )?;
        Ok(())
    }

    /// Send a task to another backend and model, with a fresh count of
    /// hand-backs (used when it is escalated to the cloud).
    pub fn route_task(&self, id: i64, backend: &str, model: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET backend = ?2, model = ?3, handbacks = 0, updated_at = ?4 WHERE id = ?1",
            params![id, backend, model, now()],
        )?;
        Ok(())
    }

    /// Count one more hand-back and return the new total.
    pub fn add_handback(&self, id: i64) -> Result<i64> {
        self.conn.execute(
            "UPDATE tasks SET handbacks = handbacks + 1, updated_at = ?2 WHERE id = ?1",
            params![id, now()],
        )?;
        Ok(self.conn.query_row(
            "SELECT handbacks FROM tasks WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )?)
    }

    /// Tasks in a given status, oldest first.
    pub fn tasks_with_status(&self, status: TaskStatus) -> Result<Vec<Task>> {
        let sql = format!(
            "SELECT {} FROM tasks t JOIN projects p ON p.id = t.project_id
             WHERE t.binned_at IS NULL AND t.status = ?1 ORDER BY t.updated_at, t.id",
            Self::TASK_COLUMNS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![status.as_str()], Self::task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Tasks with this `minds` (two minds, a research pair…), oldest first.
    pub fn tasks_with_minds(&self, minds: i64) -> Result<Vec<Task>> {
        let sql = format!(
            "SELECT {} FROM tasks t JOIN projects p ON p.id = t.project_id
             WHERE t.binned_at IS NULL AND t.minds = ?1 ORDER BY t.id",
            Self::TASK_COLUMNS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![minds], Self::task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Append an event to a run's log and return its sequence number.
    pub fn add_event(&self, run_id: i64, kind: &str, data: &serde_json::Value) -> Result<i64> {
        let seq: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(seq), 0) + 1 FROM run_events WHERE run_id = ?1",
            params![run_id],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO run_events (run_id, seq, at, kind, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![run_id, seq, now(), kind, data.to_string()],
        )?;
        Ok(seq)
    }

    pub fn list_events(&self, run_id: i64) -> Result<Vec<RunEvent>> {
        let mut stmt = self.conn.prepare(
            "SELECT run_id, seq, at, kind, data FROM run_events WHERE run_id = ?1 ORDER BY seq",
        )?;
        let rows = stmt.query_map(params![run_id], |r| {
            let at: String = r.get(2)?;
            let data: String = r.get(4)?;
            Ok(RunEvent {
                run_id: r.get(0)?,
                seq: r.get(1)?,
                at: parse_time(&at).map_err(to_sql_err)?,
                kind: r.get(3)?,
                data: serde_json::from_str(&data).map_err(|e| to_sql_err(e.into()))?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The conversation of a run up to and including event `upto` (all of
    /// it if `None`), rebuilt from its `message` events. Used to rewind a
    /// task and fork it from any step.
    pub fn messages_until(
        &self,
        run_id: i64,
        upto: Option<i64>,
    ) -> Result<Vec<crate::chat::ChatMessage>> {
        let mut out = Vec::new();
        for e in self.list_events(run_id)? {
            if upto.is_some_and(|u| e.seq > u) {
                break;
            }
            if e.kind == "message" {
                out.push(serde_json::from_value(e.data).context("reading a stored message")?);
            }
        }
        Ok(out)
    }

    pub fn get_run(&self, run_id: i64) -> Result<Option<Run>> {
        Ok(self.list_runs(None)?.into_iter().find(|r| r.id == run_id))
    }

    /// How many runs are going on a backend now.
    pub fn running_on(&self, backend: &str) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM runs WHERE status = 'running' AND backend = ?1",
            params![backend],
            |r| r.get(0),
        )?)
    }

    /// Mark runs left `running` by a crash or restart as cancelled.
    pub fn cancel_stale_runs(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE runs SET status = 'cancelled', finished_at = ?1,
                 error = COALESCE(error, ?2)
             WHERE status = 'running'",
            params![now(), STOPPED_MIDWAY],
        )?)
    }

    /// True when Forge stopped (a crash, an update, a restart) while this
    /// run was going, so a run carrying on from it can't know whether its
    /// last tool calls happened.
    pub fn stopped_midway(&self, run_id: i64) -> Result<bool> {
        Ok(self
            .get_run(run_id)?
            .is_some_and(|r| r.error.as_deref() == Some(STOPPED_MIDWAY)))
    }

    pub fn add_note(&self, task_id: i64, author: &str, kind: &str, body: &str) -> Result<Note> {
        if self.get_task(task_id)?.is_none() {
            bail!("no task with id {task_id}");
        }
        self.conn.execute(
            "INSERT INTO task_notes (task_id, at, author, kind, body) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![task_id, now(), author, kind, body],
        )?;
        let id = self.conn.last_insert_rowid();
        Ok(self
            .list_notes(task_id)?
            .into_iter()
            .find(|n| n.id == id)
            .expect("just inserted"))
    }

    /// Notes of one kind from every task, newest first (at most `limit`).
    pub fn notes_of_kind(&self, kind: &str, limit: usize) -> Result<Vec<Note>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, task_id, at, author, kind, body FROM task_notes WHERE kind = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![kind, limit as i64], |r| {
            let at: String = r.get(2)?;
            Ok(Note {
                id: r.get(0)?,
                task_id: r.get(1)?,
                at: parse_time(&at).map_err(to_sql_err)?,
                author: r.get(3)?,
                kind: r.get(4)?,
                body: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn list_notes(&self, task_id: i64) -> Result<Vec<Note>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, task_id, at, author, kind, body FROM task_notes WHERE task_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![task_id], |r| {
            let at: String = r.get(2)?;
            Ok(Note {
                id: r.get(0)?,
                task_id: r.get(1)?,
                at: parse_time(&at).map_err(to_sql_err)?,
                author: r.get(3)?,
                kind: r.get(4)?,
                body: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Set or clear the model a task runs on (none: the router picks).
    pub fn set_task_model(&self, id: i64, model: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET model = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, model, now()],
        )?;
        Ok(())
    }

    /// Set or clear the place a task runs (none: Forge picks).
    pub fn set_task_backend(&self, id: i64, backend: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET backend = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, backend, now()],
        )?;
        Ok(())
    }

    /// Set or clear the role a task is handed to.
    pub fn set_task_role(&self, id: i64, role: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET role = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, role, now()],
        )?;
        Ok(())
    }

    /// Turn Two minds on or off for a task (see `minds.rs`).
    pub fn set_task_minds(&self, id: i64, minds: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET minds = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, minds, now()],
        )?;
        Ok(())
    }

    /// A task's permission profile (how free it is); `None` for its role's.
    pub fn set_task_profile(&self, id: i64, profile: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET profile = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, profile, now()],
        )?;
        Ok(())
    }

    /// A step sent back by you gets its one retry again.
    pub fn clear_task_retries(&self, id: i64) -> Result<()> {
        self.conn
            .execute("UPDATE tasks SET retries = 0 WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Count one more try of an epic step.
    pub fn add_task_retry(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET retries = retries + 1 WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }
}
