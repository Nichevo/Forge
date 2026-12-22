//! PC care kept: game sessions, changes on the PC and speed tests (see
//! `pccare`).

use super::*;
use crate::pccare::changes::Change;
use crate::pccare::games::{Session, KEEP_DAYS};
use crate::pccare::speed::SpeedResult;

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
}
