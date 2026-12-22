//! Schedules: tasks that are created on a timetable.
//!
//! Times use the usual five cron fields (minute hour day month weekday) in
//! this PC's local time. If the PC was asleep or off when a schedule was
//! due, the missed runs are caught up as one task when Forge next runs, and
//! listed so nothing is silently dropped.

use std::str::FromStr;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Local, Utc};

/// Parse a cron expression. Five fields are accepted (seconds are added).
pub fn parse_cron(expr: &str) -> Result<cron::Schedule> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    let full = match fields.len() {
        5 => format!(
            "0 {} {} {} {} {}",
            fields[0],
            fields[1],
            fields[2],
            fields[3],
            weekday_names(fields[4])
        ),
        6 | 7 => fields.join(" "),
        _ => bail!("'{expr}' is not a cron time; use five fields, e.g. '0 2 * * *' for 2am daily"),
    };
    cron::Schedule::from_str(&full).with_context(|| format!("'{expr}' is not a valid cron time"))
}

/// Standard cron counts weekdays 0-6 from Sunday (7 is Sunday too); the
/// `cron` crate counts 1-7. Names mean the same in both, so use them.
fn weekday_names(field: &str) -> String {
    const NAMES: [&str; 8] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT", "SUN"];
    field
        .split(',')
        .map(|part| {
            let (range, step) = match part.split_once('/') {
                Some((r, s)) => (r, Some(s)),
                None => (part, None),
            };
            let range = range
                .split('-')
                .map(|d| match d.parse::<usize>() {
                    Ok(n) if n < NAMES.len() => NAMES[n].to_string(),
                    _ => d.to_string(),
                })
                .collect::<Vec<_>>()
                .join("-");
            match step {
                Some(s) => format!("{range}/{s}"),
                None => range,
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// What a schedule owes since it last fired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    /// How many times it should have fired in the window.
    pub count: usize,
    /// The first and last of those times.
    pub first: DateTime<Utc>,
    pub last: DateTime<Utc>,
}

impl Due {
    /// More than one firing means some were missed.
    pub fn missed(&self) -> usize {
        self.count.saturating_sub(1)
    }
}

/// Firings due after `since` and up to `now`.
pub fn due_between(
    schedule: &cron::Schedule,
    since: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Option<Due> {
    let since_local = since.with_timezone(&Local);
    let mut count = 0usize;
    let mut first = None;
    let mut last = None;
    for t in schedule.after(&since_local) {
        let t = t.with_timezone(&Utc);
        if t > now {
            break;
        }
        count += 1;
        first.get_or_insert(t);
        last = Some(t);
        if count > 10_000 {
            break;
        }
    }
    Some(Due {
        count,
        first: first?,
        last: last?,
    })
}

/// The next time a schedule fires after `now`.
pub fn next_after(schedule: &cron::Schedule, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    schedule
        .after(&now.with_timezone(&Local))
        .next()
        .map(|t| t.with_timezone(&Utc))
}

/// Turn plain words into a cron time: "every weekday at 7am", "daily at
/// 18:30", "every monday and thursday at 9", "every hour", "every 30
/// minutes", "on the 1st of every month at 9am". Five-field cron times
/// pass through unchanged.
pub fn from_words(text: &str) -> Result<String> {
    let t = text.trim().to_lowercase();
    if parse_cron(&t).is_ok() {
        return Ok(t);
    }
    let t = t.replace(',', " ").replace(" and ", " ");
    let words: Vec<&str> = t.split_whitespace().collect();
    let has = |w: &str| words.contains(&w);
    // "every 6 hours"
    if let Some(i) = words.iter().position(|w| *w == "hours") {
        let n: u32 = words
            .get(i.wrapping_sub(1))
            .and_then(|w| w.parse().ok())
            .unwrap_or(0);
        if (1..24).contains(&n) {
            return Ok(format!("0 */{n} * * *"));
        }
        bail!("say how many hours apart, from 1 to 23, e.g. \"every 6 hours\"");
    }
    // "every hour", "hourly", "every 30 minutes"
    if has("hourly") || (has("hour") && !has("at")) {
        return Ok("0 * * * *".into());
    }
    if let Some(i) = words.iter().position(|w| w.starts_with("minute")) {
        let n: u32 = words
            .get(i.wrapping_sub(1))
            .and_then(|w| w.parse().ok())
            .unwrap_or(0);
        if (1..60).contains(&n) {
            return Ok(format!("*/{n} * * * *"));
        }
        bail!("say how many minutes apart, from 1 to 59, e.g. \"every 30 minutes\"");
    }
    let (hour, minute) = time_in(&words).ok_or_else(|| {
        anyhow::anyhow!("say what time, e.g. \"every weekday at 7am\" or \"daily at 18:30\"")
    })?;
    // Day of the month: "on the 1st", "15th of every month".
    if let Some(day) = words.iter().find_map(|w| {
        let d = w.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        (d.len() < w.len() && !d.is_empty())
            .then(|| d.parse::<u32>().ok())
            .flatten()
            .filter(|d| (1..=31).contains(d))
    }) {
        if has("month") || has("monthly") {
            return Ok(format!("{minute} {hour} {day} * *"));
        }
    }
    const DAYS: [(&str, &str); 7] = [
        ("mon", "MON"),
        ("tue", "TUE"),
        ("wed", "WED"),
        ("thu", "THU"),
        ("fri", "FRI"),
        ("sat", "SAT"),
        ("sun", "SUN"),
    ];
    let named: Vec<&str> = DAYS
        .iter()
        .filter(|(short, _)| words.iter().any(|w| w.starts_with(short)))
        .map(|(_, cron)| *cron)
        .collect();
    let days = if words.iter().any(|w| w.starts_with("weekday")) {
        "MON-FRI".to_string()
    } else if words.iter().any(|w| w.starts_with("weekend")) {
        "SAT,SUN".to_string()
    } else if !named.is_empty() {
        named.join(",")
    } else {
        "*".to_string()
    };
    Ok(format!("{minute} {hour} * * {days}"))
}

/// The hour and minute in words like "at 7am", "7:30 pm", "18:00", "noon".
fn time_in(words: &[&str]) -> Option<(u32, u32)> {
    if words.contains(&"noon") || words.contains(&"midday") {
        return Some((12, 0));
    }
    if words.contains(&"midnight") {
        return Some((0, 0));
    }
    let at = words.iter().position(|w| *w == "at")?;
    let mut spec = words.get(at + 1)?.to_string();
    if let Some(next) = words.get(at + 2) {
        if *next == "am" || *next == "pm" {
            spec.push_str(next);
        }
    }
    let pm = spec.ends_with("pm");
    let am = spec.ends_with("am");
    let digits = spec.trim_end_matches("am").trim_end_matches("pm");
    let (h, m) = match digits.split_once([':', '.']) {
        Some((h, m)) => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        None => (digits.parse::<u32>().ok()?, 0),
    };
    let h = match (am, pm, h) {
        (true, _, 12) => 0,
        (_, true, h) if h < 12 => h + 12,
        (_, _, h) => h,
    };
    (h < 24 && m < 60).then_some((h, m))
}

/// A cron time in plain words, for the window: "weekdays at 07:00".
pub fn describe(cron: &str) -> String {
    let f: Vec<&str> = cron.split_whitespace().collect();
    if f.len() != 5 {
        return cron.to_string();
    }
    let (min, hour, dom, month, dow) = (f[0], f[1], f[2], f[3], f[4]);
    if let Some(n) = min.strip_prefix("*/") {
        if hour == "*" && dom == "*" && month == "*" && dow == "*" {
            return format!("every {n} minutes");
        }
    }
    if let Some(n) = hour.strip_prefix("*/") {
        if dom == "*" && month == "*" && dow == "*" && min == "0" {
            return format!("every {n} hours");
        }
    }
    if hour == "*" && dom == "*" && month == "*" && dow == "*" {
        if let Ok(m) = min.parse::<u32>() {
            return format!("every hour at {m:02} past");
        }
    }
    let (Ok(h), Ok(m)) = (hour.parse::<u32>(), min.parse::<u32>()) else {
        return cron.to_string();
    };
    let at = format!("{h:02}:{m:02}");
    if month != "*" {
        return cron.to_string();
    }
    if dom != "*" {
        if dow == "*" {
            return format!("on day {dom} of every month at {at}");
        }
        return cron.to_string();
    }
    let days = match dow.to_uppercase().as_str() {
        "*" => "every day".to_string(),
        "MON-FRI" | "1-5" => "weekdays".to_string(),
        "SAT,SUN" | "0,6" | "6,0" | "6-7" => "weekends".to_string(),
        other => {
            let names: Vec<String> = other
                .split(',')
                .map(|d| match d {
                    "MON" | "1" => "Monday".into(),
                    "TUE" | "2" => "Tuesday".into(),
                    "WED" | "3" => "Wednesday".into(),
                    "THU" | "4" => "Thursday".into(),
                    "FRI" | "5" => "Friday".into(),
                    "SAT" | "6" => "Saturday".into(),
                    "SUN" | "0" | "7" => "Sunday".into(),
                    d => d.to_string(),
                })
                .collect();
            format!("every {}", names.join(" and "))
        }
    };
    format!("{days} at {at}")
}

/// A start time for "run later" from words: "in 2 hours", "in 30 minutes",
/// "tonight" (9pm), "tomorrow morning" (7am), "at 10pm", "tomorrow at 6",
/// or a date and time such as "2026-12-01 22:00" or "2026-12-01T22:00".
/// Times are this PC's local time; a time already past today means tomorrow.
pub fn start_time(text: &str, now: DateTime<Local>) -> Result<DateTime<Utc>> {
    use chrono::{Duration, NaiveDateTime, TimeZone};
    let t = text.trim().to_lowercase();
    if let Ok(at) = DateTime::parse_from_rfc3339(&t) {
        return Ok(at.with_timezone(&Utc));
    }
    for fmt in ["%Y-%m-%dt%H:%M", "%Y-%m-%d %H:%M", "%Y-%m-%dt%H:%M:%S"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(&t, fmt) {
            return Local
                .from_local_datetime(&naive)
                .earliest()
                .map(|d| d.with_timezone(&Utc))
                .context("that time does not exist here (a clock change?)");
        }
    }
    let words: Vec<&str> = t.split_whitespace().collect();
    if words.first() == Some(&"in") {
        let n: i64 = words
            .get(1)
            .and_then(|w| match *w {
                "a" | "an" | "one" => Some(1),
                w => w.parse().ok(),
            })
            .context("say how long, e.g. \"in 2 hours\"")?;
        let unit = words.get(2).copied().unwrap_or("");
        let d = if unit.starts_with("min") {
            Duration::try_minutes(n)
        } else if unit.starts_with("hour") || unit.starts_with("hr") {
            Duration::try_hours(n)
        } else if unit.starts_with("day") {
            Duration::try_days(n)
        } else {
            bail!("say minutes, hours or days, e.g. \"in 2 hours\"");
        };
        // A huge number (from a model, say) would panic on the way: no
        // more than a year ahead, and never in the past.
        let at = d
            .filter(|d| *d > Duration::zero() && *d <= Duration::days(366))
            .and_then(|d| now.checked_add_signed(d))
            .context("say a time from now up to a year ahead, e.g. \"in 2 hours\"")?;
        return Ok(at.with_timezone(&Utc));
    }
    let tomorrow = words.contains(&"tomorrow");
    let (h, m) = if let Some(hm) = time_in(&words) {
        hm
    } else if t.contains("tonight") || t.contains("evening") {
        (21, 0)
    } else if t.contains("morning") {
        (7, 0)
    } else if t.contains("afternoon") {
        (14, 0)
    } else if let Some(hm) = time_in(&["at", words.first().copied().unwrap_or("")]) {
        hm
    } else {
        bail!("say when, e.g. \"tonight\", \"at 10pm\", \"in 2 hours\" or \"tomorrow at 6am\"");
    };
    let mut day = now.date_naive();
    if tomorrow {
        day = day.succ_opt().context("date out of range")?;
    }
    let naive = day.and_hms_opt(h, m, 0).context("not a time of day")?;
    let mut at = Local
        .from_local_datetime(&naive)
        .earliest()
        .context("that time does not exist here (a clock change?)")?;
    if !tomorrow && at <= now {
        at += Duration::days(1);
    }
    Ok(at.with_timezone(&Utc))
}

/// A schedule name from the first words of what it asks, made unique with
/// the time: "summarise-the-news-071503".
pub fn name_for(ask: &str) -> String {
    let words: Vec<String> = ask
        .split_whitespace()
        .take(5)
        .map(|w| {
            w.chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect();
    let base = if words.is_empty() {
        "schedule".to_string()
    } else {
        words.join("-")
    };
    format!("{base}-{}", Local::now().format("%H%M%S"))
}

/// A change a task asks for to an existing schedule. Only what is set
/// changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Change {
    /// The new cron time, already read from plain words.
    pub cron: Option<String>,
    /// The new time in words, for a schedule with no cron time ("tonight
    /// at 23:30"), or when the words are not a repeating time.
    pub when: Option<String>,
    pub ask: Option<String>,
    pub paused: Option<bool>,
    /// Skip the next timetable run (true), or don't (false).
    pub skip_next: Option<bool>,
}

impl Change {
    /// Read the arguments of an update_schedule call.
    pub fn from_args(a: &serde_json::Value) -> Result<Self> {
        let text = |k: &str| {
            a.get(k)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
        };
        let when = text("when");
        let cron = when.as_deref().and_then(|w| from_words(w).ok());
        // Words that are neither a repeating time nor a start time.
        if let Some(w) = &when {
            if cron.is_none() && start_time(w, Local::now()).is_err() {
                from_words(w)?;
            }
        }
        let change = Self {
            when: if cron.is_some() { None } else { when },
            cron,
            ask: text("ask"),
            paused: a.get("paused").and_then(serde_json::Value::as_bool),
            skip_next: a.get("skip_next").and_then(serde_json::Value::as_bool),
        };
        if change == Self::default() {
            bail!("say what to change: when, ask, paused or skip_next");
        }
        Ok(change)
    }

    /// One line for the approval card.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(c) = &self.cron {
            parts.push(format!("run {}", describe(c)));
        }
        if let Some(w) = &self.when {
            parts.push(format!("start {w}"));
        }
        if let Some(a) = &self.ask {
            parts.push(format!("ask \"{}\"", crate::tools::truncate_middle(a, 120)));
        }
        match self.paused {
            Some(true) => parts.push("pause it".into()),
            Some(false) => parts.push("resume it".into()),
            None => {}
        }
        match self.skip_next {
            Some(true) => parts.push("skip its next run".into()),
            Some(false) => parts.push("don't skip its next run".into()),
            None => {}
        }
        parts.join(", ")
    }
}

/// What a task sees from list_schedules.
pub fn listing(schedules: &[crate::store::Schedule]) -> String {
    listing_with(schedules, &std::collections::HashMap::new())
}

/// list_schedules from the store, with each schedule's last outcomes.
pub fn listing_from(store: &crate::store::Store) -> Result<String> {
    let all = store.list_schedules()?;
    let mut recent = std::collections::HashMap::new();
    for s in &all {
        let runs: Vec<String> = store
            .schedule_runs(s.id, 3)?
            .into_iter()
            .map(|r| r.outcome.replace('_', " "))
            .collect();
        recent.insert(s.id, runs);
    }
    Ok(listing_with(&all, &recent))
}

/// The status of a schedule in a few words.
pub fn status_words(s: &crate::store::Schedule) -> String {
    if let Some(why) = &s.state.finished {
        return format!("finished: {why}");
    }
    if !s.enabled {
        return match (&s.state.paused_why, s.state.paused_until) {
            (Some(why), _) => format!("paused itself, needs you: {why}"),
            (None, Some(t)) => format!(
                "paused until {}",
                t.with_timezone(&Local).format("%a %d %b %H:%M")
            ),
            _ => "paused".into(),
        };
    }
    "on".into()
}

fn listing_with(
    schedules: &[crate::store::Schedule],
    recent: &std::collections::HashMap<i64, Vec<String>>,
) -> String {
    if schedules.is_empty() {
        return "Forge has no schedules yet.".into();
    }
    let now = Utc::now();
    schedules
        .iter()
        .map(|s| {
            let next = s
                .next_run(now)
                .map(|t| {
                    format!(
                        ", next {}",
                        t.with_timezone(&Local).format("%a %d %b %H:%M")
                    )
                })
                .unwrap_or_default();
            let last = recent
                .get(&s.id)
                .filter(|r| !r.is_empty())
                .map(|r| format!(" Last runs (newest first): {}.", r.join(", ")))
                .unwrap_or_default();
            format!(
                "- {} [{}]: {} Status: {}{next}, in project {}.{last} Asks: {}",
                s.name,
                s.plan.kind.as_str(),
                s.summary(),
                status_words(s),
                s.template.project,
                crate::tools::truncate_middle(
                    if s.template.spec.trim().is_empty() {
                        &s.template.title
                    } else {
                        &s.template.spec
                    },
                    300
                )
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A window of hours such as "18-23", or "22-6" over midnight.
pub fn parse_hours(spec: &str) -> Option<(u32, u32)> {
    let (a, b) = spec.split_once('-')?;
    let a: u32 = a.trim().parse().ok()?;
    let b: u32 = b.trim().parse().ok()?;
    (a < 24 && b <= 24 && a != b).then_some((a, b))
}

/// True if `hour` (0-23) is inside the window from [`parse_hours`].
pub fn in_hours(window: (u32, u32), hour: u32) -> bool {
    let (a, b) = window;
    if a < b {
        hour >= a && hour < b
    } else {
        hour >= a || hour < b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn start_times_from_words() {
        use chrono::TimeZone;
        let now = Local.with_ymd_and_hms(2026, 12, 1, 15, 0, 0).unwrap();
        let at = |w: &str| start_time(w, now).unwrap().with_timezone(&Local);
        assert_eq!(at("in 2 hours"), now + Duration::hours(2));
        assert_eq!(at("in 30 minutes"), now + Duration::minutes(30));
        assert_eq!(at("tonight").format("%d %H:%M").to_string(), "01 21:00");
        assert_eq!(at("at 10pm").format("%d %H:%M").to_string(), "01 22:00");
        assert_eq!(at("at 9am").format("%d %H:%M").to_string(), "02 09:00");
        assert_eq!(
            at("tomorrow morning").format("%d %H:%M").to_string(),
            "02 07:00"
        );
        assert_eq!(
            at("tomorrow at 6pm").format("%d %H:%M").to_string(),
            "02 18:00"
        );
        assert_eq!(
            at("2026-12-03T08:15").format("%d %H:%M").to_string(),
            "03 08:15"
        );
        assert!(start_time("whenever", now).is_err());
    }

    #[test]
    fn five_field_cron_is_accepted() {
        assert!(parse_cron("0 2 * * *").is_ok());
        assert!(parse_cron("*/15 * * * *").is_ok());
        assert!(parse_cron("0 0 2 * * *").is_ok());
        assert!(parse_cron("nightly").is_err());
        assert!(parse_cron("99 2 * * *").is_err());
    }

    #[test]
    fn missed_firings_are_counted() {
        let s = parse_cron("0 * * * *").unwrap(); // hourly
        let since = Utc::now() - Duration::hours(5) - Duration::minutes(1);
        let due = due_between(&s, since, Utc::now()).unwrap();
        assert!((5..=6).contains(&due.count), "{due:?}");
        assert!(due.missed() >= 4);
        assert!(due_between(&s, Utc::now(), Utc::now()).is_none());
        assert!(next_after(&s, Utc::now()).unwrap() > Utc::now());
    }

    #[test]
    fn weekdays_count_from_sunday_as_in_standard_cron() {
        for expr in [
            "0 3 * * 0",
            "0 3 * * 7",
            "0 9 * * 1-5",
            "0 9 * * 0,6",
            "*/15 * * * *",
        ] {
            assert!(parse_cron(expr).is_ok(), "{expr}");
        }
        assert_eq!(weekday_names("1-5"), "MON-FRI");
        assert_eq!(weekday_names("0,6"), "SUN,SAT");
        assert_eq!(weekday_names("*/2"), "*/2");
    }

    #[test]
    fn plain_words_become_cron_times() {
        let w = |s: &str| from_words(s).unwrap();
        assert_eq!(w("every weekday at 7am"), "0 7 * * MON-FRI");
        assert_eq!(w("daily at 18:30"), "30 18 * * *");
        assert_eq!(w("Every Monday and Thursday at 9"), "0 9 * * MON,THU");
        assert_eq!(w("every weekend at 9.15 am"), "15 9 * * SAT,SUN");
        assert_eq!(w("every day at 12am"), "0 0 * * *");
        assert_eq!(w("every day at 7 pm"), "0 19 * * *");
        assert_eq!(w("on the 1st of every month at 9am"), "0 9 1 * *");
        assert_eq!(w("every 30 minutes"), "*/30 * * * *");
        assert_eq!(w("hourly"), "0 * * * *");
        assert_eq!(w("0 2 * * *"), "0 2 * * *");
        assert!(from_words("sometimes").is_err());
        for c in [
            w("every weekday at 7am"),
            w("on the 1st of every month at 9am"),
        ] {
            assert!(parse_cron(&c).is_ok(), "{c}");
        }
    }

    #[test]
    fn cron_times_read_as_words() {
        assert_eq!(describe("0 7 * * MON-FRI"), "weekdays at 07:00");
        assert_eq!(describe("30 18 * * *"), "every day at 18:30");
        assert_eq!(
            describe("0 9 * * MON,THU"),
            "every Monday and Thursday at 09:00"
        );
        assert_eq!(describe("*/30 * * * *"), "every 30 minutes");
        assert_eq!(describe("0 9 1 * *"), "on day 1 of every month at 09:00");
    }

    #[test]
    fn hour_windows_can_run_over_midnight() {
        let w = parse_hours("22-6").unwrap();
        assert!(in_hours(w, 23) && in_hours(w, 2) && !in_hours(w, 12));
        let w = parse_hours("18-23").unwrap();
        assert!(in_hours(w, 18) && !in_hours(w, 23));
        assert!(parse_hours("evening").is_none());
    }
}
