//! Notifications kept with what you said about them, and how often each
//! page of the window is opened (see `health.rs`).

use super::*;

/// A notification as kept.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct StoredNotice {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub title: String,
    pub body: String,
    /// done, failed, question, waiting, info, test.
    pub kind: String,
    /// What it is about, finer than its kind: `task-done`, `bench`, …,
    /// so you can quiet one sort.
    pub topic: String,
    pub link: String,
    /// It popped up (in the tray or the window); false: history only.
    pub popped: bool,
    /// `not_needed` or `unclear`, once you said so.
    pub feedback: Option<String>,
    pub feedback_note: Option<String>,
}

fn notice_row(r: &Row) -> rusqlite::Result<StoredNotice> {
    Ok(StoredNotice {
        id: r.get(0)?,
        at: parse_time(&r.get::<_, String>(1)?).map_err(to_sql_err)?,
        title: r.get(2)?,
        body: r.get(3)?,
        kind: r.get(4)?,
        topic: r.get(5)?,
        link: r.get(6)?,
        popped: r.get::<_, i64>(7)? != 0,
        feedback: r.get(8)?,
        feedback_note: r.get(9)?,
    })
}

const NOTICE_COLUMNS: &str =
    "id, at, title, body, kind, topic, link, popped, feedback, feedback_note";

/// One sort of notification: (topic, sent, popped up, not needed, unclear).
pub type NoticeCount = (String, i64, i64, i64, i64);

/// How many notifications are kept.
pub const NOTICES_KEPT: i64 = 2_000;

impl Store {
    /// Keep a notification; its id.
    pub fn add_notice(
        &self,
        title: &str,
        body: &str,
        kind: &str,
        topic: &str,
        link: &str,
        popped: bool,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO notices (at, title, body, kind, topic, link, popped)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![now(), title, body, kind, topic, link, popped as i64],
        )?;
        let id = self.conn.last_insert_rowid();
        self.conn.execute(
            "DELETE FROM notices WHERE id <= ?1",
            params![id - NOTICES_KEPT],
        )?;
        Ok(id)
    }

    /// Notifications after `after`, oldest first, at most `limit`.
    pub fn notices_after(&self, after: i64, limit: i64) -> Result<Vec<StoredNotice>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {NOTICE_COLUMNS} FROM notices WHERE id > ?1 ORDER BY id LIMIT ?2"
        ))?;
        let rows = st.query_map(params![after, limit], notice_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The newest notifications, newest first.
    pub fn recent_notices(&self, limit: i64) -> Result<Vec<StoredNotice>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {NOTICE_COLUMNS} FROM notices ORDER BY id DESC LIMIT ?1"
        ))?;
        let rows = st.query_map(params![limit], notice_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn latest_notice_id(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COALESCE(MAX(id), 0) FROM notices", [], |r| r.get(0))?)
    }

    /// Say a notification was not needed, or unclear (with a note).
    /// `None` takes it back.
    pub fn notice_feedback(
        &self,
        id: i64,
        feedback: Option<&str>,
        note: Option<&str>,
    ) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE notices SET feedback = ?2, feedback_note = ?3, feedback_at = ?4 WHERE id = ?1",
            params![
                id,
                feedback,
                note.filter(|n| !n.trim().is_empty()),
                feedback.map(|_| now())
            ],
        )?;
        if n == 0 {
            bail!("no notification {id}");
        }
        Ok(())
    }

    /// For each topic: how many notifications, how many popped up, how
    /// many you marked not needed and unclear, since `since`.
    pub fn notice_counts(&self, since: DateTime<Utc>) -> Result<Vec<NoticeCount>> {
        let mut st = self.conn.prepare(
            "SELECT topic, COUNT(*), SUM(popped),
                    SUM(feedback = 'not_needed'), SUM(feedback = 'unclear')
             FROM notices WHERE at >= ?1 GROUP BY topic ORDER BY COUNT(*) DESC",
        )?;
        let rows = st.query_map(params![since.to_rfc3339()], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                r.get::<_, Option<i64>>(4)?.unwrap_or(0),
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Count a page of the window being opened today.
    pub fn count_page(&self, page: &str) -> Result<()> {
        let day = Utc::now().format("%Y-%m-%d").to_string();
        self.conn.execute(
            "INSERT INTO page_use (page, day, count) VALUES (?1, ?2, 1)
             ON CONFLICT(page, day) DO UPDATE SET count = count + 1",
            params![page, day],
        )?;
        Ok(())
    }

    /// How often each page was opened since `since`, most first.
    pub fn page_use_since(&self, since: DateTime<Utc>) -> Result<Vec<(String, i64)>> {
        let day = since.format("%Y-%m-%d").to_string();
        let mut st = self.conn.prepare(
            "SELECT page, SUM(count) FROM page_use WHERE day >= ?1 GROUP BY page ORDER BY 2 DESC",
        )?;
        let rows = st.query_map(params![day], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
