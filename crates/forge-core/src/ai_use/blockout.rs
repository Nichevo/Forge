//! Block-out times: set windows of the week (weekday evenings, say) when
//! the apps you pick, Forge's own tasks, or both keep off the graphics
//! card. While one is on, the apps are paused through their
//! gpu-pause.json (as for a game) and Forge's tasks step aside and don't
//! start. When it ends, everything carries on by itself.
//!
//! Times are the PC's own local time. A window whose end is earlier than
//! its start runs past midnight (10 pm to 7 am); one whose start and end
//! are the same lasts the whole day.

use chrono::{Datelike, Duration, NaiveDateTime, NaiveTime, Timelike};
use serde::{Deserialize, Serialize};

/// The store setting with the list.
pub const KEY: &str = "gpu_blockouts";
/// Who [`Blockout::apps`] means when it holds this: every app Forge looks
/// after.
pub const ALL_APPS: &str = "*";
/// The end of every reason Forge gives for a block-out, so a pause file
/// can be told apart from one for a game.
pub const WHY_END: &str = "(your block-out times under GPU sharing)";

/// One block-out window, repeated each week on its days.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Blockout {
    pub id: u32,
    /// What you call it ("Evenings"); may be empty.
    pub name: String,
    /// Off keeps it listed without it doing anything.
    pub on: bool,
    /// The days it starts on: 0 is Monday, 6 is Sunday.
    pub days: Vec<u8>,
    /// Start and end, "HH:MM" in the PC's local time.
    pub from: String,
    pub to: String,
    /// Forge's own tasks keep off the GPU too.
    pub forge: bool,
    /// The apps that are paused, by key (lower-case name), or
    /// [`ALL_APPS`].
    pub apps: Vec<String>,
}

impl Default for Blockout {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            on: true,
            days: (0..7).collect(),
            from: "18:00".into(),
            to: "22:00".into(),
            forge: false,
            apps: vec![ALL_APPS.into()],
        }
    }
}

fn parse(t: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(t.trim(), "%H:%M").ok()
}

const DAY_NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

fn clock(t: NaiveTime) -> String {
    let h = t.hour();
    let (h12, ap) = match h {
        0 => (12, "am"),
        1..=11 => (h, "am"),
        12 => (12, "pm"),
        _ => (h - 12, "pm"),
    };
    if t.minute() == 0 {
        format!("{h12} {ap}")
    } else {
        format!("{h12}:{:02} {ap}", t.minute())
    }
}

impl Blockout {
    /// Why it can't be saved, in words; `None` when it can.
    pub fn problem(&self) -> Option<String> {
        if parse(&self.from).is_none() || parse(&self.to).is_none() {
            return Some("Give the start and end as a time, such as 18:00".into());
        }
        if self.days.is_empty() || self.days.iter().any(|d| *d > 6) {
            return Some("Pick at least one day".into());
        }
        if !self.forge && self.apps.iter().all(|a| a.trim().is_empty()) {
            return Some("Pick what keeps off the GPU: Forge's tasks, apps, or both".into());
        }
        if self.name.chars().count() > 60 {
            return Some("Keep the name under 60 characters".into());
        }
        None
    }

    /// It pauses the app with this key.
    pub fn covers(&self, key: &str) -> bool {
        self.apps
            .iter()
            .any(|a| a == ALL_APPS || a.trim().eq_ignore_ascii_case(key.trim()))
    }

    /// The window that holds `now` (local), as its start and end; `None`
    /// when it is off or `now` is outside it.
    pub fn window_at(&self, now: NaiveDateTime) -> Option<(NaiveDateTime, NaiveDateTime)> {
        if !self.on {
            return None;
        }
        let (from, to) = (parse(&self.from)?, parse(&self.to)?);
        let length = if to > from {
            to - from
        } else {
            // Past midnight, or the whole day when they are the same.
            to - from + Duration::days(1)
        };
        // It may have started today or yesterday.
        for back in 0..2 {
            let day = now.date() - Duration::days(back);
            let weekday = day.weekday().num_days_from_monday() as u8;
            if !self.days.contains(&weekday) {
                continue;
            }
            let start = day.and_time(from);
            let end = start + length;
            if start <= now && now < end {
                return Some((start, end));
            }
        }
        None
    }

    /// When it ends, if it is on at `now`; back-to-back windows (every day,
    /// all day) run on into each other.
    pub fn ends_at(&self, now: NaiveDateTime) -> Option<NaiveDateTime> {
        let (_, mut end) = self.window_at(now)?;
        for _ in 0..8 {
            match self.window_at(end) {
                Some((_, next)) if next > end => end = next,
                _ => break,
            }
        }
        Some(end)
    }

    /// When it next starts after `now` (local), within a week.
    pub fn next_start(&self, now: NaiveDateTime) -> Option<NaiveDateTime> {
        if !self.on {
            return None;
        }
        let from = parse(&self.from)?;
        (0..8)
            .map(|d| (now.date() + Duration::days(d)).and_time(from))
            .find(|s| {
                *s > now
                    && self
                        .days
                        .contains(&(s.date().weekday().num_days_from_monday() as u8))
            })
    }

    /// The days in words: "Every day", "Weekdays", "Mon, Wed".
    pub fn days_words(&self) -> String {
        let mut d = self.days.clone();
        d.sort_unstable();
        d.dedup();
        match d.as_slice() {
            [0, 1, 2, 3, 4, 5, 6] => "Every day".into(),
            [0, 1, 2, 3, 4] => "Weekdays".into(),
            [5, 6] => "Weekends".into(),
            _ => d
                .iter()
                .filter_map(|i| DAY_NAMES.get(*i as usize))
                .copied()
                .collect::<Vec<_>>()
                .join(", "),
        }
    }

    /// "Weekdays 6 pm to 10 pm".
    pub fn words(&self) -> String {
        let (Some(from), Some(to)) = (parse(&self.from), parse(&self.to)) else {
            return self.days_words();
        };
        if from == to {
            return format!("{} all day", self.days_words());
        }
        format!("{} {} to {}", self.days_words(), clock(from), clock(to))
    }

    /// What it is called: its name, or its times.
    pub fn label(&self) -> String {
        let n = self.name.trim();
        if n.is_empty() {
            self.words()
        } else {
            n.to_string()
        }
    }

    /// The reason Forge gives, in the apps' pause files and its own
    /// step-aside line.
    pub fn why(&self, ends: Option<NaiveDateTime>) -> String {
        let until = ends
            .map(|e| format!(" until {}", clock(e.time())))
            .unwrap_or_default();
        format!("block-out \"{}\"{until} {WHY_END}", self.label())
    }
}

/// The block-outs on at `now` (local).
pub fn active(list: &[Blockout], now: NaiveDateTime) -> Vec<&Blockout> {
    list.iter().filter(|b| b.window_at(now).is_some()).collect()
}

/// The first block-out on at `now` that keeps Forge's tasks off the GPU,
/// with the reason.
pub fn forge_why(list: &[Blockout], now: NaiveDateTime) -> Option<String> {
    active(list, now)
        .into_iter()
        .find(|b| b.forge)
        .map(|b| b.why(b.ends_at(now)))
}

/// The reason the app with this key is blocked out at `now`, if it is.
pub fn app_why(list: &[Blockout], key: &str, now: NaiveDateTime) -> Option<String> {
    active(list, now)
        .into_iter()
        .find(|b| b.covers(key))
        .map(|b| b.why(b.ends_at(now)))
}

pub fn load(store: &crate::store::Store) -> Vec<Blockout> {
    store
        .get_setting(KEY)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

pub fn save(store: &crate::store::Store, list: &[Blockout]) -> anyhow::Result<()> {
    store.set_setting(KEY, &serde_json::to_value(list)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    // 28 Dec 2026 is a Monday.
    fn at(day: u32, h: u32, m: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, day)
            .unwrap()
            .and_hms_opt(h, m, 0)
            .unwrap()
    }

    fn evenings() -> Blockout {
        Blockout {
            id: 1,
            days: vec![0, 1, 2, 3, 4],
            from: "18:00".into(),
            to: "22:00".into(),
            ..Default::default()
        }
    }

    #[test]
    fn weekday_evenings_are_on_only_in_their_hours() {
        let b = evenings();
        assert!(b.window_at(at(28, 17, 59)).is_none());
        assert!(b.window_at(at(28, 18, 0)).is_some());
        assert!(b.window_at(at(28, 21, 59)).is_some());
        assert!(b.window_at(at(28, 22, 0)).is_none());
        // Saturday 2 Jan 2027 is not a weekday.
        let sat = NaiveDate::from_ymd_opt(2027, 1, 2)
            .unwrap()
            .and_hms_opt(19, 0, 0)
            .unwrap();
        assert!(b.window_at(sat).is_none());
        assert_eq!(b.ends_at(at(28, 19, 0)), Some(at(28, 22, 0)));
        assert_eq!(b.words(), "Weekdays 6 pm to 10 pm");
        assert_eq!(b.next_start(at(28, 22, 30)), Some(at(29, 18, 0)));
        let off = Blockout { on: false, ..b };
        assert!(off.window_at(at(28, 19, 0)).is_none());
    }

    #[test]
    fn a_window_past_midnight_belongs_to_the_day_it_starts() {
        // Friday nights only: 10 pm Friday to 7 am Saturday.
        let b = Blockout {
            days: vec![4],
            from: "22:00".into(),
            to: "07:00".into(),
            ..Default::default()
        };
        // Fri 1 Jan 2027 23:00 and Sat 2 Jan 06:59 are in; Sat 22:30 isn't.
        let d = |day, h, m| {
            NaiveDate::from_ymd_opt(2027, 1, day)
                .unwrap()
                .and_hms_opt(h, m, 0)
                .unwrap()
        };
        assert!(b.window_at(d(1, 23, 0)).is_some());
        assert!(b.window_at(d(2, 6, 59)).is_some());
        assert!(b.window_at(d(2, 7, 0)).is_none());
        assert!(b.window_at(d(2, 22, 30)).is_none());
        assert_eq!(b.ends_at(d(1, 23, 0)), Some(d(2, 7, 0)));
        assert_eq!(b.words(), "Fri 10 pm to 7 am");
    }

    #[test]
    fn all_day_every_day_runs_on() {
        let b = Blockout {
            from: "00:00".into(),
            to: "00:00".into(),
            ..Default::default()
        };
        assert!(b.window_at(at(28, 3, 0)).is_some());
        assert_eq!(b.words(), "Every day all day");
        // Back-to-back days: it ends a week on at most, not at midnight.
        assert!(b.ends_at(at(28, 3, 0)).unwrap() > at(29, 0, 0));
    }

    #[test]
    fn who_it_covers_and_why() {
        let mut b = evenings();
        assert!(b.covers("newsdesk"));
        b.apps = vec!["worldmodel".into()];
        assert!(b.covers("Worldmodel"));
        assert!(!b.covers("newsdesk"));
        b.forge = true;
        b.name = "Family time".into();
        let list = vec![b.clone()];
        let why = forge_why(&list, at(28, 19, 0)).unwrap();
        assert_eq!(
            why,
            format!("block-out \"Family time\" until 10 pm {WHY_END}")
        );
        assert!(app_why(&list, "worldmodel", at(28, 19, 0)).is_some());
        assert!(app_why(&list, "newsdesk", at(28, 19, 0)).is_none());
        assert!(forge_why(&list, at(28, 12, 0)).is_none());
    }

    #[test]
    fn bad_ones_are_refused_in_words() {
        let mut b = evenings();
        assert_eq!(b.problem(), None);
        b.from = "6pm".into();
        assert!(b.problem().unwrap().contains("time"));
        b.from = "18:00".into();
        b.days.clear();
        assert!(b.problem().unwrap().contains("day"));
        b.days = vec![1];
        b.apps.clear();
        assert!(b.problem().unwrap().contains("Forge's tasks"));
        b.forge = true;
        assert_eq!(b.problem(), None);
    }
}
