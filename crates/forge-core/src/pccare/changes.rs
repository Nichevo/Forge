//! What changed on the PC: graphics drivers, Windows updates, programs
//! installed, updated or removed, start-up apps and the BIOS. Each checkup
//! keeps a snapshot; what differs from the last one becomes a change. The
//! first snapshot also brings in the last 90 days that Windows dated
//! itself (installs and updates), so the timeline isn't empty on day one.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use super::facts::Facts;

/// One change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    #[serde(default)]
    pub id: i64,
    pub at: DateTime<Utc>,
    /// driver, windows_update, installed, updated, removed, startup, bios.
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    /// Stable: the same change is kept once.
    pub key: String,
    /// Forge only knows the day, not the time.
    #[serde(default)]
    pub day_only: bool,
}

/// What a snapshot keeps.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub at: Option<DateTime<Utc>>,
    /// Program name to version.
    pub programs: BTreeMap<String, String>,
    pub hotfixes: Vec<String>,
    /// Graphics adapter to driver version.
    pub drivers: BTreeMap<String, String>,
    pub startup: Vec<String>,
    pub bios: Option<String>,
}

impl Snapshot {
    pub fn of(f: &Facts, at: DateTime<Utc>) -> Self {
        let mut startup: Vec<String> = f
            .startup
            .iter()
            .filter(|s| s.enabled)
            .map(|s| s.name.clone())
            .collect();
        startup.sort();
        startup.dedup();
        let mut hotfixes: Vec<String> = f.hotfixes.iter().map(|h| h.id.clone()).collect();
        hotfixes.sort();
        hotfixes.dedup();
        Self {
            at: Some(at),
            programs: f
                .programs
                .iter()
                .map(|p| (p.name.clone(), p.version.clone()))
                .collect(),
            hotfixes,
            drivers: f
                .video
                .iter()
                .filter(|v| !v.driver.is_empty())
                .map(|v| (v.name.clone(), v.driver.clone()))
                .collect(),
            startup,
            bios: f.bios.clone().filter(|b| !b.is_empty()),
        }
    }
}

/// A day Windows wrote down (yyyymmdd or yyyy-mm-dd), as noon UTC on that
/// day so it lands on the right day in New Zealand and Europe alike.
pub fn day(text: &str) -> Option<DateTime<Utc>> {
    let t = text.trim();
    let d = NaiveDate::parse_from_str(t, "%Y%m%d")
        .or_else(|_| NaiveDate::parse_from_str(t, "%Y-%m-%d"))
        .ok()?;
    Utc.from_local_datetime(&d.and_hms_opt(12, 0, 0)?).single()
}

/// NVIDIA's driver number from Windows' (32.0.15.7216 is 572.16).
pub fn nvidia_version(windows: &str) -> Option<String> {
    let digits: String = windows
        .split('.')
        .rev()
        .take(2)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if digits.len() < 5 || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let n = &digits[digits.len() - 5..];
    Some(format!("{}.{}", &n[..3], &n[3..]))
}

fn driver_words(adapter: &str, version: &str) -> String {
    match nvidia_version(version).filter(|_| adapter.contains("NVIDIA")) {
        Some(v) => format!("NVIDIA driver {v}"),
        None => format!("{adapter} driver {version}"),
    }
}

/// The changes since the last snapshot. With no last snapshot: what
/// Windows dated in the 90 days before `now`.
pub fn diff(old: Option<&Snapshot>, f: &Facts, now: DateTime<Utc>) -> Vec<Change> {
    let mut out = Vec::new();
    let new = Snapshot::of(f, now);
    let installed: BTreeMap<&str, Option<DateTime<Utc>>> = f
        .programs
        .iter()
        .map(|p| (p.name.as_str(), p.installed.as_deref().and_then(day)))
        .collect();
    let hotfix_day: BTreeMap<&str, (Option<DateTime<Utc>>, Option<&str>)> = f
        .hotfixes
        .iter()
        .map(|h| {
            (
                h.id.as_str(),
                (h.installed.as_deref().and_then(day), h.what.as_deref()),
            )
        })
        .collect();
    let push = |out: &mut Vec<Change>,
                at: DateTime<Utc>,
                day_only: bool,
                kind: &str,
                title: String,
                detail: String,
                key: String| {
        out.push(Change {
            id: 0,
            at,
            kind: kind.into(),
            title,
            detail,
            key,
            day_only,
        });
    };
    let Some(old) = old else {
        let since = now - Duration::days(90);
        for p in &f.programs {
            if let Some(at) = installed
                .get(p.name.as_str())
                .copied()
                .flatten()
                .filter(|a| *a >= since && *a <= now)
            {
                push(
                    &mut out,
                    at,
                    true,
                    "installed",
                    format!("{} installed or updated", p.name),
                    version_words(&p.version),
                    format!("program:{}:{}", p.name, p.version),
                );
            }
        }
        for h in &f.hotfixes {
            if let Some(at) = h
                .installed
                .as_deref()
                .and_then(day)
                .filter(|a| *a >= since && *a <= now)
            {
                push(
                    &mut out,
                    at,
                    true,
                    "windows_update",
                    format!("Windows update {}", h.id),
                    h.what.clone().unwrap_or_default(),
                    format!("hotfix:{}", h.id),
                );
            }
        }
        for v in &f.video {
            if let Some(at) = v
                .driver_date
                .as_deref()
                .and_then(day)
                .filter(|a| *a >= since && *a <= now)
            {
                push(
                    &mut out,
                    at,
                    true,
                    "driver",
                    driver_words(&v.name, &v.driver),
                    format!("{} (the driver's own date)", v.name),
                    format!("driver:{}:{}", v.name, v.driver),
                );
            }
        }
        return out;
    };
    // A change seen now happened since the last look: Windows' own day
    // when it gives one within that time, else now.
    let when = |d: Option<DateTime<Utc>>| -> (DateTime<Utc>, bool) {
        match d.filter(|d| old.at.is_none_or(|o| *d >= o - Duration::days(1)) && *d <= now) {
            Some(d) => (d, true),
            None => (now, false),
        }
    };
    for (name, ver) in &new.programs {
        match old.programs.get(name) {
            None => {
                let (at, d) = when(installed.get(name.as_str()).copied().flatten());
                push(
                    &mut out,
                    at,
                    d,
                    "installed",
                    format!("{name} installed"),
                    version_words(ver),
                    format!("program:{name}:{ver}"),
                );
            }
            Some(was) if was != ver => {
                let (at, d) = when(installed.get(name.as_str()).copied().flatten());
                push(
                    &mut out,
                    at,
                    d,
                    "updated",
                    format!("{name} updated"),
                    format!("{was} → {ver}"),
                    format!("program:{name}:{ver}"),
                );
            }
            _ => {}
        }
    }
    for name in old
        .programs
        .keys()
        .filter(|n| !new.programs.contains_key(*n))
    {
        push(
            &mut out,
            now,
            false,
            "removed",
            format!("{name} removed"),
            String::new(),
            format!("removed:{name}:{}", now.date_naive()),
        );
    }
    for id in new.hotfixes.iter().filter(|h| !old.hotfixes.contains(h)) {
        let (d, what) = hotfix_day.get(id.as_str()).copied().unwrap_or((None, None));
        let (at, day_only) = when(d);
        push(
            &mut out,
            at,
            day_only,
            "windows_update",
            format!("Windows update {id}"),
            what.unwrap_or("").into(),
            format!("hotfix:{id}"),
        );
    }
    for (adapter, ver) in &new.drivers {
        if old.drivers.get(adapter).is_some_and(|was| was != ver)
            || !old.drivers.contains_key(adapter)
        {
            let was = old
                .drivers
                .get(adapter)
                .map(|w| driver_words(adapter, w))
                .unwrap_or_default();
            push(
                &mut out,
                now,
                false,
                "driver",
                driver_words(adapter, ver),
                if was.is_empty() {
                    adapter.clone()
                } else {
                    format!("was {was}")
                },
                format!("driver:{adapter}:{ver}"),
            );
        }
    }
    for s in new.startup.iter().filter(|s| !old.startup.contains(s)) {
        push(
            &mut out,
            now,
            false,
            "startup",
            format!("{s} now starts with Windows"),
            String::new(),
            format!("startup:{s}:{}", now.date_naive()),
        );
    }
    if let (Some(was), Some(is)) = (&old.bios, &new.bios) {
        if was != is {
            push(
                &mut out,
                now,
                false,
                "bios",
                format!("BIOS updated to {is}"),
                format!("was {was}"),
                format!("bios:{is}"),
            );
        }
    }
    out
}

fn version_words(v: &str) -> String {
    if v.is_empty() {
        String::new()
    } else {
        format!("version {v}")
    }
}

/// The changes between two times, for "what changed before it got slower".
/// Program updates Windows didn't date are counted on the day Forge saw
/// them.
pub fn between<'a>(list: &'a [Change], from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<&'a Change> {
    let from = from - Duration::hours(12);
    let mut out: Vec<&Change> = list.iter().filter(|c| c.at >= from && c.at <= to).collect();
    // Drivers and Windows updates first: they move game speed most.
    let rank = |k: &str| match k {
        "driver" => 0,
        "bios" => 1,
        "windows_update" => 2,
        _ => 3,
    };
    out.sort_by_key(|c| (rank(&c.kind), c.at));
    out
}

#[cfg(test)]
mod tests {
    use super::super::facts::{Hotfix, Program, Startup, Video};
    use super::*;

    fn facts() -> Facts {
        Facts {
            programs: vec![
                Program {
                    name: "Steam".into(),
                    version: "2.10".into(),
                    installed: Some("20261101".into()),
                },
                Program {
                    name: "Old Tool".into(),
                    version: "1".into(),
                    installed: None,
                },
            ],
            hotfixes: vec![Hotfix {
                id: "KB1".into(),
                installed: Some("2026-12-10".into()),
                what: Some("Security Update".into()),
            }],
            video: vec![Video {
                name: "NVIDIA GeForce RTX 5090".into(),
                driver: "32.0.15.7216".into(),
                driver_date: Some("2026-12-03".into()),
            }],
            startup: vec![Startup {
                name: "Steam".into(),
                command: String::new(),
                enabled: true,
            }],
            bios: Some("F12".into()),
            ..Default::default()
        }
    }

    fn at(day: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, day, 9, 0, 0).unwrap()
    }

    #[test]
    fn nvidia_numbers_from_windows_numbers() {
        assert_eq!(nvidia_version("32.0.15.7216").as_deref(), Some("572.16"));
        assert_eq!(nvidia_version("31.0.15.5222").as_deref(), Some("552.22"));
        assert_eq!(nvidia_version("10.1"), None);
    }

    #[test]
    fn the_first_look_brings_in_what_windows_dated() {
        let ch = diff(None, &facts(), at(20));
        let kinds: Vec<&str> = ch.iter().map(|c| c.kind.as_str()).collect();
        assert_eq!(kinds, ["installed", "windows_update", "driver"]);
        assert!(ch.iter().all(|c| c.day_only));
        assert_eq!(ch[2].title, "NVIDIA driver 572.16");
    }

    #[test]
    fn later_looks_find_what_differs() {
        let f = facts();
        let old = Snapshot::of(&f, at(18));
        let mut g = f.clone();
        g.programs[0].version = "2.11".into();
        g.programs.remove(1);
        g.programs.push(Program {
            name: "Game".into(),
            version: "1.0".into(),
            installed: Some("20261219".into()),
        });
        g.hotfixes.push(Hotfix {
            id: "KB2".into(),
            installed: Some("2026-12-19".into()),
            what: None,
        });
        g.video[0].driver = "32.0.15.7247".into();
        g.startup.push(Startup {
            name: "Helper".into(),
            command: String::new(),
            enabled: true,
        });
        g.startup.push(Startup {
            name: "Off".into(),
            command: String::new(),
            enabled: false,
        });
        g.bios = Some("F13".into());
        let ch = diff(Some(&old), &g, at(20));
        let titles: Vec<&str> = ch.iter().map(|c| c.title.as_str()).collect();
        assert!(titles.contains(&"Game installed"));
        assert!(titles.contains(&"Steam updated"));
        assert!(titles.contains(&"Old Tool removed"));
        assert!(titles.contains(&"Windows update KB2"));
        assert!(titles.contains(&"NVIDIA driver 572.47"));
        assert!(titles.contains(&"Helper now starts with Windows"));
        assert!(titles.contains(&"BIOS updated to F13"));
        assert!(!titles.iter().any(|t| t.contains("Off")));
        let game = ch.iter().find(|c| c.title == "Game installed").unwrap();
        assert!(game.day_only, "Windows dated it within the gap");
        let drv = ch.iter().find(|c| c.kind == "driver").unwrap();
        assert_eq!(drv.detail, "was NVIDIA driver 572.16");
        // Nothing changed: nothing found.
        assert!(diff(Some(&Snapshot::of(&g, at(20))), &g, at(21)).is_empty());
    }

    #[test]
    fn drivers_come_first_between_two_times() {
        let list = vec![
            Change {
                id: 1,
                at: at(17),
                kind: "updated".into(),
                title: "App".into(),
                detail: String::new(),
                key: "a".into(),
                day_only: false,
            },
            Change {
                id: 2,
                at: at(18),
                kind: "driver".into(),
                title: "Driver".into(),
                detail: String::new(),
                key: "b".into(),
                day_only: false,
            },
            Change {
                id: 3,
                at: at(25),
                kind: "driver".into(),
                title: "Later".into(),
                detail: String::new(),
                key: "c".into(),
                day_only: false,
            },
        ];
        let got = between(&list, at(16), at(19));
        assert_eq!(got.iter().map(|c| c.id).collect::<Vec<_>>(), [2, 1]);
    }
}
