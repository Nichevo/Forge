//! Noticing when Edge, which draws Forge's window, crashes.
//!
//! The window is Edge in app mode with its own profile in `data/window`
//! (see the daemon's `desktop.rs`). When Edge crashes, its crash reporter
//! leaves one minidump per crashed part in `window/Crashpad/reports`, and
//! nothing else tells Forge: the service and tasks carry on, but the window
//! is gone or blank. Dumps written within a couple of minutes of each other
//! are one crash.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// The settings key: the newest dump already reported.
pub const SEEN_KEY: &str = "window_crash_seen";

/// Dumps this close together are one crash.
const SAME_CRASH_SECS: i64 = 120;

/// How far back the first look goes, so a crash just before an update
/// still shows once, but months of old dumps don't.
const FIRST_LOOK_HOURS: i64 = 24;

/// Crashpad writes its annotations near the end of a dump.
const TAIL_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowCrash {
    /// When the first dump of this crash was written.
    pub at: DateTime<Utc>,
    /// When the last one was.
    pub last: DateTime<Utc>,
    /// The parts of Edge that crashed: "gpu-process", "renderer", …
    pub parts: Vec<String>,
    /// Edge's version, when a dump says it.
    pub version: Option<String>,
}

pub fn reports_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("window").join("Crashpad").join("reports")
}

/// Crashes with a dump newer than `seen` (or from the last day, on the
/// first look), oldest first.
pub fn new_crashes(data_dir: &Path, seen: Option<DateTime<Utc>>) -> Vec<WindowCrash> {
    let since = seen.unwrap_or_else(|| Utc::now() - Duration::hours(FIRST_LOOK_HOURS));
    let Ok(entries) = std::fs::read_dir(reports_dir(data_dir)) else {
        return Vec::new();
    };
    let mut dumps: Vec<(DateTime<Utc>, PathBuf)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dmp")))
        .filter_map(|p| {
            let at: DateTime<Utc> = std::fs::metadata(&p).ok()?.modified().ok()?.into();
            (at > since).then_some((at, p))
        })
        .collect();
    dumps.sort();
    let found: Vec<(DateTime<Utc>, Annotations)> = dumps
        .into_iter()
        .map(|(at, p)| (at, read_annotations(&p)))
        .collect();
    group(&found)
}

/// What one dump says about itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Annotations {
    pub ptype: Option<String>,
    pub version: Option<String>,
}

fn read_annotations(path: &Path) -> Annotations {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return Annotations::default();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)));
    let mut buf = Vec::new();
    let _ = f.take(TAIL_BYTES).read_to_end(&mut buf);
    parse_annotations(&buf)
}

/// Crashpad keeps each annotation as a 4-byte length and the key, then a
/// 4-byte length and the value.
pub fn parse_annotations(buf: &[u8]) -> Annotations {
    Annotations {
        ptype: value_after(buf, b"ptype"),
        version: value_after(buf, b"ver"),
    }
}

fn value_after(buf: &[u8], key: &[u8]) -> Option<String> {
    let mut needle = (key.len() as u32).to_le_bytes().to_vec();
    needle.extend_from_slice(key);
    let at = buf.windows(needle.len()).position(|w| w == needle)? + needle.len();
    let n = u32::from_le_bytes(buf.get(at..at + 4)?.try_into().ok()?) as usize;
    if n == 0 || n > 200 {
        return None;
    }
    let v = std::str::from_utf8(buf.get(at + 4..at + 4 + n)?).ok()?;
    let v = v.trim_matches(char::from(0)).trim();
    (!v.is_empty() && v.chars().all(|c| c.is_ascii_graphic())).then(|| v.to_string())
}

/// Dumps a couple of minutes apart at most make one crash.
pub fn group(dumps: &[(DateTime<Utc>, Annotations)]) -> Vec<WindowCrash> {
    let mut out: Vec<WindowCrash> = Vec::new();
    for (at, a) in dumps {
        let part = a.ptype.clone().unwrap_or_else(|| "browser".into());
        match out.last_mut() {
            Some(c) if (*at - c.last).num_seconds() <= SAME_CRASH_SECS => {
                c.last = *at;
                c.parts.push(part);
                if c.version.is_none() {
                    c.version = a.version.clone();
                }
            }
            _ => out.push(WindowCrash {
                at: *at,
                last: *at,
                parts: vec![part],
                version: a.version.clone(),
            }),
        }
    }
    out
}

/// The crashed parts in plain words, most first: "8 parts (the page 4
/// times, the drawing part, …)".
pub fn parts_in_words(parts: &[String]) -> String {
    let word = |p: &str| match p {
        "gpu-process" => "the drawing part (GPU)",
        "renderer" => "the page",
        "utility" => "a helper",
        "browser" => "Edge's main part",
        "crashpad-handler" => "the crash reporter",
        _ => "another part",
    };
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for p in parts {
        let w = word(p);
        match counts.iter_mut().find(|(x, _)| *x == w) {
            Some((_, n)) => *n += 1,
            None => counts.push((w, 1)),
        }
    }
    counts.sort_by_key(|c| std::cmp::Reverse(c.1));
    let list: Vec<String> = counts
        .iter()
        .map(|(w, n)| {
            if *n > 1 {
                format!("{w} ×{n}")
            } else {
                w.to_string()
            }
        })
        .collect();
    if parts.len() == 1 {
        list.join("")
    } else {
        format!("{} parts at once: {}", parts.len(), list.join(", "))
    }
}

/// Did the crash take the whole window down? Edge's main part leaves no
/// dump of its own, but when the drawing part and the page go together the
/// window is gone or blank.
pub fn whole_window(c: &WindowCrash) -> bool {
    let has = |p: &str| c.parts.iter().any(|x| x == p);
    has("browser") || (has("gpu-process") && has("renderer"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ann(key: &str, value: &str) -> Vec<u8> {
        let mut b = (key.len() as u32).to_le_bytes().to_vec();
        b.extend_from_slice(key.as_bytes());
        b.extend_from_slice(&(value.len() as u32).to_le_bytes());
        b.extend_from_slice(value.as_bytes());
        b
    }

    #[test]
    fn reads_the_crashed_part_and_version() {
        let mut buf = b"junk\x00\x00".to_vec();
        buf.extend(ann("plat", "Win64"));
        buf.extend(ann("ptype", "gpu-process"));
        buf.extend(ann("ver", "159.0.4402.78"));
        let a = parse_annotations(&buf);
        assert_eq!(a.ptype.as_deref(), Some("gpu-process"));
        assert_eq!(a.version.as_deref(), Some("159.0.4402.78"));
        assert_eq!(parse_annotations(b"nothing here"), Annotations::default());
    }

    #[test]
    fn dumps_close_together_are_one_crash() {
        let t = |s: i64| DateTime::from_timestamp(1_800_000_000 + s, 0).unwrap();
        let a = |p: &str| Annotations {
            ptype: Some(p.into()),
            version: None,
        };
        let crashes = group(&[
            (t(0), a("gpu-process")),
            (t(1), a("renderer")),
            (t(2), a("renderer")),
            (t(3), a("utility")),
            (t(3600), a("renderer")),
        ]);
        assert_eq!(crashes.len(), 2);
        assert_eq!(crashes[0].parts.len(), 4);
        assert!(whole_window(&crashes[0]));
        assert!(!whole_window(&crashes[1]));
        assert_eq!(
            parts_in_words(&crashes[0].parts),
            "4 parts at once: the page ×2, the drawing part (GPU), a helper"
        );
        assert_eq!(parts_in_words(&crashes[1].parts), "the page");
    }

    #[test]
    fn finds_new_dumps_in_the_window_profile() {
        let dir = std::env::temp_dir().join(format!("forge-wincrash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let reports = reports_dir(&dir);
        std::fs::create_dir_all(&reports).unwrap();
        let mut body = vec![0u8; 100];
        body.extend(ann("ptype", "renderer"));
        std::fs::write(reports.join("a.dmp"), &body).unwrap();
        std::fs::write(reports.join("notes.txt"), b"not a dump").unwrap();
        let found = new_crashes(&dir, None);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].parts, vec!["renderer".to_string()]);
        // Already reported: nothing new.
        assert!(new_crashes(&dir, Some(found[0].last)).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
