//! Slowdowns kept (see `slowdown`).

use super::*;
use crate::slowdown::{Slowdown, KEEP_DAYS};

impl Store {
    /// Keep a slowdown; its id.
    pub fn add_slowdown(&self, s: &Slowdown) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO slowdowns (at, kind, app, body) VALUES (?1, ?2, ?3, ?4)",
            params![
                s.at.to_rfc3339(),
                s.kind,
                s.app.clone().unwrap_or_default(),
                serde_json::to_string(s)?
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Slowdowns since a time, newest first.
    pub fn slowdowns_since(&self, since: DateTime<Utc>) -> Result<Vec<Slowdown>> {
        let mut st = self
            .conn
            .prepare("SELECT id, body FROM slowdowns WHERE at >= ?1 ORDER BY at DESC LIMIT 2000")?;
        let rows = st.query_map(params![since.to_rfc3339()], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, body) = row?;
            if let Ok(mut s) = serde_json::from_str::<Slowdown>(&body) {
                s.id = id;
                out.push(s);
            }
        }
        Ok(out)
    }

    /// Forget slowdowns older than `KEEP_DAYS`.
    pub fn prune_slowdowns(&self) -> Result<usize> {
        let before = (Utc::now() - chrono::Duration::days(KEEP_DAYS)).to_rfc3339();
        Ok(self
            .conn
            .execute("DELETE FROM slowdowns WHERE at < ?1", params![before])?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_and_reads_slowdowns() {
        let store = Store::open_in_memory().unwrap();
        let s = Slowdown {
            id: 0,
            at: Utc::now(),
            ended: Utc::now(),
            kind: "stutter".into(),
            app: Some("game.exe".into()),
            words: "game stuttered".into(),
            hitches: 3,
            worst_ms: Some(80.0),
            usual_ms: Some(8.0),
            blame: Default::default(),
            reaction: String::new(),
            reacted: false,
            hitches_after: None,
        };
        let id = store.add_slowdown(&s).unwrap();
        let got = store
            .slowdowns_since(Utc::now() - chrono::Duration::hours(1))
            .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, id);
        assert_eq!(got[0].words, "game stuttered");
        assert_eq!(store.prune_slowdowns().unwrap(), 0);
    }
}
