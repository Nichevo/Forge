//! Every AI model run on this PC, the problems that came with them, and
//! the apps Forge has seen (see `ai_use`).

use super::*;
use crate::ai_use::{AiEvent, AiRun, Caller};

fn t(s: String) -> DateTime<Utc> {
    parse_time(&s).unwrap_or_default()
}

/// How long runs and problems are kept.
pub const AI_KEEP_DAYS: i64 = 90;

impl Store {
    /// Keep a run another app made. A run with an `ext_key` already kept
    /// (an InvokeAI queue item, say) is kept once. True when it was new.
    pub fn add_ai_run(&self, r: &AiRun) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO ai_runs (app, model, source, started_at, ended_at, requests, what, energy_wh, outcome, ext_key, detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                r.app,
                r.model,
                r.source,
                r.started_at.to_rfc3339(),
                r.ended_at.to_rfc3339(),
                r.requests,
                r.what,
                r.energy_wh,
                r.outcome,
                r.ext_key,
                if r.detail.is_null() {
                    String::new()
                } else {
                    r.detail.to_string()
                }
            ],
        )?;
        Ok(n > 0)
    }

    /// Runs other apps made that started at or after `since`.
    pub fn ai_runs_since(&self, since: DateTime<Utc>) -> Result<Vec<AiRun>> {
        let mut st = self.conn.prepare(
            "SELECT id, app, model, source, started_at, ended_at, requests, what, energy_wh, outcome, ext_key, detail
             FROM ai_runs WHERE ended_at >= ?1 ORDER BY started_at",
        )?;
        let rows = st.query_map(params![since.to_rfc3339()], |r| {
            Ok(AiRun {
                id: r.get(0)?,
                app: r.get(1)?,
                model: r.get(2)?,
                source: r.get(3)?,
                started_at: t(r.get(4)?),
                ended_at: t(r.get(5)?),
                requests: r.get(6)?,
                what: r.get(7)?,
                energy_wh: r.get(8)?,
                outcome: r.get(9)?,
                ext_key: r.get(10)?,
                task_id: None,
                detail: serde_json::from_str(&r.get::<_, String>(11)?).unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Forge's own runs since `since`, as AI runs: model, backend, task,
    /// and energy from the run's average GPU power. Runs still going end
    /// now.
    pub fn forge_ai_runs_since(&self, since: DateTime<Utc>) -> Result<Vec<AiRun>> {
        let mut st = self.conn.prepare(
            "SELECT r.id, r.task_id, t.title, r.model, COALESCE(r.backend, ''), r.started_at, r.finished_at,
                    r.status, r.outcome, r.avg_power_w, r.completion_tokens
             FROM runs r JOIN tasks t ON t.id = r.task_id
             WHERE r.started_at >= ?1 OR r.finished_at IS NULL OR r.finished_at >= ?1
             ORDER BY r.started_at",
        )?;
        let now = Utc::now();
        let rows = st.query_map(params![since.to_rfc3339()], |r| {
            let started = t(r.get(5)?);
            let finished: Option<String> = r.get(6)?;
            let status: String = r.get(7)?;
            let outcome: Option<String> = r.get(8)?;
            let power: Option<f64> = r.get(9)?;
            let tokens: Option<i64> = r.get(10)?;
            let ended = finished.map(t).unwrap_or(now);
            let title: String = r.get(2)?;
            let outcome = match (status.as_str(), outcome.as_deref()) {
                ("running", _) => "running",
                ("failed", _) | (_, Some("failed")) => "failed",
                ("cancelled", _) => "canceled",
                _ => "done",
            };
            let secs = (ended - started).num_seconds().max(0) as f64;
            Ok(AiRun {
                id: r.get(0)?,
                app: "forge".into(),
                model: r.get(3)?,
                source: r.get(4)?,
                started_at: started,
                ended_at: ended,
                requests: 0,
                what: match tokens {
                    Some(n) if n > 0 => {
                        format!("Task #{}: {title} · {n} tokens out", r.get::<_, i64>(1)?)
                    }
                    _ => format!("Task #{}: {title}", r.get::<_, i64>(1)?),
                },
                energy_wh: power.unwrap_or(0.0) * secs / 3600.0,
                outcome: outcome.into(),
                ext_key: None,
                task_id: Some(r.get(1)?),
                detail: serde_json::Value::Null,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Keep a problem; `None` when it was kept before (same `ext_key`).
    pub fn add_ai_event(&self, e: &AiEvent) -> Result<Option<i64>> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO ai_events (at, kind, source, summary, detail, context, ext_key)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                e.at.to_rfc3339(),
                e.kind,
                e.source,
                e.summary,
                e.detail,
                e.context.to_string(),
                e.ext_key
            ],
        )?;
        Ok((n > 0).then(|| self.conn.last_insert_rowid()))
    }

    pub fn ai_events_since(&self, since: DateTime<Utc>) -> Result<Vec<AiEvent>> {
        let mut st = self.conn.prepare(
            "SELECT id, at, kind, source, summary, detail, context, ext_key FROM ai_events WHERE at >= ?1 ORDER BY at DESC",
        )?;
        let rows = st.query_map(params![since.to_rfc3339()], |r| {
            let ctx: String = r.get(6)?;
            Ok(AiEvent {
                id: r.get(0)?,
                at: t(r.get(1)?),
                kind: r.get(2)?,
                source: r.get(3)?,
                summary: r.get(4)?,
                detail: r.get(5)?,
                context: serde_json::from_str(&ctx).unwrap_or_default(),
                ext_key: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Note that an app was seen using a model.
    pub fn see_caller(&self, key: &str, hint: &str, at: DateTime<Utc>) -> Result<()> {
        self.conn.execute(
            "INSERT INTO ai_callers (key, first_seen, last_seen, hint) VALUES (?1, ?2, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET last_seen = ?2, hint = CASE WHEN ?3 = '' THEN hint ELSE ?3 END",
            params![key, at.to_rfc3339(), hint],
        )?;
        Ok(())
    }

    pub fn callers(&self) -> Result<Vec<Caller>> {
        let mut st = self.conn.prepare(
            "SELECT key, name, first_seen, last_seen, hint FROM ai_callers ORDER BY last_seen DESC",
        )?;
        let rows = st.query_map([], |r| {
            Ok(Caller {
                key: r.get(0)?,
                name: r.get(1)?,
                first_seen: t(r.get(2)?),
                last_seen: t(r.get(3)?),
                hint: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Give an app your own name; empty takes it away.
    pub fn name_caller(&self, key: &str, name: &str) -> Result<()> {
        let name = name.trim();
        let at = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO ai_callers (key, name, first_seen, last_seen) VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT(key) DO UPDATE SET name = ?2",
            params![key, (!name.is_empty()).then_some(name), at],
        )?;
        Ok(())
    }

    /// The names you gave apps, by key.
    pub fn caller_names(&self) -> Result<std::collections::BTreeMap<String, String>> {
        Ok(self
            .callers()?
            .into_iter()
            .filter_map(|c| c.name.map(|n| (c.key, n)))
            .collect())
    }

    /// Forget runs by id (the same work an app's own log already
    /// records); how many went.
    pub fn drop_ai_runs(&self, ids: &[i64]) -> Result<usize> {
        let mut n = 0;
        for id in ids {
            n += self
                .conn
                .execute("DELETE FROM ai_runs WHERE id = ?1", params![id])?;
        }
        Ok(n)
    }

    /// Forget runs and problems older than [`AI_KEEP_DAYS`].
    pub fn prune_ai(&self) -> Result<()> {
        let before = (Utc::now() - chrono::Duration::days(AI_KEEP_DAYS)).to_rfc3339();
        self.conn
            .execute("DELETE FROM ai_runs WHERE ended_at < ?1", params![before])?;
        self.conn
            .execute("DELETE FROM ai_events WHERE at < ?1", params![before])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ai_runs_events_and_callers_keep() {
        let s = Store::open_in_memory().unwrap();
        let at = Utc::now() - chrono::Duration::minutes(10);
        let mut r = AiRun {
            app: "invokeai".into(),
            model: "FLUX.1 schnell".into(),
            source: "InvokeAI".into(),
            started_at: at,
            ended_at: at + chrono::Duration::seconds(30),
            outcome: "done".into(),
            ext_key: Some("invokeai:7".into()),
            energy_wh: 3.5,
            ..Default::default()
        };
        assert!(s.add_ai_run(&r).unwrap());
        assert!(!s.add_ai_run(&r).unwrap(), "kept once");
        r.ext_key = None;
        assert!(s.add_ai_run(&r).unwrap());
        let got = s.ai_runs_since(at - chrono::Duration::hours(1)).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].model, "FLUX.1 schnell");
        assert_eq!(got[0].seconds(), 30);
        assert!(s.ai_runs_since(Utc::now()).unwrap().is_empty());

        let e = AiEvent {
            at,
            kind: "driver_reset".into(),
            source: "Windows event log".into(),
            summary: "reset".into(),
            ext_key: "System:9912".into(),
            context: serde_json::json!({"vram": 1}),
            ..Default::default()
        };
        assert!(s.add_ai_event(&e).unwrap().is_some());
        assert!(s.add_ai_event(&e).unwrap().is_none());
        let ev = s.ai_events_since(at - chrono::Duration::hours(1)).unwrap();
        assert_eq!(ev[0].context["vram"], 1);

        s.see_caller("proc:newsletter.exe", "C:\\apps\\newsletter.exe", at)
            .unwrap();
        s.see_caller("proc:newsletter.exe", "", at + chrono::Duration::days(1))
            .unwrap();
        s.name_caller("proc:newsletter.exe", "Newsletter").unwrap();
        let c = s.callers().unwrap();
        assert_eq!(c[0].hint, "C:\\apps\\newsletter.exe");
        assert_eq!(c[0].name.as_deref(), Some("Newsletter"));
        assert_eq!(
            s.caller_names().unwrap()["proc:newsletter.exe"],
            "Newsletter"
        );
        s.prune_ai().unwrap();
    }
}
