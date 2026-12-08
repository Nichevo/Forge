//! Lines in the service log (`forged.log`), each starting with the time.
//!
//! The service's output is sent to `forged.log`, so every line the service
//! prints goes through [`log_out!`](crate::log_out) or
//! [`log_err!`](crate::log_err), which put this PC's local time and its
//! offset from UTC in front: `2026-12-08 22:07:31 +13:00 ...`.

use chrono::{DateTime, Local, TimeZone};

/// The time at the start of a log line, for `at`.
pub fn stamp_at<Tz: TimeZone>(at: &DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    at.format("%Y-%m-%d %H:%M:%S %:z").to_string()
}

/// The time at the start of a log line, now.
pub fn stamp() -> String {
    stamp_at(&Local::now())
}

/// Put the time in front of every line of `text`, so a message that runs
/// over several lines still reads as one entry.
pub fn stamped(text: &str) -> String {
    let at = stamp();
    let mut out = String::with_capacity(text.len() + 32);
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&at);
        out.push(' ');
        out.push_str(line);
    }
    out
}

/// Print a line to the service log (standard output), with the time.
#[macro_export]
macro_rules! log_out {
    ($($arg:tt)*) => {
        println!("{}", $crate::logline::stamped(&format!($($arg)*)))
    };
}

/// Print a line to the service log (standard error), with the time.
#[macro_export]
macro_rules! log_err {
    ($($arg:tt)*) => {
        eprintln!("{}", $crate::logline::stamped(&format!($($arg)*)))
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    #[test]
    fn lines_start_with_local_time_and_offset() {
        let nz = FixedOffset::east_opt(13 * 3600).unwrap();
        let at = nz.with_ymd_and_hms(2026, 12, 8, 22, 7, 31).unwrap();
        assert_eq!(stamp_at(&at), "2026-12-08 22:07:31 +13:00");
        let s = stamped("first\nsecond");
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines
            .iter()
            .all(|l| l.len() > 26 && l.as_bytes()[4] == b'-'));
        assert!(lines[0].ends_with(" first") && lines[1].ends_with(" second"));
    }
}
