//! Mockups and comments on them.

use super::*;

/// One saved version of a mockup a task wrote.
#[derive(Debug, Clone, Serialize)]
pub struct Mockup {
    pub id: i64,
    pub task_id: i64,
    pub run_id: Option<i64>,
    /// Where the task wrote it, e.g. `design/settings.html`.
    pub name: String,
    pub version: i64,
    /// The saved copy.
    pub file: String,
    /// A screenshot of it, if one could be taken.
    pub shot: Option<String>,
    /// draft, approved or changes (you asked for changes).
    pub status: String,
    pub created_at: DateTime<Utc>,
}

/// A comment pinned on a mockup, at a point given as a fraction of its
/// width and height.
#[derive(Debug, Clone, Serialize)]
pub struct MockupComment {
    pub id: i64,
    pub mockup_id: i64,
    pub x: f64,
    pub y: f64,
    /// What was clicked, e.g. `button "Save"`.
    pub target: Option<String>,
    pub body: String,
    /// Sent to the task as a change to make.
    pub sent: bool,
    pub created_at: DateTime<Utc>,
}

impl Store {
    /// Save a new version of a mockup; its number follows the last one of
    /// the same name for the task.
    pub fn add_mockup(
        &self,
        task_id: i64,
        run_id: Option<i64>,
        name: &str,
        file: &str,
        shot: Option<&str>,
    ) -> Result<Mockup> {
        let version: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM mockups WHERE task_id = ?1 AND name = ?2",
            params![task_id, name],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO mockups (task_id, run_id, name, version, file, shot, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![task_id, run_id, name, version, file, shot, now()],
        )?;
        let id = self.conn.last_insert_rowid();
        self.get_mockup(id)?
            .ok_or_else(|| anyhow!("mockup vanished"))
    }

    pub(super) fn mockup_from_row(r: &Row<'_>) -> rusqlite::Result<Mockup> {
        let at: String = r.get(8)?;
        Ok(Mockup {
            id: r.get(0)?,
            task_id: r.get(1)?,
            run_id: r.get(2)?,
            name: r.get(3)?,
            version: r.get(4)?,
            file: r.get(5)?,
            shot: r.get(6)?,
            status: r.get(7)?,
            created_at: parse_time(&at).map_err(to_sql_err)?,
        })
    }

    pub fn get_mockup(&self, id: i64) -> Result<Option<Mockup>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, task_id, run_id, name, version, file, shot, status, created_at FROM mockups WHERE id = ?1",
                params![id],
                Self::mockup_from_row,
            )
            .optional()?)
    }

    /// Mockups, newest first: one task's, or all of them.
    pub fn list_mockups(&self, task_id: Option<i64>) -> Result<Vec<Mockup>> {
        // Not `?1 IS NULL OR task_id = ?1`: SQLite can't use the index then.
        let mut stmt = self.conn.prepare(if task_id.is_some() {
            "SELECT id, task_id, run_id, name, version, file, shot, status, created_at FROM mockups
             WHERE task_id = ?1 ORDER BY id DESC"
        } else {
            "SELECT id, task_id, run_id, name, version, file, shot, status, created_at FROM mockups
             WHERE ?1 IS NULL ORDER BY id DESC"
        })?;
        let rows = stmt.query_map(params![task_id], Self::mockup_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn set_mockup_status(&self, id: i64, status: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE mockups SET status = ?2 WHERE id = ?1",
            params![id, status],
        )?;
        Ok(())
    }

    pub fn add_mockup_comment(
        &self,
        mockup_id: i64,
        x: f64,
        y: f64,
        target: Option<&str>,
        body: &str,
    ) -> Result<i64> {
        if body.trim().is_empty() {
            bail!("write the comment first");
        }
        self.conn.execute(
            "INSERT INTO mockup_comments (mockup_id, x, y, target, body, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![mockup_id, x.clamp(0.0, 1.0), y.clamp(0.0, 1.0), target, body.trim(), now()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_mockup_comments(&self, mockup_id: i64) -> Result<Vec<MockupComment>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, mockup_id, x, y, target, body, sent, created_at FROM mockup_comments
             WHERE mockup_id = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![mockup_id], |r| {
            let at: String = r.get(7)?;
            Ok(MockupComment {
                id: r.get(0)?,
                mockup_id: r.get(1)?,
                x: r.get(2)?,
                y: r.get(3)?,
                target: r.get(4)?,
                body: r.get(5)?,
                sent: r.get::<_, i64>(6)? != 0,
                created_at: parse_time(&at).map_err(to_sql_err)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn delete_mockup_comment(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM mockup_comments WHERE id = ?1 AND sent = 0",
            params![id],
        )?;
        Ok(())
    }

    pub fn mark_mockup_comments_sent(&self, mockup_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE mockup_comments SET sent = 1 WHERE mockup_id = ?1",
            params![mockup_id],
        )?;
        Ok(())
    }
}
