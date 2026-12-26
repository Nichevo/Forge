//! Epics: goals planned into steps.

use super::*;

/// One line of an epic's log.
#[derive(Debug, Clone, Serialize)]
pub struct EpicLogEntry {
    pub at: DateTime<Utc>,
    /// `plan`, `retry`, `replan`, `check`, `milestone`, `done` or `stuck`.
    pub kind: String,
    pub text: String,
}

impl Store {
    /// Create an epic with no requirements yet (the planner adds them).
    /// With `review`, its plan waits for you to approve it.
    /// An epic in a project with no folder gets a folder of its own, so
    /// its steps share their files.
    pub fn add_epic(&self, project: &str, goal: &str, spec: &str, review: bool) -> Result<i64> {
        let project_id = self.ensure_project(project)?;
        let has_folder = self
            .get_project(project)?
            .is_some_and(|p| p.root.is_some_and(|r| !r.trim().is_empty()));
        let space = if has_folder { "" } else { crate::space::OWN };
        self.conn.execute(
            "INSERT INTO epics (project_id, goal, spec, requirements, created_at, review, space) VALUES (?1, ?2, ?3, '[]', ?4, ?5, ?6)",
            params![project_id, goal, spec, now(), review as i64, space],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// The models an epic is locked to (empty: any model).
    pub fn set_epic_models(&self, id: i64, lock: &crate::variety::ModelLock) -> Result<()> {
        let text = if lock.is_empty() {
            String::new()
        } else {
            serde_json::to_string(lock)?
        };
        self.conn.execute(
            "UPDATE epics SET models = ?2 WHERE id = ?1",
            params![id, text],
        )?;
        Ok(())
    }

    /// Archive an epic (hide it from the list), or bring it back.
    pub fn set_epic_archived(&self, id: i64, archived: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE epics SET archived = ?2 WHERE id = ?1",
            params![id, archived as i64],
        )?;
        Ok(())
    }

    /// Delete an epic with its tasks, their runs, notes, approvals and
    /// mockups, and its log. Spend and problem records stay, so totals and
    /// the failure log don't change. Returns the tasks deleted.
    pub fn delete_epic(&self, id: i64) -> Result<Vec<i64>> {
        // Immediate: a read that later writes can hit "database is locked"
        // at once when another connection wrote meanwhile; taking the write
        // lock first waits its turn instead.
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let tasks: Vec<i64> = {
            let mut st = tx.prepare("SELECT id FROM tasks WHERE epic_id = ?1")?;
            let rows = st.query_map(params![id], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        const IN_TASKS: &str = "(SELECT id FROM tasks WHERE epic_id = ?1)";
        const IN_RUNS: &str =
            "(SELECT r.id FROM runs r JOIN tasks t ON t.id = r.task_id WHERE t.epic_id = ?1)";
        for sql in [
            format!("UPDATE tasks SET after_task = NULL WHERE after_task IN {IN_TASKS}"),
            format!("UPDATE tasks SET parent_id = NULL WHERE parent_id IN {IN_TASKS}"),
            format!("UPDATE resource_samples SET run_id = NULL WHERE run_id IN {IN_RUNS}"),
            format!("DELETE FROM run_events WHERE run_id IN {IN_RUNS}"),
            format!("DELETE FROM grades WHERE run_id IN {IN_RUNS}"),
            format!("DELETE FROM approvals WHERE task_id IN {IN_TASKS}"),
            format!("DELETE FROM mockup_comments WHERE mockup_id IN (SELECT id FROM mockups WHERE task_id IN {IN_TASKS})"),
            format!("DELETE FROM mockups WHERE task_id IN {IN_TASKS}"),
            format!("DELETE FROM task_notes WHERE task_id IN {IN_TASKS}"),
            format!("DELETE FROM runs WHERE task_id IN {IN_TASKS}"),
            "DELETE FROM tasks WHERE epic_id = ?1".to_string(),
            "DELETE FROM epic_log WHERE epic_id = ?1".to_string(),
            "DELETE FROM epics WHERE id = ?1".to_string(),
        ] {
            tx.execute(&sql, params![id])?;
        }
        tx.commit()?;
        Ok(tasks)
    }

    /// Change an epic's goal and notes.
    pub fn set_epic_goal(&self, id: i64, goal: &str, spec: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE epics SET goal = ?2, spec = ?3 WHERE id = ?1",
            params![id, goal.trim(), spec.trim()],
        )?;
        Ok(())
    }

    /// Where an epic works: empty for its project's folder, `own` for a
    /// folder of its own, or a folder on this PC.
    pub fn set_epic_space(&self, id: i64, space: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE epics SET space = ?2 WHERE id = ?1",
            params![id, space.trim()],
        )?;
        Ok(())
    }

    /// The container profile an epic's steps share: empty for the
    /// default, `off` for no Python.
    pub fn set_epic_python(&self, id: i64, python: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE epics SET python = ?2 WHERE id = ?1",
            params![id, python.trim()],
        )?;
        Ok(())
    }

    /// Where an epic has got: `planning`, `review`, `running`, `checking`,
    /// `stuck` or `done`.
    pub fn set_epic_stage(&self, id: i64, stage: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE epics SET stage = ?2 WHERE id = ?1",
            params![id, stage],
        )?;
        Ok(())
    }

    /// The plan or re-plan waiting for approval, or none.
    pub fn set_epic_proposal(
        &self,
        id: i64,
        proposal: Option<&crate::planner::Proposal>,
    ) -> Result<()> {
        let text = match proposal {
            Some(p) => Some(serde_json::to_string(p)?),
            None => None,
        };
        self.conn.execute(
            "UPDATE epics SET proposal = ?2 WHERE id = ?1",
            params![id, text],
        )?;
        Ok(())
    }

    pub fn set_epic_plan_info(
        &self,
        id: i64,
        milestones: &[String],
        assumptions: &[crate::planner::Question],
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE epics SET milestones = ?2, assumptions = ?3 WHERE id = ?1",
            params![
                id,
                serde_json::to_string(milestones)?,
                serde_json::to_string(assumptions)?
            ],
        )?;
        Ok(())
    }

    /// Count one more re-plan.
    pub fn add_epic_round(&self, id: i64) -> Result<i64> {
        self.conn.execute(
            "UPDATE epics SET rounds = rounds + 1 WHERE id = ?1",
            params![id],
        )?;
        Ok(self
            .conn
            .query_row("SELECT rounds FROM epics WHERE id = ?1", params![id], |r| {
                r.get(0)
            })?)
    }

    /// Note what an epic's supervisor did, for the epic's page.
    pub fn add_epic_log(&self, epic_id: i64, kind: &str, text: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO epic_log (epic_id, at, kind, text) VALUES (?1, ?2, ?3, ?4)",
            params![epic_id, now(), kind, text],
        )?;
        Ok(())
    }

    /// An epic's log, oldest first.
    pub fn epic_log(&self, epic_id: i64) -> Result<Vec<EpicLogEntry>> {
        let mut stmt = self
            .conn
            .prepare("SELECT at, kind, text FROM epic_log WHERE epic_id = ?1 ORDER BY id")?;
        let rows = stmt.query_map(params![epic_id], |r| {
            let at: String = r.get(0)?;
            Ok(EpicLogEntry {
                at: parse_time(&at).map_err(to_sql_err)?,
                kind: r.get(1)?,
                text: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Take an epic step out of the plan, for a re-plan. A step that is
    /// done or still running is left as it is.
    pub fn replace_task(&self, id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE tasks SET kind = 'replaced', status = 'cancelled', updated_at = ?2
             WHERE (id = ?1 OR (parent_id = ?1 AND minds = ?3))
               AND status NOT IN ('done', 'running', 'checking')",
            params![id, now(), crate::pair::ROUND],
        )?;
        Ok(())
    }

    /// Epic log lines after `id`, with their ids and epics, for notices.
    pub fn epic_log_after(&self, id: i64) -> Result<Vec<(i64, i64, String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, epic_id, kind, text FROM epic_log WHERE id > ?1 ORDER BY id")?;
        let rows = stmt.query_map(params![id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn set_epic_requirements(
        &self,
        id: i64,
        requirements: &[crate::planner::Requirement],
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE epics SET requirements = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(requirements)?],
        )?;
        Ok(())
    }

    pub(super) fn epic_from_row(r: &Row<'_>) -> rusqlite::Result<crate::planner::Epic> {
        let reqs: String = r.get(4)?;
        Ok(crate::planner::Epic {
            id: r.get(0)?,
            project: r.get(1)?,
            goal: r.get(2)?,
            spec: r.get(3)?,
            requirements: serde_json::from_str(&reqs).unwrap_or_default(),
            created_at: r.get(5)?,
            planner_task: r.get(6)?,
            stage: r.get(7)?,
            review: r.get::<_, i64>(8)? != 0,
            proposal: r
                .get::<_, Option<String>>(9)?
                .and_then(|p| serde_json::from_str(&p).ok()),
            rounds: r.get(10)?,
            milestones: serde_json::from_str(&r.get::<_, String>(11)?).unwrap_or_default(),
            assumptions: serde_json::from_str(&r.get::<_, String>(12)?).unwrap_or_default(),
            space: r.get(13)?,
            python: r.get(14)?,
            archived: r.get::<_, i64>(15)? != 0,
            models: crate::variety::ModelLock::parse(&r.get::<_, String>(16)?),
        })
    }

    pub fn get_epic(&self, id: i64) -> Result<Option<crate::planner::Epic>> {
        Ok(self
            .conn
            .query_row(
                &format!("{} WHERE e.id = ?1", Self::EPIC_SELECT),
                params![id],
                Self::epic_from_row,
            )
            .optional()?)
    }

    /// Epics, newest first.
    pub fn list_epics(&self) -> Result<Vec<crate::planner::Epic>> {
        let mut stmt = self
            .conn
            .prepare(&format!("{} ORDER BY e.id DESC", Self::EPIC_SELECT))?;
        let rows = stmt.query_map([], Self::epic_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn tasks_for_epic(&self, epic_id: i64) -> Result<Vec<Task>> {
        let sql = format!(
            "SELECT {} FROM tasks t JOIN projects p ON p.id = t.project_id
             WHERE t.epic_id = ?1 ORDER BY t.id",
            Self::TASK_COLUMNS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![epic_id], Self::task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn tasks_in_batch(&self, batch: &str) -> Result<Vec<Task>> {
        let sql = format!(
            "SELECT {} FROM tasks t JOIN projects p ON p.id = t.project_id
             WHERE t.batch = ?1 ORDER BY t.id",
            Self::TASK_COLUMNS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![batch], Self::task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}
