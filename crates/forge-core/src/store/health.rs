//! The raw counts behind the health report (see `crate::health`): every
//! number is worked out from what Forge already records, for a span of
//! time or for the runs of one Forge version. Bench runs are left out:
//! they are measured on the bench.

use super::*;

/// Which runs to count.
#[derive(Debug, Clone)]
pub enum RunFilter {
    /// Runs started in `[from, to)`.
    Between(DateTime<Utc>, DateTime<Utc>),
    /// Runs made by this Forge version (`before 0.50` for older runs).
    Version(String),
}

/// Runs made before Forge noted its version on each run.
pub const UNKNOWN_VERSION: &str = "before 0.50";

impl RunFilter {
    fn clause(&self) -> (String, Vec<String>) {
        match self {
            RunFilter::Between(a, b) => (
                "r.started_at >= ?1 AND r.started_at < ?2".into(),
                vec![a.to_rfc3339(), b.to_rfc3339()],
            ),
            RunFilter::Version(v) => (
                "COALESCE(r.forge_version, ?1) = ?2".into(),
                vec![UNKNOWN_VERSION.to_string(), v.clone()],
            ),
        }
    }
}

/// The counts for one span or version.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct RawHealth {
    pub runs: i64,
    pub done: i64,
    pub failed: i64,
    pub handed_back: i64,
    pub waiting: i64,
    /// Runs whose result a check command judged, and how many passed.
    pub checked: i64,
    pub check_passed: i64,
    /// Runs a review model scored, and the average score (0 to 10).
    pub graded: i64,
    pub avg_grade: Option<f64>,
    /// Minutes from a task being asked to its first run starting.
    pub queue_waits_min: Vec<f64>,
    pub approvals_decided: i64,
    pub approvals_yes: i64,
    pub tool_calls: i64,
    pub tool_errors: i64,
    /// Times a model was nudged (stopped short, said what it would do, the
    /// same call again …).
    pub nudges: i64,
    pub questions: i64,
    /// Hours the models were working.
    pub model_hours: f64,
    pub cloud_usd: f64,
    pub problems: i64,
}

/// One tool's use: calls, the calls that came back as errors, and the runs
/// that were offered it.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ToolCount {
    pub name: String,
    pub calls: i64,
    pub errors: i64,
    pub offered: i64,
}

/// More about one tool's use (see `Store::tool_details`).
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ToolDetail {
    /// Errors, with the same error in the same run counted once.
    pub errors_once: i64,
    /// Errors that said there is no tool by that name.
    pub no_such_tool: i64,
    pub last_error_at: Option<String>,
    pub last_error_version: Option<String>,
    /// The most common error, with numbers and addresses taken out.
    pub top_error: Option<String>,
    pub top_error_count: i64,
    /// A task that hit it.
    pub top_error_task: Option<i64>,
    /// Why runs had it, most common first: `(why, runs)`.
    pub why_offered: Vec<(String, i64)>,
    /// Calls Forge put right.
    pub repaired: i64,
    /// For a name Forge doesn't have: the tool it ran instead, and how often.
    pub ran_instead: Vec<(String, i64)>,
}

/// An error in a shape that groups alike ones: addresses, paths in quotes
/// and numbers taken out, cut to one line.
pub fn error_kind(content: &str) -> String {
    let first = content.lines().next().unwrap_or("").trim();
    let mut out = String::new();
    for word in first.split(' ') {
        let w = if word.contains("://") {
            "<address>"
        } else if word.contains('\\') || (word.contains('/') && word.len() > 12) {
            "<path>"
        } else {
            word
        };
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    let out: String = out
        .chars()
        .map(|c| if c.is_ascii_digit() { '#' } else { c })
        .collect();
    crate::tools::truncate_middle(&out, 160)
}

const NOT_BENCH: &str =
    "r.task_id IN (SELECT id FROM tasks WHERE batch IS NULL OR batch NOT LIKE 'bench-%')";

impl Store {
    fn health_count(&self, sql: &str, f: &RunFilter) -> Result<i64> {
        let (c, args) = f.clause();
        let sql = sql.replace("{F}", &format!("{c} AND {NOT_BENCH}"));
        Ok(self
            .conn
            .query_row(&sql, rusqlite::params_from_iter(args.iter()), |r| {
                r.get::<_, Option<i64>>(0)
            })?
            .unwrap_or(0))
    }

    /// The counts behind the health report.
    pub fn raw_health(&self, f: &RunFilter) -> Result<RawHealth> {
        let c = |sql: &str| self.health_count(sql, f);
        let mut h = RawHealth {
            runs: c("SELECT COUNT(*) FROM runs r WHERE {F}")?,
            done: c("SELECT COUNT(*) FROM runs r WHERE {F} AND r.outcome = 'done'")?,
            failed: c("SELECT COUNT(*) FROM runs r WHERE {F} AND r.outcome = 'failed'")?,
            handed_back: c("SELECT COUNT(*) FROM runs r WHERE {F} AND r.outcome = 'handed-back'")?,
            waiting: c("SELECT COUNT(*) FROM runs r WHERE {F} AND r.outcome = 'waiting'")?,
            checked: c("SELECT COUNT(*) FROM runs r WHERE {F} AND r.check_passed IS NOT NULL")?,
            check_passed: c("SELECT COUNT(*) FROM runs r WHERE {F} AND r.check_passed = 1")?,
            graded: c(
                "SELECT COUNT(*) FROM grades g JOIN runs r ON r.id = g.run_id
                       WHERE {F} AND g.score IS NOT NULL",
            )?,
            approvals_decided: c(
                "SELECT COUNT(*) FROM approvals a JOIN runs r ON r.id = a.run_id
                                  WHERE {F} AND a.status IN ('allowed', 'denied')",
            )?,
            approvals_yes: c(
                "SELECT COUNT(*) FROM approvals a JOIN runs r ON r.id = a.run_id
                              WHERE {F} AND a.status = 'allowed'",
            )?,
            tool_calls: c(
                "SELECT COUNT(*) FROM run_events e JOIN runs r ON r.id = e.run_id,
                                  json_each(json_extract(e.data, '$.tool_calls'))
                           WHERE {F} AND e.kind = 'message'
                             AND json_extract(e.data, '$.role') = 'assistant'",
            )?,
            tool_errors: c(
                "SELECT COUNT(*) FROM run_events e JOIN runs r ON r.id = e.run_id
                            WHERE {F} AND e.kind = 'message'
                              AND json_extract(e.data, '$.role') = 'tool'
                              AND json_extract(e.data, '$.content') LIKE 'Error%'",
            )?,
            nudges: c(
                "SELECT COUNT(*) FROM run_events e JOIN runs r ON r.id = e.run_id
                       WHERE {F} AND e.kind = 'nudge'",
            )?,
            questions: c(
                "SELECT COUNT(*) FROM run_events e JOIN runs r ON r.id = e.run_id
                          WHERE {F} AND e.kind = 'question'",
            )?,
            ..RawHealth::default()
        };
        let (clause, args) = f.clause();
        let filter = format!("{clause} AND {NOT_BENCH}");
        let p = || rusqlite::params_from_iter(args.iter());
        h.avg_grade = self.conn.query_row(
            &format!(
                "SELECT AVG(g.score) FROM grades g JOIN runs r ON r.id = g.run_id WHERE {filter}"
            ),
            p(),
            |r| r.get(0),
        )?;
        let ms: Option<f64> = self.conn.query_row(
            &format!("SELECT SUM(r.total_ms) FROM runs r WHERE {filter}"),
            p(),
            |r| r.get(0),
        )?;
        h.model_hours = ms.unwrap_or(0.0) / 3_600_000.0;
        let usd: Option<f64> = self.conn.query_row(
            &format!(
                "SELECT SUM(s.usd) FROM spend s JOIN runs r ON r.id = s.run_id WHERE {filter}"
            ),
            p(),
            |r| r.get(0),
        )?;
        h.cloud_usd = usd.unwrap_or(0.0);
        h.problems = self.conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM problems x JOIN runs r ON r.id = x.run_id WHERE {filter}"
            ),
            p(),
            |r| r.get(0),
        )?;
        let mut st = self.conn.prepare(&format!(
            "SELECT (julianday(r.started_at) - julianday(t.created_at)) * 1440
             FROM runs r JOIN tasks t ON t.id = r.task_id
             WHERE {filter} AND r.attempt = 1"
        ))?;
        h.queue_waits_min = st
            .query_map(p(), |r| r.get::<_, Option<f64>>(0))?
            .filter_map(|x| x.ok().flatten())
            .map(|m| m.max(0.0))
            .collect();
        Ok(h)
    }

    /// Forge versions that made runs, newest first by their first run.
    pub fn run_versions(&self) -> Result<Vec<(String, DateTime<Utc>)>> {
        let mut st = self.conn.prepare(
            "SELECT COALESCE(forge_version, ?1) v, MIN(started_at) FROM runs GROUP BY v ORDER BY 2 DESC",
        )?;
        let rows = st.query_map(params![UNKNOWN_VERSION], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (v, at) = row?;
            out.push((v, parse_time(&at)?));
        }
        Ok(out)
    }

    /// Each tool's calls, errors and the runs that were offered it, since
    /// `since` (bench runs left out).
    pub fn tool_counts(&self, since: DateTime<Utc>) -> Result<Vec<ToolCount>> {
        let at = since.to_rfc3339();
        let mut map: std::collections::BTreeMap<String, ToolCount> = Default::default();
        let mut st = self.conn.prepare(&format!(
            "SELECT json_extract(c.value, '$.name'), COUNT(*)
             FROM run_events e JOIN runs r ON r.id = e.run_id,
                  json_each(json_extract(e.data, '$.tool_calls')) c
             WHERE r.started_at >= ?1 AND {NOT_BENCH} AND e.kind = 'message'
               AND json_extract(e.data, '$.role') = 'assistant'
             GROUP BY 1"
        ))?;
        for row in st.query_map(params![at], |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?))
        })? {
            let (name, n) = row?;
            if let Some(name) = name {
                map.entry(name.clone())
                    .or_insert_with(|| ToolCount {
                        name,
                        ..Default::default()
                    })
                    .calls += n;
            }
        }
        let mut st = self.conn.prepare(&format!(
            "SELECT json_extract(e.data, '$.tool_name'), COUNT(*)
             FROM run_events e JOIN runs r ON r.id = e.run_id
             WHERE r.started_at >= ?1 AND {NOT_BENCH} AND e.kind = 'message'
               AND json_extract(e.data, '$.role') = 'tool'
               AND json_extract(e.data, '$.content') LIKE 'Error%'
             GROUP BY 1"
        ))?;
        for row in st.query_map(params![at], |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?))
        })? {
            let (name, n) = row?;
            if let Some(name) = name {
                map.entry(name.clone())
                    .or_insert_with(|| ToolCount {
                        name,
                        ..Default::default()
                    })
                    .errors += n;
            }
        }
        // Offered: the tools a run started with, then any it turned on.
        let mut st = self.conn.prepare(&format!(
            "SELECT t.value, COUNT(DISTINCT e.run_id)
             FROM run_events e JOIN runs r ON r.id = e.run_id,
                  json_each(json_extract(e.data, '$.tools')) t
             WHERE r.started_at >= ?1 AND {NOT_BENCH} AND e.kind = 'offered'
             GROUP BY 1"
        ))?;
        for row in st.query_map(params![at], |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?))
        })? {
            let (name, n) = row?;
            if let Some(name) = name {
                map.entry(name.clone())
                    .or_insert_with(|| ToolCount {
                        name,
                        ..Default::default()
                    })
                    .offered += n;
            }
        }
        Ok(map.into_values().collect())
    }

    /// More about each tool's use since `since` (bench runs left out): its
    /// errors with the same call's repeats counted once, the newest error
    /// and the most common one, why runs were offered it, and calls Forge
    /// put right.
    pub fn tool_details(
        &self,
        since: DateTime<Utc>,
    ) -> Result<std::collections::BTreeMap<String, ToolDetail>> {
        let at = since.to_rfc3339();
        let mut map: std::collections::BTreeMap<String, ToolDetail> = Default::default();
        let mut st = self.conn.prepare(&format!(
            "SELECT json_extract(e.data, '$.tool_name'), e.run_id, r.task_id, e.at,
                    COALESCE(r.forge_version, ''), json_extract(e.data, '$.content')
             FROM run_events e JOIN runs r ON r.id = e.run_id
             WHERE r.started_at >= ?1 AND {NOT_BENCH} AND e.kind = 'message'
               AND json_extract(e.data, '$.role') = 'tool'
               AND json_extract(e.data, '$.content') LIKE 'Error%'
             ORDER BY e.id"
        ))?;
        let rows = st.query_map(params![at], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })?;
        let mut seen: std::collections::HashSet<(String, i64, String)> = Default::default();
        let mut kinds: std::collections::BTreeMap<
            String,
            std::collections::BTreeMap<String, (i64, i64)>,
        > = Default::default();
        for row in rows {
            let (Some(name), run, task, when, version, content) = row? else {
                continue;
            };
            let content = content.unwrap_or_default();
            let d = map.entry(name.clone()).or_default();
            if seen.insert((name.clone(), run, content.clone())) {
                d.errors_once += 1;
            }
            if content.contains("there is no tool named") {
                d.no_such_tool += 1;
            }
            d.last_error_at = Some(when);
            d.last_error_version = (!version.is_empty()).then_some(version);
            let k = kinds
                .entry(name)
                .or_default()
                .entry(error_kind(&content))
                .or_insert((0, task));
            k.0 += 1;
            k.1 = task;
        }
        for (name, ks) in kinds {
            if let Some((text, (n, task))) = ks.into_iter().max_by_key(|(_, (n, _))| *n) {
                let d = map.entry(name).or_default();
                d.top_error = Some(text);
                d.top_error_count = n;
                d.top_error_task = Some(task);
            }
        }
        // Why runs were offered each tool.
        let mut st = self.conn.prepare(&format!(
            "SELECT w.key, w.value, COUNT(DISTINCT e.run_id)
             FROM run_events e JOIN runs r ON r.id = e.run_id,
                  json_each(json_extract(e.data, '$.why')) w
             WHERE r.started_at >= ?1 AND {NOT_BENCH} AND e.kind = 'offered'
             GROUP BY 1, 2 ORDER BY 3 DESC"
        ))?;
        for row in st.query_map(params![at], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })? {
            let (name, why, n) = row?;
            let d = map.entry(name).or_default();
            if d.why_offered.len() < 3 {
                d.why_offered.push((why, n));
            }
        }
        // Calls Forge put right, under the name the model used.
        let mut st = self.conn.prepare(&format!(
            "SELECT COALESCE(json_extract(e.data, '$.was'), json_extract(e.data, '$.name')),
                    json_extract(e.data, '$.name'), COUNT(*)
             FROM run_events e JOIN runs r ON r.id = e.run_id
             WHERE r.started_at >= ?1 AND {NOT_BENCH} AND e.kind = 'repaired'
             GROUP BY 1, 2"
        ))?;
        for row in st.query_map(params![at], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })? {
            let (Some(was), Some(now_name), n) = row? else {
                continue;
            };
            let d = map.entry(was.clone()).or_default();
            d.repaired += n;
            if was != now_name {
                d.ran_instead.push((now_name, n));
            }
        }
        Ok(map)
    }

    /// When the runs of `version` began, if any ran.
    pub fn version_started(&self, version: &str) -> Result<Option<DateTime<Utc>>> {
        Ok(self
            .run_versions()?
            .into_iter()
            .find(|(v, _)| v == version)
            .map(|(_, at)| at))
    }

    /// Runs per day since `since`, by project: `(project, day, runs)`.
    pub fn runs_per_project_day(&self, since: DateTime<Utc>) -> Result<Vec<(String, String, i64)>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT p.name, substr(r.started_at, 1, 10), COUNT(*)
             FROM runs r JOIN tasks t ON t.id = r.task_id JOIN projects p ON p.id = t.project_id
             WHERE r.started_at >= ?1 AND {NOT_BENCH}
             GROUP BY 1, 2 ORDER BY 1, 2"
        ))?;
        let rows = st.query_map(params![since.to_rfc3339()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
