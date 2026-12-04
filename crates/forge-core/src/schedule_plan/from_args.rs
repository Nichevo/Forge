//! A schedule's plan from a model's tool call, with end dates in words.

use super::*;

/// Read the kind and rules from a create_schedule call or the window's
/// form. `when` is read separately (it may be a cron time or a start
/// time).
pub fn plan_from_args(a: &Value, now: DateTime<Utc>) -> Result<(Plan, Option<String>)> {
    let text = |k: &str| {
        a.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string()
    };
    let num = |k: &str| -> Option<f64> {
        let v = a.get(k)?;
        v.as_f64().or_else(|| {
            v.as_str()
                .and_then(|s| s.split_whitespace().next())
                .and_then(|s| s.parse().ok())
        })
    };
    let kind = Kind::parse(&text("kind"))?;
    let when = text("when");
    let mut plan = Plan {
        kind,
        done_when: text("done_when"),
        check: text("check"),
        then: text("then"),
        why: text("why"),
        ..Default::default()
    };
    // "retry 2 times", "2", "skip"
    let if_fails = text("if_fails").to_ascii_lowercase();
    if let Some(n) = num("retries") {
        plan.retries = n.clamp(0.0, 10.0) as u32;
    } else if !if_fails.is_empty() {
        plan.retries = if if_fails.contains("skip") || if_fails.contains("don") {
            0
        } else {
            if_fails
                .split_whitespace()
                .find_map(|w| w.parse::<u32>().ok())
                .or_else(|| if_fails.contains("once").then_some(1))
                .or_else(|| if_fails.contains("twice").then_some(2))
                .unwrap_or(1)
                .min(10)
        };
    }
    if let Some(m) = num("wait_minutes") {
        plan.wait_minutes = m.clamp(1.0, 24.0 * 60.0) as u32;
    }
    if let Some(s) = num("min_score") {
        plan.min_score = Some(s.clamp(0.0, 10.0));
    }
    let stop = a.get("stop").cloned().unwrap_or(Value::Null);
    let stop_num = |k: &str| stop.get(k).and_then(Value::as_f64).or_else(|| num(k));
    if let Some(n) = stop_num("max_runs") {
        plan.max_runs = Some(n.clamp(1.0, 1000.0) as u32);
    }
    if let Some(n) = stop_num("max_hours") {
        plan.max_hours = Some(n.clamp(1.0, 24.0 * 30.0) as u32);
    }
    if let Some(n) = stop_num("no_gain") {
        plan.no_gain = Some(n.clamp(1.0, 20.0) as u32);
    }
    if let Some(n) = stop_num("fail_streak") {
        plan.fail_streak = Some(n.clamp(1.0, 50.0) as u32);
    }
    let ends = stop
        .get("ends")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| text("ends"));
    if !ends.trim().is_empty() && !matches!(ends.trim(), "never" | "none") {
        plan.ends = Some(end_date(&ends, now)?);
    }
    if matches!(kind, Kind::Watch) && plan.done_when.is_empty() {
        bail!("a watch schedule needs 'done_when': what must be true, e.g. \"a release newer than 0.6.4 is listed\"");
    }
    // Once, retry and rounds take a start time; timetable and watch a
    // repeating time.
    let cron = if kind.uses_cron() {
        if when.is_empty() {
            bail!("say how often in 'when', e.g. \"every 6 hours\" or \"weekdays at 7am\"");
        }
        Some(crate::schedule::from_words(&when)?)
    } else {
        if !when.is_empty()
            && !matches!(
                when.to_ascii_lowercase().as_str(),
                "now" | "right away" | "straight away"
            )
        {
            plan.start_at = Some(crate::schedule::start_time(
                &when,
                now.with_timezone(&Local),
            )?);
        } else if kind == Kind::Once {
            bail!("say when in 'when', e.g. \"tonight at 23:30\" or \"in 2 hours\"");
        }
        None
    };
    Ok((plan.with_defaults(now), cron))
}

/// An end date from words: "31 Dec", "2026-12-31", "in 30 days".
pub(super) fn end_date(text: &str, now: DateTime<Utc>) -> Result<DateTime<Utc>> {
    let t = text.trim();
    if let Ok(at) = crate::schedule::start_time(t, now.with_timezone(&Local)) {
        return Ok(at);
    }
    let local_now = now.with_timezone(&Local);
    for fmt in ["%Y-%m-%d", "%d %b %Y", "%d %B %Y"] {
        if let Ok(d) = chrono::NaiveDate::parse_from_str(t, fmt) {
            return end_of(d);
        }
    }
    for fmt in ["%d %b %Y", "%d %B %Y"] {
        let with_year = format!("{t} {}", local_now.format("%Y"));
        if let Ok(d) = chrono::NaiveDate::parse_from_str(&with_year, fmt) {
            let d = if d < local_now.date_naive() {
                d.with_year_plus_one()
            } else {
                d
            };
            return end_of(d);
        }
    }
    bail!(
        "'{t}' is not a date Forge can read; say e.g. \"31 Dec\", \"2026-12-31\" or \"in 30 days\""
    )
}

pub(super) trait YearPlusOne {
    fn with_year_plus_one(self) -> Self;
}
impl YearPlusOne for chrono::NaiveDate {
    fn with_year_plus_one(self) -> Self {
        use chrono::Datelike;
        self.with_year(self.year() + 1).unwrap_or(self)
    }
}

pub(super) fn end_of(d: chrono::NaiveDate) -> Result<DateTime<Utc>> {
    use chrono::TimeZone;
    let naive = d
        .and_hms_opt(23, 59, 0)
        .ok_or_else(|| anyhow::anyhow!("not a date"))?;
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|t| t.with_timezone(&Utc))
        .ok_or_else(|| anyhow::anyhow!("that date does not exist here"))
}
