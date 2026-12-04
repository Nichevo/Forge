//! Look back findings and wished-for tools.

use super::*;

/// A tool a model reached for and did not have (see `feedback.rs`).
#[derive(Debug, Clone, Serialize)]
pub struct ToolGap {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub task_id: Option<i64>,
    pub run_id: Option<i64>,
    pub model: String,
    /// `unknown` (called a tool that does not exist), `request` (asked for
    /// one with request_tool), `error` (a tool kept failing) or
    /// `workaround` (dug through Forge's own files instead).
    pub kind: String,
    pub name: String,
    pub detail: String,
}

impl Store {
    /// Add a finding, or bring an open one with the same key up to date.
    /// One you dismissed or applied stays as it is. Returns its id, and
    /// whether it is new.
    pub fn upsert_lookback_finding(&self, f: &NewFinding) -> Result<(i64, bool)> {
        let existing: Option<(i64, String)> = self
            .conn
            .query_row(
                "SELECT id, status FROM findings WHERE key = ?1",
                params![f.key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let tasks = serde_json::to_string(&f.tasks)?;
        let fix = f.fix.as_ref().map(|v| v.to_string());
        match existing {
            Some((id, status)) => {
                if status == "open" {
                    self.conn.execute(
                        "UPDATE findings SET kind = ?2, title = ?3, detail = ?4, tasks = ?5, share = ?6, fix = ?7 WHERE id = ?1",
                        params![id, f.kind, f.title, f.detail, tasks, f.share, fix],
                    )?;
                }
                Ok((id, false))
            }
            None => {
                self.conn.execute(
                    "INSERT INTO findings (key, found_at, kind, title, detail, tasks, share, fix)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![f.key, now(), f.kind, f.title, f.detail, tasks, f.share, fix],
                )?;
                Ok((self.conn.last_insert_rowid(), true))
            }
        }
    }

    /// Findings, open ones first, then newest first.
    pub fn list_lookback_findings(&self) -> Result<Vec<Finding>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINDING_COLUMNS} FROM findings ORDER BY status != 'open', id DESC"
        ))?;
        let rows = stmt.query_map([], finding_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn get_lookback_finding(&self, id: i64) -> Result<Option<Finding>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {FINDING_COLUMNS} FROM findings WHERE id = ?1"),
                params![id],
                finding_from_row,
            )
            .optional()?)
    }

    /// Mark a finding `applied` or `dismissed`.
    pub fn decide_lookback_finding(&self, id: i64, status: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE findings SET status = ?2, decided_at = ?3 WHERE id = ?1",
            params![id, status, now()],
        )?;
        Ok(())
    }

    pub fn set_lookback_finding_replay(&self, id: i64, batch: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE findings SET replay = ?2 WHERE id = ?1",
            params![id, batch],
        )?;
        Ok(())
    }

    /// Runs you gave a thumbs up.
    pub fn thumbs_up_runs(&self) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare("SELECT id FROM runs WHERE rating = 1")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Record a tool a model reached for and did not have.
    pub fn add_tool_gap(
        &self,
        task_id: Option<i64>,
        run_id: Option<i64>,
        model: &str,
        kind: &str,
        name: &str,
        detail: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO tool_gaps (at, task_id, run_id, model, kind, name, detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![now(), task_id, run_id, model, kind, name, detail],
        )?;
        Ok(())
    }

    /// Tool gaps since `since`, newest first.
    pub fn tool_gaps_since(&self, since: DateTime<Utc>) -> Result<Vec<ToolGap>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, at, task_id, run_id, model, kind, name, detail FROM tool_gaps
             WHERE at >= ?1 ORDER BY id DESC",
        )?;
        let rows = stmt.query_map(params![since.to_rfc3339()], |r| {
            let at: String = r.get(1)?;
            Ok(ToolGap {
                id: r.get(0)?,
                at: parse_time(&at).map_err(to_sql_err)?,
                task_id: r.get(2)?,
                run_id: r.get(3)?,
                model: r.get(4)?,
                kind: r.get(5)?,
                name: r.get(6)?,
                detail: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}
