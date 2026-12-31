//! PC care kept: game sessions, changes on the PC and speed tests (see
//! `pccare`).

use super::*;
use crate::pccare::changes::Change;
use crate::pccare::games::{Session, KEEP_DAYS};
use crate::pccare::speed::SpeedResult;
use crate::pccare::trouble::repairs::{FixRecord, Outcome};

impl Store {
    /// Keep a game session; its id.
    pub fn add_game_session(&self, s: &Session) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO game_sessions (game, started, body) VALUES (?1, ?2, ?3)",
            params![s.game, s.started.to_rfc3339(), serde_json::to_string(s)?],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Game sessions that started since a time, newest first.
    pub fn game_sessions_since(&self, since: DateTime<Utc>) -> Result<Vec<Session>> {
        let mut st = self.conn.prepare(
            "SELECT id, body FROM game_sessions WHERE started >= ?1 ORDER BY started DESC LIMIT 5000",
        )?;
        let rows = st.query_map(params![since.to_rfc3339()], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, body) = row?;
            if let Ok(mut s) = serde_json::from_str::<Session>(&body) {
                s.id = id;
                out.push(s);
            }
        }
        Ok(out)
    }

    /// Keep changes not kept before (by key); how many were new.
    pub fn add_pc_changes(&self, list: &[Change]) -> Result<usize> {
        let mut n = 0;
        for c in list {
            n += self.conn.execute(
                "INSERT OR IGNORE INTO pc_changes (at, key, body) VALUES (?1, ?2, ?3)",
                params![c.at.to_rfc3339(), c.key, serde_json::to_string(c)?],
            )?;
        }
        Ok(n)
    }

    /// Changes since a time, newest first.
    pub fn pc_changes_since(&self, since: DateTime<Utc>) -> Result<Vec<Change>> {
        let mut st = self.conn.prepare(
            "SELECT id, body FROM pc_changes WHERE at >= ?1 ORDER BY at DESC LIMIT 2000",
        )?;
        let rows = st.query_map(params![since.to_rfc3339()], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, body) = row?;
            if let Ok(mut c) = serde_json::from_str::<Change>(&body) {
                c.id = id;
                out.push(c);
            }
        }
        Ok(out)
    }

    /// Keep a speed test; its id.
    pub fn add_speed_test(&self, r: &SpeedResult) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO speed_tests (at, body) VALUES (?1, ?2)",
            params![r.at.to_rfc3339(), serde_json::to_string(r)?],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Every speed test, oldest first.
    pub fn speed_tests(&self) -> Result<Vec<SpeedResult>> {
        let mut st = self
            .conn
            .prepare("SELECT id, body FROM speed_tests ORDER BY at ASC LIMIT 500")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (id, body) = row?;
            if let Ok(mut r) = serde_json::from_str::<SpeedResult>(&body) {
                r.id = id;
                out.push(r);
            }
        }
        Ok(out)
    }

    /// Forget game sessions older than `KEEP_DAYS` and changes older than
    /// a year.
    pub fn prune_pc_care(&self) -> Result<usize> {
        let games = (Utc::now() - chrono::Duration::days(KEEP_DAYS)).to_rfc3339();
        let year = (Utc::now() - chrono::Duration::days(365)).to_rfc3339();
        Ok(self.conn.execute(
            "DELETE FROM game_sessions WHERE started < ?1",
            params![games],
        )? + self
            .conn
            .execute("DELETE FROM pc_changes WHERE at < ?1", params![year])?)
    }

    /// Note a fix down before it runs; its id.
    pub fn add_pc_fix(
        &self,
        source: &str,
        key: &str,
        label: &str,
        command: &str,
        admin: bool,
        before: &str,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO pc_fixes (at, source, key, label, command, admin, outcome, before) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7)",
            params![Utc::now().to_rfc3339(), source, key, label, command, admin, before],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// How a fix ended.
    pub fn finish_pc_fix(&self, id: i64, outcome: Outcome, note: &str, after: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE pc_fixes SET outcome = ?2, note = ?3, after = ?4, done_at = ?5 WHERE id = ?1",
            params![id, outcome.as_str(), note, after, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    fn pc_fix_rows(&self, sql: &str, p: impl rusqlite::Params) -> Result<Vec<FixRecord>> {
        let mut st = self.conn.prepare(sql)?;
        let rows = st.query_map(p, |r| {
            Ok(FixRecord {
                id: r.get(0)?,
                at: r
                    .get::<_, String>(1)?
                    .parse()
                    .unwrap_or_else(|_| Utc::now()),
                source: r.get(2)?,
                key: r.get(3)?,
                label: r.get(4)?,
                command: r.get(5)?,
                admin: r.get(6)?,
                outcome: Outcome::parse(&r.get::<_, String>(7)?),
                note: r.get(8)?,
                before: r.get(9)?,
                after: r.get(10)?,
                done_at: r.get::<_, Option<String>>(11)?.and_then(|t| t.parse().ok()),
                cleared: r.get(12)?,
            })
        })?;
        Ok(rows.filter_map(std::result::Result::ok).collect())
    }

    /// The newest fixes first.
    pub fn pc_fixes(&self, limit: usize) -> Result<Vec<FixRecord>> {
        self.pc_fix_rows(
            "SELECT id, at, source, key, label, command, admin, outcome, note, before, after, done_at, cleared FROM pc_fixes ORDER BY id DESC LIMIT ?1",
            params![limit as i64],
        )
    }

    /// A fix for this key that ended "Not sure" (or never ended) and you
    /// haven't cleared: the same fix waits until you do.
    pub fn pc_fix_lock(&self, key: &str) -> Result<Option<FixRecord>> {
        Ok(self
            .pc_fix_rows(
                "SELECT id, at, source, key, label, command, admin, outcome, note, before, after, done_at, cleared FROM pc_fixes WHERE key = ?1 AND cleared = 0 AND outcome IN ('unsure', 'pending') ORDER BY id DESC LIMIT 1",
                params![key],
            )?
            .into_iter()
            .next())
    }

    /// You looked at a "Not sure" fix: it no longer holds the fix back.
    pub fn clear_pc_fix(&self, id: i64) -> Result<bool> {
        Ok(self
            .conn
            .execute("UPDATE pc_fixes SET cleared = 1 WHERE id = ?1", params![id])?
            > 0)
    }

    /// Fixes still running when Forge stopped: they become "Not sure", and
    /// are never run again by themselves. How many.
    pub fn pc_fixes_interrupted(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "UPDATE pc_fixes SET outcome = 'unsure', note = 'Forge stopped while this fix ran, so it can''t tell whether it worked. It wasn''t run again: check, then press Clear.', done_at = ?1 WHERE outcome = 'pending'",
            params![Utc::now().to_rfc3339()],
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_sessions_changes_and_speed_tests() {
        let store = Store::open_in_memory().unwrap();
        let now = Utc::now();
        let s = Session {
            id: 0,
            game: "Arena".into(),
            started: now - chrono::Duration::hours(1),
            ended: now,
            fps: 140.0,
            low_fps: 98.0,
            hitches: 3,
            ping_ms: Some(18.0),
            jitter_ms: None,
            loss_pct: None,
            max_temp_c: None,
            max_power_w: None,
        };
        let id = store.add_game_session(&s).unwrap();
        let got = store
            .game_sessions_since(now - chrono::Duration::days(1))
            .unwrap();
        assert_eq!(got[0].id, id);
        assert_eq!(got[0].game, "Arena");

        let c = Change {
            id: 0,
            at: now,
            kind: "driver".into(),
            title: "NVIDIA driver 572.16".into(),
            detail: String::new(),
            key: "driver:x:1".into(),
            day_only: false,
        };
        assert_eq!(store.add_pc_changes(&[c.clone(), c.clone()]).unwrap(), 1);
        assert_eq!(store.add_pc_changes(&[c]).unwrap(), 0, "kept once");
        assert_eq!(
            store
                .pc_changes_since(now - chrono::Duration::days(1))
                .unwrap()
                .len(),
            1
        );

        store
            .add_speed_test(&SpeedResult {
                at: now,
                cpu_one: 1.0,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(store.speed_tests().unwrap().len(), 1);
        assert_eq!(store.prune_pc_care().unwrap(), 0);
    }

    #[test]
    fn fix_log_locks_unsure_fixes_until_cleared() {
        let store = Store::open_in_memory().unwrap();
        let id = store
            .add_pc_fix(
                "trouble",
                "service:Spooler",
                "Start it",
                "Start-Service Spooler",
                true,
                "Print Spooler isn't running",
            )
            .unwrap();
        assert!(
            store.pc_fix_lock("service:Spooler").unwrap().is_some(),
            "running counts"
        );
        store
            .finish_pc_fix(
                id,
                Outcome::Fixed,
                "Checked again: it reads fine now.",
                "running",
            )
            .unwrap();
        assert!(store.pc_fix_lock("service:Spooler").unwrap().is_none());
        let id2 = store
            .add_pc_fix("trouble", "service:Spooler", "Start it", "x", true, "")
            .unwrap();
        assert_eq!(store.pc_fixes_interrupted().unwrap(), 1);
        let lock = store.pc_fix_lock("service:Spooler").unwrap().unwrap();
        assert_eq!(lock.id, id2);
        assert_eq!(lock.outcome, Outcome::Unsure);
        assert!(store.clear_pc_fix(id2).unwrap());
        assert!(store.pc_fix_lock("service:Spooler").unwrap().is_none());
        let all = store.pc_fixes(10).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].outcome, Outcome::Fixed);
        assert!(all[1].done_at.is_some());
    }
}
