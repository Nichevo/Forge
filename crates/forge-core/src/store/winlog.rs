//! Events kept from the Windows event logs (see `winlog`).

use super::*;
use crate::winlog::{LogEvent, KEEP_DAYS};

/// Events of one kind about one thing kept one by one on one day; more
/// than this are counted on the last one kept (a flood).
pub const WIN_EVENTS_PER_DAY: i64 = 200;

fn win_row(r: &Row) -> rusqlite::Result<LogEvent> {
    Ok(LogEvent {
        log: r.get(0)?,
        record: r.get::<_, i64>(1)? as u64,
        at: parse_time(&r.get::<_, String>(2)?).map_err(to_sql_err)?,
        provider: r.get(3)?,
        id: r.get::<_, i64>(4)? as u32,
        level: r.get::<_, i64>(5)? as u8,
        kind: r.get(6)?,
        subject: r.get(7)?,
        message: r.get(8)?,
        repeats: r.get::<_, i64>(9)? as u32,
    })
}

const WIN_COLUMNS: &str =
    "log, record, at, provider, event_id, level, kind, subject, message, repeats";

impl Store {
    /// Keep events read from the logs; the ones that were new. Past
    /// `WIN_EVENTS_PER_DAY` of one kind on one day, an event is counted on
    /// the newest one kept instead.
    pub fn add_win_events(&self, events: &[LogEvent]) -> Result<Vec<LogEvent>> {
        // Immediate: a read that later writes can hit "database is locked"
        // at once when another connection wrote meanwhile; taking the write
        // lock first waits its turn instead.
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let mut new = Vec::new();
        // Kept so far per kind, thing and UTC day, counted once each.
        let mut kept: std::collections::HashMap<(String, String, String), i64> =
            std::collections::HashMap::new();
        for e in events {
            let day = e.at.format("%Y-%m-%d").to_string();
            let from = format!("{day}T00:00:00");
            let to = format!("{day}T23:59:59.999999999+99:99");
            let key = (e.kind.clone(), e.subject.clone(), day.clone());
            let same = match kept.get(&key) {
                Some(n) => *n,
                None => {
                    let n: i64 = tx.query_row(
                        "SELECT COUNT(*) FROM win_events WHERE kind = ?1 AND subject = ?2 AND at >= ?3 AND at <= ?4",
                        params![e.kind, e.subject, from, to],
                        |r| r.get(0),
                    )?;
                    kept.insert(key.clone(), n);
                    n
                }
            };
            if same >= WIN_EVENTS_PER_DAY {
                let known: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM win_events WHERE log = ?1 AND record = ?2 AND at = ?3",
                    params![e.log, e.record as i64, e.at.to_rfc3339()],
                    |r| r.get(0),
                )?;
                if known == 0 {
                    tx.execute(
                        "UPDATE win_events SET repeats = repeats + 1 WHERE id = (
                           SELECT id FROM win_events WHERE kind = ?1 AND subject = ?2 AND at >= ?3 AND at <= ?4
                           ORDER BY at DESC LIMIT 1)",
                        params![e.kind, e.subject, from, to],
                    )?;
                }
                continue;
            }
            let n = tx.execute(
                "INSERT OR IGNORE INTO win_events (log, record, at, provider, event_id, level, kind, subject, message, repeats)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    e.log,
                    e.record as i64,
                    e.at.to_rfc3339(),
                    e.provider,
                    e.id,
                    e.level,
                    e.kind,
                    e.subject,
                    e.message,
                    e.repeats
                ],
            )?;
            if n > 0 {
                *kept.entry(key).or_insert(0) += 1;
                new.push(e.clone());
            }
        }
        tx.commit()?;
        Ok(new)
    }

    /// Events from `since`, oldest first.
    pub fn win_events_since(&self, since: DateTime<Utc>) -> Result<Vec<LogEvent>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {WIN_COLUMNS} FROM win_events WHERE at >= ?1 ORDER BY at"
        ))?;
        let rows = st.query_map(params![since.to_rfc3339()], win_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The newest events of one kind about one thing, newest first.
    pub fn win_events_of(&self, kind: &str, subject: &str, limit: i64) -> Result<Vec<LogEvent>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {WIN_COLUMNS} FROM win_events WHERE kind = ?1 AND subject = ?2 ORDER BY at DESC LIMIT ?3"
        ))?;
        let rows = st.query_map(params![kind, subject, limit], win_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// How many events are kept, and the oldest.
    pub fn win_events_kept(&self) -> Result<(i64, Option<DateTime<Utc>>)> {
        let (n, oldest): (i64, Option<String>) =
            self.conn
                .query_row("SELECT COUNT(*), MIN(at) FROM win_events", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?;
        Ok((n, oldest.and_then(|s| parse_time(&s).ok())))
    }

    /// Drop events older than `KEEP_DAYS`.
    pub fn prune_win_events(&self) -> Result<usize> {
        let before = (Utc::now() - chrono::Duration::days(KEEP_DAYS)).to_rfc3339();
        Ok(self
            .conn
            .execute("DELETE FROM win_events WHERE at < ?1", params![before])?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(record: u64, at: &str) -> LogEvent {
        LogEvent {
            log: "Application".into(),
            record,
            at: at.parse().unwrap(),
            provider: ".NET Runtime".into(),
            id: 1023,
            level: 2,
            kind: "app_missing_parts".into(),
            subject: "x.exe".into(),
            message: "m".into(),
            repeats: 0,
        }
    }

    #[test]
    fn floods_are_folded_and_records_kept_once() {
        let store = Store::open_in_memory().unwrap();
        let list: Vec<LogEvent> = (1..=WIN_EVENTS_PER_DAY as u64 + 50)
            .map(|i| ev(i, "2026-12-18T01:00:00Z"))
            .collect();
        let new = store.add_win_events(&list).unwrap();
        assert_eq!(new.len(), WIN_EVENTS_PER_DAY as usize);
        // Read again: nothing new, and the fold isn't counted twice.
        assert!(store.add_win_events(&list[..10]).unwrap().is_empty());
        let kept = store
            .win_events_since("2026-12-01T00:00:00Z".parse().unwrap())
            .unwrap();
        assert_eq!(kept.len(), WIN_EVENTS_PER_DAY as usize);
        assert_eq!(
            kept.iter().map(LogEvent::count).sum::<u64>(),
            WIN_EVENTS_PER_DAY as u64 + 50
        );
        assert_eq!(
            store
                .win_events_of("app_missing_parts", "x.exe", 5)
                .unwrap()
                .len(),
            5
        );
    }
}
