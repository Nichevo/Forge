//! What is usual for each program, and what stands out now: plain rules
//! against each program's own last 30 days, no model.
//!
//! Every reading is added up by program and by hour (`program_hours`), and
//! once a minute the busiest few are kept (`program_minutes`), so a spike
//! on the charts can name its programs later. A program needs [`MIN_HOURS`]
//! hours on [`MIN_DAYS`] days before anything is called unusual for it.

use std::collections::{BTreeMap, HashMap, VecDeque};

use anyhow::Result;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::{App, Owner, Proc};
use crate::store::Store;

pub const KEEP_DAYS: i64 = 30;
pub const MIN_HOURS: usize = 20;
pub const MIN_DAYS: usize = 4;
/// Programs named for each minute.
const TOP: usize = 12;
/// One point of the small graphs covers this long; this many are kept.
const POINT_SECS: i64 = 10;
const POINTS: usize = 60;
/// Something has to stand out for this many points (3 minutes).
const STANDS_OUT: usize = 18;

/// What is measured for a program.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Amount {
    /// 0 to 100.
    pub cpu: f64,
    pub ram_mb: f64,
    pub disk_kb_s: f64,
    /// 0 to 100.
    pub gpu: f64,
}

impl Amount {
    pub fn of(a: &App) -> Self {
        Self {
            cpu: f64::from(a.cpu_percent),
            ram_mb: a.ram_mb as f64,
            disk_kb_s: a.disk_kb_s,
            gpu: f64::from(a.gpu_percent.unwrap_or(0.0)),
        }
    }

    fn with(self, o: Self, f: impl Fn(f64, f64) -> f64) -> Self {
        Self {
            cpu: f(self.cpu, o.cpu),
            ram_mb: f(self.ram_mb, o.ram_mb),
            disk_kb_s: f(self.disk_kb_s, o.disk_kb_s),
            gpu: f(self.gpu, o.gpu),
        }
    }

    fn divided(self, n: f64) -> Self {
        self.with(self, |a, _| a / n.max(1.0))
    }
}

/// Readings added up: their sum, the highest of each, and how many.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sum {
    pub n: i64,
    pub sum: Amount,
    pub max: Amount,
}

impl Sum {
    fn add(&mut self, a: Amount) {
        self.n += 1;
        self.sum = self.sum.with(a, |x, y| x + y);
        self.max = self.max.with(a, f64::max);
    }

    pub fn avg(&self) -> Amount {
        self.sum.divided(self.n as f64)
    }
}

/// A program's hours, oldest first.
pub type Hours = Vec<(DateTime<Utc>, Sum)>;

/// The low and high ends of what a program usually does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Usual {
    pub low: Amount,
    pub high: Amount,
    pub hours: usize,
    pub days: usize,
}

impl Usual {
    /// Enough has been seen to call something unusual.
    pub fn known(&self) -> bool {
        self.hours >= MIN_HOURS && self.days >= MIN_DAYS
    }
}

fn nth(mut v: Vec<f64>, part: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    v[((v.len() - 1) as f64 * part).round() as usize]
}

/// The usual range from a program's hours: from what nine hours in ten
/// average at least, to what nineteen in twenty never go above.
pub fn usual(hours: &[(DateTime<Utc>, Sum)]) -> Usual {
    let col = |f: &dyn Fn(&Sum) -> f64, part| nth(hours.iter().map(|(_, s)| f(s)).collect(), part);
    let low = |f: fn(&Amount) -> f64| col(&|s| f(&s.avg()), 0.1);
    let high = |f: fn(&Amount) -> f64| col(&|s| f(&s.max), 0.95);
    let days: std::collections::BTreeSet<_> = hours
        .iter()
        .map(|(at, _)| at.with_timezone(&chrono::Local).date_naive())
        .collect();
    Usual {
        low: Amount {
            cpu: low(|a| a.cpu),
            ram_mb: low(|a| a.ram_mb),
            disk_kb_s: low(|a| a.disk_kb_s),
            gpu: low(|a| a.gpu),
        },
        high: Amount {
            cpu: high(|a| a.cpu),
            ram_mb: high(|a| a.ram_mb),
            disk_kb_s: high(|a| a.disk_kb_s),
            gpu: high(|a| a.gpu),
        },
        hours: hours.len(),
        days: days.len(),
    }
}

/// Something worth a look about a program.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    /// `not_responding`, `leak`, `unusual` or `new`.
    pub kind: String,
    /// A word or two, beside the name.
    pub short: String,
    pub words: String,
}

fn mark(kind: &str, short: &str, words: String) -> Mark {
    Mark {
        kind: kind.into(),
        short: short.into(),
        words,
    }
}

/// How far above its usual a program has to be: half again as much, and by
/// at least this.
const STEP: Amount = Amount {
    cpu: 8.0,
    ram_mb: 700.0,
    disk_kb_s: 20.0 * 1024.0,
    gpu: 20.0,
};

fn size(mb: f64) -> String {
    crate::resources::fmt_mb(mb.max(0.0) as u64)
}

/// What is unusual in the last minutes (`now`, their average) against a
/// program's own range.
pub fn unusual(now: Amount, u: &Usual) -> Vec<Mark> {
    if !u.known() {
        return Vec::new();
    }
    let over = |now: f64, high: f64, step: f64| now > high * 1.5 && now > high + step;
    let mut out = Vec::new();
    if over(now.cpu, u.high.cpu, STEP.cpu) {
        out.push(mark(
            "unusual",
            "CPU high",
            format!(
                "Using {:.0}% of the CPU for the last 3 minutes. It usually stays under {:.0}%.",
                now.cpu, u.high.cpu
            ),
        ));
    }
    if over(now.gpu, u.high.gpu, STEP.gpu) {
        out.push(mark(
            "unusual",
            "GPU high",
            format!(
                "Using {:.0}% of the graphics card for the last 3 minutes. It usually stays under {:.0}%.",
                now.gpu, u.high.gpu
            ),
        ));
    }
    if over(now.ram_mb, u.high.ram_mb, STEP.ram_mb) {
        out.push(mark(
            "unusual",
            "RAM high",
            format!(
                "Holding {} of RAM. It usually stays under {}.",
                size(now.ram_mb),
                size(u.high.ram_mb)
            ),
        ));
    }
    if over(now.disk_kb_s, u.high.disk_kb_s, STEP.disk_kb_s) {
        out.push(mark(
            "unusual",
            "Disk high",
            format!(
                "Reading and writing {}/s for the last 3 minutes. It usually stays under {}/s.",
                size(now.disk_kb_s / 1024.0),
                size(u.high.disk_kb_s / 1024.0)
            ),
        ));
    }
    out
}

/// How often a process's memory and handles are noted for leaks, and how
/// many notes are kept and needed.
const LEAK_EVERY: i64 = 30;
const LEAK_KEPT: usize = 20;
const LEAK_LEAST: usize = 15;
const LEAK_MB: u64 = 200;
const LEAK_HANDLES: u64 = 2000;

/// Whether these only ever go up: in each third the lowest is above the
/// highest of the third before. One big file opened once doesn't count,
/// nor does memory that comes down again.
fn climbs(v: &[u64], least: u64) -> Option<(u64, u64)> {
    let third = v.len() / 3;
    if third == 0 {
        return None;
    }
    let (a, b, c) = (&v[..third], &v[third..2 * third], &v[2 * third..]);
    let low = |p: &[u64]| p.iter().copied().min().unwrap_or(0);
    let high = |p: &[u64]| p.iter().copied().max().unwrap_or(0);
    let (from, to) = (v[0], v[v.len() - 1]);
    (high(a) < low(b) && high(b) < low(c) && to >= from + least && to * 10 >= from * 13)
        .then_some((from, to))
}

/// A process's notes: RAM in MB and handles.
#[derive(Default)]
struct Notes(VecDeque<(u64, u64)>);

impl Notes {
    fn leak(&self) -> Option<Mark> {
        if self.0.len() < LEAK_LEAST {
            return None;
        }
        let minutes = (self.0.len() as i64 - 1) * LEAK_EVERY / 60;
        let ram: Vec<u64> = self.0.iter().map(|x| x.0).collect();
        let handles: Vec<u64> = self.0.iter().map(|x| x.1).collect();
        if let Some((from, to)) = climbs(&ram, LEAK_MB) {
            return Some(mark(
                "leak",
                "RAM climbing",
                format!(
                    "Its RAM has only gone up: from {} to {} in {minutes} minutes. It may be leaking.",
                    size(from as f64),
                    size(to as f64)
                ),
            ));
        }
        climbs(&handles, LEAK_HANDLES).map(|(from, to)| {
            mark(
                "leak",
                "Handles climbing",
                format!(
                    "It keeps opening things without closing them: from {from} to {to} handles in {minutes} minutes. It may be leaking."
                ),
            )
        })
    }
}

/// The last ten minutes of a program, a point every ten seconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Graph {
    pub cpu: Vec<f32>,
    pub ram_mb: Vec<f32>,
    pub disk_kb_s: Vec<f32>,
    pub gpu: Vec<f32>,
}

/// A program in a kept minute.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Busy {
    pub app: String,
    #[serde(flatten)]
    pub used: Amount,
    #[serde(default)]
    pub vram_mb: u64,
}

/// What the service keeps about programs between readings.
#[derive(Default)]
pub struct Tracker {
    pub at: Option<DateTime<Utc>>,
    pub procs: Vec<Proc>,
    pub apps: Vec<App>,
    hung: std::collections::HashSet<u32>,
    point: HashMap<String, Sum>,
    point_at: Option<DateTime<Utc>>,
    graphs: HashMap<String, VecDeque<Amount>>,
    /// Added up since the last write, by the hour they fell in.
    hours: BTreeMap<String, HashMap<String, Sum>>,
    minute: HashMap<String, (Sum, u64)>,
    minute_at: Option<DateTime<Utc>>,
    written_at: Option<DateTime<Utc>>,
    notes: HashMap<(u32, u64), Notes>,
    noted_at: Option<DateTime<Utc>>,
    pub usual: HashMap<String, Usual>,
    usual_at: Option<DateTime<Utc>>,
    /// When each program was first seen, and since when Forge has looked.
    first_seen: HashMap<String, DateTime<Utc>>,
    since: Option<DateTime<Utc>>,
}

fn hour_of(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:00:00Z").to_string()
}

fn stamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn due(last: Option<DateTime<Utc>>, now: DateTime<Utc>, secs: i64) -> bool {
    // A clock put back counts as due, rather than waiting for it.
    last.is_none_or(|l| now - l >= Duration::seconds(secs) || now < l)
}

impl Tracker {
    /// Take in a reading of every program.
    pub fn note(&mut self, now: DateTime<Utc>, procs: Vec<Proc>, windows: &super::Windows) {
        self.apps = super::apps(&procs, windows);
        self.procs = procs;
        self.hung = windows.hung.clone();
        self.at = Some(now);
        let hour = self.hours.entry(hour_of(now)).or_default();
        for a in &self.apps {
            let used = Amount::of(a);
            hour.entry(a.key.clone()).or_default().add(used);
            self.point.entry(a.key.clone()).or_default().add(used);
            let m = self.minute.entry(a.key.clone()).or_default();
            m.0.add(used);
            m.1 = m.1.max(a.vram_mb.unwrap_or(0));
        }
        self.point_at.get_or_insert(now);
        self.minute_at.get_or_insert(now);
        if due(self.point_at, now, POINT_SECS) {
            self.point_at = Some(now);
            let point = std::mem::take(&mut self.point);
            // A program that closed loses its graph.
            self.graphs.retain(|k, _| point.contains_key(k));
            for (k, s) in point {
                let g = self.graphs.entry(k).or_default();
                g.push_back(s.avg());
                while g.len() > POINTS {
                    g.pop_front();
                }
            }
        }
        if due(self.noted_at, now, LEAK_EVERY) {
            self.noted_at = Some(now);
            let mut before = std::mem::take(&mut self.notes);
            for p in self.procs.iter().filter(|p| p.owner != Owner::ModelServer) {
                let id = (p.pid, p.started);
                let mut n = before.remove(&id).unwrap_or_default();
                n.0.push_back((p.ram_mb, u64::from(p.handles)));
                while n.0.len() > LEAK_KEPT {
                    n.0.pop_front();
                }
                self.notes.insert(id, n);
            }
        }
    }

    /// Write what is due: the minute's busiest every minute, the hours
    /// every five, and work out the usual ranges afresh every hour.
    pub fn save(&mut self, store: &Store, now: DateTime<Utc>) -> Result<()> {
        if due(self.minute_at, now, 60) {
            self.minute_at = Some(now);
            let mut top: Vec<Busy> = std::mem::take(&mut self.minute)
                .into_iter()
                .map(|(app, (s, vram_mb))| Busy {
                    app,
                    used: s.avg(),
                    vram_mb,
                })
                .collect();
            top.sort_by(|a, b| weight(b).total_cmp(&weight(a)));
            top.truncate(TOP);
            store.add_program_minute(now, &top)?;
        }
        if due(self.written_at, now, 300) {
            // The first round only learns what is there.
            let first = self.written_at.is_none();
            self.written_at = Some(now);
            let hours = std::mem::take(&mut self.hours);
            store.add_program_hours(&hours)?;
            store.see_programs(now, &self.apps, &self.procs)?;
            if first || due(self.usual_at, now, 3600) {
                self.usual_at = Some(now);
                store.prune_programs(now)?;
                let since = now - Duration::days(KEEP_DAYS);
                self.usual = store
                    .program_hours(None, since)?
                    .into_iter()
                    .map(|(k, v)| (k, usual(&v)))
                    .collect();
            }
            self.first_seen = store.programs_seen()?;
            self.since = self.first_seen.values().min().copied();
        }
        Ok(())
    }

    /// Write what has not been written yet, as Forge stops.
    pub fn flush(&mut self, store: &Store) -> Result<()> {
        store.add_program_hours(&std::mem::take(&mut self.hours))
    }

    pub fn graph(&self, key: &str) -> Graph {
        let mut g = Graph::default();
        for p in self.graphs.get(key).into_iter().flatten() {
            g.cpu.push(p.cpu as f32);
            g.ram_mb.push(p.ram_mb as f32);
            g.disk_kb_s.push(p.disk_kb_s as f32);
            g.gpu.push(p.gpu as f32);
        }
        g
    }

    /// What stands out about a program now, worst first.
    pub fn marks(&self, a: &App) -> Vec<Mark> {
        let mut out = Vec::new();
        let mine: Vec<&Proc> = self
            .procs
            .iter()
            .filter(|p| super::key_of(p) == a.key)
            .collect();
        if mine.iter().any(|p| self.hung.contains(&p.pid)) {
            out.push(mark(
                "not_responding",
                "Not responding",
                "One of its windows has stopped answering. It may come back by itself; if not, end it.".into(),
            ));
        }
        out.extend(
            mine.iter()
                .find_map(|p| self.notes.get(&(p.pid, p.started)).and_then(Notes::leak)),
        );
        if let (Some(g), Some(u)) = (self.graphs.get(&a.key), self.usual.get(&a.key)) {
            if g.len() >= STANDS_OUT {
                let mut s = Sum::default();
                g.iter().rev().take(STANDS_OUT).for_each(|p| s.add(*p));
                // The model server and Forge are busy when you ask them to
                // be; that is no surprise.
                if a.owner == Owner::Other {
                    out.extend(unusual(s.avg(), u));
                }
            }
        }
        if let (Some(first), Some(since), Some(now)) =
            (self.first_seen.get(&a.key), self.since, self.at)
        {
            if now - *first < Duration::hours(24) && *first - since > Duration::days(3) {
                out.push(mark(
                    "new",
                    "New",
                    "First seen on this PC in the last 24 hours.".into(),
                ));
            }
        }
        out
    }

    /// Days Forge has watched programs for, 0 to 30.
    pub fn days_watched(&self, now: DateTime<Utc>) -> i64 {
        self.since
            .map_or(0, |s| (now - s).num_days().clamp(0, KEEP_DAYS))
    }
}

fn weight(b: &Busy) -> f64 {
    b.used.cpu * 100.0
        + b.used.gpu * 50.0
        + b.used.disk_kb_s / 100.0
        + b.used.ram_mb / 100.0
        + b.vram_mb as f64 / 10.0
}

impl Store {
    /// Add readings to the hours they fell in.
    pub fn add_program_hours(&self, hours: &BTreeMap<String, HashMap<String, Sum>>) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut st = tx.prepare(
                "INSERT INTO program_hours (hour, app, n, cpu, cpu_max, ram, ram_max, disk, disk_max, gpu, gpu_max)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT (app, hour) DO UPDATE SET n = n + excluded.n,
                   cpu = cpu + excluded.cpu, cpu_max = max(cpu_max, excluded.cpu_max),
                   ram = ram + excluded.ram, ram_max = max(ram_max, excluded.ram_max),
                   disk = disk + excluded.disk, disk_max = max(disk_max, excluded.disk_max),
                   gpu = gpu + excluded.gpu, gpu_max = max(gpu_max, excluded.gpu_max)",
            )?;
            for (hour, apps) in hours {
                for (app, s) in apps {
                    st.execute(params![
                        hour,
                        app,
                        s.n,
                        s.sum.cpu,
                        s.max.cpu,
                        s.sum.ram_mb,
                        s.max.ram_mb,
                        s.sum.disk_kb_s,
                        s.max.disk_kb_s,
                        s.sum.gpu,
                        s.max.gpu
                    ])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The hours kept since a time, by program, oldest first.
    pub fn program_hours(
        &self,
        app: Option<&str>,
        since: DateTime<Utc>,
    ) -> Result<HashMap<String, Hours>> {
        let mut st = self.conn.prepare(
            "SELECT app, hour, n, cpu, cpu_max, ram, ram_max, disk, disk_max, gpu, gpu_max
             FROM program_hours WHERE hour >= ?1 AND (?2 IS NULL OR app = ?2) ORDER BY app, hour",
        )?;
        let rows = st.query_map(params![hour_of(since), app], |r| {
            let hour: String = r.get(1)?;
            Ok((
                r.get::<_, String>(0)?,
                hour,
                Sum {
                    n: r.get(2)?,
                    sum: Amount {
                        cpu: r.get(3)?,
                        ram_mb: r.get(5)?,
                        disk_kb_s: r.get(7)?,
                        gpu: r.get(9)?,
                    },
                    max: Amount {
                        cpu: r.get(4)?,
                        ram_mb: r.get(6)?,
                        disk_kb_s: r.get(8)?,
                        gpu: r.get(10)?,
                    },
                },
            ))
        })?;
        let mut out: HashMap<String, Hours> = HashMap::new();
        for row in rows {
            let (app, hour, s) = row?;
            if let Ok(at) = DateTime::parse_from_rfc3339(&hour) {
                out.entry(app)
                    .or_default()
                    .push((at.with_timezone(&Utc), s));
            }
        }
        Ok(out)
    }

    fn see_programs(&self, now: DateTime<Utc>, apps: &[App], procs: &[Proc]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for a in apps {
            let path = procs
                .iter()
                .find(|p| super::key_of(p) == a.key && !p.path.is_empty())
                .map_or("", |p| p.path.as_str());
            tx.execute(
                "INSERT INTO program_seen (app, name, path, first_seen, last_seen) VALUES (?1, ?2, ?3, ?4, ?4)
                 ON CONFLICT (app) DO UPDATE SET name = excluded.name, last_seen = excluded.last_seen,
                   path = CASE excluded.path WHEN '' THEN path ELSE excluded.path END",
                params![a.key, a.title.as_ref().unwrap_or(&a.name), path, stamp(now)],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    fn programs_seen(&self) -> Result<HashMap<String, DateTime<Utc>>> {
        let mut st = self
            .conn
            .prepare("SELECT app, first_seen FROM program_seen")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = HashMap::new();
        for row in rows {
            let (app, at) = row?;
            if let Ok(at) = DateTime::parse_from_rfc3339(&at) {
                out.insert(app, at.with_timezone(&Utc));
            }
        }
        Ok(out)
    }

    /// The name shown for each program seen so far.
    pub fn program_names(&self) -> Result<HashMap<String, String>> {
        let mut st = self.conn.prepare("SELECT app, name FROM program_seen")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn add_program_minute(&self, at: DateTime<Utc>, top: &[Busy]) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO program_minutes (at, top) VALUES (?1, ?2)",
            params![stamp(at), serde_json::to_string(top)?],
        )?;
        Ok(())
    }

    /// The busiest programs at a moment: the kept minute closest to it
    /// within `within`, and when that was.
    pub fn busy_at(
        &self,
        at: DateTime<Utc>,
        within: Duration,
    ) -> Result<Option<(DateTime<Utc>, Vec<Busy>)>> {
        let row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT at, top FROM program_minutes WHERE at BETWEEN ?1 AND ?2
                 ORDER BY abs(julianday(at) - julianday(?3)) LIMIT 1",
                params![stamp(at - within), stamp(at + within), stamp(at)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(row.and_then(|(at, top)| {
            let at = DateTime::parse_from_rfc3339(&at).ok()?;
            Some((at.with_timezone(&Utc), serde_json::from_str(&top).ok()?))
        }))
    }

    fn prune_programs(&self, now: DateTime<Utc>) -> Result<()> {
        let old = now - Duration::days(KEEP_DAYS);
        self.conn.execute(
            "DELETE FROM program_hours WHERE hour < ?1",
            params![hour_of(old)],
        )?;
        self.conn.execute(
            "DELETE FROM program_minutes WHERE at < ?1",
            params![stamp(old)],
        )?;
        // Kept longer, so a program you use twice a year isn't "new".
        self.conn.execute(
            "DELETE FROM program_seen WHERE last_seen < ?1",
            params![stamp(now - Duration::days(365))],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::proc;
    use super::super::Windows;
    use super::*;

    fn hours(n: i64, high: f64) -> Vec<(DateTime<Utc>, Sum)> {
        let start = Utc::now() - Duration::hours(n * 5);
        (0..n)
            .map(|i| {
                let a = Amount {
                    cpu: high,
                    ram_mb: 1000.0,
                    ..Default::default()
                };
                (
                    start + Duration::hours(i * 5),
                    Sum {
                        n: 1,
                        sum: a.divided(2.0),
                        max: a,
                    },
                )
            })
            .collect()
    }

    #[test]
    fn unusual_is_far_above_a_programs_own_range_once_that_is_known() {
        let u = usual(&hours(30, 10.0));
        assert!(u.known(), "{u:?}");
        assert_eq!((u.low.cpu, u.high.cpu), (5.0, 10.0));
        let at = |cpu, ram_mb| Amount {
            cpu,
            ram_mb,
            ..Default::default()
        };
        assert!(unusual(at(12.0, 1100.0), &u).is_empty());
        let m = unusual(at(40.0, 1100.0), &u);
        assert_eq!(m.len(), 1);
        assert!(m[0].words.contains("under 10%"), "{}", m[0].words);
        assert_eq!(unusual(at(5.0, 3000.0), &u)[0].short, "RAM high");
        // Too little is known yet.
        assert!(unusual(at(90.0, 9000.0), &usual(&hours(5, 10.0))).is_empty());
    }

    #[test]
    fn a_leak_only_ever_goes_up() {
        let notes = |f: &dyn Fn(u64) -> (u64, u64), n: u64| Notes((0..n).map(f).collect()).leak();
        assert!(notes(&|i| (300 + 30 * i, 500), 20)
            .unwrap()
            .words
            .contains("RAM has only gone up"));
        assert!(notes(&|i| (300, 1000 + 400 * i), 20)
            .unwrap()
            .words
            .contains("handles"));
        assert!(notes(&|i| (300 + 30 * i, 500), 10).is_none(), "too soon");
        assert!(notes(&|i| (300 + 200 * (i % 5), 500), 20).is_none());
        assert!(notes(&|i| (if i < 8 { 300 } else { 900 }, 500), 20).is_none());
        assert!(notes(&|i| (9000 + 15 * i, 500), 20).is_none());
    }

    #[test]
    fn readings_are_kept_by_hour_and_minute_and_graphs_by_ten_seconds() {
        let dir = std::env::temp_dir().join(format!("forge-programs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open(&dir.join("forge.db")).unwrap();
        let mut t = Tracker::default();
        let t0 = DateTime::parse_from_rfc3339("2026-12-01T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let mut w = Windows::default();
        w.hung.insert(20);
        for i in 0..400 {
            let now = t0 + Duration::seconds(2 * i);
            let mut p = proc(20, 1, 50, "App");
            p.cpu_percent = if i == 30 { 90.0 } else { 2.0 };
            t.note(now, vec![p], &w);
            t.save(&store, now).unwrap();
        }
        t.flush(&store).unwrap();
        let g = t.graph("app");
        assert_eq!(g.cpu.len(), POINTS);
        assert!(g.cpu.iter().all(|v| (*v - 2.0).abs() < 0.01));
        let h = store
            .program_hours(Some("app"), t0 - Duration::hours(1))
            .unwrap();
        let (at, s) = h["app"][0];
        assert_eq!((at, s.n, s.max.cpu), (t0, 400, 90.0));
        assert!(s.avg().cpu < 3.0);
        let (when, top) = store
            .busy_at(t0 + Duration::seconds(62), Duration::minutes(2))
            .unwrap()
            .unwrap();
        assert_eq!(top[0].app, "app");
        assert!((when - t0).num_seconds() <= 62);
        assert!(store
            .busy_at(t0 - Duration::hours(2), Duration::minutes(2))
            .unwrap()
            .is_none());
        assert_eq!(t.marks(&t.apps[0])[0].kind, "not_responding");
        assert_eq!(store.program_names().unwrap()["app"], "App");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
