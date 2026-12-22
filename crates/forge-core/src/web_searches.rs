//! Web searches: every one is written down, repeats are answered from a
//! cache, and budgets stop a runaway.
//!
//! On 8 Dec 2026 Forge sent about 465 searches to Brave in one day, where
//! 0 to 50 is normal. Nearly all came from research pairs: each turn of a
//! pair searched afresh (6 a turn on average, 46 in one turn that never
//! finished), the other model's turns searched the same ground again in
//! other words, and a dozen pair questions ran that day. Only 2 searches
//! were word-for-word repeats, so a plain cache was not enough. Three
//! things now hold it in:
//!
//! - **A cache.** The same words (in any order, small words left out)
//!   within `cache_hours` get the stored results, from any task. Inside one
//!   question (a task with its steps or a pair with its turns), a search
//!   that shares most of its words with an earlier one gets that one's
//!   results back, with a note to use other words for something new.
//! - **Budgets.** At most `per_task` searches in one task (one pair turn is
//!   a task) and `per_question` in a question with all its steps and turns.
//!   Past them the model is told to work with what it found.
//! - **A daily limit** on paid Brave searches in any 24 hours. Past it,
//!   searches go to the free keyless search instead, so work goes on.
//!
//! The limits are set on Settings > Forge health > Web searches (settings key
//! `search_budget`); the counts show there and on each task.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::{Duration, Local, SecondsFormat, Utc};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::store::Store;

/// Settings key for [`Limits`].
pub const SETTING: &str = "search_budget";

/// Share of words two searches in one question must have in common to
/// count as the same search.
pub const SIMILAR: f64 = 0.75;

/// Stored results are dropped after this many days (the counts stay).
const KEEP_RESULTS_DAYS: i64 = 7;
/// Rows are forgotten after this many days.
const KEEP_DAYS: i64 = 180;

/// How many searches Forge may make. 0 means no limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    /// Most searches one task may make (one research pair turn is a task).
    pub per_task: u32,
    /// Most searches one question may make, with all its steps and turns.
    pub per_question: u32,
    /// Most paid (Brave) searches in any 24 hours; past it, the free
    /// keyless search is used.
    pub per_day: u32,
    /// How long a search's results are reused for the same words.
    pub cache_hours: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            per_task: 10,
            per_question: 30,
            per_day: 100,
            cache_hours: 24,
        }
    }
}

pub fn limits(store: &Store) -> Limits {
    store
        .get_setting(SETTING)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

pub fn set_limits(store: &Store, l: &Limits) -> Result<()> {
    store.set_setting(SETTING, &serde_json::to_value(l)?)
}

/// Where searches go, picked in the window (Settings › Tools inside tasks);
/// it wins over `[search] provider` in forge.toml.
pub const PROVIDER_SETTING: &str = "search_provider";

/// The search providers Forge knows: name, label, whether it is paid.
pub const PROVIDERS: &[(&str, &str, bool)] = &[
    ("brave", "Brave (your key)", true),
    ("browser", "Browser on this PC (DuckDuckGo, free)", false),
    ("duckduckgo", "DuckDuckGo (free)", false),
];

/// Where searches go: your pick in the window, else forge.toml's.
pub fn provider(store: &Store, config: &str) -> String {
    store
        .get_setting(PROVIDER_SETTING)
        .ok()
        .flatten()
        .and_then(|v| v.as_str().map(str::to_string))
        .filter(|p| PROVIDERS.iter().any(|(n, _, _)| n == p))
        .unwrap_or_else(|| config.to_string())
}

/// Pick where searches go; `None` goes back to forge.toml's.
pub fn set_provider(store: &Store, provider: Option<&str>) -> Result<()> {
    match provider {
        Some(p) => {
            if !PROVIDERS.iter().any(|(n, _, _)| *n == p) {
                anyhow::bail!("unknown search provider '{p}'; use brave, browser or duckduckgo");
            }
            store.set_setting(PROVIDER_SETTING, &serde_json::Value::String(p.into()))
        }
        None => store.set_setting(PROVIDER_SETTING, &serde_json::Value::Null),
    }
}

/// Small words left out when comparing searches.
const STOP: &[&str] = &[
    "a", "an", "the", "of", "in", "on", "for", "and", "or", "is", "are", "to", "vs", "with",
    "what", "which", "how", "why", "does", "do", "should", "be", "it", "its", "about", "at", "by",
    "from", "as", "&",
];

/// The words of a search, lower case, without small words.
pub fn words(query: &str) -> BTreeSet<String> {
    query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !STOP.contains(w))
        .map(str::to_string)
        .collect()
}

/// The words of a search in order, as the cache key.
pub fn key(query: &str) -> String {
    let w = words(query);
    if w.is_empty() {
        query.trim().to_lowercase()
    } else {
        w.into_iter().collect::<Vec<_>>().join(" ")
    }
}

/// Share of words two keys have in common (0 to 1).
pub fn overlap(a: &str, b: &str) -> f64 {
    let a: BTreeSet<&str> = a.split(' ').filter(|w| !w.is_empty()).collect();
    let b: BTreeSet<&str> = b.split(' ').filter(|w| !w.is_empty()).collect();
    let all = a.union(&b).count();
    if all == 0 {
        return 0.0;
    }
    a.intersection(&b).count() as f64 / all as f64
}

/// The top task of `task_id`: the pair, or the task a step belongs to.
pub fn question_of(store: &Store, task_id: i64) -> i64 {
    let mut id = task_id;
    for _ in 0..10 {
        match store.get_task(id) {
            Ok(Some(t)) => match t.parent_id {
                Some(p) if p != id => id = p,
                _ => break,
            },
            _ => break,
        }
    }
    id
}

/// What to do with a search before it is sent.
#[derive(Debug, Clone, PartialEq)]
pub enum Before {
    /// Send it to the search set in `[search]`.
    Send,
    /// Over the daily limit for paid searches: use the free search.
    Free { used: u32, limit: u32 },
    /// Answer with these stored results.
    Cached { text: String, minutes_ago: i64 },
    /// An earlier search in this question was nearly the same.
    Similar { text: String, earlier: String },
    /// Over a budget: tell the model why, send nothing.
    Refuse(String),
}

/// Searches one task makes, written to the database.
#[derive(Debug, Clone)]
pub struct Ledger {
    db: PathBuf,
    pub task_id: i64,
    /// The question: the pair or top task this task belongs to.
    pub question_id: i64,
    pub limits: Limits,
}

impl Ledger {
    /// A ledger for `task_id`, writing to the database `store` has open.
    /// None for a database kept in memory (tests).
    pub fn for_task(store: &Store, task_id: i64) -> Option<Self> {
        let db = store.conn.path().filter(|p| !p.is_empty())?;
        Some(Self {
            db: PathBuf::from(db),
            task_id,
            question_id: question_of(store, task_id),
            limits: limits(store),
        })
    }

    /// A ledger for searches that belong to no task (Noticed news).
    pub fn for_db(db: &Path, limits: Limits) -> Self {
        Self {
            db: db.to_path_buf(),
            task_id: 0,
            question_id: 0,
            limits,
        }
    }

    fn open(&self) -> Result<Store> {
        Store::open(&self.db)
    }

    /// Decide what to do with `query` for a search through `provider`.
    pub fn before(&self, query: &str, provider: &str) -> Result<Before> {
        before(&self.open()?, self, query, provider)
    }

    /// Write down a search and what came of it.
    pub fn record(&self, query: &str, provider: &str, outcome: &str, result: &str) {
        let r = self
            .open()
            .and_then(|s| record(&s, self, query, provider, outcome, result));
        if let Err(e) = r {
            crate::log_err!("could not write down a web search: {e:#}");
        }
    }

    /// May a search that belongs to no task go to Brave now (the daily
    /// limit)?
    pub fn paid_allowed(&self) -> bool {
        self.open()
            .map(|s| {
                self.limits.per_day == 0 || paid_last_day(&s).unwrap_or(0) < self.limits.per_day
            })
            .unwrap_or(true)
    }
}

fn since(hours: i64) -> String {
    (Utc::now() - Duration::hours(hours)).to_rfc3339_opts(SecondsFormat::Micros, true)
}

/// Searches really sent (any provider) by a task or a question.
fn sent_by(store: &Store, column: &str, id: i64) -> Result<u32> {
    let sql = format!("SELECT COUNT(*) FROM web_searches WHERE {column} = ?1 AND outcome = 'sent'");
    Ok(store.conn.query_row(&sql, params![id], |r| r.get(0))?)
}

/// Paid searches sent to Brave in the last 24 hours, Noticed news included.
pub fn paid_last_day(store: &Store) -> Result<u32> {
    Ok(store.conn.query_row(
        "SELECT COUNT(*) FROM web_searches
         WHERE at >= ?1 AND outcome = 'sent' AND provider IN ('brave', 'news')",
        params![since(24)],
        |r| r.get(0),
    )?)
}

pub fn before(store: &Store, l: &Ledger, query: &str, provider: &str) -> Result<Before> {
    let k = key(query);
    let lim = l.limits;
    // The same words, from any task, not long ago.
    if lim.cache_hours > 0 {
        let hit: Option<(String, String)> = store
            .conn
            .query_row(
                "SELECT result, at FROM web_searches
                 WHERE norm = ?1 AND outcome = 'sent' AND result != '' AND at >= ?2
                 ORDER BY id DESC LIMIT 1",
                params![k, since(lim.cache_hours as i64)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((text, at)) = hit {
            let minutes_ago = chrono::DateTime::parse_from_rfc3339(&at)
                .map(|t| (Utc::now() - t.with_timezone(&Utc)).num_minutes().max(0))
                .unwrap_or(0);
            return Ok(Before::Cached { text, minutes_ago });
        }
        // Nearly the same words, earlier in this question.
        if l.question_id > 0 {
            let mut stmt = store.conn.prepare(
                "SELECT norm, query, result FROM web_searches
                 WHERE question_id = ?1 AND outcome = 'sent' AND result != '' AND at >= ?2
                 ORDER BY id DESC LIMIT 200",
            )?;
            let rows =
                stmt.query_map(params![l.question_id, since(lim.cache_hours as i64)], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?;
            for row in rows {
                let (norm, earlier, text) = row?;
                if overlap(&k, &norm) >= SIMILAR {
                    return Ok(Before::Similar { text, earlier });
                }
            }
        }
    }
    if l.task_id > 0 && lim.per_task > 0 && sent_by(store, "task_id", l.task_id)? >= lim.per_task {
        return Ok(Before::Refuse(format!(
            "No search was made: this task has used its {} web searches (the most for one task, \
             set on Settings > Forge health > Web searches). Work with what the earlier searches found, read a \
             page from them with web_fetch, or say what is still unknown.",
            lim.per_task
        )));
    }
    if l.question_id > 0
        && lim.per_question > 0
        && sent_by(store, "question_id", l.question_id)? >= lim.per_question
    {
        return Ok(Before::Refuse(format!(
            "No search was made: this question has used its {} web searches across all its steps \
             and turns (set on Settings > Forge health > Web searches). Work with what has been found so far, \
             read a page from it with web_fetch, or say what is still unknown.",
            lim.per_question
        )));
    }
    if provider == "brave" && lim.per_day > 0 {
        let used = paid_last_day(store)?;
        if used >= lim.per_day {
            return Ok(Before::Free {
                used,
                limit: lim.per_day,
            });
        }
    }
    Ok(Before::Send)
}

pub fn record(
    store: &Store,
    l: &Ledger,
    query: &str,
    provider: &str,
    outcome: &str,
    result: &str,
) -> Result<()> {
    let id = |v: i64| (v > 0).then_some(v);
    store.conn.execute(
        "INSERT INTO web_searches (at, task_id, question_id, query, norm, provider, outcome, result)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            Utc::now().to_rfc3339_opts(SecondsFormat::Micros, true),
            id(l.task_id),
            id(l.question_id),
            query,
            key(query),
            provider,
            outcome,
            // Only real results are kept for the cache.
            if outcome == "sent" { result } else { "" },
        ],
    )?;
    Ok(())
}

/// Drop old stored results and old rows. Run once a day.
pub fn prune(store: &Store) -> Result<()> {
    store.conn.execute(
        "UPDATE web_searches SET result = '' WHERE at < ?1 AND result != ''",
        params![since(KEEP_RESULTS_DAYS * 24)],
    )?;
    store.conn.execute(
        "DELETE FROM web_searches WHERE at < ?1",
        params![since(KEEP_DAYS * 24)],
    )?;
    Ok(())
}

/// A task's searches, for its page.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TaskCount {
    /// Searches really sent.
    pub sent: u32,
    /// Answered from the cache, or as a near repeat.
    pub cached: u32,
    /// Stopped by a budget.
    pub refused: u32,
    /// The task's own budget, 0 for none.
    pub per_task: u32,
}

pub fn task_count(store: &Store, task_id: i64) -> Result<TaskCount> {
    count_by(store, "task_id", task_id, limits(store).per_task)
}

/// A question's searches with all its steps and turns, against
/// `per_question` (in `per_task`).
pub fn question_count(store: &Store, question_id: i64) -> Result<TaskCount> {
    count_by(
        store,
        "question_id",
        question_id,
        limits(store).per_question,
    )
}

fn count_by(store: &Store, column: &str, id: i64, limit: u32) -> Result<TaskCount> {
    let mut c = TaskCount {
        per_task: limit,
        ..Default::default()
    };
    let mut stmt = store.conn.prepare(&format!(
        "SELECT outcome, COUNT(*) FROM web_searches WHERE {column} = ?1 GROUP BY outcome"
    ))?;
    for row in stmt.query_map(params![id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?))
    })? {
        let (o, n) = row?;
        match o.as_str() {
            "sent" => c.sent += n,
            "cached" | "similar" => c.cached += n,
            "refused" => c.refused += n,
            _ => {}
        }
    }
    Ok(c)
}

/// One day of searches.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Day {
    /// Local date, YYYY-MM-DD.
    pub day: String,
    /// Sent to Brave (task searches and Noticed news).
    pub paid: u32,
    /// Sent to the free keyless search.
    pub free: u32,
    pub cached: u32,
    pub refused: u32,
}

/// The tasks that searched most.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TopQuestion {
    pub task_id: i64,
    pub title: String,
    pub sent: u32,
    pub cached: u32,
    pub refused: u32,
}

/// Everything Settings > Forge health > Web searches shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub limits: Limits,
    /// Paid searches in the last 24 hours, against `per_day`.
    pub paid_last_day: u32,
    /// The last 14 days, oldest first.
    pub days: Vec<Day>,
    /// The questions that searched most in the last 24 hours.
    pub top_last_day: Vec<TopQuestion>,
}

pub fn summary(store: &Store) -> Result<Summary> {
    let limits = limits(store);
    let mut days: Vec<Day> = (0..14)
        .rev()
        .map(|d| Day {
            day: (Local::now() - Duration::days(d))
                .format("%Y-%m-%d")
                .to_string(),
            ..Default::default()
        })
        .collect();
    let mut stmt = store
        .conn
        .prepare("SELECT at, provider, outcome FROM web_searches WHERE at >= ?1")?;
    for row in stmt.query_map(params![since(15 * 24)], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })? {
        let (at, provider, outcome) = row?;
        let Ok(t) = chrono::DateTime::parse_from_rfc3339(&at) else {
            continue;
        };
        let day = t.with_timezone(&Local).format("%Y-%m-%d").to_string();
        let Some(d) = days.iter_mut().find(|d| d.day == day) else {
            continue;
        };
        match (outcome.as_str(), provider.as_str()) {
            ("sent", "brave" | "news") => d.paid += 1,
            ("sent", _) => d.free += 1,
            ("cached" | "similar", _) => d.cached += 1,
            ("refused", _) => d.refused += 1,
            _ => {}
        }
    }
    let mut stmt = store.conn.prepare(
        "SELECT w.question_id, COALESCE(t.title, ''),
                SUM(w.outcome = 'sent'), SUM(w.outcome IN ('cached', 'similar')),
                SUM(w.outcome = 'refused')
         FROM web_searches w LEFT JOIN tasks t ON t.id = w.question_id
         WHERE w.at >= ?1 AND w.question_id IS NOT NULL
         GROUP BY w.question_id ORDER BY 3 DESC, 4 DESC LIMIT 8",
    )?;
    let top_last_day = stmt
        .query_map(params![since(24)], |r| {
            Ok(TopQuestion {
                task_id: r.get(0)?,
                title: r.get(1)?,
                sent: r.get(2)?,
                cached: r.get(3)?,
                refused: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Summary {
        limits,
        paid_last_day: paid_last_day(store)?,
        days,
        top_last_day,
    })
}

/// Searches in one time slot of a chart.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Slot {
    pub paid: u32,
    pub free: u32,
    pub cached: u32,
    pub refused: u32,
}

/// Searches from `since` to `until` in slots of `step_s` seconds, oldest
/// first, for This PC's Recent use and Over time charts.
pub fn slots(
    store: &Store,
    since: chrono::DateTime<Utc>,
    until: chrono::DateTime<Utc>,
    step_s: i64,
) -> Result<Vec<Slot>> {
    let step_s = step_s.max(1);
    let since = chrono::Timelike::with_nanosecond(&since, since.timestamp_subsec_micros() * 1000)
        .unwrap_or(since);
    let n = ((until - since).num_seconds().max(0) + step_s - 1) / step_s;
    let mut out = vec![Slot::default(); n.clamp(0, 10_000) as usize];
    let mut stmt = store
        .conn
        .prepare("SELECT at, provider, outcome FROM web_searches WHERE at >= ?1 AND at <= ?2")?;
    for row in stmt.query_map(
        params![
            since.to_rfc3339_opts(SecondsFormat::Micros, true),
            until.to_rfc3339_opts(SecondsFormat::Micros, true)
        ],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        },
    )? {
        let (at, provider, outcome) = row?;
        let Ok(t) = chrono::DateTime::parse_from_rfc3339(&at) else {
            continue;
        };
        let i = (t.with_timezone(&Utc) - since).num_seconds() / step_s;
        let Some(s) = usize::try_from(i).ok().and_then(|i| out.get_mut(i)) else {
            continue;
        };
        match (outcome.as_str(), provider.as_str()) {
            ("sent", "brave" | "news") => s.paid += 1,
            ("sent", _) => s.free += 1,
            ("cached" | "similar", _) => s.cached += 1,
            ("refused", _) => s.refused += 1,
            _ => {}
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store in a file (the ledger opens it again by its path).
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_store() -> (Temp, Store) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "forge-searches-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let store = Store::open(&dir.join("forge.db")).unwrap();
        (Temp(dir), store)
    }

    fn ledger(store: &Store, task: i64, question: i64, limits: Limits) -> Ledger {
        Ledger {
            db: PathBuf::from(store.conn.path().unwrap()),
            task_id: task,
            question_id: question,
            limits,
        }
    }

    #[test]
    fn keys_ignore_order_case_and_small_words() {
        assert_eq!(key("Is FPH a good Investment?"), key("investment good FPH"));
        assert_ne!(key("FPH share price"), key("FPH dividend"));
        assert!(
            overlap(
                &key("Fisher Paykel FPH NZX share price 2026"),
                &key("FPH NZX share price 2026 Fisher Paykel today")
            ) >= SIMILAR
        );
        assert!(
            overlap(
                &key("FPH share price"),
                &key("Fisher Paykel revenue outlook")
            ) < SIMILAR
        );
    }

    #[test]
    fn repeats_come_from_the_cache_and_near_repeats_within_a_question() {
        let (_d, store) = temp_store();
        let a = ledger(&store, 11, 10, Limits::default());
        assert_eq!(
            before(&store, &a, "FPH share price NZX 2026", "brave").unwrap(),
            Before::Send
        );
        record(
            &store,
            &a,
            "FPH share price NZX 2026",
            "brave",
            "sent",
            "results 1",
        )
        .unwrap();
        // Same words, another task in another question: the cache.
        let other = ledger(&store, 20, 20, Limits::default());
        match before(&store, &other, "nzx fph 2026 share price", "brave").unwrap() {
            Before::Cached { text, .. } => assert_eq!(text, "results 1"),
            b => panic!("{b:?}"),
        }
        // Nearly the same, the other turn of the same pair: the earlier results.
        let b = ledger(&store, 12, 10, Limits::default());
        match before(&store, &b, "FPH share price NZX 2026 today", "brave").unwrap() {
            Before::Similar { text, earlier } => {
                assert_eq!(text, "results 1");
                assert_eq!(earlier, "FPH share price NZX 2026");
            }
            x => panic!("{x:?}"),
        }
        // ...but not from another question.
        assert_eq!(
            before(&store, &other, "FPH share price NZX 2026 today", "brave").unwrap(),
            Before::Send
        );
    }

    #[test]
    fn budgets_stop_a_task_a_question_and_a_day() {
        let (_d, store) = temp_store();
        let lim = Limits {
            per_task: 2,
            per_question: 3,
            per_day: 4,
            cache_hours: 24,
        };
        let t1 = ledger(&store, 11, 10, lim);
        record(&store, &t1, "one", "brave", "sent", "r").unwrap();
        record(&store, &t1, "two", "brave", "sent", "r").unwrap();
        assert!(
            matches!(before(&store, &t1, "three", "brave").unwrap(), Before::Refuse(m) if m.contains("this task"))
        );
        // A refused or cached search does not count.
        record(&store, &t1, "three", "brave", "refused", "").unwrap();
        let t2 = ledger(&store, 12, 10, lim);
        assert_eq!(before(&store, &t2, "four", "brave").unwrap(), Before::Send);
        record(&store, &t2, "four", "brave", "sent", "r").unwrap();
        assert!(
            matches!(before(&store, &t2, "five", "brave").unwrap(), Before::Refuse(m) if m.contains("this question"))
        );
        // Another question: only the daily limit is left, and the news counts.
        let other = ledger(&store, 30, 30, lim);
        record(
            &store,
            &Ledger::for_db(Path::new(store.conn.path().unwrap()), lim),
            "news topic",
            "news",
            "sent",
            "",
        )
        .unwrap();
        assert_eq!(
            before(&store, &other, "six", "brave").unwrap(),
            Before::Free { used: 4, limit: 4 }
        );
        // The free search is not held to the daily limit.
        assert_eq!(
            before(&store, &other, "six", "duckduckgo").unwrap(),
            Before::Send
        );
        // 0 means no limit.
        let open = ledger(
            &store,
            11,
            10,
            Limits {
                per_task: 0,
                per_question: 0,
                per_day: 0,
                cache_hours: 0,
            },
        );
        assert_eq!(before(&store, &open, "one", "brave").unwrap(), Before::Send);

        let c = task_count(&store, 11).unwrap();
        assert_eq!((c.sent, c.cached, c.refused, c.per_task), (2, 0, 1, 10));
        let q = question_count(&store, 10).unwrap();
        assert_eq!((q.sent, q.per_task), (3, 30));
        let s = summary(&store).unwrap();
        assert_eq!(s.paid_last_day, 4);
        let today = s.days.last().unwrap();
        assert_eq!((today.paid, today.refused), (4, 1));
        assert_eq!(s.top_last_day[0].task_id, 10);
        assert_eq!(s.top_last_day[0].sent, 3);
        let now = Utc::now();
        let sl = slots(
            &store,
            now - Duration::minutes(10),
            now + Duration::seconds(1),
            60,
        )
        .unwrap();
        assert_eq!(sl.len(), 11);
        let last = sl.iter().rev().find(|x| x.paid > 0).unwrap();
        assert_eq!((last.paid, last.refused), (4, 1));
    }

    #[test]
    fn questions_are_the_top_task() {
        let (_d, store) = temp_store();
        let new = |title: &str| {
            store
                .add_task(&crate::store::NewTask {
                    project: "p".into(),
                    title: title.into(),
                    spec: "q".into(),
                    ..Default::default()
                })
                .unwrap()
                .id
        };
        let parent = new("pair");
        let turn = new("[pair A1] q");
        store.set_parent(turn, parent).unwrap();
        assert_eq!(question_of(&store, turn), parent);
        assert_eq!(question_of(&store, parent), parent);
        let l = Ledger::for_task(&store, turn).unwrap();
        assert_eq!(l.question_id, parent);
        assert_eq!(l.limits, Limits::default());
        set_limits(
            &store,
            &Limits {
                per_task: 5,
                ..Limits::default()
            },
        )
        .unwrap();
        assert_eq!(limits(&store).per_task, 5);
        assert!(Ledger::for_task(&Store::open_in_memory().unwrap(), 1).is_none());
    }
}
