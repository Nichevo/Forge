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
const SCHEMA_VERSION: i64 = 2;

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
        }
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
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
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
            "INSERT INTO tasks (project_id, title, spec, kind, model, status, created_at, updated_at, backend)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8)",
            params![
                project_id,
                new.title.trim(),
                new.spec,
                new.kind.as_deref().unwrap_or("general"),
                new.model,
                TaskStatus::Ready.as_str(),
                ts,
                new.backend
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.get_task(id)?
            .ok_or_else(|| anyhow!("task {id} vanished after insert"))
    }

    const TASK_COLUMNS: &'static str =
        "t.id, p.name, t.title, t.spec, t.kind, t.model, t.status, t.created_at, t.updated_at, t.backend";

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
                backend: None,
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
