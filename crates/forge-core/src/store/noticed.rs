//! Noticed findings and connection reads.

use super::*;

/// One read of a connection, for its log.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConnectionRead {
    pub connection: String,
    /// `task #12`, `noticed` or `test`.
    pub who: String,
    pub what: String,
    pub ok: bool,
    pub chars: usize,
    pub note: Option<String>,
    pub at: DateTime<Utc>,
}

pub(super) const FINDING_COLS: &str = "id, key, source, kind, title, detail, fix, project, link, estimate, score, status, found_at, until, task_id, evidence, outcome, updated_at, looks, was";

pub(super) fn finding_row(r: &rusqlite::Row) -> rusqlite::Result<crate::noticed::Finding> {
    let found: String = r.get(12)?;
    let until: Option<String> = r.get(13)?;
    Ok(crate::noticed::Finding {
        id: r.get(0)?,
        key: r.get(1)?,
        source: r.get(2)?,
        kind: r.get(3)?,
        title: r.get(4)?,
        detail: r.get(5)?,
        fix: r.get(6)?,
        project: r.get(7)?,
        link: r.get(8)?,
        estimate: r.get(9)?,
        score: r.get(10)?,
        status: r.get(11)?,
        found_at: parse_time(&found).map_err(to_sql_err)?,
        until: until
            .as_deref()
            .map(parse_time)
            .transpose()
            .map_err(to_sql_err)?,
        task_id: r.get(14)?,
        evidence: serde_json::from_str(&r.get::<_, String>(15)?).unwrap_or_default(),
        outcome: r.get(16)?,
        updated_at: r
            .get::<_, Option<String>>(17)?
            .as_deref()
            .map(parse_time)
            .transpose()
            .map_err(to_sql_err)?,
        looks: r.get(18)?,
        was: r.get(19)?,
    })
}

/// What the weekly look back found: a pattern, the tasks it is seen on,
/// and the fix it suggests (see `lookback.rs`).
#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub id: i64,
    /// Stays the same while the pattern goes on, so a dismissed one is not
    /// raised again.
    pub key: String,
    pub found_at: DateTime<Utc>,
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub tasks: Vec<i64>,
    /// How much of the work it touches, from 0 to 1, for the bar.
    pub share: Option<f64>,
    pub fix: Option<serde_json::Value>,
    /// `open`, `applied` or `dismissed`.
    pub status: String,
    pub decided_at: Option<DateTime<Utc>>,
    /// The replay batch that tested the fix, if one did.
    pub replay: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct NewFinding {
    pub key: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub tasks: Vec<i64>,
    pub share: Option<f64>,
    pub fix: Option<serde_json::Value>,
}

pub(super) const FINDING_COLUMNS: &str =
    "id, key, found_at, kind, title, detail, tasks, share, fix, status, decided_at, replay";

pub(super) fn finding_from_row(r: &rusqlite::Row) -> rusqlite::Result<Finding> {
    let at: String = r.get(2)?;
    let tasks: String = r.get(6)?;
    let fix: Option<String> = r.get(8)?;
    let decided: Option<String> = r.get(10)?;
    Ok(Finding {
        id: r.get(0)?,
        key: r.get(1)?,
        found_at: parse_time(&at).map_err(to_sql_err)?,
        kind: r.get(3)?,
        title: r.get(4)?,
        detail: r.get(5)?,
        tasks: serde_json::from_str(&tasks).unwrap_or_default(),
        share: r.get(7)?,
        fix: fix.and_then(|f| serde_json::from_str(&f).ok()),
        status: r.get(9)?,
        decided_at: match decided {
            Some(d) => Some(parse_time(&d).map_err(to_sql_err)?),
            None => None,
        },
        replay: r.get(11)?,
    })
}

impl Store {
    /// The latest problems, newest first. `seen` includes those already seen.
    /// Keep something Forge noticed. Returns it with its id.
    pub fn add_finding(
        &self,
        f: &crate::noticed::Candidate,
        score: f64,
    ) -> Result<crate::noticed::Finding> {
        self.conn.execute(
            "INSERT INTO noticed (key, source, kind, title, detail, fix, project, link, estimate, score, status, found_at, evidence, outcome)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'new', ?11, ?12, ?13)",
            params![
                f.key,
                f.source,
                f.kind,
                f.title,
                f.detail,
                f.fix,
                f.project,
                f.link,
                f.estimate,
                score,
                now(),
                serde_json::to_string(&f.evidence)?,
                f.outcome
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.get_finding(id)?
            .ok_or_else(|| anyhow::anyhow!("finding {id} was not saved"))
    }

    pub fn get_finding(&self, id: i64) -> Result<Option<crate::noticed::Finding>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {FINDING_COLS} FROM noticed WHERE id = ?1"),
                params![id],
                finding_row,
            )
            .optional()?)
    }

    /// Findings found at or after `since`, newest first.
    pub fn list_findings(&self, since: DateTime<Utc>) -> Result<Vec<crate::noticed::Finding>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINDING_COLS} FROM noticed WHERE found_at >= ?1 ORDER BY found_at DESC, id DESC"
        ))?;
        let rows = stmt.query_map(params![since.to_rfc3339()], finding_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Every finding with this key, newest first.
    pub fn findings_with_key(&self, key: &str) -> Result<Vec<crate::noticed::Finding>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FINDING_COLS} FROM noticed WHERE key = ?1 ORDER BY id DESC"
        ))?;
        let rows = stmt.query_map(params![key], finding_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Bring an open finding up to date with what a later look saw. Counts
    /// the look; `changed` also records when and what the title was.
    pub fn refresh_finding(
        &self,
        id: i64,
        f: &crate::noticed::Candidate,
        changed: bool,
        was: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE noticed SET title = ?2, detail = ?3, fix = ?4, project = ?5, link = ?6,
                 estimate = ?7, evidence = ?8, outcome = ?9, looks = looks + 1,
                 updated_at = CASE WHEN ?10 THEN ?11 ELSE updated_at END,
                 was = CASE WHEN ?10 AND ?12 IS NOT NULL THEN ?12 ELSE was END
             WHERE id = ?1",
            params![
                id,
                f.title,
                f.detail,
                f.fix,
                f.project,
                f.link,
                f.estimate,
                serde_json::to_string(&f.evidence)?,
                f.outcome,
                changed,
                now(),
                was
            ],
        )?;
        Ok(())
    }

    /// A later look no longer saw what an open finding is about.
    pub fn finding_gone(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE noticed SET status = 'gone', until = NULL, updated_at = ?2 WHERE id = ?1",
            params![id, now()],
        )?;
        Ok(())
    }

    /// Log one read of (or change through) a connection.
    pub fn add_connection_read(
        &self,
        connection: &str,
        who: &str,
        what: &str,
        ok: bool,
        chars: usize,
        note: Option<&str>,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO connection_reads (connection, who, what, ok, chars, note, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![connection, who, what, ok, chars as i64, note, now()],
        )?;
        // Keep the log to the last 2000 reads.
        self.conn.execute(
            "DELETE FROM connection_reads WHERE id <= (SELECT MAX(id) FROM connection_reads) - 2000",
            [],
        )?;
        Ok(())
    }

    /// The latest reads of one connection (or all), newest first.
    pub fn connection_reads(
        &self,
        connection: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ConnectionRead>> {
        let mut stmt = self.conn.prepare(
            "SELECT connection, who, what, ok, chars, note, at FROM connection_reads
             WHERE ?1 IS NULL OR connection = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![connection, limit as i64], |r| {
            let at: String = r.get(6)?;
            Ok(ConnectionRead {
                connection: r.get(0)?,
                who: r.get(1)?,
                what: r.get(2)?,
                ok: r.get(3)?,
                chars: r.get::<_, i64>(4)? as usize,
                note: r.get(5)?,
                at: parse_time(&at).map_err(to_sql_err)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// What you did with a finding: `new`, `later` (with when it comes
    /// back), `done` (with the task it started) or `dropped`.
    pub fn set_finding_status(
        &self,
        id: i64,
        status: &str,
        until: Option<DateTime<Utc>>,
        task_id: Option<i64>,
    ) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE noticed SET status = ?2, until = ?3, task_id = COALESCE(?4, task_id) WHERE id = ?1",
            params![id, status, until.map(|t| t.to_rfc3339()), task_id],
        )?;
        if n == 0 {
            bail!("no finding {id}");
        }
        Ok(())
    }
}
