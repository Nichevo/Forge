//! SQLite storage for projects, tasks, runs and resource samples.

use std::path::Path;
use std::str::FromStr;

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::Serialize;

use crate::monitor::Sample;
use crate::ollama::ChatStats;

mod projects;
pub use projects::*;
mod tasks;
pub use tasks::*;
mod mockups;
pub use mockups::*;
mod models;
pub use models::*;
mod noticed;
mod problems;
pub use noticed::*;
mod approvals;
pub use approvals::*;
mod schedules;
pub use schedules::*;
mod access;
pub use access::*;
mod epics;
pub use epics::*;
mod lookback;
pub use lookback::*;
mod notices;
pub use notices::*;
mod ui_use;
pub use ui_use::*;
mod ai_use;
mod code_notes;
mod command_history;
mod health;
pub use ai_use::AI_KEEP_DAYS;

/// Is this a fault in Forge's own queries (a missing column or table, a
/// mistyped statement), rather than something missing or a bad request?
/// The window shows these as a server fault and logs them, so they are
/// seen and fixed instead of reading like "not found".
pub fn is_query_fault(e: &anyhow::Error) -> bool {
    e.chain()
        .any(|c| match c.downcast_ref::<rusqlite::Error>() {
            Some(rusqlite::Error::SqliteFailure(f, _)) => f.code == rusqlite::ErrorCode::Unknown,
            Some(
                rusqlite::Error::SqlInputError { .. }
                | rusqlite::Error::InvalidColumnName(_)
                | rusqlite::Error::InvalidColumnIndex(_)
                | rusqlite::Error::InvalidColumnType(..)
                | rusqlite::Error::InvalidParameterCount(..)
                | rusqlite::Error::InvalidParameterName(_),
            ) => true,
            _ => false,
        })
}
pub use code_notes::*;
mod bin;
pub use bin::*;
mod oldchats;
mod pccare;
mod slowdowns;
mod waiting_notes;
mod winlog;
pub use command_history::*;
pub use health::*;
pub use oldchats::*;
mod migrations;
use migrations::*;
#[cfg(test)]
mod tests;

/// The schema version: how many migrations there are.
const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

pub struct Store {
    pub(crate) conn: Connection,
}

/// True if SQLite said the database was busy or locked by another connection.
fn is_busy(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        matches!(
            c.downcast_ref::<rusqlite::Error>()
                .and_then(|e| e.sqlite_error_code()),
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
        )
    })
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
        // A brand-new database being set up by another connection (turning
        // on WAL, or migrating) can answer "busy" without waiting, so try
        // again for a few seconds before giving up.
        let mut tries = 0;
        loop {
            let conn = Connection::open(path)
                .with_context(|| format!("opening database {}", path.display()))?;
            match Self::init(conn) {
                Err(e) if is_busy(&e) && tries < 50 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                other => return other,
            }
        }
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
        if self.schema_version()? == SCHEMA_VERSION {
            return Ok(());
        }
        // Two connections opening a new or older database at once must not
        // both run the same migration: take the write lock first, then look
        // at the version again. The other one waits, then sees it done.
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let result = self.migrate_locked();
        let end = if result.is_ok() { "COMMIT" } else { "ROLLBACK" };
        self.conn.execute_batch(end)?;
        result
    }

    fn schema_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?)
    }

    fn migrate_locked(&self) -> Result<()> {
        let version = self.schema_version()?;
        if version > SCHEMA_VERSION {
            bail!(
                "database schema is version {version}, newer than this Forge (version {SCHEMA_VERSION}); please update Forge"
            );
        }
        for (n, sql) in (1..).zip(MIGRATIONS) {
            if version < n {
                self.conn
                    .execute_batch(sql)
                    .with_context(|| format!("updating the database to schema {n}"))?;
            }
        }
        self.conn
            .pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Ok(())
    }

    const TASK_COLUMNS: &'static str =
        "t.id, p.name, t.title, t.spec, t.kind, t.model, t.status, t.created_at, t.updated_at, t.backend,
         t.profile, t.reviewer, t.handbacks, t.workspace, t.branch, t.resume_run, t.role, t.after_task, t.batch,
         t.epic_id, t.covers, t.sandbox, t.not_before, t.bump, t.wait_for, t.milestone, t.retries, t.away, t.parent_id, t.minds";
}

fn opt_time(s: Option<String>) -> rusqlite::Result<Option<DateTime<Utc>>> {
    s.map(|s| parse_time(&s)).transpose().map_err(to_sql_err)
}

impl Store {
    /// A setting changed from the window, as JSON.
    pub fn get_setting(&self, key: &str) -> Result<Option<serde_json::Value>> {
        let v: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        Ok(v.and_then(|v| serde_json::from_str(&v).ok()))
    }

    pub fn set_setting(&self, key: &str, value: &serde_json::Value) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value.to_string()],
        )?;
        Ok(())
    }

    // ---- Run event log ------------------------------------------------

    // ---- Task conversation ---------------------------------------------

    // ---- Approvals -----------------------------------------------------

    // ---- Schedules -----------------------------------------------------

    // ---- Devices -------------------------------------------------------

    // ---- Memory keys and the read log ----

    // ---- Phase 2: what runs achieved, ratings, the model registry ----

    /// Write a consistent copy of the whole database to `path` (which must
    /// not exist), while Forge keeps using it.
    pub fn vacuum_into(&self, path: &Path) -> Result<()> {
        self.conn
            .execute("VACUUM INTO ?1", params![path.to_string_lossy()])?;
        Ok(())
    }

    const EPIC_SELECT: &'static str =
        "SELECT e.id, p.name, e.goal, e.spec, e.requirements, e.created_at,
         (SELECT MIN(t.id) FROM tasks t WHERE t.epic_id = e.id AND t.kind = 'plan'),
         e.stage, e.review, e.proposal, e.rounds, e.milestones, e.assumptions,
         e.space, e.python, e.archived, e.models
         FROM epics e JOIN projects p ON p.id = e.project_id";
}

impl Store {}

impl Store {
    // ---- The feedback loop ---------------------------------------------
}
