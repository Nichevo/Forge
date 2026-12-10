//! The command history: every command a task ran, every library tool and
//! saved command you ran, and what your shells ran first. The Terminal
//! panel keeps an hour; this keeps 90 days, for This PC › History, Rerun
//! and Save as tool.

use super::*;

/// How long the history is kept.
pub const HISTORY_KEEP_DAYS: i64 = 90;

/// One command in the history.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CommandRecord {
    pub id: i64,
    /// The Terminal panel session it came from (start time and number).
    pub live_key: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    /// task, background or shell.
    pub kind: String,
    pub task_id: Option<i64>,
    pub epic_id: Option<i64>,
    pub command: String,
    /// The tool's or saved command's name it came from, or empty.
    pub source: String,
    /// A folder on this PC, or the container's name.
    pub place: String,
    pub contained: bool,
    pub exit_code: Option<i32>,
    pub last_line: String,
    /// The end of what it printed.
    pub tail: String,
}

/// What to look for in the history.
#[derive(Debug, Clone, Default)]
pub struct HistoryQuery {
    /// Words in the command, its tool or its last line.
    pub text: String,
    /// "tasks" (a task ran it), "you" (you ran it) or empty for both.
    pub who: String,
    pub task_id: Option<i64>,
    /// Only those older than this id (for the next page).
    pub before: Option<i64>,
    pub limit: usize,
}

const COLS: &str = "id, live_key, started_at, ended_at, kind, task_id, epic_id, command, source, place, contained, exit_code, last_line, tail";

fn record(r: &Row) -> rusqlite::Result<CommandRecord> {
    Ok(CommandRecord {
        id: r.get(0)?,
        live_key: r.get(1)?,
        started_at: parse_time(&r.get::<_, String>(2)?).unwrap_or_default(),
        ended_at: r
            .get::<_, Option<String>>(3)?
            .and_then(|s| parse_time(&s).ok()),
        kind: r.get(4)?,
        task_id: r.get(5)?,
        epic_id: r.get(6)?,
        command: r.get(7)?,
        source: r.get(8)?,
        place: r.get(9)?,
        contained: r.get::<_, i64>(10)? != 0,
        exit_code: r.get(11)?,
        last_line: r.get(12)?,
        tail: r.get(13)?,
    })
}

impl Store {
    /// Keep a command, or bring its record up to date (by `live_key`).
    pub fn keep_command(&self, c: &CommandRecord) -> Result<()> {
        self.conn.execute(
            "INSERT INTO command_history (live_key, started_at, ended_at, kind, task_id, epic_id, command, source, place, contained, exit_code, last_line, tail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(live_key) DO UPDATE SET ended_at = ?3, source = ?8, exit_code = ?11, last_line = ?12, tail = ?13",
            params![
                c.live_key,
                c.started_at.to_rfc3339(),
                c.ended_at.map(|t| t.to_rfc3339()),
                c.kind,
                c.task_id,
                c.epic_id,
                c.command,
                c.source,
                c.place,
                i64::from(c.contained),
                c.exit_code,
                c.last_line,
                c.tail,
            ],
        )?;
        Ok(())
    }

    /// The history, newest first.
    pub fn command_history(&self, q: &HistoryQuery) -> Result<Vec<CommandRecord>> {
        let mut sql = format!("SELECT {COLS} FROM command_history WHERE 1=1");
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        match q.who.as_str() {
            "tasks" => sql.push_str(" AND task_id IS NOT NULL"),
            "you" => sql.push_str(" AND task_id IS NULL"),
            _ => {}
        }
        if let Some(t) = q.task_id {
            sql.push_str(" AND task_id = ?");
            args.push(t.into());
        }
        if let Some(b) = q.before {
            sql.push_str(" AND id < ?");
            args.push(b.into());
        }
        for w in q.text.split_whitespace().take(6) {
            sql.push_str(
                " AND (command LIKE ? OR source LIKE ? OR last_line LIKE ? OR place LIKE ?)",
            );
            let like = format!("%{}%", w.replace(['%', '_'], ""));
            for _ in 0..4 {
                args.push(like.clone().into());
            }
        }
        sql.push_str(" ORDER BY id DESC LIMIT ?");
        args.push((q.limit.clamp(1, 500) as i64).into());
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(rusqlite::params_from_iter(args), record)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn command_record(&self, id: i64) -> Result<Option<CommandRecord>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {COLS} FROM command_history WHERE id = ?1"),
                params![id],
                record,
            )
            .optional()?)
    }

    /// Drop history older than [`HISTORY_KEEP_DAYS`].
    pub fn prune_command_history(&self) -> Result<usize> {
        let cutoff = Utc::now() - chrono::Duration::days(HISTORY_KEEP_DAYS);
        Ok(self.conn.execute(
            "DELETE FROM command_history WHERE started_at < ?1",
            params![cutoff.to_rfc3339()],
        )?)
    }
}
