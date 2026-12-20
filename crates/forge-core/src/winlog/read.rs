//! Reading the Windows event logs with `wevtutil`: new events since the
//! last look, and each log's state (switched off, needs admin, full and
//! overwriting, how far back it goes).

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::ai_use::sources::{parse_events_xml, parse_loose_time, WinEvent};
use crate::quiet::NoWindow;

/// The logs Forge reads, with a short name for each.
pub const LOGS: &[(&str, &str)] = &[
    ("System", "System"),
    ("Application", "Programs"),
    ("Microsoft-Windows-Windows Defender/Operational", "Defender"),
    (
        "Microsoft-Windows-WindowsUpdateClient/Operational",
        "Windows Update",
    ),
    (
        "Microsoft-Windows-Diagnostics-Performance/Operational",
        "Start-up times",
    ),
    ("Setup", "Setup"),
];

/// Information events worth keeping (starts, restarts, sleep, updates
/// installed, start-up times), as single IDs and ranges; every warning,
/// error and critical is read. Windows refuses a filter with too many
/// terms (26 failed on a real PC with a misleading "This operator is
/// unsupported" error; 15 worked), so keep this short.
const INFO_IDS: &str = "EventID=1 or EventID=12 or EventID=13 or EventID=19 or EventID=42 or EventID=1074 or EventID=6005 or EventID=6006 or (EventID>=100 and EventID<=110) or (EventID>=200 and EventID<=203)";

/// Most terms Forge puts in one filter.
pub const MAX_TERMS: usize = 20;

/// On the first look, how far back to read.
pub const FIRST_LOOK_DAYS: i64 = 90;

/// Most events read from one log in one call.
pub const BATCH: usize = 500;

/// The query for events after record `after` (0: the first look, which
/// reads `FIRST_LOOK_DAYS` back), oldest first.
pub fn query(after: u64) -> String {
    let ids = INFO_IDS;
    let when = if after == 0 {
        format!(
            " and TimeCreated[timediff(@SystemTime) <= {}]",
            FIRST_LOOK_DAYS * 86_400_000
        )
    } else {
        format!(" and EventRecordID > {after}")
    };
    format!("*[System[(Level=1 or Level=2 or Level=3 or {ids}){when}]]")
}

/// How many terms a filter has: each comparison counts once.
pub fn terms(query: &str) -> usize {
    query.matches(['=', '>', '<']).count()
        - query.matches(">=").count()
        - query.matches("<=").count()
}

/// Each event in wevtutil's XML with its data fields (for events whose
/// message is missing).
pub fn split_events(text: &str) -> Vec<(WinEvent, String)> {
    text.split("<Event ")
        .skip(1)
        .filter_map(|chunk| {
            let xml = format!("<Event {chunk}");
            let e = parse_events_xml(&xml).into_iter().next()?;
            Some((e, super::data_fields(&xml)))
        })
        .collect()
}

/// How one log is, for the page.
#[derive(Debug, Clone, Serialize, Default)]
pub struct LogState {
    pub log: String,
    pub label: String,
    /// ok, no_access, off, missing or error.
    pub status: String,
    pub note: String,
    /// The oldest event Windows still has in it.
    pub oldest: Option<DateTime<Utc>>,
    pub size_mb: f64,
    pub max_mb: f64,
    /// Full, and Windows overwrites the oldest events.
    pub full: bool,
    pub last_look: Option<DateTime<Utc>>,
    /// Events Forge kept from it in the last look.
    pub new_events: usize,
    /// The newest record number in the log (0: unknown). Lower than
    /// Forge's place in it means the log was cleared.
    pub newest_record: u64,
}

/// What a wevtutil failure means, in words.
pub fn error_state(err: &str) -> (&'static str, String) {
    let l = err.to_lowercase();
    if l.contains("access is denied") || l.contains("access denied") {
        (
            "no_access",
            "Needs admin: Windows only lets administrators read this log. Forge runs as you, so it skips it.".into(),
        )
    } else if l.contains("could not be found") || l.contains("not found") {
        ("missing", "This log isn't on this PC.".into())
    } else {
        ("error", err.chars().take(200).collect())
    }
}

/// `wevtutil gl` and `gli` output: enabled, max size, whether it keeps old
/// events (retention), file size.
pub fn parse_log_settings(gl: &str, gli: &str) -> (bool, u64, bool, u64) {
    let field = |text: &str, name: &str| {
        text.lines().find_map(|l| {
            let l = l.trim();
            l.strip_prefix(name)
                .and_then(|v| v.strip_prefix(':'))
                .map(|v| v.trim().to_string())
        })
    };
    let enabled = field(gl, "enabled").is_none_or(|v| v == "true");
    let max = field(gl, "maxSize")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let retention = field(gl, "retention").is_some_and(|v| v == "true");
    let size = field(gli, "fileSize")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    (enabled, max, retention, size)
}

/// The newest record number from `wevtutil gli` (oldest + count - 1).
pub fn newest_record(gli: &str) -> u64 {
    let field = |name: &str| -> u64 {
        gli.lines()
            .find_map(|l| {
                l.trim()
                    .strip_prefix(name)?
                    .strip_prefix(':')?
                    .trim()
                    .parse()
                    .ok()
            })
            .unwrap_or(0)
    };
    let (oldest, count) = (field("oldestRecordNumber"), field("numberOfLogRecords"));
    if count == 0 {
        0
    } else {
        oldest + count - 1
    }
}

async fn wevtutil(args: &[&str]) -> Result<String> {
    if !cfg!(windows) {
        bail!("The Windows event log is only on Windows");
    }
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(180),
        tokio::process::Command::new("wevtutil")
            .args(args)
            .no_window()
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("wevtutil took too long")?
    .context("could not run wevtutil")?;
    if !out.status.success() {
        bail!(
            "{}",
            String::from_utf8_lossy(&out.stderr)
                .trim()
                .chars()
                .take(300)
                .collect::<String>()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Up to `BATCH` events from `log` after record `after`, oldest first.
pub async fn read_after(log: &str, after: u64) -> Result<Vec<(WinEvent, String)>> {
    let q = format!("/q:{}", query(after));
    let c = format!("/c:{BATCH}");
    let text = wevtutil(&["qe", log, &q, "/f:RenderedXml", &c]).await?;
    Ok(split_events(&text))
}

/// The log's settings, size and oldest event.
pub async fn state(log: &str, label: &str) -> LogState {
    let mut s = LogState {
        log: log.to_string(),
        label: label.to_string(),
        status: "ok".into(),
        ..Default::default()
    };
    let gl = match wevtutil(&["gl", log]).await {
        Ok(t) => t,
        Err(e) => {
            let (st, note) = error_state(&e.to_string());
            s.status = st.into();
            s.note = note;
            return s;
        }
    };
    let gli = wevtutil(&["gli", log]).await.unwrap_or_default();
    let (enabled, max, retention, size) = parse_log_settings(&gl, &gli);
    s.newest_record = newest_record(&gli);
    s.max_mb = max as f64 / 1_048_576.0;
    s.size_mb = size as f64 / 1_048_576.0;
    if !enabled {
        s.status = "off".into();
        s.note = "Switched off on this PC, so Windows writes nothing to it.".into();
        return s;
    }
    s.full = !retention && max > 0 && size * 100 >= max * 97;
    if s.full {
        s.note = format!(
            "Full at its {:.0} MB limit: Windows overwrites the oldest events. Forge keeps its own copy for trends.",
            s.max_mb
        );
    }
    // The oldest event (no /rd: oldest first).
    if let Ok(text) = wevtutil(&["qe", log, "/c:1", "/f:RenderedXml"]).await {
        s.oldest = text
            .split("SystemTime='")
            .nth(1)
            .or_else(|| text.split("SystemTime=\"").nth(1))
            .and_then(|r| r.split(['\'', '"']).next())
            .and_then(parse_loose_time);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queries_and_settings() {
        let q = query(0);
        assert!(q.contains("timediff(@SystemTime) <= 7776000000"));
        assert!(q.contains("EventID=1074"));
        assert!(query(55).contains("EventRecordID > 55"));
        // Windows refuses long filters.
        assert!(terms(&query(0)) <= MAX_TERMS, "{}", terms(&query(0)));
        assert!(terms(&query(55)) <= MAX_TERMS);
        assert_eq!(terms("Level=1 or (EventID>=100 and EventID<=110)"), 3);
        let gl = "name: Application\nenabled: true\ntype: Admin\nlogging:\n  logFileName: x\n  retention: false\n  autoBackup: false\n  maxSize: 20971520\n";
        let gli = "creationTime: 2026-01-01\nfileSize: 20975616\nnumberOfLogRecords: 12631\noldestRecordNumber: 100\n";
        assert_eq!(newest_record(gli), 12730);
        let (en, max, ret, size) = parse_log_settings(gl, gli);
        assert!(en && !ret && max == 20_971_520 && size == 20_975_616);
        assert_eq!(
            error_state("Failed to read: Access is denied.").0,
            "no_access"
        );
        assert_eq!(
            error_state("The specified channel could not be found.").0,
            "missing"
        );
    }

    #[test]
    fn nvidia_events_fall_back_to_their_data() {
        let xml = r"<Event xmlns='x'><System><Provider Name='nvlddmkm'/><EventID Qualifiers='49322'>153</EventID><Level>2</Level><TimeCreated SystemTime='2026-12-08T02:41:10.5Z'/><EventRecordID>9912</EventRecordID></System><EventData><Data>\Device\Video3</Data><Data>Error occurred on GPUID: 100</Data><Binary>00</Binary></EventData><RenderingInfo Culture='en-US'><Message>The description for Event ID 153 from source nvlddmkm cannot be found.</Message></RenderingInfo></Event>";
        let list = split_events(xml);
        assert_eq!(list.len(), 1);
        let kept = super::super::keep("System", &list[0].0, &list[0].1).unwrap();
        assert_eq!(kept.kind, "gpu_driver_error");
        assert!(
            kept.message.contains("Error occurred on GPUID: 100"),
            "{}",
            kept.message
        );
    }
}
