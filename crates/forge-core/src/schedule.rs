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

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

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
}
