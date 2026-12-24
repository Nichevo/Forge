//! Models, scores, grades and prompt versions.

use super::*;

/// What a run achieved, stored for the scorecards.
#[derive(Debug, Clone, Default)]
pub struct RunResult {
    /// `done`, `handed-back`, `failed` or `waiting`.
    pub outcome: String,
    pub kind: String,
    pub role: Option<String>,
    pub check_passed: Option<bool>,
    pub review_accepted: Option<bool>,
    /// The skill the task needed (see `reputation::skill_for`).
    pub skill: Option<String>,
}

/// How a model has done on one kind of work on one backend.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Score {
    pub backend: String,
    pub model: String,
    /// The role, or the task kind when there was no role.
    pub key: String,
    pub runs: i64,
    pub done: i64,
    pub handed_back: i64,
    pub failed: i64,
    pub thumbs_up: i64,
    pub thumbs_down: i64,
    pub tokens_per_second: Option<f64>,
    pub minutes: Option<f64>,
    pub checks_passed: i64,
    pub checks_run: i64,
    pub reviews_passed: i64,
    pub reviews_failed: i64,
    /// Runs the review model scored, and the sum of their scores out of 10.
    #[serde(default)]
    pub graded: i64,
    #[serde(default)]
    pub grade_total: f64,
}

/// How many runs a starting estimate counts for: after a few real runs
/// the model's own results outweigh its reputation.
pub const PRIOR_RUNS: f64 = 3.0;

impl Score {
    /// Estimated chance the model does this kind of task well, with no
    /// starting estimate (even odds).
    pub fn value(&self) -> f64 {
        self.estimate(0.5)
    }

    /// The review model's average score out of 10, once it scored any.
    pub fn average_grade(&self) -> Option<f64> {
        (self.graded > 0).then_some(self.grade_total / self.graded as f64)
    }

    /// Estimated chance the model does this kind of task well: its good
    /// runs blended with a starting estimate `prior` worth `PRIOR_RUNS`
    /// runs, so a single lucky run does not win, nudged by your ratings.
    /// A run counts as good when it finished; a failed check or review
    /// takes half of that back.
    pub fn estimate(&self, prior: f64) -> f64 {
        let checks_failed = (self.checks_run - self.checks_passed).max(0);
        let good = (self.done as f64 - 0.5 * (checks_failed + self.reviews_failed) as f64).max(0.0);
        let base = (good + prior * PRIOR_RUNS) / (self.runs as f64 + PRIOR_RUNS);
        // Answer scores from the review model count too: the more answers
        // were scored, the more their average weighs.
        let base = match self.average_grade() {
            Some(avg) => {
                let w = self.graded as f64 / (self.graded as f64 + PRIOR_RUNS);
                base * (1.0 - w) + (avg / 10.0) * w
            }
            None => base,
        };
        (base + 0.05 * (self.thumbs_up - self.thumbs_down) as f64).clamp(0.0, 1.0)
    }
}

/// A model in the registry.
#[derive(Debug, Clone, Serialize)]
pub struct ModelRecord {
    pub backend: String,
    pub name: String,
    pub size_mb: Option<u64>,
    pub family: Option<String>,
    pub parameter_size: Option<String>,
    pub quantization: Option<String>,
    pub context_length: Option<u64>,
    pub capabilities: Vec<String>,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    /// Bytes of GPU memory per token of context; `None` until looked up,
    /// 0 when the backend does not say.
    #[serde(default)]
    pub kv_per_token: Option<u64>,
}

impl ModelRecord {
    /// True unless the backend said the model cannot call tools.
    pub fn can_use_tools(&self) -> bool {
        self.capabilities.is_empty() || self.capabilities.iter().any(|c| c == "tools")
    }
    pub fn has_vision(&self) -> bool {
        self.capabilities.iter().any(|c| c == "vision")
    }
}

/// A review model's score for one run's answer, or why it could not score it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Grade {
    pub id: i64,
    pub run_id: i64,
    pub task_id: i64,
    pub at: DateTime<Utc>,
    /// Where the review model ran; `None` for a score you gave.
    pub judge_backend: Option<String>,
    /// The review model, or `you`.
    pub judge: String,
    /// Out of 10, one decimal place. `None` when scoring failed.
    pub score: Option<f64>,
    pub parts: Vec<crate::grading::Part>,
    pub reason: String,
    pub error: Option<String>,
    /// What a cloud review model charged, in US dollars.
    pub usd: Option<f64>,
}

/// A score to record.
#[derive(Debug, Clone, Default)]
pub struct NewGrade {
    pub run_id: i64,
    pub task_id: i64,
    pub judge_backend: Option<String>,
    pub judge: String,
    pub score: Option<f64>,
    pub parts: Vec<crate::grading::Part>,
    pub reason: String,
    pub error: Option<String>,
    pub usd: Option<f64>,
}

pub(super) const GRADE_COLUMNS: &str =
    "id, run_id, task_id, at, judge_backend, judge, score, parts, reason, error, usd";

pub(super) fn grade_row(r: &Row) -> rusqlite::Result<Grade> {
    let at: String = r.get(3)?;
    let parts: String = r.get(7)?;
    Ok(Grade {
        id: r.get(0)?,
        run_id: r.get(1)?,
        task_id: r.get(2)?,
        at: parse_time(&at).map_err(to_sql_err)?,
        judge_backend: r.get(4)?,
        judge: r.get(5)?,
        score: r.get(6)?,
        parts: serde_json::from_str(&parts).unwrap_or_default(),
        reason: r.get(8)?,
        error: r.get(9)?,
        usd: r.get(10)?,
    })
}

impl Store {
    /// Every saved version of a prompt, oldest first.
    pub fn prompt_versions(&self, name: &str) -> Result<Vec<crate::prompts::PromptVersion>> {
        let mut stmt = self.conn.prepare(
            "SELECT name, version, body, note, created_at FROM prompts WHERE name = ?1 ORDER BY version",
        )?;
        let rows = stmt.query_map(params![name], |r| {
            Ok(crate::prompts::PromptVersion {
                name: r.get(0)?,
                version: r.get(1)?,
                body: r.get(2)?,
                note: r.get(3)?,
                created_at: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The newest saved version of a prompt.
    pub fn latest_prompt(&self, name: &str) -> Result<Option<crate::prompts::PromptVersion>> {
        Ok(self.prompt_versions(name)?.pop())
    }

    /// Save a new version of a prompt and return its number.
    pub fn add_prompt_version(&self, name: &str, body: &str, note: &str) -> Result<i64> {
        let version: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(version), 0) + 1 FROM prompts WHERE name = ?1",
            params![name],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO prompts (name, version, body, note, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![name, version, body, note, now()],
        )?;
        Ok(version)
    }

    /// Record which prompt versions a run used.
    pub fn set_run_prompts(&self, run_id: i64, label: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE runs SET prompts = ?2 WHERE id = ?1",
            params![run_id, label],
        )?;
        Ok(())
    }

    /// Rows of `(labels…, value)` from a grouping query, for the metrics page.
    pub fn metric_groups(&self, sql: &str) -> Result<Vec<(Vec<String>, f64)>> {
        let mut stmt = self.conn.prepare(sql)?;
        let n = stmt.column_count();
        let rows = stmt.query_map([], |r| {
            let mut labels = Vec::new();
            for i in 0..n - 1 {
                labels.push(r.get::<_, Option<String>>(i)?.unwrap_or_default());
            }
            Ok((labels, r.get::<_, Option<f64>>(n - 1)?.unwrap_or(0.0)))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Record what a run achieved, for the scorecards.
    pub fn set_run_result(&self, run_id: i64, result: &RunResult) -> Result<()> {
        self.conn.execute(
            "UPDATE runs SET outcome = ?2, kind = ?3, role = ?4, check_passed = ?5, review_accepted = ?6,
                    skill = ?7
             WHERE id = ?1",
            params![
                run_id,
                result.outcome,
                result.kind,
                result.role,
                result.check_passed,
                result.review_accepted,
                result.skill
            ],
        )?;
        Ok(())
    }

    /// Your thumbs up (`true`) or down on a run's result.
    pub fn rate_run(&self, run_id: i64, up: bool, note: Option<&str>) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE runs SET rating = ?2, rating_note = ?3 WHERE id = ?1",
            params![run_id, if up { 1 } else { -1 }, note],
        )?;
        if n == 0 {
            bail!("no run with id {run_id}");
        }
        Ok(())
    }

    /// Models that did not finish this task on earlier runs, with how often.
    pub fn failed_models_for_task(&self, task_id: i64) -> Result<Vec<(String, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT model, COUNT(*) FROM runs
             WHERE task_id = ?1 AND outcome IN ('handed-back', 'failed')
             GROUP BY model",
        )?;
        let rows = stmt.query_map(params![task_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Scorecards per backend, model and kind of work (the skill the run
    /// needed; for older runs the role, else the task's kind). `key` limits
    /// them to one.
    /// How runs went with each version of a prompt, newest version first,
    /// so a change to a prompt can be judged by its results.
    pub fn prompt_results(&self, name: &str) -> Result<Vec<PromptResult>> {
        let mut stmt = self.conn.prepare(
            "SELECT prompts, outcome, check_passed, review_accepted, rating, model,
                    (SELECT g.score FROM grades g WHERE g.run_id = runs.id ORDER BY g.id DESC LIMIT 1)
             FROM runs WHERE prompts IS NOT NULL AND outcome IS NOT NULL AND outcome NOT IN ('waiting', 'split')",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<f64>>(6)?,
            ))
        })?;
        let prefix = format!("{name}@");
        let mut by: std::collections::BTreeMap<
            i64,
            (PromptResult, std::collections::BTreeSet<String>),
        > = Default::default();
        for row in rows {
            let (label, outcome, check, review, rating, model, score) = row?;
            let Some(version) = label
                .split_whitespace()
                .find_map(|p| p.strip_prefix(&prefix)?.parse::<i64>().ok())
            else {
                continue;
            };
            let (r, models) = by.entry(version).or_insert_with(|| {
                (
                    PromptResult {
                        version,
                        ..Default::default()
                    },
                    Default::default(),
                )
            });
            r.runs += 1;
            match outcome.as_str() {
                "done" => r.done += 1,
                "failed" => r.failed += 1,
                "handed-back" => r.handed_back += 1,
                _ => {}
            }
            match check {
                Some(1) => {
                    r.checks_run += 1;
                    r.checks_passed += 1
                }
                Some(_) => r.checks_run += 1,
                None => {}
            }
            match review {
                Some(1) => r.reviews_passed += 1,
                Some(0) => r.reviews_failed += 1,
                _ => {}
            }
            match rating {
                Some(1) => r.thumbs_up += 1,
                Some(-1) => r.thumbs_down += 1,
                _ => {}
            }
            if let Some(score) = score {
                let total = r.avg_score.unwrap_or(0.0) * r.scored as f64 + score;
                r.scored += 1;
                r.avg_score = Some(total / r.scored as f64);
            }
            models.insert(model);
        }
        Ok(by
            .into_values()
            .rev()
            .map(|(mut r, models)| {
                r.models = models.into_iter().collect();
                r
            })
            .collect())
    }

    /// When each model last started a run, for the line-up's "not picked
    /// for 30 days".
    pub fn last_run_by_model(&self) -> Result<std::collections::HashMap<String, DateTime<Utc>>> {
        let mut stmt = self
            .conn
            .prepare("SELECT model, MAX(started_at) FROM runs GROUP BY model")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (model, at) = row?;
            out.insert(model, parse_time(&at)?);
        }
        Ok(out)
    }

    pub fn scorecards(&self, key: Option<&str>) -> Result<Vec<Score>> {
        let mut stmt = self.conn.prepare(
            "SELECT COALESCE(backend, ''), model, COALESCE(skill, role, kind) AS k,
                    COUNT(*),
                    SUM(outcome = 'done'),
                    SUM(outcome = 'handed-back'),
                    SUM(outcome = 'failed'),
                    SUM(rating = 1), SUM(rating = -1),
                    AVG(tokens_per_second),
                    AVG(total_ms) / 60000.0,
                    SUM(check_passed = 1), SUM(check_passed IS NOT NULL),
                    SUM(review_accepted = 1), SUM(review_accepted = 0),
                    COUNT(g.score), SUM(g.score)
             FROM runs
             LEFT JOIN (SELECT run_id, score FROM grades
                        WHERE id IN (SELECT MAX(id) FROM grades WHERE score IS NOT NULL GROUP BY run_id)) g
                    ON g.run_id = runs.id
             WHERE outcome IS NOT NULL AND outcome NOT IN ('waiting', 'split') AND COALESCE(placement, '') <> 'cpu' AND (?1 IS NULL OR COALESCE(skill, role, kind) = ?1)
             GROUP BY 1, 2, 3
             ORDER BY 3, 2",
        )?;
        let rows = stmt.query_map(params![key], |r| {
            let n = |i: usize| -> rusqlite::Result<i64> {
                Ok(r.get::<_, Option<i64>>(i)?.unwrap_or(0))
            };
            Ok(Score {
                backend: r.get(0)?,
                model: r.get(1)?,
                key: r
                    .get::<_, Option<String>>(2)?
                    .unwrap_or_else(|| "general".into()),
                runs: n(3)?,
                done: n(4)?,
                handed_back: n(5)?,
                failed: n(6)?,
                thumbs_up: n(7)?,
                thumbs_down: n(8)?,
                tokens_per_second: r.get(9)?,
                minutes: r.get(10)?,
                checks_passed: n(11)?,
                checks_run: n(12)?,
                reviews_passed: n(13)?,
                reviews_failed: n(14)?,
                graded: n(15)?,
                grade_total: r.get::<_, Option<f64>>(16)?.unwrap_or(0.0),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Mark runs on `backends` that started between `from` and `to` (None:
    /// until now) as having run on the `gpu` or the `cpu`. Runs already
    /// marked are left alone. Returns how many were marked.
    pub fn mark_run_placement(
        &self,
        backends: &[String],
        from: DateTime<Utc>,
        to: Option<DateTime<Utc>>,
        placement: &str,
    ) -> Result<usize> {
        let fmt = |t: DateTime<Utc>| t.to_rfc3339_opts(chrono::SecondsFormat::Nanos, false);
        let mut n = 0;
        for b in backends {
            n += self.conn.execute(
                "UPDATE runs SET placement = ?1
                 WHERE placement IS NULL AND backend = ?2
                   AND started_at >= ?3 AND (?4 IS NULL OR started_at < ?4)",
                params![placement, b, fmt(from), to.map(fmt)],
            )?;
        }
        Ok(n)
    }

    /// Runs on the CPU, by backend and model: how many, how many finished,
    /// their average speed and when the last one started. They are kept
    /// out of the scorecards, so a model isn't judged by a stretch when
    /// Ollama couldn't use the graphics card, and shown as a CPU benchmark.
    pub fn cpu_runs(&self) -> Result<Vec<CpuRuns>> {
        let mut stmt = self.conn.prepare(
            "SELECT COALESCE(backend, ''), model, COUNT(*), SUM(outcome = 'done'),
                    AVG(tokens_per_second), MAX(started_at)
             FROM runs WHERE placement = 'cpu' GROUP BY 1, 2 ORDER BY 2",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(CpuRuns {
                backend: r.get(0)?,
                model: r.get(1)?,
                runs: r.get(2)?,
                done: r.get::<_, Option<i64>>(3)?.unwrap_or(0),
                tokens_per_second: r.get(4)?,
                last: r.get::<_, String>(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Add or refresh a model in the registry.
    pub fn upsert_model(
        &self,
        backend: &str,
        name: &str,
        size_mb: Option<u64>,
        facts: Option<&crate::ollama::ModelFacts>,
    ) -> Result<()> {
        let ts = now();
        self.conn.execute(
            "INSERT INTO models (backend, name, size_mb, first_seen, last_seen) VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT (backend, name) DO UPDATE SET size_mb = COALESCE(?3, size_mb), last_seen = ?4",
            params![backend, name, size_mb.map(|v| v as i64), ts],
        )?;
        if let Some(f) = facts {
            self.conn.execute(
                "UPDATE models SET family = ?3, parameter_size = ?4, quantization = ?5,
                     context_length = ?6, capabilities = ?7, kv_per_token = ?8
                 WHERE backend = ?1 AND name = ?2",
                params![
                    backend,
                    name,
                    f.family,
                    f.parameter_size,
                    f.quantization,
                    f.context_length.map(|v| v as i64),
                    f.capabilities.join(","),
                    f.kv_bytes_per_token.map(|v| v as i64),
                ],
            )?;
        }
        Ok(())
    }

    /// Forget a model that was removed from a backend.
    pub fn forget_model(&self, backend: &str, name: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM models WHERE backend = ?1 AND name = ?2",
            params![backend, name],
        )?;
        Ok(())
    }

    /// Models known on a backend (or all backends).
    pub fn list_models(&self, backend: Option<&str>) -> Result<Vec<ModelRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT backend, name, size_mb, family, parameter_size, quantization, context_length,
                    capabilities, first_seen, last_seen, kv_per_token
             FROM models WHERE (?1 IS NULL OR backend = ?1) ORDER BY backend, name",
        )?;
        let rows = stmt.query_map(params![backend], |r| {
            let caps: String = r.get(7)?;
            let first: String = r.get(8)?;
            let last: String = r.get(9)?;
            Ok(ModelRecord {
                backend: r.get(0)?,
                name: r.get(1)?,
                size_mb: r.get::<_, Option<i64>>(2)?.map(|v| v as u64),
                family: r.get(3)?,
                parameter_size: r.get(4)?,
                quantization: r.get(5)?,
                context_length: r.get::<_, Option<i64>>(6)?.map(|v| v as u64),
                capabilities: caps
                    .split(',')
                    .filter(|c| !c.is_empty())
                    .map(str::to_string)
                    .collect(),
                first_seen: parse_time(&first).map_err(to_sql_err)?,
                last_seen: parse_time(&last).map_err(to_sql_err)?,
                kv_per_token: r.get::<_, Option<i64>>(10)?.map(|v| v as u64),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Keep one model's answer to a probe or a task, for the variety map.
    /// A newer answer from the same model to the same item replaces it.
    pub fn put_variety_answer(&self, a: &crate::variety::Answer) -> Result<()> {
        self.conn.execute(
            "INSERT INTO variety_answers (item, skill, model, run_id, text, correct, embedding, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(item, model) DO UPDATE SET skill = ?2, run_id = ?4, text = ?5,
             correct = ?6, embedding = ?7, at = ?8",
            params![
                a.item,
                a.skill,
                a.model,
                a.run_id,
                a.text,
                a.correct.map(|c| c as i64),
                a.embedding
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                a.at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    /// Every kept answer, oldest first.
    pub fn variety_answers(&self) -> Result<Vec<crate::variety::Answer>> {
        let mut st = self.conn.prepare(
            "SELECT item, skill, model, run_id, text, correct, embedding, at FROM variety_answers ORDER BY id",
        )?;
        let rows = st.query_map([], |r| {
            let at: String = r.get(7)?;
            Ok(crate::variety::Answer {
                item: r.get(0)?,
                skill: r.get(1)?,
                model: r.get(2)?,
                run_id: r.get(3)?,
                text: r.get(4)?,
                correct: r.get::<_, Option<i64>>(5)?.map(|c| c != 0),
                embedding: r
                    .get::<_, Option<String>>(6)?
                    .and_then(|e| serde_json::from_str(&e).ok()),
                at: parse_time(&at).map_err(to_sql_err)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Drop the kept vectors (the embedding model changed).
    pub fn clear_variety_embeddings(&self) -> Result<()> {
        self.conn
            .execute("UPDATE variety_answers SET embedding = NULL", [])?;
        Ok(())
    }

    /// Keep the vector of a kept answer.
    pub fn set_variety_embedding(&self, item: &str, model: &str, v: &[f32]) -> Result<()> {
        self.conn.execute(
            "UPDATE variety_answers SET embedding = ?3 WHERE item = ?1 AND model = ?2",
            params![item, model, serde_json::to_string(v)?],
        )?;
        Ok(())
    }

    /// Forget a model's kept answers (it was removed).
    pub fn forget_variety_model(&self, model: &str) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM variety_answers WHERE model = ?1",
            params![model],
        )?)
    }

    /// Record a score (or a failed attempt at one).
    pub fn add_grade(&self, g: &NewGrade) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO grades (run_id, task_id, at, judge_backend, judge, score, parts, reason, error, usd)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                g.run_id,
                g.task_id,
                now(),
                g.judge_backend,
                g.judge,
                g.score,
                serde_json::to_string(&g.parts)?,
                g.reason,
                g.error,
                g.usd
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// A task's scores, oldest first.
    pub fn grades_for_task(&self, task_id: i64) -> Result<Vec<Grade>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {GRADE_COLUMNS} FROM grades WHERE task_id = ?1 ORDER BY id"
        ))?;
        let rows = stmt.query_map(params![task_id], grade_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The newest score (or failed attempt) of every run that has one.
    pub fn latest_grades(&self) -> Result<std::collections::HashMap<i64, Grade>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {GRADE_COLUMNS} FROM grades
             WHERE id IN (SELECT MAX(id) FROM grades GROUP BY run_id)"
        ))?;
        let rows = stmt.query_map([], grade_row)?;
        let mut out = std::collections::HashMap::new();
        for g in rows {
            let g = g?;
            out.insert(g.run_id, g);
        }
        Ok(out)
    }

    /// Whether a run's check passed and the reviewer accepted it, where
    /// those ran.
    pub fn run_checks(&self, run_id: i64) -> Result<(Option<bool>, Option<bool>)> {
        Ok(self
            .conn
            .query_row(
                "SELECT check_passed, review_accepted FROM runs WHERE id = ?1",
                params![run_id],
                |r| {
                    Ok((
                        r.get::<_, Option<i64>>(0)?.map(|v| v == 1),
                        r.get::<_, Option<i64>>(1)?.map(|v| v == 1),
                    ))
                },
            )
            .optional()?
            .unwrap_or((None, None)))
    }

    /// The prompt versions each run used (`system@2 tools@0 …`), for runs
    /// that recorded them.
    pub fn run_prompt_labels(&self) -> Result<std::collections::HashMap<i64, String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, prompts FROM runs WHERE prompts IS NOT NULL")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// Runs of one model that ran on the CPU (`Store::cpu_runs`).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CpuRuns {
    pub backend: String,
    pub model: String,
    pub runs: i64,
    pub done: i64,
    pub tokens_per_second: Option<f64>,
    /// When the last one started, as stored.
    pub last: String,
}
