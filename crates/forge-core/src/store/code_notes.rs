//! Notes on lines of code and the Ctrl+K asks about each file (Code page).

use super::*;

/// A note you left on a line of a file.
#[derive(Debug, Clone, Serialize)]
pub struct CodeNote {
    pub id: i64,
    /// The folder open on the Code page.
    pub folder: String,
    /// The file, from that folder, with `/`.
    pub path: String,
    /// 1-based.
    pub line: i64,
    /// The line's text when the note was left, to find it again after the
    /// file changes.
    pub anchor: String,
    pub body: String,
    /// The task "Fix my notes" handed it to.
    pub task_id: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn code_note_from_row(r: &Row<'_>) -> rusqlite::Result<CodeNote> {
    let time = |i: usize| -> rusqlite::Result<DateTime<Utc>> {
        parse_time(&r.get::<_, String>(i)?).map_err(to_sql_err)
    };
    Ok(CodeNote {
        id: r.get(0)?,
        folder: r.get(1)?,
        path: r.get(2)?,
        line: r.get(3)?,
        anchor: r.get(4)?,
        body: r.get(5)?,
        task_id: r.get(6)?,
        created_at: time(7)?,
        updated_at: time(8)?,
    })
}

const CODE_NOTE_COLUMNS: &str =
    "id, folder, path, line, anchor, body, task_id, created_at, updated_at";

/// One Ctrl+K ask about a file, and what became of it.
#[derive(Debug, Clone, Serialize)]
pub struct CodeAsk {
    pub id: i64,
    pub folder: String,
    pub path: String,
    /// explain, fix, test, tidy or change.
    pub kind: String,
    pub note: String,
    pub model: String,
    pub first_line: i64,
    pub last_line: i64,
    pub selection: String,
    pub answer: String,
    pub code: Option<String>,
    /// "" (no change, or not decided), kept, undone or task.
    pub outcome: String,
    pub task_id: Option<i64>,
    pub created_at: DateTime<Utc>,
}

fn code_ask_from_row(r: &Row<'_>) -> rusqlite::Result<CodeAsk> {
    Ok(CodeAsk {
        id: r.get(0)?,
        folder: r.get(1)?,
        path: r.get(2)?,
        kind: r.get(3)?,
        note: r.get(4)?,
        model: r.get(5)?,
        first_line: r.get(6)?,
        last_line: r.get(7)?,
        selection: r.get(8)?,
        answer: r.get(9)?,
        code: r.get(10)?,
        outcome: r.get(11)?,
        task_id: r.get(12)?,
        created_at: parse_time(&r.get::<_, String>(13)?).map_err(to_sql_err)?,
    })
}

const CODE_ASK_COLUMNS: &str = "id, folder, path, kind, note, model, first_line, last_line, selection, answer, code, outcome, task_id, created_at";

/// A new ask to keep.
#[derive(Debug, Clone, Default)]
pub struct NewCodeAsk<'a> {
    pub folder: &'a str,
    pub path: &'a str,
    pub kind: &'a str,
    pub note: &'a str,
    pub model: &'a str,
    pub first_line: i64,
    pub last_line: i64,
    pub selection: &'a str,
    pub answer: &'a str,
    pub code: Option<&'a str>,
}

/// How long asks are kept.
const ASK_KEEP_DAYS: i64 = 90;

impl Store {
    /// Leave a note on a line.
    pub fn add_code_note(
        &self,
        folder: &str,
        path: &str,
        line: i64,
        anchor: &str,
        body: &str,
    ) -> Result<CodeNote> {
        let at = now();
        self.conn.execute(
            "INSERT INTO code_notes (folder, path, line, anchor, body, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            params![folder, path, line.max(1), anchor, body, at],
        )?;
        self.code_note(self.conn.last_insert_rowid())?
            .ok_or_else(|| anyhow!("note vanished"))
    }

    pub fn code_note(&self, id: i64) -> Result<Option<CodeNote>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {CODE_NOTE_COLUMNS} FROM code_notes WHERE id = ?1"),
                params![id],
                code_note_from_row,
            )
            .optional()?)
    }

    /// The notes in a folder: one file's, or every file's with an empty
    /// path. In file and line order.
    pub fn code_notes(&self, folder: &str, path: &str) -> Result<Vec<CodeNote>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CODE_NOTE_COLUMNS} FROM code_notes WHERE folder = ?1 AND (?2 = '' OR path = ?2)
             ORDER BY path, line, id"
        ))?;
        let rows = stmt.query_map(params![folder, path], code_note_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Every note, for finding the ones under a project's folder.
    pub fn all_code_notes(&self) -> Result<Vec<CodeNote>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CODE_NOTE_COLUMNS} FROM code_notes ORDER BY folder, path, line, id LIMIT 2000"
        ))?;
        let rows = stmt.query_map([], code_note_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Change a note's words, or where it sits.
    pub fn update_code_note(
        &self,
        id: i64,
        body: Option<&str>,
        line: Option<i64>,
        anchor: Option<&str>,
    ) -> Result<CodeNote> {
        let n = self
            .code_note(id)?
            .ok_or_else(|| anyhow!("no note #{id}"))?;
        self.conn.execute(
            "UPDATE code_notes SET body = ?2, line = ?3, anchor = ?4, updated_at = ?5 WHERE id = ?1",
            params![
                id,
                body.unwrap_or(&n.body),
                line.unwrap_or(n.line).max(1),
                anchor.unwrap_or(&n.anchor),
                now()
            ],
        )?;
        self.code_note(id)?.ok_or_else(|| anyhow!("note vanished"))
    }

    /// The task now working on these notes.
    pub fn hand_code_notes(&self, ids: &[i64], task: i64) -> Result<()> {
        for id in ids {
            self.conn.execute(
                "UPDATE code_notes SET task_id = ?2 WHERE id = ?1",
                params![id, task],
            )?;
        }
        Ok(())
    }

    pub fn delete_code_note(&self, id: i64) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM code_notes WHERE id = ?1", params![id])?
            > 0)
    }

    /// Keep an ask; old ones (past 90 days) go.
    pub fn add_code_ask(&self, a: &NewCodeAsk) -> Result<i64> {
        let cut = (Utc::now() - chrono::Duration::days(ASK_KEEP_DAYS)).to_rfc3339();
        self.conn
            .execute("DELETE FROM code_asks WHERE created_at < ?1", params![cut])?;
        self.conn.execute(
            "INSERT INTO code_asks (folder, path, kind, note, model, first_line, last_line, selection, answer, code, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                a.folder,
                a.path,
                a.kind,
                a.note,
                a.model,
                a.first_line,
                a.last_line,
                a.selection,
                a.answer,
                a.code,
                now()
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// What became of an ask: kept, undone or task.
    pub fn set_code_ask_outcome(&self, id: i64, outcome: &str, task: Option<i64>) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE code_asks SET outcome = ?2, task_id = COALESCE(?3, task_id) WHERE id = ?1",
            params![id, outcome, task],
        )? > 0)
    }

    /// The newest asks in a folder: one file's, or every file's with an
    /// empty path.
    pub fn code_asks(&self, folder: &str, path: &str, limit: usize) -> Result<Vec<CodeAsk>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {CODE_ASK_COLUMNS} FROM code_asks WHERE folder = ?1 AND (?2 = '' OR path = ?2)
             ORDER BY id DESC LIMIT ?3"
        ))?;
        let rows = stmt.query_map(params![folder, path, limit as i64], code_ask_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}
