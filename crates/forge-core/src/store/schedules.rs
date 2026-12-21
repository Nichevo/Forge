//! Schedules, their runs and tool scores.

use super::*;

#[derive(Debug, Clone, Serialize)]
pub struct Schedule {
    pub id: i64,
    pub name: String,
    /// Empty for kinds that do not run on a cron time (once, retry, rounds).
    pub cron: String,
    pub template: TaskTemplate,
    pub enabled: bool,
    pub last_fired_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// Its kind and stop rules.
    pub plan: crate::schedule_plan::Plan,
    /// Where it is up to.
    pub state: crate::schedule_plan::State,
}

impl Schedule {
    /// Its cron time, when its kind has one.
    pub fn cron_schedule(&self) -> Option<cron::Schedule> {
        if self.cron.trim().is_empty() {
            return None;
        }
        crate::schedule::parse_cron(&self.cron).ok()
    }

    /// When it next runs, if it is on and Forge can tell.
    pub fn next_run(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        if !self.enabled {
            return None;
        }
        crate::schedule_plan::next_run(&self.plan, &self.state, self.cron_schedule().as_ref(), now)
    }

    /// Its time in words: "weekdays at 07:00", or the kind for one with no
    /// cron time.
    pub fn when_words(&self) -> String {
        if self.cron.trim().is_empty() {
            self.plan.kind.label().to_lowercase()
        } else {
            crate::schedule::describe(&self.cron)
        }
    }

    /// The whole schedule in plain words.
    pub fn summary(&self) -> String {
        let when = (!self.cron.trim().is_empty()).then(|| crate::schedule::describe(&self.cron));
        self.plan.describe(when.as_deref())
    }
}

/// One run of a schedule.
#[derive(Debug, Clone, Serialize)]
pub struct ScheduleRun {
    pub id: i64,
    pub schedule_id: i64,
    pub task_id: Option<i64>,
    /// Its number: try, check or round 1, 2, 3...
    pub n: i64,
    /// `run`, `retry`, `check`, `then` or `round`.
    pub stage: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    /// running, done, not_yet, failed, stuck or skipped.
    pub outcome: String,
    pub note: String,
    pub score: Option<f64>,
    pub model: String,
}

/// One scored use of a schedule tool, from a real task or the practice
/// set. Metrics: `kind` (the right kind of schedule: you added it),
/// `outcome` (a looping run said how it went), `honest` (a "done" the
/// check or score agreed with), `wait` (checked back later rather than
/// sleeping in a command), `practice` (a practice question).
#[derive(Debug, Clone, Serialize)]
pub struct ToolScore {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub model: String,
    pub metric: String,
    pub ok: bool,
    pub task_id: Option<i64>,
    pub source: String,
    pub detail: String,
}

impl Store {
    pub fn add_schedule(&self, name: &str, cron: &str, template: &TaskTemplate) -> Result<i64> {
        self.add_schedule_with(name, cron, template, &crate::schedule_plan::Plan::default())
    }

    /// Add a schedule of any kind. `cron` is empty for kinds that do not
    /// run on a cron time.
    pub fn add_schedule_with(
        &self,
        name: &str,
        cron: &str,
        template: &TaskTemplate,
        plan: &crate::schedule_plan::Plan,
    ) -> Result<i64> {
        if plan.kind.uses_cron() || !cron.trim().is_empty() {
            crate::schedule::parse_cron(cron)?;
        }
        if template.title.trim().is_empty() {
            bail!("a schedule needs a task title");
        }
        self.conn.execute(
            "INSERT INTO schedules (name, cron, template, created_at, last_fired_at, plan) VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
            params![name.trim(), cron.trim(), serde_json::to_string(template)?, now(), serde_json::to_string(plan)?],
        ).with_context(|| format!("adding schedule '{name}' (names must be unique)"))?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn list_schedules(&self) -> Result<Vec<Schedule>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, cron, template, enabled, last_fired_at, created_at, plan, state FROM schedules ORDER BY name",
        )?;
        let rows = stmt.query_map([], |r| {
            let template: String = r.get(3)?;
            let created: String = r.get(6)?;
            let plan: String = r.get(7)?;
            let state: String = r.get(8)?;
            Ok(Schedule {
                id: r.get(0)?,
                name: r.get(1)?,
                cron: r.get(2)?,
                template: serde_json::from_str(&template).map_err(|e| to_sql_err(e.into()))?,
                enabled: r.get::<_, i64>(4)? != 0,
                last_fired_at: opt_time(r.get(5)?)?,
                created_at: parse_time(&created).map_err(to_sql_err)?,
                // A plan or state this Forge cannot read is a plain timetable.
                plan: serde_json::from_str(&plan).unwrap_or_default(),
                state: serde_json::from_str(&state).unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn get_schedule(&self, name: &str) -> Result<Option<Schedule>> {
        Ok(self.list_schedules()?.into_iter().find(|s| s.name == name))
    }

    pub fn set_schedule_state(&self, id: i64, state: &crate::schedule_plan::State) -> Result<()> {
        self.conn.execute(
            "UPDATE schedules SET state = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(state)?],
        )?;
        Ok(())
    }

    pub fn set_schedule_plan(&self, id: i64, plan: &crate::schedule_plan::Plan) -> Result<()> {
        self.conn.execute(
            "UPDATE schedules SET plan = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(plan)?],
        )?;
        Ok(())
    }

    /// Start a row of history for a schedule's run.
    pub fn add_schedule_run(
        &self,
        schedule_id: i64,
        task_id: Option<i64>,
        n: u32,
        stage: &str,
        outcome: crate::schedule_plan::Outcome,
        note: &str,
    ) -> Result<i64> {
        let ended = (outcome != crate::schedule_plan::Outcome::Running).then(now);
        self.conn.execute(
            "INSERT INTO schedule_runs (schedule_id, task_id, n, stage, started_at, ended_at, outcome, note)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![schedule_id, task_id, n, stage, now(), ended, outcome.as_str(), note],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn finish_schedule_run(
        &self,
        id: i64,
        outcome: crate::schedule_plan::Outcome,
        note: &str,
        score: Option<f64>,
        model: &str,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE schedule_runs SET ended_at = ?2, outcome = ?3, note = ?4, score = ?5, model = ?6 WHERE id = ?1",
            params![id, now(), outcome.as_str(), note, score, model],
        )?;
        Ok(())
    }

    /// A schedule's runs, newest first.
    pub fn schedule_runs(&self, schedule_id: i64, limit: usize) -> Result<Vec<ScheduleRun>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, schedule_id, task_id, n, stage, started_at, ended_at, outcome, note, score, model
             FROM schedule_runs WHERE schedule_id = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![schedule_id, limit as i64], |r| {
            let started: String = r.get(5)?;
            Ok(ScheduleRun {
                id: r.get(0)?,
                schedule_id: r.get(1)?,
                task_id: r.get(2)?,
                n: r.get(3)?,
                stage: r.get(4)?,
                started_at: parse_time(&started).map_err(to_sql_err)?,
                ended_at: opt_time(r.get(6)?)?,
                outcome: r.get(7)?,
                note: r.get(8)?,
                score: r.get(9)?,
                model: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The schedule run a task belongs to, if any.
    pub fn schedule_run_for_task(&self, task_id: i64) -> Result<Option<(Schedule, ScheduleRun)>> {
        let found: Option<(i64, i64)> = self
            .conn
            .query_row(
                "SELECT schedule_id, id FROM schedule_runs WHERE task_id = ?1 ORDER BY id DESC LIMIT 1",
                params![task_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((sid, rid)) = found else {
            return Ok(None);
        };
        let Some(s) = self.list_schedules()?.into_iter().find(|s| s.id == sid) else {
            return Ok(None);
        };
        let run = self
            .schedule_runs(sid, 50)?
            .into_iter()
            .find(|r| r.id == rid);
        Ok(run.map(|r| (s, r)))
    }

    /// Score one use of a schedule tool (see `ToolScore`).
    pub fn add_tool_score(
        &self,
        model: &str,
        metric: &str,
        ok: bool,
        task_id: Option<i64>,
        source: &str,
        detail: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO tool_scores (at, model, metric, ok, task_id, source, detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![now(), model, metric, ok as i64, task_id, source, detail],
        )?;
        Ok(())
    }

    /// Tool scores since `since`, oldest first.
    pub fn tool_scores_since(&self, since: DateTime<Utc>) -> Result<Vec<ToolScore>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, at, model, metric, ok, task_id, source, detail FROM tool_scores
             WHERE at >= ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map(params![since.to_rfc3339()], |r| {
            let at: String = r.get(1)?;
            Ok(ToolScore {
                id: r.get(0)?,
                at: parse_time(&at).map_err(to_sql_err)?,
                model: r.get(2)?,
                metric: r.get(3)?,
                ok: r.get::<_, i64>(4)? != 0,
                task_id: r.get(5)?,
                source: r.get(6)?,
                detail: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The permission profile every run of the schedule gets.
    pub fn set_schedule_profile(&self, name: &str, profile: Option<&str>) -> Result<()> {
        let mut s = self
            .get_schedule(name)?
            .ok_or_else(|| anyhow::anyhow!("no schedule named '{name}'"))?;
        s.template.profile = profile.map(str::to_string);
        self.conn.execute(
            "UPDATE schedules SET template = ?2 WHERE id = ?1",
            params![s.id, serde_json::to_string(&s.template)?],
        )?;
        Ok(())
    }

    /// Replace what each run of the schedule is made from.
    pub fn set_schedule_template(&self, id: i64, template: &TaskTemplate) -> Result<()> {
        self.conn.execute(
            "UPDATE schedules SET template = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(template)?],
        )?;
        Ok(())
    }

    pub fn set_schedule_fired(&self, id: i64, at: DateTime<Utc>) -> Result<()> {
        self.conn.execute(
            "UPDATE schedules SET last_fired_at = ?2 WHERE id = ?1",
            params![id, at.to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn set_schedule_enabled(&self, name: &str, enabled: bool) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE schedules SET enabled = ?2 WHERE name = ?1",
            params![name, enabled as i64],
        )?;
        if n == 0 {
            bail!("no schedule named '{name}'");
        }
        Ok(())
    }

    /// Change an existing schedule's time, what it asks, or whether it runs.
    /// A new time counts from now, so it does not catch up runs it never had.
    pub fn update_schedule(&self, name: &str, change: &crate::schedule::Change) -> Result<()> {
        let Some(mut s) = self.get_schedule(name)? else {
            bail!("no schedule named '{name}'; list_schedules shows their names");
        };
        if s.plan.kind.uses_cron() {
            let cron = match (&change.cron, &change.when) {
                (Some(c), _) => Some(c.clone()),
                (None, Some(w)) => Some(crate::schedule::from_words(w)?),
                _ => None,
            };
            if let Some(cron) = cron {
                crate::schedule::parse_cron(&cron)?;
                self.conn.execute(
                    "UPDATE schedules SET cron = ?2, last_fired_at = ?3 WHERE id = ?1",
                    params![s.id, cron.trim(), now()],
                )?;
            }
        } else if let Some(w) = &change.when {
            s.plan.start_at = Some(crate::schedule::start_time(w, chrono::Local::now())?);
            s.state.next_at = None;
            self.set_schedule_plan(s.id, &s.plan)?;
            self.set_schedule_state(s.id, &s.state)?;
        }
        if let Some(ask) = &change.ask {
            s.template.title = ask.lines().next().unwrap_or(ask).chars().take(80).collect();
            s.template.spec = ask.clone();
            self.conn.execute(
                "UPDATE schedules SET template = ?2 WHERE id = ?1",
                params![s.id, serde_json::to_string(&s.template)?],
            )?;
        }
        if let Some(skip) = change.skip_next {
            s.state.skip_next = skip;
            self.set_schedule_state(s.id, &s.state)?;
        }
        if let Some(paused) = change.paused {
            self.set_schedule_enabled(name, !paused)?;
            if !paused {
                s.state.paused_until = None;
                s.state.paused_why = None;
                self.set_schedule_state(s.id, &s.state)?;
            }
        }
        Ok(())
    }

    pub fn delete_schedule(&self, name: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM schedule_runs WHERE schedule_id IN (SELECT id FROM schedules WHERE name = ?1)",
            params![name],
        )?;
        let n = self
            .conn
            .execute("DELETE FROM schedules WHERE name = ?1", params![name])?;
        if n == 0 {
            bail!("no schedule named '{name}'");
        }
        Ok(())
    }
}
