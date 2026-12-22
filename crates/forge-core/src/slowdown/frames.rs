//! Frame times from PresentMon, and the hitches in them.
//!
//! PresentMon (Intel's free, open-source frame timer) writes one CSV line
//! for each frame a program puts on the screen. Forge reads the time
//! between frames for the program in front and looks for **hitches**: a
//! frame that took far longer than the ones around it, in a program that
//! was drawing smoothly. A low frame rate alone isn't a hitch: a still
//! desktop or a paused video draws few frames and that is fine.

use std::collections::{HashMap, VecDeque};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Frames looked back over for a program's usual frame time.
const WINDOW: usize = 90;
/// Frames needed before Forge judges a program at all.
const STEADY_FRAMES: usize = 30;
/// A program is drawing smoothly while its usual frame is this fast or
/// faster (25 frames a second).
const STEADY_MS: f64 = 40.0;
/// A frame counts as a hitch when it takes this many times the usual one,
/// and at least [`HITCH_MIN_MS`].
const HITCH_TIMES: f64 = 3.0;
const HITCH_MIN_MS: f64 = 50.0;
/// A frame this long is a freeze: you see the picture stop.
pub const FREEZE_MS: f64 = 250.0;
/// Longer than this, the program most likely stopped drawing on purpose
/// (nothing moved), not froze.
const IDLE_MS: f64 = 3000.0;
/// A hitch is kept only once the program draws smoothly again for this
/// many frames: a program that slows down for good isn't hitching, and one
/// that stops drawing was only idle.
const CONFIRM_FRAMES: usize = 8;
/// More long frames in a row than this: the program is just slower now.
const MAX_LONGS: usize = 6;
/// A program not seen for this long is forgotten.
const FORGET_SECS: i64 = 60;

/// Where PresentMon's columns are, found by name in its header line (the
/// order and the set of columns differ between versions).
#[derive(Debug, Clone, PartialEq)]
pub struct Columns {
    app: usize,
    pid: usize,
    ms: usize,
    dropped: Option<usize>,
    displayed: Option<usize>,
}

/// One frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub app: String,
    pub pid: u32,
    /// Time since the program's previous frame, in milliseconds.
    pub ms: f64,
    /// The frame never reached the screen.
    pub dropped: bool,
}

impl Columns {
    /// Read the header line. `None` when it isn't one PresentMon wrote.
    pub fn from_header(line: &str) -> Option<Self> {
        let names: Vec<String> = line
            .split(',')
            .map(|s| s.trim().trim_matches('"').to_ascii_lowercase())
            .collect();
        let find = |want: &[&str]| want.iter().find_map(|w| names.iter().position(|n| n == w));
        Some(Self {
            app: find(&["application"])?,
            pid: find(&["processid"])?,
            ms: find(&["msbetweenpresents", "frametime", "msbetweenappstart"])?,
            dropped: find(&["dropped"]),
            displayed: find(&["displayedtime"]),
        })
    }

    /// Read one line. `None` for a line that isn't a frame.
    pub fn frame(&self, line: &str) -> Option<Frame> {
        let cells: Vec<&str> = line.split(',').map(str::trim).collect();
        let get = |i: usize| cells.get(i).copied();
        let ms: f64 = get(self.ms)?.parse().ok()?;
        if !ms.is_finite() || ms <= 0.0 {
            return None;
        }
        let dropped = self.dropped.and_then(get).is_some_and(|d| d == "1")
            || self
                .displayed
                .and_then(get)
                .is_some_and(|d| d.eq_ignore_ascii_case("na"));
        Some(Frame {
            app: get(self.app)?.trim_matches('"').to_string(),
            pid: get(self.pid)?.parse().ok()?,
            ms,
            dropped,
        })
    }
}

/// A frame that took far longer than the ones around it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hitch {
    pub at: DateTime<Utc>,
    pub app: String,
    pub pid: u32,
    /// How long the frame took.
    pub ms: f64,
    /// The program's usual frame then.
    pub usual_ms: f64,
}

impl Hitch {
    pub fn is_freeze(&self) -> bool {
        self.ms >= FREEZE_MS
    }
}

/// How a program is drawing now, for the page.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppFrames {
    pub app: String,
    pub pid: u32,
    /// Frames a second, from its usual frame time.
    pub fps: f64,
    /// The slowest frame in a hundred (the "1% low"), as frames a second.
    pub low_fps: f64,
    pub hitches_last_minute: u32,
    /// Its window is in front.
    pub front: bool,
}

#[derive(Debug, Default)]
struct Track {
    app: String,
    ms: VecDeque<f64>,
    last: Option<DateTime<Utc>>,
    /// A long frame waiting to see whether smooth frames follow.
    /// With the smooth and long frames since.
    pending: Option<(Hitch, usize, usize)>,
    hitches: VecDeque<DateTime<Utc>>,
}

fn median(v: &VecDeque<f64>) -> f64 {
    let mut s: Vec<f64> = v.iter().copied().collect();
    s.sort_by(f64::total_cmp);
    s.get(s.len() / 2).copied().unwrap_or(0.0)
}

impl Track {
    fn usual(&self) -> Option<f64> {
        (self.ms.len() >= STEADY_FRAMES).then(|| median(&self.ms))
    }
}

/// Follows every program's frames and finds their hitches.
#[derive(Debug, Default)]
pub struct FrameWatch {
    tracks: HashMap<u32, Track>,
    /// The program in front, by process id.
    pub front: Option<u32>,
}

impl FrameWatch {
    /// Take one frame. Returns a hitch once it is sure of one (a few frames
    /// later). Only the program in front is judged when Forge knows which
    /// it is: what you are looking at is what you feel.
    pub fn push(&mut self, f: &Frame, now: DateTime<Utc>) -> Option<Hitch> {
        let judge = self.front.is_none_or(|p| p == f.pid);
        let t = self.tracks.entry(f.pid).or_default();
        if t.app.is_empty() {
            t.app = f.app.clone();
        }
        t.last = Some(now);
        let mut found = None;
        let usual = t.usual();
        let is_long = usual.is_some_and(|u| {
            u <= STEADY_MS && f.ms >= (u * HITCH_TIMES).max(HITCH_MIN_MS) && f.ms < IDLE_MS
        });
        if let Some((mut h, smooth, longs)) = t.pending.take() {
            let u = usual.unwrap_or(f.ms);
            if f.ms >= IDLE_MS {
                // It stopped drawing: idle, not stuck.
            } else if is_long {
                // A run of long frames is one hitch, unless it keeps on:
                // then the program is just slower now.
                h.ms = h.ms.max(f.ms);
                if longs < MAX_LONGS {
                    t.pending = Some((h, smooth, longs + 1));
                }
            } else if f.ms <= (u * 1.5).max(u + 4.0) {
                if smooth + 1 >= CONFIRM_FRAMES {
                    t.hitches.push_back(h.at);
                    found = Some(h);
                } else {
                    t.pending = Some((h, smooth + 1, longs));
                }
            }
            // Otherwise it stayed slow: not a hitch, just slower.
        } else if is_long && judge {
            t.pending = Some((
                Hitch {
                    at: now,
                    app: t.app.clone(),
                    pid: f.pid,
                    ms: f.ms,
                    usual_ms: usual.unwrap_or(0.0),
                },
                0,
                1,
            ));
        }
        // The usual frame is the middle one, which a few long ones don't
        // move; a gap while idle starts it again.
        if f.ms >= IDLE_MS {
            t.ms.clear();
        } else {
            t.ms.push_back(f.ms);
            while t.ms.len() > WINDOW {
                t.ms.pop_front();
            }
        }
        while t
            .hitches
            .front()
            .is_some_and(|h| (now - *h).num_seconds() > 60)
        {
            t.hitches.pop_front();
        }
        found
    }

    /// Forget programs that stopped drawing.
    pub fn tidy(&mut self, now: DateTime<Utc>) {
        self.tracks.retain(|_, t| {
            t.last
                .is_some_and(|l| (now - l).num_seconds() < FORGET_SECS)
        });
    }

    /// How each program is drawing now, the one in front first.
    pub fn live(&self, now: DateTime<Utc>) -> Vec<AppFrames> {
        let mut out: Vec<AppFrames> = self
            .tracks
            .iter()
            .filter(|(_, t)| {
                t.ms.len() >= STEADY_FRAMES && t.last.is_some_and(|l| (now - l).num_seconds() < 5)
            })
            .map(|(pid, t)| {
                let usual = median(&t.ms);
                let mut s: Vec<f64> = t.ms.iter().copied().collect();
                s.sort_by(f64::total_cmp);
                let slow = s[(s.len() * 99 / 100).min(s.len() - 1)];
                AppFrames {
                    app: t.app.clone(),
                    pid: *pid,
                    fps: if usual > 0.0 { 1000.0 / usual } else { 0.0 },
                    low_fps: if slow > 0.0 { 1000.0 / slow } else { 0.0 },
                    hitches_last_minute: t
                        .hitches
                        .iter()
                        .filter(|h| (now - **h).num_seconds() <= 60)
                        .count() as u32,
                    front: self.front == Some(*pid),
                }
            })
            .collect();
        out.sort_by(|a, b| b.front.cmp(&a.front).then(b.fps.total_cmp(&a.fps)));
        out.truncate(8);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: i64) -> DateTime<Utc> {
        DateTime::from_timestamp_millis(1_766_000_000_000 + ms).unwrap()
    }

    fn frame(ms: f64) -> Frame {
        Frame {
            app: "game.exe".into(),
            pid: 7,
            ms,
            dropped: false,
        }
    }

    /// Push frames of these lengths, the clock moving on by each; the
    /// hitches found.
    fn run(w: &mut FrameWatch, frames: &[f64]) -> Vec<Hitch> {
        let mut t = 0i64;
        let mut out = vec![];
        for ms in frames {
            t += *ms as i64;
            out.extend(w.push(&frame(*ms), at(t)));
        }
        out
    }

    #[test]
    fn reads_presentmon_lines_by_column_name() {
        let c = Columns::from_header(
            "Application,ProcessID,SwapChainAddress,PresentRuntime,SyncInterval,PresentFlags,AllowsTearing,PresentMode,CPUStartTime,MsBetweenSimulationStart,MsBetweenPresents,MsBetweenDisplayChange,MsInPresentAPI,DisplayedTime",
        )
        .unwrap();
        let f = c
            .frame("game.exe,1234,0x01,DXGI,1,0,0,Hardware: Independent Flip,1.5,NA,16.67,16.6,0.2,16.6")
            .unwrap();
        assert_eq!(f.app, "game.exe");
        assert_eq!(f.pid, 1234);
        assert!((f.ms - 16.67).abs() < 1e-9);
        assert!(!f.dropped);
        let f = c
            .frame("game.exe,1234,0x01,DXGI,1,0,0,Composed: Flip,1.5,NA,16.67,NA,0.2,NA")
            .unwrap();
        assert!(f.dropped);
        // PresentMon 1.x names: Dropped instead of DisplayedTime.
        let c = Columns::from_header("Application,ProcessID,SwapChainAddress,Runtime,SyncInterval,PresentFlags,Dropped,TimeInSeconds,MsBetweenPresents").unwrap();
        assert!(c.frame("a.exe,9,0x0,DXGI,1,0,1,0.5,8.3").unwrap().dropped);
        assert!(Columns::from_header("hello,world").is_none());
        assert!(c.frame("a.exe,9,0x0,DXGI,1,0,1,0.5,NA").is_none());
    }

    #[test]
    fn one_long_frame_in_smooth_drawing_is_a_hitch() {
        let mut w = FrameWatch::default();
        let mut frames = vec![16.7; 60];
        frames.push(120.0);
        frames.extend(vec![16.7; 10]);
        let h = run(&mut w, &frames);
        assert_eq!(h.len(), 1);
        assert!((h[0].ms - 120.0).abs() < 1e-9);
        assert!((h[0].usual_ms - 16.7).abs() < 1e-9);
        assert!(!h[0].is_freeze());
        let live = w.live(at(2000));
        assert_eq!(live[0].hitches_last_minute, 1);
        assert!((live[0].fps - 59.88).abs() < 0.1);
    }

    #[test]
    fn a_low_frame_rate_or_a_pause_is_not_a_hitch() {
        let mut w = FrameWatch::default();
        // Slow but even (a still desktop, a 10 fps animation).
        assert!(run(&mut w, &[100.0; 80]).is_empty());
        // Smooth, then it stops drawing for a while (nothing moved).
        let mut w = FrameWatch::default();
        let mut frames = vec![16.7; 60];
        frames.push(8000.0);
        frames.extend(vec![16.7; 40]);
        assert!(run(&mut w, &frames).is_empty());
        // Smooth, then slower for good: not a hitch.
        let mut w = FrameWatch::default();
        let mut frames = vec![8.3; 60];
        frames.extend(vec![60.0; 40]);
        assert!(run(&mut w, &frames).is_empty());
    }

    #[test]
    fn only_the_program_in_front_is_judged() {
        let mut w = FrameWatch {
            front: Some(99),
            ..Default::default()
        };
        let mut frames = vec![16.7; 60];
        frames.push(300.0);
        frames.extend(vec![16.7; 10]);
        assert!(run(&mut w, &frames).is_empty());
        w.front = Some(7);
        let h = run(&mut w, &frames);
        assert_eq!(h.len(), 1);
        assert!(h[0].is_freeze());
    }
}
