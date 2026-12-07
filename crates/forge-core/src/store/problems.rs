//! Problems logged, and money and power spent.

use super::*;

impl Store {
    /// Record what a cloud model turn cost.
    #[allow(clippy::too_many_arguments)]
    pub fn add_spend(
        &self,
        task_id: Option<i64>,
        run_id: Option<i64>,
        backend: &str,
        model: &str,
        input_tokens: u64,
        output_tokens: u64,
        usd: f64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO spend (at, task_id, run_id, backend, model, input_tokens, output_tokens, usd)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![now(), task_id, run_id, backend, model, input_tokens as i64, output_tokens as i64, usd],
        )?;
        Ok(())
    }

    /// Add a problem to the failure log, or count it again if the same one
    /// (same place, task and summary) is already there and not seen yet,
    /// however long ago it was first logged.
    pub fn add_problem(&self, p: &crate::problems::NewProblem) -> Result<i64> {
        let same: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM problems
                 WHERE source = ?1 AND task_id IS ?2 AND summary = ?3 AND seen = 0
                 ORDER BY id DESC LIMIT 1",
                params![p.source, p.task_id, p.summary],
                |r| r.get(0),
            )
            .optional()?;
        let context = p.context.to_string();
        if let Some(id) = same {
            self.conn.execute(
                "UPDATE problems SET count = count + 1, last_at = ?2, run_id = COALESCE(?3, run_id),
                 detail = ?4, context = ?5 WHERE id = ?1",
                params![id, now(), p.run_id, p.detail, context],
            )?;
            return Ok(id);
        }
        let at = now();
        self.conn.execute(
            "INSERT INTO problems (first_at, last_at, level, source, task_id, run_id, summary, detail, context)
             VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![at, p.level.as_str(), p.source, p.task_id, p.run_id, p.summary, p.detail, context],
        )?;
        // Keep the log to the latest 2,000.
        self.conn.execute(
            "DELETE FROM problems WHERE id <= (SELECT MAX(id) FROM problems) - 2000",
            [],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_problems(&self, limit: usize, seen: bool) -> Result<Vec<crate::problems::Problem>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, first_at, last_at, count, level, source, task_id, run_id, summary, detail, context, seen
             FROM problems WHERE (?1 OR seen = 0) ORDER BY last_at DESC, id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![seen, limit as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<i64>>(6)?,
                r.get::<_, Option<i64>>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, String>(10)?,
                r.get::<_, bool>(11)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (
                id,
                first,
                last,
                count,
                level,
                source,
                task_id,
                run_id,
                summary,
                detail,
                context,
                seen,
            ) = row?;
            out.push(crate::problems::Problem {
                id,
                first_at: parse_time(&first)?,
                last_at: parse_time(&last)?,
                count,
                level: crate::problems::Level::parse(&level),
                source,
                task_id,
                run_id,
                summary,
                detail,
                context: serde_json::from_str(&context).unwrap_or_default(),
                seen,
            });
        }
        Ok(out)
    }

    /// Fold unseen repeats of the same problem (same place, task and
    /// summary) into one with their counts added, as the log keeps them
    /// from now on. Returns how many were folded in.
    pub fn merge_repeat_problems(&self) -> Result<usize> {
        type Group = (i64, i64, String, String, Option<i64>, String);
        let groups: Vec<Group> = {
            let mut stmt = self.conn.prepare(
                "SELECT MAX(id), SUM(count), MIN(first_at), source, task_id, summary
                 FROM problems WHERE seen = 0
                 GROUP BY source, task_id, summary HAVING COUNT(*) > 1",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        let mut folded = 0;
        for (keep, count, first, source, task_id, summary) in groups {
            folded += self.conn.execute(
                "DELETE FROM problems WHERE seen = 0 AND id != ?1
                 AND source = ?2 AND task_id IS ?3 AND summary = ?4",
                params![keep, source, task_id, summary],
            )?;
            self.conn.execute(
                "UPDATE problems SET count = ?2, first_at = ?3 WHERE id = ?1",
                params![keep, count, first],
            )?;
        }
        Ok(folded)
    }

    /// How many problems you have not looked at yet.
    pub fn unseen_problems(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM problems WHERE seen = 0", [], |r| {
                r.get(0)
            })?)
    }

    pub fn mark_problems_seen(&self) -> Result<()> {
        self.conn
            .execute("UPDATE problems SET seen = 1 WHERE seen = 0", [])?;
        Ok(())
    }

    /// Average GPU power draw (watts) of each of `runs`, where samples
    /// recorded it. Kept on the run when its samples are saved: the
    /// samples table holds a row a second of every run, too many to
    /// average each time.
    pub fn average_power_of(&self, runs: &[i64]) -> Result<std::collections::HashMap<i64, f64>> {
        self.by_run(
            "SELECT id, avg_power_w FROM runs WHERE avg_power_w IS NOT NULL AND id IN",
            "",
            runs,
        )
    }

    /// US dollars each of `runs` spent on cloud models.
    pub fn spend_of(&self, runs: &[i64]) -> Result<std::collections::HashMap<i64, f64>> {
        self.by_run(
            "SELECT run_id, SUM(usd) FROM spend WHERE run_id IN",
            "GROUP BY run_id",
            runs,
        )
    }

    /// `head (ids…) tail`, a few hundred ids at a time.
    fn by_run(
        &self,
        head: &str,
        tail: &str,
        runs: &[i64],
    ) -> Result<std::collections::HashMap<i64, f64>> {
        let mut out = std::collections::HashMap::new();
        for chunk in runs.chunks(500) {
            let ids = chunk
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let mut stmt = self.conn.prepare(&format!("{head} ({ids}) {tail}"))?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?)))?;
            for row in rows {
                let (k, v) = row?;
                out.insert(k, v);
            }
        }
        Ok(out)
    }

    /// US dollars spent on cloud models since `since`.
    pub fn spend_since(&self, since: DateTime<Utc>) -> Result<f64> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(SUM(usd), 0) FROM spend WHERE at >= ?1",
            params![since.to_rfc3339()],
            |r| r.get(0),
        )?)
    }

    /// US dollars spent on cloud models each UTC day since `since`, oldest
    /// first; days with no spend are left out.
    pub fn spend_by_day(&self, since: DateTime<Utc>) -> Result<Vec<(String, f64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT substr(at, 1, 10) AS day, SUM(usd) FROM spend WHERE at >= ?1 GROUP BY day ORDER BY day",
        )?;
        let rows = stmt.query_map(params![since.to_rfc3339()], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// US dollars a task has spent on cloud models.
    pub fn spend_for_task(&self, task_id: i64) -> Result<f64> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(SUM(usd), 0) FROM spend WHERE task_id = ?1",
            params![task_id],
            |r| r.get(0),
        )?)
    }
}
