//! What you use in the window, kept for later reviews of its layout: page
//! opens are in `page_use` (see `notices.rs`); everything else is here,
//! counted per day, kind, name and the place it came from.

use super::*;

/// Kinds of use: a card that came into view, a button or switch pressed,
/// seconds on a page, a Ctrl+K pick and a Ctrl+K search that found nothing.
pub const UI_USE_KINDS: [&str; 5] = ["seen", "pressed", "time", "jump", "missed"];
/// Where a use came from.
pub const UI_USE_SOURCES: [&str; 6] = ["window", "panel", "mini", "ctrlk", "tray", "home"];
/// Days kept.
pub const UI_USE_KEEP_DAYS: i64 = 365;

/// One use sent by the window or the tray.
#[derive(Debug, Clone, serde::Deserialize, Serialize)]
pub struct UiUse {
    pub kind: String,
    pub name: String,
    #[serde(default = "window_source")]
    pub source: String,
    #[serde(default = "one")]
    pub count: i64,
    #[serde(default)]
    pub secs: i64,
}

fn window_source() -> String {
    "window".into()
}

fn one() -> i64 {
    1
}

/// Totals of one kind, name and source over a span.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct UiUseTotal {
    pub kind: String,
    pub name: String,
    pub source: String,
    pub count: i64,
    pub secs: i64,
    /// Days it was used on.
    pub days: i64,
}

/// A name as kept: task numbers (`#421`) and runs of three or more digits
/// become `#`, small numbers such as "1 hour" stay, runs of spaces become
/// one, at most 80 characters. Empty when nothing is left worth keeping.
pub fn clean_use_name(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() && out.chars().count() < 80 {
        let c = chars[i];
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let after_hash = out.ends_with('#');
            if after_hash || i - start >= 3 {
                if !after_hash {
                    out.push('#');
                }
            } else {
                out.extend(&chars[start..i]);
            }
            continue;
        }
        if c.is_whitespace() || c.is_control() {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
        i += 1;
    }
    let out = out.trim().to_string();
    if !out.chars().any(char::is_alphabetic) {
        return String::new();
    }
    out
}

impl Store {
    /// Add uses to today's counts. Unknown kinds or sources, and names
    /// with nothing left after cleaning, are skipped; the count of uses
    /// kept is returned.
    pub fn count_ui_use(&self, uses: &[UiUse]) -> Result<usize> {
        let day = Utc::now().format("%Y-%m-%d").to_string();
        let mut kept = 0;
        for u in uses.iter().take(500) {
            let name = clean_use_name(&u.name);
            if name.is_empty()
                || !UI_USE_KINDS.contains(&u.kind.as_str())
                || !UI_USE_SOURCES.contains(&u.source.as_str())
            {
                continue;
            }
            let count = u.count.clamp(0, 1000);
            let secs = u.secs.clamp(0, 6 * 3600);
            if count == 0 && secs == 0 {
                continue;
            }
            self.conn.execute(
                "INSERT INTO ui_use (day, kind, name, source, count, secs) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(day, kind, name, source) DO UPDATE SET count = count + ?5, secs = secs + ?6",
                params![day, u.kind, name, u.source, count, secs],
            )?;
            kept += 1;
        }
        Ok(kept)
    }

    /// Totals since a day, most used first.
    pub fn ui_use_since(&self, since: DateTime<Utc>) -> Result<Vec<UiUseTotal>> {
        let day = since.format("%Y-%m-%d").to_string();
        let mut st = self.conn.prepare(
            "SELECT kind, name, source, SUM(count), SUM(secs), COUNT(DISTINCT day) FROM ui_use
             WHERE day >= ?1 GROUP BY kind, name, source ORDER BY 4 DESC, 5 DESC",
        )?;
        let rows = st.query_map(params![day], |r| {
            Ok(UiUseTotal {
                kind: r.get(0)?,
                name: r.get(1)?,
                source: r.get(2)?,
                count: r.get(3)?,
                secs: r.get(4)?,
                days: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Page opens since a day with the days each was opened on, most first.
    pub fn page_use_days_since(&self, since: DateTime<Utc>) -> Result<Vec<(String, i64, i64)>> {
        let day = since.format("%Y-%m-%d").to_string();
        let mut st = self.conn.prepare(
            "SELECT page, SUM(count), COUNT(DISTINCT day) FROM page_use WHERE day >= ?1
             GROUP BY page ORDER BY 2 DESC",
        )?;
        let rows = st.query_map(params![day], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The first day anything was counted, page opens included.
    pub fn ui_use_first_day(&self) -> Result<Option<String>> {
        Ok(self.conn.query_row(
            "SELECT MIN(d) FROM (SELECT MIN(day) AS d FROM page_use UNION ALL SELECT MIN(day) FROM ui_use)",
            [],
            |r| r.get(0),
        )?)
    }

    /// Forget uses older than `UI_USE_KEEP_DAYS`.
    pub fn prune_ui_use(&self) -> Result<usize> {
        let day = (Utc::now() - chrono::Duration::days(UI_USE_KEEP_DAYS))
            .format("%Y-%m-%d")
            .to_string();
        Ok(self
            .conn
            .execute("DELETE FROM ui_use WHERE day < ?1", params![day])?
            + self
                .conn
                .execute("DELETE FROM page_use WHERE day < ?1", params![day])?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(kind: &str, name: &str, source: &str) -> UiUse {
        UiUse {
            kind: kind.into(),
            name: name.into(),
            source: source.into(),
            count: 1,
            secs: 0,
        }
    }

    #[test]
    fn names_lose_numbers_and_spaces() {
        assert_eq!(clean_use_name("  Open   #421 task "), "Open # task");
        assert_eq!(
            clean_use_name("Pause everything for 1 hour"),
            "Pause everything for 1 hour"
        );
        assert_eq!(clean_use_name("Task 20261226 done"), "Task # done");
        assert_eq!(clean_use_name("123"), "");
        assert_eq!(clean_use_name(&"a".repeat(200)).len(), 80);
    }

    #[test]
    fn counts_add_up_and_bad_ones_are_skipped() {
        let store = Store::open_in_memory().unwrap();
        let kept = store
            .count_ui_use(&[
                u("pressed", "Live use › Pause everything", "window"),
                u("pressed", "Live use › Pause everything", "window"),
                u("pressed", "Live use › Pause everything", "panel"),
                u("seen", "Live use › Limits", "window"),
                u("bogus", "x", "window"),
                u("seen", "x", "nowhere"),
                u("seen", "42", "window"),
                UiUse {
                    kind: "time".into(),
                    name: "system".into(),
                    source: "window".into(),
                    count: 0,
                    secs: 90,
                },
            ])
            .unwrap();
        assert_eq!(kept, 5);
        let all = store
            .ui_use_since(Utc::now() - chrono::Duration::days(1))
            .unwrap();
        let p = all
            .iter()
            .find(|t| t.kind == "pressed" && t.source == "window")
            .unwrap();
        assert_eq!((p.count, p.days), (2, 1));
        let t = all.iter().find(|t| t.kind == "time").unwrap();
        assert_eq!((t.count, t.secs), (0, 90));
        store.count_page("system").unwrap();
        assert!(store.ui_use_first_day().unwrap().is_some());
        assert_eq!(
            store
                .page_use_days_since(Utc::now() - chrono::Duration::days(1))
                .unwrap()[0],
            ("system".into(), 1, 1)
        );
        assert_eq!(store.prune_ui_use().unwrap(), 0);
    }
}
