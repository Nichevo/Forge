//! Notes that wait for a moment (see `moments.rs`).

use super::*;
use crate::moments::{WaitingNote, When};

fn note_from_row(r: &Row<'_>) -> rusqlite::Result<WaitingNote> {
    let time = |s: Option<String>| -> rusqlite::Result<Option<DateTime<Utc>>> {
        s.map(|s| parse_time(&s)).transpose().map_err(to_sql_err)
    };
    let when: String = r.get(3)?;
    Ok(WaitingNote {
        id: r.get(0)?,
        text: r.get(1)?,
        project: r.get(2)?,
        when: serde_json::from_str(&when).map_err(|e| to_sql_err(e.into()))?,
        made_by_task: r.get(4)?,
        state: r.get(5)?,
        up_at: time(r.get(6)?)?,
        up_why: r.get(7)?,
        up_task: r.get(8)?,
        looked_at: time(r.get(9)?)?,
        created_at: parse_time(&r.get::<_, String>(10)?).map_err(to_sql_err)?,
    })
}

const COLUMNS: &str = "id, text, project, waits_for, made_by_task, state, up_at, up_why, up_task, looked_at, created_at";

/// Notes dealt with are kept this long.
const KEEP_DAYS: i64 = 30;

impl Store {
    pub fn add_waiting_note(
        &self,
        text: &str,
        project: &str,
        when: &When,
        made_by_task: Option<i64>,
    ) -> Result<WaitingNote> {
        let cut = (Utc::now() - chrono::Duration::days(KEEP_DAYS)).to_rfc3339();
        self.conn.execute(
            "DELETE FROM waiting_notes WHERE state = 'done' AND created_at < ?1",
            params![cut],
        )?;
        self.conn.execute(
            "INSERT INTO waiting_notes (text, project, waits_for, made_by_task, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                text,
                project,
                serde_json::to_string(when)?,
                made_by_task,
                now()
            ],
        )?;
        self.waiting_note(self.conn.last_insert_rowid())
    }

    pub fn waiting_note(&self, id: i64) -> Result<WaitingNote> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM waiting_notes WHERE id = ?1"),
                params![id],
                note_from_row,
            )
            .optional()?
            .ok_or_else(|| anyhow!("no note {id}"))
    }

    /// The notes in a state (`waiting`, `up` or `done`), oldest first.
    pub fn waiting_notes(&self, state: &str) -> Result<Vec<WaitingNote>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM waiting_notes WHERE state = ?1 ORDER BY id LIMIT 500"
        ))?;
        let rows = st.query_map(params![state], note_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A note's moment has come. False when it was not waiting any more.
    pub fn bring_up_note(&self, id: i64, why: &str, task: Option<i64>) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE waiting_notes SET state = 'up', up_at = ?2, up_why = ?3, up_task = ?4
             WHERE id = ?1 AND state = 'waiting'",
            params![id, now(), why, task],
        )? > 0)
    }

    /// Put a note back to wait, for its own moment again or a new one.
    /// Work that finished before now no longer counts for it.
    pub fn wait_again(&self, id: i64, when: Option<&When>) -> Result<WaitingNote> {
        let n = self.waiting_note(id)?;
        self.conn.execute(
            "UPDATE waiting_notes SET state = 'waiting', waits_for = ?2, up_at = NULL, up_why = NULL,
                up_task = NULL, looked_at = ?3 WHERE id = ?1",
            params![id, serde_json::to_string(when.unwrap_or(&n.when))?, now()],
        )?;
        self.waiting_note(id)
    }

    /// You dealt with a note, or no longer want it.
    pub fn finish_note(&self, id: i64) -> Result<()> {
        self.waiting_note(id)?;
        self.conn.execute(
            "UPDATE waiting_notes SET state = 'done' WHERE id = ?1",
            params![id],
        )?;
        Ok(())
    }

    /// Work that finished up to `at` has been compared with these notes.
    pub fn notes_looked_at(&self, ids: &[i64], at: DateTime<Utc>) -> Result<()> {
        for id in ids {
            self.conn.execute(
                "UPDATE waiting_notes SET looked_at = ?2 WHERE id = ?1",
                params![id, at.to_rfc3339()],
            )?;
        }
        Ok(())
    }
}
