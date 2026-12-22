//! Outside tools report in: Claude Code, Codex, a script of yours or any
//! program says when it is working, waiting for you or done, with
//! `forge outside waiting --tool "Claude Code"` or `POST /api/outside`.
//! Forge shows the ones waiting under Home's Needs you (and counts them for
//! the tray's dot), and the rest on Home's Working now.
//!
//! The board lives in the service's memory: a restart clears it, and each
//! tool says how it is again the next time something changes.

use std::collections::HashMap;

use anyhow::{bail, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// How long a "done" stays on the board.
pub const DONE_KEPT_MINUTES: i64 = 120;
/// A tool not heard from for this long is taken off the board, whatever it
/// last said (it was likely closed without saying so).
pub const FORGOTTEN_HOURS: i64 = 12;
/// At most this many on the board; the oldest go first.
pub const MAX_ON_BOARD: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Working,
    Waiting,
    Done,
}

impl State {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "working" | "busy" | "running" | "start" | "started" => Some(Self::Working),
            "waiting" | "needs-you" | "needs_you" | "ask" | "question" | "blocked" => {
                Some(Self::Waiting)
            }
            "done" | "finished" | "stop" | "stopped" | "idle" => Some(Self::Done),
            _ => None,
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Waiting => "waiting for you",
            Self::Done => "done",
        }
    }
}

/// What a tool sends.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ReportIn {
    /// The tool's name, e.g. "Claude Code".
    pub tool: String,
    /// working, waiting or done (a few other words are understood too).
    pub state: String,
    /// What it is doing or asking, in a line.
    #[serde(default)]
    pub note: String,
    /// The folder it works in.
    #[serde(default)]
    pub folder: String,
    /// Tells apart two sessions of the same tool (e.g. a session id).
    #[serde(default)]
    pub session: String,
}

/// One tool on the board.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub key: String,
    pub tool: String,
    pub state: State,
    pub note: String,
    pub folder: String,
    /// When it last said anything.
    pub at: DateTime<Utc>,
    /// When it came into the state it is in.
    pub since: DateTime<Utc>,
}

#[derive(Debug, Default)]
pub struct Board {
    map: HashMap<String, Report>,
}

fn clean(s: &str, max: usize) -> String {
    let one: String = s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    if one.chars().count() > max {
        let cut: String = one.chars().take(max - 1).collect();
        format!("{cut}…")
    } else {
        one
    }
}

impl Board {
    /// Take a report in. Returns the report and whether it just turned to
    /// waiting (so a notification goes out once, not on every repeat).
    pub fn report(&mut self, r: &ReportIn, now: DateTime<Utc>) -> Result<(Report, bool)> {
        let tool = clean(&r.tool, 60);
        if tool.is_empty() {
            bail!("say which tool this is (tool), e.g. \"Claude Code\"");
        }
        let Some(state) = State::parse(&r.state) else {
            bail!(
                "state must be working, waiting or done, not \"{}\"",
                clean(&r.state, 30)
            );
        };
        let session = clean(&r.session, 80);
        let folder = clean(&r.folder, 300);
        // A session id tells two apart; without one, the folder does.
        let tag = if session.is_empty() {
            &folder
        } else {
            &session
        };
        let key = format!("{}|{}", tool.to_lowercase(), tag);
        let prev = self.map.get(&key);
        let since = match prev {
            Some(p) if p.state == state => p.since,
            _ => now,
        };
        let turned_waiting =
            state == State::Waiting && prev.is_none_or(|p| p.state != State::Waiting);
        // A waiting tool keeps its question when the next word is empty.
        let note = match (clean(&r.note, 300), prev) {
            (n, Some(p)) if n.is_empty() && p.state == state => p.note.clone(),
            (n, _) => n,
        };
        let rep = Report {
            key: key.clone(),
            tool,
            state,
            note,
            folder,
            at: now,
            since,
        };
        self.map.insert(key, rep.clone());
        self.tidy(now);
        Ok((rep, turned_waiting))
    }

    /// Forget old ones, and keep the board to its size.
    fn tidy(&mut self, now: DateTime<Utc>) {
        self.map.retain(|_, r| {
            now - r.at < Duration::hours(FORGOTTEN_HOURS)
                && !(r.state == State::Done
                    && now - r.since >= Duration::minutes(DONE_KEPT_MINUTES))
        });
        while self.map.len() > MAX_ON_BOARD {
            let Some(oldest) = self
                .map
                .values()
                .min_by_key(|r| r.at)
                .map(|r| r.key.clone())
            else {
                break;
            };
            self.map.remove(&oldest);
        }
    }

    /// Everything on the board: waiting first, then working, then done,
    /// newest first within each.
    pub fn list(&mut self, now: DateTime<Utc>) -> Vec<Report> {
        self.tidy(now);
        let mut v: Vec<Report> = self.map.values().cloned().collect();
        let rank = |s: State| match s {
            State::Waiting => 0,
            State::Working => 1,
            State::Done => 2,
        };
        v.sort_by(|a, b| rank(a.state).cmp(&rank(b.state)).then(b.at.cmp(&a.at)));
        v
    }

    /// How many wait for you.
    pub fn waiting(&mut self, now: DateTime<Utc>) -> usize {
        self.tidy(now);
        self.map
            .values()
            .filter(|r| r.state == State::Waiting)
            .count()
    }

    /// Take one off the board (you dealt with it).
    pub fn dismiss(&mut self, key: &str) -> bool {
        self.map.remove(key).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(tool: &str, state: &str, note: &str, folder: &str) -> ReportIn {
        ReportIn {
            tool: tool.into(),
            state: state.into(),
            note: note.into(),
            folder: folder.into(),
            session: String::new(),
        }
    }

    #[test]
    fn waiting_counts_once_and_keeps_its_question() {
        let mut b = Board::default();
        let t0 = Utc::now();
        let (_, first) = b
            .report(&r("Claude Code", "working", "", "C:/p"), t0)
            .unwrap();
        assert!(!first);
        let (_, turned) = b
            .report(
                &r("Claude Code", "waiting", "May I run the tests?", "C:/p"),
                t0,
            )
            .unwrap();
        assert!(turned);
        let (rep, again) = b
            .report(&r("Claude Code", "waiting", "", "C:/p"), t0)
            .unwrap();
        assert!(!again, "a repeat doesn't notify again");
        assert_eq!(rep.note, "May I run the tests?");
        assert_eq!(b.waiting(t0), 1);
        // Another folder is another session.
        b.report(&r("Claude Code", "waiting", "", "C:/q"), t0)
            .unwrap();
        assert_eq!(b.waiting(t0), 2);
        assert_eq!(b.list(t0)[0].state, State::Waiting);
    }

    #[test]
    fn done_goes_after_two_hours_and_silence_after_twelve() {
        let mut b = Board::default();
        let t0 = Utc::now();
        b.report(&r("Codex", "done", "", ""), t0).unwrap();
        b.report(&r("script", "working", "", ""), t0).unwrap();
        assert_eq!(b.list(t0 + Duration::minutes(119)).len(), 2);
        assert_eq!(b.list(t0 + Duration::minutes(121)).len(), 1);
        assert!(b.list(t0 + Duration::hours(13)).is_empty());
    }

    #[test]
    fn bad_reports_say_what_to_send() {
        let mut b = Board::default();
        let now = Utc::now();
        assert!(b.report(&r("", "working", "", ""), now).is_err());
        let e = b.report(&r("x", "dancing", "", ""), now).unwrap_err();
        assert!(e.to_string().contains("working, waiting or done"));
        assert_eq!(State::parse("Stop"), Some(State::Done));
    }

    #[test]
    fn the_board_stays_small() {
        let mut b = Board::default();
        let t0 = Utc::now();
        for i in 0..(MAX_ON_BOARD + 5) {
            b.report(
                &r("t", "working", "", &format!("f{i}")),
                t0 + Duration::seconds(i as i64),
            )
            .unwrap();
        }
        let list = b.list(t0 + Duration::seconds(100));
        assert_eq!(list.len(), MAX_ON_BOARD);
        assert!(!list.iter().any(|x| x.folder == "f0"));
    }
}
