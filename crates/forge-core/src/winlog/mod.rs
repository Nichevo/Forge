//! This PC › Windows events: the Windows event logs read every few
//! minutes, each event matched to a kind with plain words (`rules.rs`),
//! kept in Forge's own store so trends outlast Windows overwriting its
//! logs, and summed up as insights: what needs you, what is worth a look,
//! what is getting better or worse, and what Forge hides as routine.

pub mod read;
pub mod rules;

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::Serialize;

use crate::ai_use::sources::WinEvent;
pub use rules::Severity;

/// How long events are kept for trends.
pub const KEEP_DAYS: i64 = 400;

/// Events in the same group this close together are one incident: a
/// driver that logs five lines for one reset counts once.
pub const INCIDENT_GAP_SECS: i64 = 120;

/// One kept event.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LogEvent {
    pub log: String,
    pub record: u64,
    pub at: DateTime<Utc>,
    pub provider: String,
    pub id: u32,
    pub level: u8,
    pub kind: String,
    pub subject: String,
    pub message: String,
    /// More events like this one on the same day that weren't kept one by
    /// one (a flood).
    pub repeats: u32,
}

impl LogEvent {
    /// This event and the ones folded into it.
    pub fn count(&self) -> u64 {
        1 + u64::from(self.repeats)
    }
}

/// A Windows message that only says its text is missing: the event's own
/// data (in `<Data>`) says more.
fn message_missing(m: &str) -> bool {
    let l = m.to_lowercase();
    l.is_empty()
        || (l.contains("description for event id") && l.contains("cannot be found"))
        || l.contains("the message resource is present but the message was not found")
}

/// The data fields of an event's XML, joined, for events whose message is
/// missing.
pub fn data_fields(xml: &str) -> String {
    xml.split("<Data")
        .skip(1)
        .filter_map(|d| {
            d.split_once('>')
                .and_then(|(_, r)| r.split("</Data>").next())
                .map(str::trim)
                .filter(|v| !v.is_empty() && !v.starts_with('<'))
                .map(|v| {
                    v.replace("&amp;", "&")
                        .replace("&lt;", "<")
                        .replace("&gt;", ">")
                })
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// A read event matched to its kind; `None` for information events with
/// no rule. `data` is the event's own data, used when the message is
/// missing.
pub fn keep(log: &str, e: &WinEvent, data: &str) -> Option<LogEvent> {
    let message = if message_missing(&e.message) && !data.is_empty() {
        data.chars().take(1500).collect()
    } else {
        e.message.clone()
    };
    let found = rules::classify(log, &e.provider, e.id, e.level, &message)?;
    Some(LogEvent {
        log: log.to_string(),
        record: e.record,
        at: e.at,
        provider: e.provider.clone(),
        id: e.id,
        level: e.level,
        kind: found.kind,
        subject: found.subject,
        message,
        repeats: 0,
    })
}

/// One group of events of the same kind about the same thing, summed up.
#[derive(Debug, Clone, Serialize)]
pub struct Insight {
    /// `kind|subject`, used to open its events and to hide it.
    pub key: String,
    pub kind: String,
    pub subject: String,
    pub area: &'static str,
    pub severity: Severity,
    pub title: String,
    pub meaning: &'static str,
    pub todo: &'static str,
    /// Incidents in the range (events close together count once).
    pub incidents: u64,
    /// Every event in the range, repeats included.
    pub events: u64,
    /// Incidents in the same length of time before the range.
    pub prev_incidents: u64,
    /// new, rising, falling, steady, or quiet (none in the range).
    pub trend: &'static str,
    pub first: DateTime<Utc>,
    pub last: DateTime<Utc>,
    /// Incidents per day across the range, oldest first.
    pub daily: Vec<u64>,
    /// Many events a day: one program filling the log.
    pub flood: bool,
    /// The most events on one day.
    pub busiest_day: u64,
    pub sample: String,
    /// Where it came from, such as "System · nvlddmkm 153".
    pub sources: Vec<String>,
    pub hidden: bool,
}

/// One part of the PC over the range.
#[derive(Debug, Clone, Serialize)]
pub struct AreaLine {
    pub area: &'static str,
    pub label: &'static str,
    pub incidents: u64,
    pub prev_incidents: u64,
    pub daily: Vec<u64>,
    /// The worst kind seen.
    pub worst: Option<Severity>,
}

/// A restart or shutdown, for the restarts list.
#[derive(Debug, Clone, Serialize)]
pub struct Restart {
    pub at: DateTime<Utc>,
    /// unexpected, blue_screen or asked.
    pub how: &'static str,
    pub words: String,
}

/// The page's summary.
#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub days: i64,
    /// Local dates of the range, oldest first.
    pub dates: Vec<String>,
    /// calm, look or act.
    pub verdict: &'static str,
    pub headline: String,
    /// The range against the one before, in words.
    pub compared: String,
    pub incidents: u64,
    pub prev_incidents: u64,
    pub act: usize,
    pub look: usize,
    pub areas: Vec<AreaLine>,
    /// Needs you, then worth a look, then good to know.
    pub insights: Vec<Insight>,
    /// Kinds seen before the range but not in it.
    pub gone_quiet: Vec<Insight>,
    /// Hidden as routine (or by you), with how many events each.
    pub routine: Vec<Insight>,
    pub routine_events: u64,
    pub restarts: Vec<Restart>,
    /// Start-up times in seconds.
    pub boots: Vec<(DateTime<Utc>, f64)>,
    pub boot_avg: Option<f64>,
    pub prev_boot_avg: Option<f64>,
    /// The last time Windows started.
    pub up_since: Option<DateTime<Utc>>,
    /// The last event that needed you, in any range.
    pub last_act: Option<DateTime<Utc>>,
}

fn local_day(at: DateTime<Utc>, tz: Tz) -> NaiveDate {
    at.with_timezone(&tz).date_naive()
}

/// Incidents in a time-sorted run of events: a new one starts after a gap.
fn incidents(events: &[&LogEvent]) -> Vec<DateTime<Utc>> {
    let mut out = Vec::new();
    let mut last: Option<DateTime<Utc>> = None;
    for e in events {
        if last.is_none_or(|l| (e.at - l).num_seconds() > INCIDENT_GAP_SECS) {
            out.push(e.at);
        }
        last = Some(e.at);
    }
    out
}

fn trend_of(cur: u64, prev: u64) -> &'static str {
    if cur == 0 {
        "quiet"
    } else if prev == 0 {
        "new"
    } else if cur >= prev + 2 && cur * 2 >= prev * 3 {
        "rising"
    } else if cur * 2 <= prev {
        "falling"
    } else {
        "steady"
    }
}

/// Above this many events on one day, a group is a flood.
pub const FLOOD_PER_DAY: u64 = 500;

/// Sum up `events` (the range and the same length before it) for the
/// page. `hidden` are group keys you hid.
pub fn summarize(
    events: &[LogEvent],
    now: DateTime<Utc>,
    days: i64,
    tz: Tz,
    hidden: &BTreeSet<String>,
) -> Summary {
    let start = now - Duration::days(days);
    let prev_start = start - Duration::days(days);
    let today = local_day(now, tz);
    let first_day = today - Duration::days(days - 1);
    let dates: Vec<String> = (0..days)
        .map(|i| (first_day + Duration::days(i)).to_string())
        .collect();
    let day_index = |at: DateTime<Utc>| -> Option<usize> {
        let d = (local_day(at, tz) - first_day).num_days();
        (0..days).contains(&d).then_some(d as usize)
    };
    let mut groups: BTreeMap<(String, String), Vec<&LogEvent>> = BTreeMap::new();
    for e in events.iter().filter(|e| e.at >= prev_start && e.at <= now) {
        groups
            .entry((e.kind.clone(), e.subject.clone()))
            .or_default()
            .push(e);
    }
    let mut insights = Vec::new();
    let mut gone_quiet = Vec::new();
    let mut routine = Vec::new();
    let mut routine_events = 0;
    for ((kind, subject), mut list) in groups {
        list.sort_by_key(|e| e.at);
        let info = rules::info(&kind);
        let (prev, cur): (Vec<&LogEvent>, Vec<&LogEvent>) = list.iter().partition(|e| e.at < start);
        let cur_inc = incidents(&cur);
        let prev_inc = incidents(&prev);
        let mut daily = vec![0u64; days as usize];
        for at in &cur_inc {
            if let Some(i) = day_index(*at) {
                daily[i] += 1;
            }
        }
        let mut per_day = vec![0u64; days as usize];
        for e in &cur {
            if let Some(i) = day_index(e.at) {
                per_day[i] += e.count();
            }
        }
        let busiest_day = per_day.iter().copied().max().unwrap_or(0);
        let mut sources: Vec<String> = list
            .iter()
            .map(|e| format!("{} · {} {}", e.log, e.provider, e.id))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        sources.truncate(6);
        let newest = list.last().copied();
        let key = format!("{kind}|{subject}");
        let is_hidden = hidden.contains(&key);
        let insight = Insight {
            key: key.clone(),
            title: rules::title(&kind, &subject),
            kind: kind.clone(),
            subject: subject.clone(),
            area: info.area,
            severity: info.severity,
            meaning: info.meaning,
            todo: info.todo,
            incidents: cur_inc.len() as u64,
            events: cur.iter().map(|e| e.count()).sum(),
            prev_incidents: prev_inc.len() as u64,
            trend: trend_of(cur_inc.len() as u64, prev_inc.len() as u64),
            first: cur.first().or(list.first()).map_or(now, |e| e.at),
            last: newest.map_or(now, |e| e.at),
            daily,
            flood: busiest_day >= FLOOD_PER_DAY,
            busiest_day,
            sample: newest.map(|e| e.message.clone()).unwrap_or_default(),
            sources,
            hidden: is_hidden,
        };
        if !rules::counted(&kind) {
            continue;
        }
        if info.severity == Severity::Routine || is_hidden {
            if insight.events > 0 {
                routine_events += insight.events;
                routine.push(insight);
            }
        } else if cur.is_empty() {
            if info.severity <= Severity::Look {
                gone_quiet.push(insight);
            }
        } else {
            insights.push(insight);
        }
    }
    // Needs you first; within a level, floods and more incidents first.
    insights.sort_by(|a, b| {
        a.severity
            .cmp(&b.severity)
            .then(b.flood.cmp(&a.flood))
            .then(b.incidents.cmp(&a.incidents))
            .then(b.last.cmp(&a.last))
    });
    gone_quiet.sort_by_key(|i| std::cmp::Reverse(i.prev_incidents));
    routine.sort_by_key(|i| std::cmp::Reverse(i.events));
    let areas = area_lines(&insights, &gone_quiet, days);
    let counted_now: u64 = insights
        .iter()
        .filter(|i| i.severity <= Severity::Look)
        .map(|i| i.incidents)
        .sum();
    let counted_before: u64 = insights
        .iter()
        .chain(gone_quiet.iter())
        .filter(|i| i.severity <= Severity::Look)
        .map(|i| i.prev_incidents)
        .sum();
    let act = insights
        .iter()
        .filter(|i| i.severity == Severity::Act)
        .count();
    let look = insights
        .iter()
        .filter(|i| i.severity == Severity::Look)
        .count();
    let (verdict, headline) = if act > 0 {
        (
            "act",
            format!(
                "{act} {} your attention",
                if act == 1 {
                    "thing needs"
                } else {
                    "things need"
                }
            ),
        )
    } else if look > 0 {
        (
            "look",
            format!(
                "Nothing urgent. {look} {} worth a look",
                if look == 1 { "thing is" } else { "things are" }
            ),
        )
    } else {
        ("calm", "All calm: nothing worth your time".to_string())
    };
    let span = match days {
        1 => "day".to_string(),
        7 => "week".to_string(),
        d => format!("{d} days"),
    };
    let compared = if counted_before == 0 && counted_now == 0 {
        format!("No problems in this {span} or the one before.")
    } else if counted_before == 0 {
        format!(
            "{counted_now} problem {} this {span}; none the {span} before.",
            if counted_now == 1 {
                "incident"
            } else {
                "incidents"
            }
        )
    } else if counted_now * 10 <= counted_before * 8 {
        format!("Getting better: {counted_now} problem incidents against {counted_before} the {span} before.")
    } else if counted_now * 10 >= counted_before * 12 {
        format!("Getting worse: {counted_now} problem incidents against {counted_before} the {span} before.")
    } else {
        format!(
            "About the same as before: {counted_now} problem incidents against {counted_before}."
        )
    };
    let restarts = restarts_in(events, start, now);
    let boots: Vec<(DateTime<Utc>, f64)> = events
        .iter()
        .filter(|e| e.kind == "boot_time" && e.at >= prev_start)
        .filter_map(|e| rules::boot_seconds(&e.message).map(|s| (e.at, s)))
        .collect();
    let avg = |v: Vec<f64>| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64);
    let boot_avg = avg(boots.iter().filter(|b| b.0 >= start).map(|b| b.1).collect());
    let prev_boot_avg = avg(boots.iter().filter(|b| b.0 < start).map(|b| b.1).collect());
    let up_since = events
        .iter()
        .filter(|e| e.kind == "pc_started")
        .map(|e| e.at)
        .max();
    let last_act = events
        .iter()
        .filter(|e| {
            rules::info(&e.kind).severity == Severity::Act
                && !hidden.contains(&format!("{}|{}", e.kind, e.subject))
        })
        .map(|e| e.at)
        .max();
    Summary {
        days,
        dates,
        verdict,
        headline,
        compared,
        incidents: counted_now,
        prev_incidents: counted_before,
        act,
        look,
        areas,
        insights,
        gone_quiet,
        routine,
        routine_events,
        restarts,
        boots: boots.into_iter().filter(|b| b.0 >= start).collect(),
        boot_avg,
        prev_boot_avg,
        up_since,
        last_act,
    }
}

fn area_lines(insights: &[Insight], quiet: &[Insight], days: i64) -> Vec<AreaLine> {
    rules::AREAS
        .iter()
        .map(|(area, label)| {
            let mine: Vec<&Insight> = insights
                .iter()
                .filter(|i| i.area == *area && i.severity <= Severity::Look)
                .collect();
            let mut daily = vec![0u64; days as usize];
            for i in &mine {
                for (d, n) in i.daily.iter().enumerate() {
                    daily[d] += n;
                }
            }
            AreaLine {
                area,
                label,
                incidents: mine.iter().map(|i| i.incidents).sum(),
                prev_incidents: mine
                    .iter()
                    .copied()
                    .chain(quiet.iter().filter(|i| i.area == *area))
                    .map(|i| i.prev_incidents)
                    .sum(),
                daily,
                worst: mine.iter().map(|i| i.severity).min(),
            }
        })
        .collect()
}

fn restarts_in(events: &[LogEvent], start: DateTime<Utc>, now: DateTime<Utc>) -> Vec<Restart> {
    let mut out: Vec<Restart> = events
        .iter()
        .filter(|e| e.at >= start && e.at <= now)
        .filter_map(|e| {
            let (how, words) = match e.kind.as_str() {
                "unexpected_restart" => (
                    "unexpected",
                    "Restarted without shutting down cleanly".to_string(),
                ),
                "blue_screen" => ("blue_screen", "Blue screen".to_string()),
                "restart_asked" => {
                    let what = if e.message.to_lowercase().contains("power off")
                        || e.message.to_lowercase().contains("shutdown type: power")
                    {
                        "Shut down"
                    } else {
                        "Restarted"
                    };
                    ("asked", format!("{what} by {}", e.subject))
                }
                _ => return None,
            };
            Some(Restart {
                at: e.at,
                how,
                words,
            })
        })
        .collect();
    out.sort_by_key(|r| std::cmp::Reverse(r.at));
    // User32 logs one line per program asking; keep one per minute.
    out.dedup_by(|a, b| a.how == b.how && (b.at - a.at).num_seconds().abs() < 60);
    out
}

/// What to say in a notification about events that need you, found in
/// the last look: one line per kind, at most a few.
pub fn alert_lines(new: &[LogEvent], hidden: &BTreeSet<String>) -> Vec<(String, String)> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for e in new {
        let key = format!("{}|{}", e.kind, e.subject);
        if rules::info(&e.kind).severity != Severity::Act
            || hidden.contains(&key)
            || !seen.insert(key)
        {
            continue;
        }
        out.push((
            rules::title(&e.kind, &e.subject),
            rules::info(&e.kind).todo.to_string(),
        ));
    }
    out
}

#[cfg(test)]
mod tests;
