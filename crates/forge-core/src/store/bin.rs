//! The bin: tasks you threw away, kept 30 days so you can take them back.

use super::*;

/// Days a task stays in the bin before it is deleted for good.
pub const BIN_DAYS: i64 = 30;

/// A task in the bin.
#[derive(Debug, Clone, Serialize)]
pub struct Binned {
    pub task: Task,
    pub binned_at: DateTime<Utc>,
}

impl Store {
    /// Put a task in the bin: it leaves every list and the queue.
    pub fn bin_task(&self, id: i64) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE tasks SET binned_at = ?2 WHERE id = ?1 AND binned_at IS NULL",
            params![id, now()],
        )? > 0)
    }

    /// Take a task back out of the bin.
    pub fn unbin_task(&self, id: i64) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE tasks SET binned_at = NULL WHERE id = ?1 AND binned_at IS NOT NULL",
            params![id],
        )? > 0)
    }

    /// When a task went in the bin, if it is there.
    pub fn binned_at(&self, id: i64) -> Result<Option<DateTime<Utc>>> {
        let at: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT binned_at FROM tasks WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        at.flatten().map(|s| parse_time(&s)).transpose()
    }

    /// What is in the bin, newest thrown away first.
    pub fn binned_tasks(&self) -> Result<Vec<Binned>> {
        let ids: Vec<(i64, String)> = {
            let mut st = self.conn.prepare(
                "SELECT id, binned_at FROM tasks WHERE binned_at IS NOT NULL ORDER BY binned_at DESC, id DESC",
            )?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut out = Vec::new();
        for (id, at) in ids {
            if let Some(task) = self.get_task(id)? {
                out.push(Binned {
                    task,
                    binned_at: parse_time(&at)?,
                });
            }
        }
        Ok(out)
    }

    /// Delete for good what has been in the bin longer than `days`.
    pub fn empty_bin_older_than(&self, days: i64) -> Result<Vec<i64>> {
        let cut = (Utc::now() - chrono::Duration::days(days)).to_rfc3339();
        let ids: Vec<i64> = {
            let mut st = self
                .conn
                .prepare("SELECT id FROM tasks WHERE binned_at IS NOT NULL AND binned_at < ?1")?;
            let rows = st.query_map(params![cut], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for id in &ids {
            self.delete_task(*id)?;
        }
        Ok(ids)
    }

    /// Delete a task and everything kept about it (its runs, their events,
    /// notes, approvals, mockups). Its files stay where they are.
    pub fn delete_task(&self, id: i64) -> Result<()> {
        // Immediate: a read that later writes can hit "database is locked"
        // at once when another connection wrote meanwhile; taking the write
        // lock first waits its turn instead.
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        const IN_RUNS: &str = "(SELECT id FROM runs WHERE task_id = ?1)";
        for sql in [
            "UPDATE tasks SET after_task = NULL WHERE after_task = ?1".to_string(),
            "UPDATE tasks SET parent_id = NULL WHERE parent_id = ?1".to_string(),
            format!("UPDATE resource_samples SET run_id = NULL WHERE run_id IN {IN_RUNS}"),
            format!("DELETE FROM run_events WHERE run_id IN {IN_RUNS}"),
            format!("DELETE FROM grades WHERE run_id IN {IN_RUNS}"),
            "DELETE FROM approvals WHERE task_id = ?1".to_string(),
            "DELETE FROM mockup_comments WHERE mockup_id IN (SELECT id FROM mockups WHERE task_id = ?1)"
                .to_string(),
            "DELETE FROM mockups WHERE task_id = ?1".to_string(),
            "DELETE FROM task_notes WHERE task_id = ?1".to_string(),
            "UPDATE code_notes SET task_id = NULL WHERE task_id = ?1".to_string(),
            "UPDATE code_asks SET task_id = NULL WHERE task_id = ?1".to_string(),
            "DELETE FROM runs WHERE task_id = ?1".to_string(),
            "DELETE FROM tasks WHERE id = ?1".to_string(),
        ] {
            tx.execute(&sql, params![id])?;
        }
        tx.commit()?;
        Ok(())
    }
}
