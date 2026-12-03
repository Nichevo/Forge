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
mod migrations;
use migrations::*;
#[cfg(test)]
mod tests;

/// Bump when adding a migration below.
const SCHEMA_VERSION: i64 = 26;

pub struct Store {
    pub(crate) conn: Connection,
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
        if version < 4 {
            self.conn.execute_batch(MIGRATION_4)?;
        }
        if version < 5 {
            self.conn.execute_batch(MIGRATION_5)?;
        }
        if version < 6 {
            self.conn.execute_batch(MIGRATION_6)?;
        }
        if version < 7 {
            self.conn.execute_batch(MIGRATION_7)?;
        }
        if version < 8 {
            self.conn.execute_batch(MIGRATION_8)?;
        }
        if version < 9 {
            self.conn.execute_batch(MIGRATION_9)?;
        }
        if version < 10 {
            self.conn.execute_batch(MIGRATION_10)?;
        }
        if version < 11 {
            self.conn.execute_batch(MIGRATION_11)?;
        }
        if version < 12 {
            self.conn.execute_batch(MIGRATION_12)?;
        }
        if version < 13 {
            self.conn.execute_batch(MIGRATION_13)?;
        }
        if version < 14 {
            self.conn.execute_batch(MIGRATION_14)?;
        }
        if version < 15 {
            self.conn.execute_batch(MIGRATION_15)?;
        }
        if version < 16 {
            self.conn.execute_batch(MIGRATION_16)?;
        }
        if version < 17 {
            self.conn.execute_batch(MIGRATION_17)?;
        }
        if version < 18 {
            self.conn.execute_batch(MIGRATION_18)?;
        }
        if version < 19 {
            self.conn.execute_batch(MIGRATION_19)?;
        }
        if version < 20 {
            self.conn.execute_batch(MIGRATION_20)?;
        }
        if version < 21 {
            self.conn.execute_batch(MIGRATION_21)?;
        }
        if version < 22 {
            self.conn.execute_batch(MIGRATION_22)?;
        }
        if version < 23 {
            self.conn.execute_batch(MIGRATION_23)?;
        }
        if version < 24 {
            self.conn.execute_batch(MIGRATION_24)?;
        }
        if version < 25 {
            self.conn.execute_batch(MIGRATION_25)?;
        }
        if version < 26 {
            self.conn.execute_batch(MIGRATION_26)?;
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
