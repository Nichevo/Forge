//! Old chats brought in from other apps (see `oldchats.rs`).

use super::*;
use crate::oldchats::Chat;

/// A chat kept in Forge.
#[derive(Debug, Clone, Serialize)]
pub struct OldChat {
    pub id: i64,
    pub source: String,
    pub title: String,
    pub created_at: Option<DateTime<Utc>>,
    pub project: String,
    /// The chat as Markdown (empty in lists).
    pub body: String,
    pub messages: i64,
    /// When a model last suggested facts from it.
    pub facts_at: Option<DateTime<Utc>>,
}

fn old_chat_from_row(r: &Row<'_>) -> rusqlite::Result<OldChat> {
    let time = |i: usize| -> rusqlite::Result<Option<DateTime<Utc>>> {
        r.get::<_, Option<String>>(i)?
            .map(|s| parse_time(&s).map_err(to_sql_err))
            .transpose()
    };
    Ok(OldChat {
        id: r.get(0)?,
        source: r.get(1)?,
        title: r.get(2)?,
        created_at: time(3)?,
        project: r.get(4)?,
        body: r.get(5)?,
        messages: r.get(6)?,
        facts_at: time(7)?,
    })
}

impl Store {
    /// Keep a chat; `false` if it was brought in before.
    pub fn add_old_chat(&self, c: &Chat, project: &str) -> Result<bool> {
        let users = c.messages.iter().filter(|(r, _)| r == "user").count() as i64;
        Ok(self.conn.execute(
            "INSERT OR IGNORE INTO old_chats (source, ext_id, title, created_at, project, body, messages, imported_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                c.source,
                c.ext_id,
                c.title,
                c.created_at.map(|t| t.to_rfc3339()),
                project,
                c.markdown(),
                users,
                now()
            ],
        )? > 0)
    }

    /// Chats, newest first: one project's, or all of them.
    pub fn old_chats(&self, project: Option<&str>) -> Result<Vec<OldChat>> {
        let mut st = self.conn.prepare(
            "SELECT id, source, title, created_at, project, '', messages, facts_at FROM old_chats
             WHERE ?1 IS NULL OR project = ?1 ORDER BY COALESCE(created_at, imported_at) DESC, id DESC LIMIT 5000",
        )?;
        let rows = st.query_map(params![project], old_chat_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// One chat with its text.
    pub fn old_chat(&self, id: i64) -> Result<Option<OldChat>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, source, title, created_at, project, body, messages, facts_at FROM old_chats WHERE id = ?1",
                params![id],
                old_chat_from_row,
            )
            .optional()?)
    }

    /// The chats in a project with their text, for a task's brief.
    pub fn old_chat_texts(&self, project: &str) -> Result<Vec<OldChat>> {
        let mut st = self.conn.prepare(
            "SELECT id, source, title, created_at, project, body, messages, facts_at FROM old_chats
             WHERE project = ?1 ORDER BY id DESC LIMIT 500",
        )?;
        let rows = st.query_map(params![project], old_chat_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn set_old_chat_project(&self, id: i64, project: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE old_chats SET project = ?2 WHERE id = ?1",
            params![id, project],
        )? > 0)
    }

    pub fn old_chat_facts_done(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE old_chats SET facts_at = ?2 WHERE id = ?1",
            params![id, now()],
        )?;
        Ok(())
    }

    pub fn delete_old_chat(&self, id: i64) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM old_chats WHERE id = ?1", params![id])?
            > 0)
    }
}
