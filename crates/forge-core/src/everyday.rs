//! Everyday tools every task gets, whatever its permissions: the date and
//! time in your time zone (or anywhere else), a calculator, date sums, and a
//! description of this PC. None of them reads your files or the network, so
//! they never need an approval. Models also get the current date and time in
//! their instructions, so they never guess it.

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Datelike, Duration, Months, NaiveDate, Utc};
use chrono_tz::Tz;
use serde_json::{json, Value};

use crate::chat::ToolSpec;

/// The tool names, so the runner can tell them from the others.
pub const NAMES: &[&str] = &["current_time", "calculate", "date_math", "system_info"];

/// Your time zone: `timezone` in forge.toml, else the one Windows (or the
/// OS) is set to, else UTC.
pub fn local_zone(configured: Option<&str>) -> Tz {
    configured
        .and_then(|z| find_zone(z).ok())
        .or_else(|| {
            iana_time_zone::get_timezone()
                .ok()
                .and_then(|z| z.parse().ok())
        })
        .unwrap_or(Tz::UTC)
}

/// A time zone by its name (`Pacific/Auckland`), or a city in it
/// (`Auckland`, `new york`), or an abbreviation Forge knows (`UTC`, `NZ`).
pub fn find_zone(name: &str) -> Result<Tz> {
    let name = name.trim();
    let want = name.to_ascii_lowercase().replace([' ', '-'], "_");
    let alias = match want.as_str() {
        "gmt" | "utc" | "z" => Some("UTC"),
        "nz" | "new_zealand" | "nzst" | "nzdt" => Some("Pacific/Auckland"),
        "uk" | "britain" | "england" => Some("Europe/London"),
        "pst" | "pdt" | "pacific" | "us_pacific" => Some("America/Los_Angeles"),
        "est" | "edt" | "eastern" | "us_eastern" => Some("America/New_York"),
        "cst" | "cdt" | "central" | "us_central" => Some("America/Chicago"),
        "mst" | "mdt" | "mountain" | "us_mountain" => Some("America/Denver"),
        "aest" | "aedt" | "sydney" => Some("Australia/Sydney"),
        "cet" | "cest" => Some("Europe/Paris"),
        "ist" | "india" => Some("Asia/Kolkata"),
        "jst" | "japan" => Some("Asia/Tokyo"),
        _ => None,
    };
    if let Some(a) = alias {
        return Ok(a.parse().expect("known zone"));
    }
    if let Ok(z) = name.parse::<Tz>() {
        return Ok(z);
    }
    chrono_tz::TZ_VARIANTS
        .iter()
        .find(|z| {
            z.name()
                .rsplit('/')
                .next()
                .is_some_and(|city| city.eq_ignore_ascii_case(&want))
        })
        .copied()
        .ok_or_else(|| {
            anyhow!("'{name}' is not a time zone Forge knows; use a name like Europe/London")
        })
}

/// One line for a model's instructions: the date and time now.
/// The country a time zone is in, for the common ones. Used to tell a
/// model where the person is, so it does not have to ask.
pub fn country_for_zone(zone: &str) -> Option<&'static str> {
    Some(match zone {
        "Pacific/Auckland" | "Pacific/Chatham" | "NZ" => "New Zealand",
        z if z.starts_with("Australia/") => "Australia",
        "Europe/London" | "GB" => "the United Kingdom",
        "Europe/Dublin" => "Ireland",
        "Europe/Paris" => "France",
        "Europe/Berlin" => "Germany",
        "Europe/Madrid" => "Spain",
        "Europe/Rome" => "Italy",
        "Europe/Amsterdam" => "the Netherlands",
        "Europe/Stockholm" => "Sweden",
        "Europe/Oslo" => "Norway",
        "Europe/Copenhagen" => "Denmark",
        "Europe/Zurich" => "Switzerland",
        "Asia/Tokyo" => "Japan",
        "Asia/Singapore" => "Singapore",
        "Asia/Kolkata" | "Asia/Calcutta" => "India",
        "Asia/Hong_Kong" => "Hong Kong",
        "Asia/Shanghai" => "China",
        "Asia/Seoul" => "South Korea",
        "Pacific/Fiji" => "Fiji",
        "Africa/Johannesburg" => "South Africa",
        "America/Toronto" | "America/Vancouver" | "America/Edmonton" | "America/Winnipeg"
        | "America/Halifax" | "America/St_Johns" | "America/Regina" => "Canada",
        "America/New_York"
        | "America/Chicago"
        | "America/Denver"
        | "America/Los_Angeles"
        | "America/Phoenix"
        | "America/Anchorage"
        | "Pacific/Honolulu"
        | "America/Detroit" => "the United States",
        _ => return None,
    })
}

pub fn now_line(zone: Tz) -> String {
    let now = Utc::now().with_timezone(&zone);
    format!(
        "It is now {} ({}, UTC{}). Use this for anything about today's date or time.",
        now.format("%A %-d %B %Y, %H:%M"),
        zone.name(),
        now.format("%:z")
    )
}

fn spec(name: &str, description: &str, parameters: Value) -> ToolSpec {
    ToolSpec {
        name: name.into(),
        description: description.into(),
        parameters,
    }
}

/// The everyday tools, as offered to a model.
pub fn specs() -> Vec<ToolSpec> {
    vec![
        spec(
            "current_time",
            "The current date and time: the person's own by default, or in another time zone or city.",
            json!({"type":"object","properties":{
                "timezone":{"type":"string","description":"Optional: a time zone such as Europe/London, or a city such as Tokyo."}}}),
        ),
        spec(
            "calculate",
            "Work out an arithmetic expression exactly, instead of doing sums in your head. \
             Supports + - * / % and ^ or ** for powers, brackets, sqrt, abs, round (round(x, 2) for \
             2 decimal places), floor, ceil, ln, log, log2, exp, sin, cos, tan (radians), min, max, \
             pi and e. Example: round((1250 * 0.15) + 2 ** 10, 2).",
            json!({"type":"object","properties":{"expression":{"type":"string"}},"required":["expression"]}),
        ),
        spec(
            "date_math",
            "Date sums: the date a number of days, weeks, months or years from a date, \
             and the days between two dates. Dates are YYYY-MM-DD; `date` defaults to today.",
            json!({"type":"object","properties":{
                "date":{"type":"string"},
                "add_days":{"type":"integer"},
                "add_weeks":{"type":"integer"},
                "add_months":{"type":"integer"},
                "add_years":{"type":"integer"},
                "until":{"type":"string","description":"Optional: another date, to count the days to it."}}}),
        ),
        spec(
            "system_info",
            "This PC: Windows version, processor, memory, graphics cards and how busy they are, each drive's free space, and the Forge version.",
            json!({"type":"object","properties":{}}),
        ),
    ]
}

/// Run an everyday tool. `zone` is the person's time zone.
pub fn run(name: &str, args: &Value, zone: Tz) -> Result<String> {
    let s = |key: &str| args.get(key).and_then(Value::as_str).map(str::trim);
    match name {
        "current_time" => {
            let z = match s("timezone").filter(|t| !t.is_empty()) {
                Some(t) => find_zone(t)?,
                None => zone,
            };
            Ok(describe_time(Utc::now(), z, zone))
        }
        "calculate" => {
            let expr = s("expression").ok_or_else(|| anyhow!("calculate needs an 'expression'"))?;
            let v = calculate(expr)?;
            Ok(format!("{expr} = {}", format_number(v)))
        }
        "date_math" => date_math(args, zone),
        "system_info" => Ok(system_info()),
        other => bail!("there is no everyday tool named '{other}'"),
    }
}

fn describe_time(now: DateTime<Utc>, z: Tz, home: Tz) -> String {
    let t = now.with_timezone(&z);
    let mut out = format!(
        "{} in {} (UTC{}).",
        t.format("%A %-d %B %Y, %H:%M:%S"),
        z.name(),
        t.format("%:z")
    );
    if z != home {
        let h = now.with_timezone(&home);
        out.push_str(&format!(
            " For the person ({}) it is {}.",
            home.name(),
            h.format("%A %-d %B, %H:%M")
        ));
    }
    out.push_str(&format!(" ISO 8601: {}.", t.to_rfc3339()));
    out
}

fn parse_date(s: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
        .map_err(|_| anyhow!("'{s}' is not a date written YYYY-MM-DD"))
}

fn date_math(args: &Value, zone: Tz) -> Result<String> {
    let today = Utc::now().with_timezone(&zone).date_naive();
    let date = match args.get("date").and_then(Value::as_str) {
        Some(d) if !d.trim().is_empty() => parse_date(d)?,
        _ => today,
    };
    let n = |key: &str| args.get(key).and_then(Value::as_i64).unwrap_or(0);
    let months = n("add_months") + 12 * n("add_years");
    let mut result = date;
    if months != 0 {
        let m = Months::new(months.unsigned_abs().min(12 * 10_000) as u32);
        result = if months > 0 {
            result.checked_add_months(m)
        } else {
            result.checked_sub_months(m)
        }
        .ok_or_else(|| anyhow!("that date is out of range"))?;
    }
    let days = n("add_days") + 7 * n("add_weeks");
    result = result
        .checked_add_signed(Duration::days(days.clamp(-3_650_000, 3_650_000)))
        .ok_or_else(|| anyhow!("that date is out of range"))?;
    let show = |d: NaiveDate| format!("{} ({})", d.format("%Y-%m-%d"), d.format("%A %-d %B %Y"));
    let mut out = Vec::new();
    if result != date || args.get("until").is_none() {
        out.push(format!("{} → {}", show(date), show(result)));
    }
    if let Some(until) = args.get("until").and_then(Value::as_str) {
        let to = parse_date(until)?;
        let d = (to - result).num_days();
        let weekdays = weekdays_between(result, to);
        out.push(format!(
            "From {} to {}: {d} days ({} weeks and {} days; {weekdays} weekdays, Monday to Friday).",
            show(result),
            show(to),
            d / 7,
            d % 7
        ));
    }
    if date == today && args.get("date").is_none() {
        out.push(format!("Today is {}.", show(today)));
    }
    Ok(out.join("\n"))
}

/// Weekdays from `a` up to but not including `b` (negative if `b` is earlier).
fn weekdays_between(a: NaiveDate, b: NaiveDate) -> i64 {
    let (from, to, sign) = if a <= b { (a, b, 1) } else { (b, a, -1) };
    let total = (to - from).num_days();
    let mut n = (total / 7) * 5;
    let mut d = from + Duration::days((total / 7) * 7);
    while d < to {
        if d.weekday().number_from_monday() <= 5 {
            n += 1;
        }
        d += Duration::days(1);
    }
    sign * n
}

fn system_info() -> String {
    use sysinfo::System;
    let mut sys = System::new();
    sys.refresh_memory();
    sys.refresh_cpu_all();
    let cpus = sys.cpus();
    let brand = cpus
        .first()
        .map(|c| c.brand().trim().to_string())
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| "unknown".into());
    let mut out = vec![
        format!(
            "System: {}",
            System::long_os_version().unwrap_or_else(|| std::env::consts::OS.into())
        ),
        format!("Processor: {brand}, {} logical cores", cpus.len()),
        format!(
            "Memory: {:.1} GB, of which {:.1} GB free",
            sys.total_memory() as f64 / 1e9,
            sys.available_memory() as f64 / 1e9
        ),
    ];
    let gpus = crate::Monitor::new().gpus();
    if gpus.is_empty() {
        out.push("Graphics: no NVIDIA readings".into());
    }
    for g in gpus {
        out.push(format!(
            "Graphics {}: {}, {:.1} of {:.1} GB VRAM in use{}{}",
            g.index,
            g.name,
            g.vram_used_mb as f64 / 1024.0,
            g.vram_total_mb as f64 / 1024.0,
            g.util_percent
                .map(|u| format!(", {u}% busy"))
                .unwrap_or_default(),
            g.temperature_c
                .map(|t| format!(", {t} °C"))
                .unwrap_or_default()
        ));
    }
    let disks = sysinfo::Disks::new_with_refreshed_list();
    for d in disks.list() {
        let total = d.total_space() as f64 / 1e9;
        if total < 1.0 {
            continue;
        }
        out.push(format!(
            "Drive {}: {:.0} GB free of {:.0} GB",
            d.mount_point().display(),
            d.available_space() as f64 / 1e9,
            total
        ));
    }
    out.push(format!(
        "Up for {} hours. Forge {}.",
        System::uptime() / 3600,
        crate::update::CURRENT_VERSION
    ));
    out.join("\n")
}

// ---------------------------------------------------------------------------
// The calculator: a small recursive-descent parser, so a model's sums are
// exact and nothing it writes is ever run as code.

/// Work out an arithmetic expression.
pub fn calculate(expr: &str) -> Result<f64> {
    if expr.len() > 1000 {
        bail!("that expression is too long");
    }
    let tokens = tokenize(expr)?;
    let mut p = Parser { tokens, pos: 0 };
    let v = p.sum()?;
    if p.pos != p.tokens.len() {
        bail!("could not understand '{}'", p.rest());
    }
    if v.is_nan() {
        bail!("the result is not a number");
    }
    if v.is_infinite() {
        bail!("the result is infinite (division by zero?)");
    }
    Ok(v)
}

/// A number written plainly: whole numbers exactly, others to 12 digits.
pub fn format_number(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        let s = format!("{:.12}", v);
        let s = s.trim_end_matches('0').trim_end_matches('.');
        if v.abs() >= 1e15 || (v != 0.0 && v.abs() < 1e-9) {
            format!("{v:e}")
        } else {
            s.to_string()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Name(String),
    Op(char),
}

fn tokenize(s: &str) -> Result<Vec<Tok>> {
    let mut out = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() || c == '_' {
            i += 1;
        } else if c.is_ascii_digit() || c == '.' {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_digit() || chars[i] == '.' || chars[i] == '_')
            {
                i += 1;
            }
            // An exponent: 1e6, 2.5E-3.
            if i < chars.len()
                && (chars[i] == 'e' || chars[i] == 'E')
                && chars
                    .get(i + 1)
                    .is_some_and(|n| n.is_ascii_digit() || *n == '-' || *n == '+')
            {
                i += 2;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let text: String = chars[start..i].iter().filter(|c| **c != '_').collect();
            out.push(Tok::Num(
                text.parse()
                    .map_err(|_| anyhow!("'{text}' is not a number"))?,
            ));
        } else if c.is_ascii_alphabetic() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_alphanumeric() {
                i += 1;
            }
            out.push(Tok::Name(
                chars[start..i]
                    .iter()
                    .collect::<String>()
                    .to_ascii_lowercase(),
            ));
        } else if c == '*' && chars.get(i + 1) == Some(&'*') {
            // Python's power, as models often write it.
            out.push(Tok::Op('^'));
            i += 2;
        } else if "+-*/%^(),×÷".contains(c) {
            out.push(Tok::Op(match c {
                '×' => '*',
                '÷' => '/',
                c => c,
            }));
            i += 1;
        } else {
            bail!("'{c}' is not something the calculator understands");
        }
    }
    Ok(out)
}

struct Parser {
    tokens: Vec<Tok>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos)
    }

    fn eat(&mut self, op: char) -> bool {
        if self.peek() == Some(&Tok::Op(op)) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn rest(&self) -> String {
        self.tokens[self.pos.min(self.tokens.len())..]
            .iter()
            .map(|t| match t {
                Tok::Num(n) => format_number(*n),
                Tok::Name(n) => n.clone(),
                Tok::Op(c) => c.to_string(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn sum(&mut self) -> Result<f64> {
        let mut v = self.product()?;
        loop {
            if self.eat('+') {
                v += self.product()?;
            } else if self.eat('-') {
                v -= self.product()?;
            } else {
                return Ok(v);
            }
        }
    }

    fn product(&mut self) -> Result<f64> {
        let mut v = self.unary()?;
        loop {
            if self.eat('*') {
                v *= self.unary()?;
            } else if self.eat('/') {
                v /= self.unary()?;
            } else if self.eat('%') {
                v %= self.unary()?;
            } else {
                return Ok(v);
            }
        }
    }

    fn unary(&mut self) -> Result<f64> {
        if self.eat('-') {
            return Ok(-self.unary()?);
        }
        if self.eat('+') {
            return self.unary();
        }
        self.power()
    }

    fn power(&mut self) -> Result<f64> {
        let base = self.atom()?;
        if self.eat('^') {
            // Right to left, and -2^2 is -(2^2) as usual.
            let exp = self.unary()?;
            return Ok(base.powf(exp));
        }
        Ok(base)
    }

    fn atom(&mut self) -> Result<f64> {
        match self.peek().cloned() {
            Some(Tok::Num(n)) => {
                self.pos += 1;
                Ok(n)
            }
            Some(Tok::Op('(')) => {
                self.pos += 1;
                let v = self.sum()?;
                if !self.eat(')') {
                    bail!("a bracket is not closed");
                }
                Ok(v)
            }
            Some(Tok::Name(name)) => {
                self.pos += 1;
                match name.as_str() {
                    "pi" => return Ok(std::f64::consts::PI),
                    "e" => return Ok(std::f64::consts::E),
                    _ => {}
                }
                if !self.eat('(') {
                    bail!("'{name}' needs brackets, like {name}(2)");
                }
                let mut args = vec![self.sum()?];
                while self.eat(',') {
                    args.push(self.sum()?);
                }
                if !self.eat(')') {
                    bail!("a bracket is not closed");
                }
                let one = |f: fn(f64) -> f64| -> Result<f64> {
                    match args.as_slice() {
                        [x] => Ok(f(*x)),
                        _ => bail!("{name} takes one number"),
                    }
                };
                match name.as_str() {
                    "sqrt" => one(f64::sqrt),
                    "abs" => one(f64::abs),
                    // round(x) or round(x, places), as in Python.
                    "round" => match args.as_slice() {
                        [x] => Ok(x.round()),
                        [x, places] if places.fract() == 0.0 && (0.0..=12.0).contains(places) => {
                            let k = 10f64.powi(*places as i32);
                            Ok((x * k).round() / k)
                        }
                        _ => bail!("round takes a number and, if you like, how many decimal places (0 to 12)"),
                    },
                    "floor" => one(f64::floor),
                    "ceil" => one(f64::ceil),
                    "ln" => one(f64::ln),
                    "log" | "log10" => one(f64::log10),
                    "log2" => one(f64::log2),
                    "exp" => one(f64::exp),
                    "sin" => one(f64::sin),
                    "cos" => one(f64::cos),
                    "tan" => one(f64::tan),
                    "asin" => one(f64::asin),
                    "acos" => one(f64::acos),
                    "atan" => one(f64::atan),
                    "min" => Ok(args.iter().copied().fold(f64::INFINITY, f64::min)),
                    "max" => Ok(args.iter().copied().fold(f64::NEG_INFINITY, f64::max)),
                    other => bail!("the calculator has no function '{other}'"),
                }
            }
            Some(t) => bail!("did not expect {t:?} here"),
            None => bail!("the expression ends too soon"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_come_out_right() {
        let c = |e: &str| calculate(e).unwrap();
        assert_eq!(c("1 + 2 * 3"), 7.0);
        assert_eq!(c("(1 + 2) * 3"), 9.0);
        assert_eq!(c("2 ^ 3 ^ 2"), 512.0);
        assert_eq!(c("-2 ^ 2"), -4.0);
        assert_eq!(c("10 % 4"), 2.0);
        assert_eq!(c("sqrt(81) + abs(-1)"), 10.0);
        assert_eq!(c("max(3, 9, 4) - min(2, 5)"), 7.0);
        assert_eq!(c("1_000_000 / 1e3"), 1000.0);
        assert_eq!(c("12 × 3 ÷ 4"), 9.0);
        // As models write it: Python's power and round to places.
        assert_eq!(c("2467*1024**3"), 2467.0 * 1024f64.powi(3));
        assert_eq!(c("2 ** 3 ** 2"), 512.0);
        assert_eq!(c("round(1.575 * 29.55 / 100, 2)"), 0.47);
        assert_eq!(c("round(100.5 - 9.2, 1)"), 91.3);
        assert!(calculate("round(1.5, 2, 3)").is_err());
        assert!((c("2 * pi") - std::f64::consts::TAU).abs() < 1e-12);
        assert_eq!(format_number(c("0.1 + 0.2")), "0.3");
        assert_eq!(format_number(c("1250 * 0.15")), "187.5");
        assert!(calculate("1 / 0").is_err());
        assert!(calculate("2 +").is_err());
        assert!(calculate("system(\"rm\")").is_err());
        assert!(calculate("(1 + 2").is_err());
    }

    #[test]
    fn zones_are_found_by_name_or_city() {
        assert_eq!(
            find_zone("Pacific/Auckland").unwrap(),
            Tz::Pacific__Auckland
        );
        assert_eq!(find_zone("auckland").unwrap(), Tz::Pacific__Auckland);
        assert_eq!(find_zone("New York").unwrap(), Tz::America__New_York);
        assert_eq!(find_zone("NZ").unwrap(), Tz::Pacific__Auckland);
        assert!(find_zone("Atlantis").is_err());
        assert_eq!(local_zone(Some("Pacific/Auckland")), Tz::Pacific__Auckland);
    }

    #[test]
    fn the_time_is_given_in_your_zone_and_another() {
        let at = "2026-11-30T01:30:00Z".parse::<DateTime<Utc>>().unwrap();
        let text = describe_time(at, Tz::Pacific__Auckland, Tz::Pacific__Auckland);
        assert!(
            text.starts_with("Monday 30 November 2026, 14:30:00 in Pacific/Auckland (UTC+13:00)"),
            "{text}"
        );
        let text = describe_time(at, Tz::Europe__London, Tz::Pacific__Auckland);
        assert!(text.contains("01:30:00 in Europe/London"), "{text}");
        assert!(
            text.contains("For the person (Pacific/Auckland) it is Monday 30 November, 14:30"),
            "{text}"
        );
        assert!(now_line(Tz::UTC).contains("(UTC, UTC+00:00)"));
    }

    #[test]
    fn date_sums() {
        let z = Tz::UTC;
        let out = run(
            "date_math",
            &json!({"date": "2026-01-31", "add_months": 1}),
            z,
        )
        .unwrap();
        assert!(out.contains("→ 2026-02-28"), "{out}");
        let out = run(
            "date_math",
            &json!({"date": "2026-11-30", "until": "2026-12-25"}),
            z,
        )
        .unwrap();
        assert!(
            out.contains("25 days (3 weeks and 4 days; 19 weekdays"),
            "{out}"
        );
        assert!(run("date_math", &json!({"date": "30/11/2026"}), z).is_err());
        assert!(run("calculate", &json!({"expression": "6*7"}), z)
            .unwrap()
            .ends_with("= 42"));
        assert!(run("system_info", &json!({}), z)
            .unwrap()
            .contains("Memory"));
    }
}
