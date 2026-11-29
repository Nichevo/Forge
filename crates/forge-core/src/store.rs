//! SQLite storage for projects, tasks, runs and resource samples.

use std::path::Path;
use std::str::FromStr;

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;

use crate::monitor::Sample;
use crate::ollama::ChatStats;

/// Bump when adding a migration below.
const SCHEMA_VERSION: i64 = 3;

const MIGRATION_1: &str = r#"
CREATE TABLE projects (
    id          INTEGER PRIMARY KEY,
    name        TEXT NOT NULL UNIQUE,
    root        TEXT,
    created_at  TEXT NOT NULL
);
CREATE TABLE tasks (
    id          INTEGER PRIMARY KEY,
    project_id  INTEGER NOT NULL REFERENCES projects(id),
    title       TEXT NOT NULL,
    spec        TEXT NOT NULL DEFAULT '',
    kind        TEXT NOT NULL DEFAULT 'general',
    model       TEXT,
    status      TEXT NOT NULL DEFAULT 'ready',
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL
);
CREATE TABLE runs (
    id                 INTEGER PRIMARY KEY,
    task_id            INTEGER NOT NULL REFERENCES tasks(id),
    attempt            INTEGER NOT NULL,
    model              TEXT NOT NULL,
    num_ctx            INTEGER,
    status             TEXT NOT NULL,
    started_at         TEXT NOT NULL,
    finished_at        TEXT,
    output             TEXT NOT NULL DEFAULT '',
    error              TEXT,
    prompt_tokens      INTEGER,
    completion_tokens  INTEGER,
    tokens_per_second  REAL,
    load_ms            INTEGER,
    total_ms           INTEGER
);
CREATE TABLE resource_samples (
    id             INTEGER PRIMARY KEY,
    run_id         INTEGER REFERENCES runs(id),
    taken_at       TEXT NOT NULL,
    gpu_name       TEXT,
    gpu_util       INTEGER,
    vram_used_mb   INTEGER,
    vram_total_mb  INTEGER,
    gpu_temp_c     INTEGER,
    power_w        REAL,
    ram_used_mb    INTEGER NOT NULL,
    ram_total_mb   INTEGER NOT NULL,
    cpu_percent    REAL NOT NULL
);
CREATE INDEX idx_tasks_project ON tasks(project_id);
CREATE INDEX idx_runs_task ON runs(task_id);
CREATE INDEX idx_samples_run ON resource_samples(run_id);
"#;

/// Version 2: record which backend (this PC, another PC, a cloud API) a task
/// is pinned to and which one each run used.
const MIGRATION_2: &str = r#"
ALTER TABLE tasks ADD COLUMN backend TEXT;
ALTER TABLE runs ADD COLUMN backend TEXT;
"#;

/// Version 3: Phase 1. Permission profiles, the task conversation, the run
/// event log, approvals, schedules and paired devices.
const MIGRATION_3: &str = r#"
ALTER TABLE projects ADD COLUMN check_cmd TEXT;
ALTER TABLE tasks ADD COLUMN profile TEXT;
ALTER TABLE tasks ADD COLUMN reviewer TEXT;
ALTER TABLE tasks ADD COLUMN handbacks INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tasks ADD COLUMN workspace TEXT;
ALTER TABLE tasks ADD COLUMN branch TEXT;
ALTER TABLE tasks ADD COLUMN resume_run INTEGER;
CREATE TABLE run_events (
    id      INTEGER PRIMARY KEY,
    run_id  INTEGER NOT NULL REFERENCES runs(id),
    seq     INTEGER NOT NULL,
    at      TEXT NOT NULL,
    kind    TEXT NOT NULL,
    data    TEXT NOT NULL,
    UNIQUE (run_id, seq)
);
CREATE TABLE task_notes (
    id       INTEGER PRIMARY KEY,
    task_id  INTEGER NOT NULL REFERENCES tasks(id),
    at       TEXT NOT NULL,
    author   TEXT NOT NULL,
    kind     TEXT NOT NULL,
    body     TEXT NOT NULL
);
CREATE TABLE approvals (
    id          INTEGER PRIMARY KEY,
    task_id     INTEGER NOT NULL REFERENCES tasks(id),
    run_id      INTEGER REFERENCES runs(id),
    created_at  TEXT NOT NULL,
    action      TEXT NOT NULL,
    reason      TEXT NOT NULL,
    status      TEXT NOT NULL DEFAULT 'pending',
    decided_at  TEXT,
    decided_by  TEXT,
    note        TEXT
);
CREATE TABLE schedules (
    id             INTEGER PRIMARY KEY,
    name           TEXT NOT NULL UNIQUE,
    cron           TEXT NOT NULL,
    template       TEXT NOT NULL,
    enabled        INTEGER NOT NULL DEFAULT 1,
    last_fired_at  TEXT,
    created_at     TEXT NOT NULL
);
CREATE TABLE devices (
    id            INTEGER PRIMARY KEY,
    name          TEXT NOT NULL UNIQUE,
    token_hash    TEXT NOT NULL UNIQUE,
    role          TEXT NOT NULL,
    created_at    TEXT NOT NULL,
    last_seen_at  TEXT,
    revoked_at    TEXT
);
CREATE INDEX idx_events_run ON run_events(run_id, seq);
CREATE INDEX idx_notes_task ON task_notes(task_id);
CREATE INDEX idx_approvals_status ON approvals(status);
"#;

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
}

/// Summary of the resource samples taken during a run.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ResourceSummary {
    pub samples: u64,
    pub peak_vram_mb: Option<u64>,
    pub peak_gpu_util: Option<u32>,
    pub peak_ram_mb: u64,
    pub peak_gpu_temp_c: Option<u32>,
}

pub struct Store {
    conn: Connection,
}

fn now() -> String {
    Utc::now().to_rfc3339()
}

fn parse_time(s: &str) -> Result<DateTime<Utc>> {
    Ok(DateTime::parse_from_rfc3339(s)
        .with_context(|| format!("bad timestamp '{s}'"))?
        .with_timezone(&Utc))
}

fn to_sql_err(e: anyhow::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(e.into())
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("creating data folder {}", dir.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("opening database {}", path.display()))?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        let version: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            bail!(
                "database schema is version {version}, newer than this Forge (version {SCHEMA_VERSION}); please update Forge"
            );
        }
        if version < 1 {
            self.conn.execute_batch(MIGRATION_1)?;
        }
        if version < 2 {
            self.conn.execute_batch(MIGRATION_2)?;
        }
        if version < 3 {
            self.conn.execute_batch(MIGRATION_3)?;
        }
        self.conn
            .pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Ok(())
    }

    /// Id of the named project, creating it if needed.
    pub fn ensure_project(&self, name: &str) -> Result<i64> {
        let name = name.trim();
        if name.is_empty() {
            bail!("project name cannot be empty");
        }
        self.conn.execute(
            "INSERT OR IGNORE INTO projects (name, created_at) VALUES (?1, ?2)",
            params![name, now()],
        )?;
        Ok(self.conn.query_row(
            "SELECT id FROM projects WHERE name = ?1",
            params![name],
            |r| r.get(0),
        )?)
    }

    pub fn add_task(&self, new: &NewTask) -> Result<Task> {
        if new.title.trim().is_empty() {
            bail!("task title cannot be empty");
        }
        let project_id = self.ensure_project(&new.project)?;
        let ts = now();
        self.conn.execute(
            "INSERT INTO tasks (project_id, title, spec, kind, model, status, created_at, updated_at, backend, profile, reviewer)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9, ?10)",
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
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.get_task(id)?
            .ok_or_else(|| anyhow!("task {id} vanished after insert"))
    }

    const TASK_COLUMNS: &'static str =
        "t.id, p.name, t.title, t.spec, t.kind, t.model, t.status, t.created_at, t.updated_at, t.backend,
         t.profile, t.reviewer, t.handbacks, t.workspace, t.branch, t.resume_run";

    fn task_from_row(r: &Row<'_>) -> rusqlite::Result<Task> {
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
             WHERE (?1 IS NULL OR p.name = ?1) ORDER BY t.id DESC",
            Self::TASK_COLUMNS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![project], Self::task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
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
            "INSERT INTO runs (task_id, attempt, model, num_ctx, status, started_at, backend)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                task_id,
                attempt,
                model,
                num_ctx,
                RunStatus::Running.as_str(),
                now(),
                backend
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
        tx.commit()?;
        Ok(())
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

    /// Runs, newest first, optionally for one task.
    pub fn list_runs(&self, task_id: Option<i64>) -> Result<Vec<Run>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, task_id, attempt, model, num_ctx, status, started_at, finished_at, output, error,
                    prompt_tokens, completion_tokens, tokens_per_second, load_ms, total_ms, backend
             FROM runs WHERE (?1 IS NULL OR task_id = ?1) ORDER BY id DESC",
        )?;
        let rows = stmt.query_map(params![task_id], |r| {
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
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

/// A project and where its files live.
#[derive(Debug, Clone, Serialize)]
pub struct Project {
    pub id: i64,
    pub name: String,
    /// Folder (usually a git repository) the project's tasks work in.
    pub root: Option<String>,
    /// Command that checks a task's work, e.g. `cargo test`.
    pub check_cmd: Option<String>,
}

/// One entry in a run's append-only event log.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalStatus {
    Pending,
    Allowed,
    Denied,
    Expired,
}

impl ApprovalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Allowed => "allowed",
            Self::Denied => "denied",
            Self::Expired => "expired",
        }
    }
}

impl FromStr for ApprovalStatus {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "pending" => Self::Pending,
            "allowed" => Self::Allowed,
            "denied" => Self::Denied,
            "expired" => Self::Expired,
            other => bail!("unknown approval status '{other}'"),
        })
    }
}

/// An action waiting for (or given) a person's yes or no.
#[derive(Debug, Clone, Serialize)]
pub struct Approval {
    pub id: i64,
    pub task_id: i64,
    pub run_id: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub action: String,
    pub reason: String,
    pub status: ApprovalStatus,
    pub decided_at: Option<DateTime<Utc>>,
    pub decided_by: Option<String>,
    pub note: Option<String>,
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
}

#[derive(Debug, Clone, Serialize)]
pub struct Schedule {
    pub id: i64,
    pub name: String,
    pub cron: String,
    pub template: TaskTemplate,
    pub enabled: bool,
    pub last_fired_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// A phone or laptop paired with the background service.
#[derive(Debug, Clone, Serialize)]
pub struct Device {
    pub id: i64,
    pub name: String,
    /// `local` (this PC) or `remote`.
    pub role: String,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: Option<DateTime<Utc>>,
    pub revoked: bool,
}

fn opt_time(s: Option<String>) -> rusqlite::Result<Option<DateTime<Utc>>> {
    s.map(|s| parse_time(&s)).transpose().map_err(to_sql_err)
}

impl Store {
    pub fn get_project(&self, name: &str) -> Result<Option<Project>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, name, root, check_cmd FROM projects WHERE name = ?1",
                params![name],
                |r| {
                    Ok(Project {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        root: r.get(2)?,
                        check_cmd: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, root, check_cmd FROM projects ORDER BY name")?;
        let rows = stmt.query_map([], |r| {
            Ok(Project {
                id: r.get(0)?,
                name: r.get(1)?,
                root: r.get(2)?,
                check_cmd: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Create or update a project's folder and check command.
    pub fn set_project(
        &self,
        name: &str,
        root: Option<&str>,
        check_cmd: Option<&str>,
    ) -> Result<Project> {
        let id = self.ensure_project(name)?;
        if let Some(r) = root {
            self.conn.execute(
                "UPDATE projects SET root = ?2 WHERE id = ?1",
                params![id, r],
            )?;
        }
        if let Some(c) = check_cmd {
            let c = (!c.trim().is_empty()).then_some(c);
            self.conn.execute(
                "UPDATE projects SET check_cmd = ?2 WHERE id = ?1",
                params![id, c],
            )?;
        }
        self.get_project(name.trim())?
            .ok_or_else(|| anyhow!("project vanished"))
    }

    pub fn set_task_workspace(&self, id: i64, workspace: &str, branch: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET workspace = ?2, branch = ?3, updated_at = ?4 WHERE id = ?1",
            params![id, workspace, branch, now()],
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
             WHERE t.status = ?1 ORDER BY t.updated_at, t.id",
            Self::TASK_COLUMNS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![status.as_str()], Self::task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ---- Run event log ------------------------------------------------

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

    /// Mark runs left `running` by a crash or restart as cancelled.
    pub fn cancel_stale_runs(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE runs SET status = 'cancelled', finished_at = ?1,
                 error = COALESCE(error, 'Forge stopped while this run was going')
             WHERE status = 'running'",
            params![now()],
        )?)
    }

    // ---- Task conversation ---------------------------------------------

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

    // ---- Approvals -----------------------------------------------------

    pub fn create_approval(
        &self,
        task_id: i64,
        run_id: Option<i64>,
        action: &str,
        reason: &str,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO approvals (task_id, run_id, created_at, action, reason) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![task_id, run_id, now(), action, reason],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Record a decision. Fails if the approval was already decided.
    pub fn decide_approval(
        &self,
        id: i64,
        allow: bool,
        by: &str,
        note: Option<&str>,
    ) -> Result<Approval> {
        let status = if allow {
            ApprovalStatus::Allowed
        } else {
            ApprovalStatus::Denied
        };
        let n = self.conn.execute(
            "UPDATE approvals SET status = ?2, decided_at = ?3, decided_by = ?4, note = ?5
             WHERE id = ?1 AND status = 'pending'",
            params![id, status.as_str(), now(), by, note],
        )?;
        let a = self
            .get_approval(id)?
            .ok_or_else(|| anyhow!("no approval with id {id}"))?;
        if n == 0 {
            bail!("approval {id} was already {}", a.status.as_str());
        }
        Ok(a)
    }

    /// Expire pending approvals, e.g. after a restart. Returns how many.
    pub fn expire_approvals(&self, run_id: Option<i64>) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE approvals SET status = 'expired', decided_at = ?1
             WHERE status = 'pending' AND (?2 IS NULL OR run_id = ?2)",
            params![now(), run_id],
        )?)
    }

    pub fn get_approval(&self, id: i64) -> Result<Option<Approval>> {
        Ok(self.list_approvals(None)?.into_iter().find(|a| a.id == id))
    }

    /// Approvals, newest first, optionally only one status.
    pub fn list_approvals(&self, status: Option<ApprovalStatus>) -> Result<Vec<Approval>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, task_id, run_id, created_at, action, reason, status, decided_at, decided_by, note
             FROM approvals WHERE (?1 IS NULL OR status = ?1) ORDER BY id DESC",
        )?;
        let rows = stmt.query_map(params![status.map(|s| s.as_str())], |r| {
            let created: String = r.get(3)?;
            let status: String = r.get(6)?;
            Ok(Approval {
                id: r.get(0)?,
                task_id: r.get(1)?,
                run_id: r.get(2)?,
                created_at: parse_time(&created).map_err(to_sql_err)?,
                action: r.get(4)?,
                reason: r.get(5)?,
                status: status.parse().map_err(to_sql_err)?,
                decided_at: opt_time(r.get(7)?)?,
                decided_by: r.get(8)?,
                note: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    // ---- Schedules -----------------------------------------------------

    pub fn add_schedule(&self, name: &str, cron: &str, template: &TaskTemplate) -> Result<i64> {
        crate::schedule::parse_cron(cron)?;
        if template.title.trim().is_empty() {
            bail!("a schedule needs a task title");
        }
        self.conn.execute(
            "INSERT INTO schedules (name, cron, template, created_at, last_fired_at) VALUES (?1, ?2, ?3, ?4, ?4)",
            params![name.trim(), cron.trim(), serde_json::to_string(template)?, now()],
        ).with_context(|| format!("adding schedule '{name}' (names must be unique)"))?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_schedules(&self) -> Result<Vec<Schedule>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, cron, template, enabled, last_fired_at, created_at FROM schedules ORDER BY name",
        )?;
        let rows = stmt.query_map([], |r| {
            let template: String = r.get(3)?;
            let created: String = r.get(6)?;
            Ok(Schedule {
                id: r.get(0)?,
                name: r.get(1)?,
                cron: r.get(2)?,
                template: serde_json::from_str(&template).map_err(|e| to_sql_err(e.into()))?,
                enabled: r.get::<_, i64>(4)? != 0,
                last_fired_at: opt_time(r.get(5)?)?,
                created_at: parse_time(&created).map_err(to_sql_err)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn set_schedule_fired(&self, id: i64, at: DateTime<Utc>) -> Result<()> {
        self.conn.execute(
            "UPDATE schedules SET last_fired_at = ?2 WHERE id = ?1",
            params![id, at.to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn set_schedule_enabled(&self, name: &str, enabled: bool) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE schedules SET enabled = ?2 WHERE name = ?1",
            params![name, enabled as i64],
        )?;
        if n == 0 {
            bail!("no schedule named '{name}'");
        }
        Ok(())
    }

    pub fn delete_schedule(&self, name: &str) -> Result<()> {
        let n = self
            .conn
            .execute("DELETE FROM schedules WHERE name = ?1", params![name])?;
        if n == 0 {
            bail!("no schedule named '{name}'");
        }
        Ok(())
    }

    // ---- Devices -------------------------------------------------------

    pub fn add_device(&self, name: &str, token_hash: &str, role: &str) -> Result<i64> {
        self.conn
            .execute(
                "INSERT INTO devices (name, token_hash, role, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![name.trim(), token_hash, role, now()],
            )
            .with_context(|| format!("adding device '{name}' (names must be unique)"))?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Replace a device's token, e.g. the local CLI's token on each start.
    pub fn set_device_token(&self, name: &str, token_hash: &str, role: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO devices (name, token_hash, role, created_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(name) DO UPDATE SET token_hash = ?2, role = ?3, revoked_at = NULL",
            params![name, token_hash, role, now()],
        )?;
        Ok(())
    }

    /// The device holding this token, if it is not revoked. Records when it was last seen.
    pub fn device_for_token(&self, token_hash: &str) -> Result<Option<Device>> {
        let found = self
            .list_devices()?
            .into_iter()
            .find(|d| !d.revoked && self.token_hash_of(d.id).ok().as_deref() == Some(token_hash));
        if let Some(d) = &found {
            self.conn.execute(
                "UPDATE devices SET last_seen_at = ?2 WHERE id = ?1",
                params![d.id, now()],
            )?;
        }
        Ok(found)
    }

    fn token_hash_of(&self, id: i64) -> Result<String> {
        Ok(self.conn.query_row(
            "SELECT token_hash FROM devices WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )?)
    }

    pub fn list_devices(&self) -> Result<Vec<Device>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, role, created_at, last_seen_at, revoked_at FROM devices ORDER BY name",
        )?;
        let rows = stmt.query_map([], |r| {
            let created: String = r.get(3)?;
            Ok(Device {
                id: r.get(0)?,
                name: r.get(1)?,
                role: r.get(2)?,
                created_at: parse_time(&created).map_err(to_sql_err)?,
                last_seen_at: opt_time(r.get(4)?)?,
                revoked: r.get::<_, Option<String>>(5)?.is_some(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn revoke_device(&self, name: &str) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE devices SET revoked_at = ?2 WHERE name = ?1 AND revoked_at IS NULL",
            params![name, now()],
        )?;
        if n == 0 {
            bail!("no active device named '{name}'");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::{GpuSnapshot, SystemSnapshot};

    fn sample(vram: u64, ram: u64) -> Sample {
        Sample {
            taken_at: Utc::now(),
            gpu: Some(GpuSnapshot {
                index: 0,
                name: "Test GPU".into(),
                vram_used_mb: vram,
                vram_total_mb: 32_000,
                util_percent: Some(50),
                temperature_c: Some(60),
                power_w: Some(300.0),
            }),
            system: SystemSnapshot {
                ram_used_mb: ram,
                ram_total_mb: 96_000,
                cpu_percent: 10.0,
            },
        }
    }

    #[test]
    fn tasks_round_trip() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "forge".into(),
                title: "Write a haiku".into(),
                spec: "About GPUs".into(),
                kind: Some("docs".into()),
                model: Some("qwen3:8b".into()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(t.status, TaskStatus::Ready);
        assert_eq!(t.project, "forge");

        store
            .add_task(&NewTask {
                project: "other".into(),
                title: "x".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(store.list_tasks(None).unwrap().len(), 2);
        assert_eq!(store.list_tasks(Some("forge")).unwrap().len(), 1);

        store
            .set_task_status(t.id, TaskStatus::NeedsReview)
            .unwrap();
        assert_eq!(
            store.get_task(t.id).unwrap().unwrap().status,
            TaskStatus::NeedsReview
        );
        assert!(store.set_task_status(999, TaskStatus::Done).is_err());
    }

    #[test]
    fn empty_titles_are_rejected() {
        let store = Store::open_in_memory().unwrap();
        assert!(store
            .add_task(&NewTask {
                project: "p".into(),
                title: "  ".into(),
                ..Default::default()
            })
            .is_err());
    }

    #[test]
    fn runs_count_attempts_and_store_stats() {
        let mut store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "t".into(),
                ..Default::default()
            })
            .unwrap();

        let r1 = store.start_run(t.id, "local", "m", Some(8192)).unwrap();
        store
            .finish_run(r1, RunStatus::Failed, "", Some("boom"), None)
            .unwrap();
        let r2 = store.start_run(t.id, "office-pc", "m", None).unwrap();
        let stats = ChatStats {
            completion_tokens: 100,
            eval_ns: 2_000_000_000,
            load_ns: 1_500_000_000,
            ..Default::default()
        };
        store
            .finish_run(r2, RunStatus::Succeeded, "hello", None, Some(&stats))
            .unwrap();
        store
            .add_samples(Some(r2), &[sample(10_000, 30_000), sample(20_000, 31_000)])
            .unwrap();

        let runs = store.list_runs(Some(t.id)).unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].attempt, 2);
        assert_eq!(runs[0].backend.as_deref(), Some("office-pc"));
        assert_eq!(runs[0].status, RunStatus::Succeeded);
        assert_eq!(runs[0].tokens_per_second, Some(50.0));
        assert_eq!(runs[0].load_ms, Some(1500));
        assert_eq!(runs[1].error.as_deref(), Some("boom"));

        let summary = store.resource_summary(r2).unwrap();
        assert_eq!(summary.samples, 2);
        assert_eq!(summary.peak_vram_mb, Some(20_000));
        assert_eq!(summary.peak_ram_mb, 31_000);
    }

    #[test]
    fn upgrades_a_version_1_database() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATION_1).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        conn.execute(
            "INSERT INTO projects (name, created_at) VALUES ('p', '2026-11-28T00:00:00+00:00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (project_id, title, created_at, updated_at)
             VALUES (1, 'old task', '2026-11-28T00:00:00+00:00', '2026-11-28T00:00:00+00:00')",
            [],
        )
        .unwrap();
        let store = Store::init(conn).unwrap();
        let t = &store.list_tasks(None).unwrap()[0];
        assert_eq!(t.title, "old task");
        assert_eq!(t.backend, None);
    }

    #[test]
    fn events_rebuild_the_conversation() {
        use crate::chat::ChatMessage;
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "t".into(),
                ..Default::default()
            })
            .unwrap();
        let run = store.start_run(t.id, "local", "m", None).unwrap();
        let m1 = ChatMessage::system("sys");
        let m2 = ChatMessage::user("do it");
        let s1 = store
            .add_event(run, "message", &serde_json::to_value(&m1).unwrap())
            .unwrap();
        let s2 = store
            .add_event(run, "message", &serde_json::to_value(&m2).unwrap())
            .unwrap();
        store
            .add_event(run, "decision", &serde_json::json!({"allow": true}))
            .unwrap();
        store
            .add_event(
                run,
                "message",
                &serde_json::to_value(ChatMessage::assistant("done", vec![])).unwrap(),
            )
            .unwrap();
        assert_eq!((s1, s2), (1, 2));
        assert_eq!(store.messages_until(run, Some(2)).unwrap(), vec![m1, m2]);
        assert_eq!(store.messages_until(run, None).unwrap().len(), 3);
        assert_eq!(store.list_events(run).unwrap().len(), 4);
    }

    #[test]
    fn notes_approvals_schedules_and_devices() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "t".into(),
                queued: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(t.status, TaskStatus::Queued);
        assert_eq!(
            store.tasks_with_status(TaskStatus::Queued).unwrap().len(),
            1
        );

        store
            .add_note(t.id, "you", "correction", "use British spelling")
            .unwrap();
        assert_eq!(store.list_notes(t.id).unwrap()[0].kind, "correction");
        assert!(store.add_note(999, "you", "message", "x").is_err());
        assert_eq!(store.add_handback(t.id).unwrap(), 1);

        let a = store
            .create_approval(t.id, None, "run `rm -rf x`", "destructive")
            .unwrap();
        assert_eq!(
            store
                .list_approvals(Some(ApprovalStatus::Pending))
                .unwrap()
                .len(),
            1
        );
        let decided = store
            .decide_approval(a, false, "phone", Some("no"))
            .unwrap();
        assert_eq!(decided.status, ApprovalStatus::Denied);
        assert!(
            store.decide_approval(a, true, "phone", None).is_err(),
            "decided only once"
        );

        let tpl = TaskTemplate {
            project: "p".into(),
            title: "nightly".into(),
            ..Default::default()
        };
        store.add_schedule("nightly", "0 2 * * *", &tpl).unwrap();
        assert!(store.add_schedule("bad", "not cron", &tpl).is_err());
        assert_eq!(store.list_schedules().unwrap()[0].template.title, "nightly");
        store.set_schedule_enabled("nightly", false).unwrap();
        assert!(!store.list_schedules().unwrap()[0].enabled);

        store.add_device("phone", "hash1", "remote").unwrap();
        assert_eq!(
            store.device_for_token("hash1").unwrap().unwrap().name,
            "phone"
        );
        store.revoke_device("phone").unwrap();
        assert!(store.device_for_token("hash1").unwrap().is_none());
        store
            .set_project("p", Some("/tmp/p"), Some("cargo test"))
            .unwrap();
        assert_eq!(
            store
                .get_project("p")
                .unwrap()
                .unwrap()
                .check_cmd
                .as_deref(),
            Some("cargo test")
        );
    }

    #[test]
    fn reopening_keeps_data() {
        let dir = std::env::temp_dir().join(format!("forge-store-test-{}", std::process::id()));
        let path = dir.join("forge.db");
        {
            let store = Store::open(&path).unwrap();
            store
                .add_task(&NewTask {
                    project: "p".into(),
                    title: "keep me".into(),
                    ..Default::default()
                })
                .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.list_tasks(None).unwrap()[0].title, "keep me");
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }
}
