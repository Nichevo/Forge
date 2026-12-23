//! Games: a session for each time you play, from PresentMon's frame times
//! (the same ones Slowdowns uses), and the report card across sessions.
//!
//! A program counts as a game while it is the one in front, drawing
//! steadily, and either full screen or keeping the GPU busy; browsers,
//! the desktop and Forge's own window never count. A session ends a minute
//! after it stops being one, and is kept if it lasted five minutes.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::slowdown::{short, AppFrames};

/// Shorter sessions are not kept.
pub const MIN_MINUTES: i64 = 5;
/// A session ends once its game has not been seen for this long.
const GONE_SECS: i64 = 60;
/// The GPU this busy counts for a windowed game.
const BUSY_GPU: u32 = 40;
/// Kept this many days.
pub const KEEP_DAYS: i64 = 180;

/// Programs that draw frames but are never games.
const NOT_GAMES: [&str; 22] = [
    "msedge",
    "msedgewebview2",
    "chrome",
    "firefox",
    "brave",
    "opera",
    "vivaldi",
    "explorer",
    "dwm",
    "forge-desktop",
    "code",
    "devenv",
    "obs64",
    "discord",
    "steamwebhelper",
    "teams",
    "slack",
    "spotify",
    "vlc",
    "mpc-hc64",
    "photoshop",
    "blender",
];

/// One time you played a game.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    #[serde(default)]
    pub id: i64,
    /// The program's name, without .exe.
    pub game: String,
    pub started: DateTime<Utc>,
    pub ended: DateTime<Utc>,
    /// Frames a second, the average of the readings.
    pub fps: f64,
    /// The 1% low, the average of the readings.
    pub low_fps: f64,
    /// Hitches PresentMon found in it.
    pub hitches: u32,
    #[serde(default)]
    pub ping_ms: Option<f64>,
    #[serde(default)]
    pub jitter_ms: Option<f64>,
    #[serde(default)]
    pub loss_pct: Option<f64>,
    /// The highest GPU temperature and power seen.
    #[serde(default)]
    pub max_temp_c: Option<u32>,
    #[serde(default)]
    pub max_power_w: Option<f64>,
}

impl Session {
    pub fn minutes(&self) -> f64 {
        (self.ended - self.started).num_seconds() as f64 / 60.0
    }

    pub fn hitches_per_hour(&self) -> f64 {
        let m = self.minutes();
        if m <= 0.0 {
            0.0
        } else {
            f64::from(self.hitches) * 60.0 / m
        }
    }
}

#[derive(Debug, Clone)]
struct Going {
    s: Session,
    pid: u32,
    last_seen: DateTime<Utc>,
    readings: u32,
    fps_sum: f64,
    low_sum: f64,
    pings: Vec<Option<f64>>,
}

/// Follows the program in front and makes sessions.
#[derive(Debug, Default)]
pub struct Tracker {
    going: Option<Going>,
}

/// Folders game stores and launchers install games into. A program run
/// from one counts as a game even when it's windowed and light on the
/// graphics card (League of Legends on a big card, say).
const GAME_FOLDERS: [&str; 8] = [
    "\\steamapps\\common\\",
    "\\riot games\\",
    "\\epic games\\",
    "\\xboxgames\\",
    "\\gog galaxy\\games\\",
    "\\ea games\\",
    "\\ubisoft game launcher\\games\\",
    "\\games\\",
];

/// Whether a program's path is inside a game library folder.
pub fn in_game_folder(path: &str) -> bool {
    let p = path.replace('/', "\\").to_lowercase();
    GAME_FOLDERS.iter().any(|f| p.contains(f))
        && !p.contains("\\riot client\\")
        && !p.ends_with("\\leagueclientux.exe")
        && !p.ends_with("\\leagueclientuxrender.exe")
}

/// Whether a program's name could be a game.
pub fn could_be_game(app: &str) -> bool {
    let n = short(app).to_lowercase();
    let n = n.trim_end_matches(".exe");
    !n.is_empty() && !NOT_GAMES.contains(&n)
}

/// The name a game is shown by: the program's, without .exe.
pub fn game_name(app: &str) -> String {
    let n = short(app);
    n.strip_suffix(".exe")
        .or_else(|| n.strip_suffix(".EXE"))
        .unwrap_or(n)
        .to_string()
}

impl Tracker {
    /// The game being played now, if any.
    pub fn now(&self) -> Option<&Session> {
        self.going.as_ref().map(|g| &g.s)
    }

    /// Whether a game is being played (seen in the last minute).
    pub fn playing(&self) -> bool {
        self.going.is_some()
    }

    /// Take one look (every two seconds): the programs drawing, whether a
    /// program is full screen (or the one in front runs from a game
    /// library folder, see [`in_game_folder`]), how busy the GPU is, the hitches since the
    /// last look in each program, and the GPU's temperature and power.
    /// Returns a finished session worth keeping.
    pub fn look(
        &mut self,
        now: DateTime<Utc>,
        live: &[AppFrames],
        fullscreen: bool,
        gpu: (Option<u32>, Option<u32>, Option<f64>),
        hitches: &BTreeMap<u32, u32>,
    ) -> Option<Session> {
        let (util, temp, power) = gpu;
        let front = live
            .iter()
            .find(|a| a.front && a.fps >= 1.0 && could_be_game(&a.app));
        let counts = front.filter(|_| fullscreen || util.is_some_and(|u| u >= BUSY_GPU));
        let mut done = None;
        if let Some(a) = counts {
            let same = self.going.as_ref().is_some_and(|g| g.pid == a.pid);
            if !same {
                done = self.finish();
                self.going = Some(Going {
                    s: Session {
                        id: 0,
                        game: game_name(&a.app),
                        started: now,
                        ended: now,
                        fps: 0.0,
                        low_fps: 0.0,
                        hitches: 0,
                        ping_ms: None,
                        jitter_ms: None,
                        loss_pct: None,
                        max_temp_c: None,
                        max_power_w: None,
                    },
                    pid: a.pid,
                    last_seen: now,
                    readings: 0,
                    fps_sum: 0.0,
                    low_sum: 0.0,
                    pings: Vec::new(),
                });
            }
            let g = self.going.as_mut().expect("just set");
            g.last_seen = now;
            g.s.ended = now;
            g.readings += 1;
            g.fps_sum += a.fps;
            g.low_sum += a.low_fps.min(a.fps);
            g.s.fps = g.fps_sum / f64::from(g.readings);
            g.s.low_fps = g.low_sum / f64::from(g.readings);
            g.s.hitches += hitches.get(&a.pid).copied().unwrap_or(0);
            g.s.max_temp_c = g.s.max_temp_c.max(temp);
            if let Some(p) = power {
                g.s.max_power_w = Some(g.s.max_power_w.map_or(p, |m| m.max(p)));
            }
        } else if self
            .going
            .as_ref()
            .is_some_and(|g| (now - g.last_seen).num_seconds() >= GONE_SECS)
        {
            done = self.finish();
        }
        done
    }

    /// A ping while playing (None: no answer).
    pub fn ping(&mut self, ms: Option<f64>) {
        if let Some(g) = &mut self.going {
            g.pings.push(ms);
            let (avg, jitter, loss) = crate::pccare::network::ping_stats(&g.pings);
            g.s.ping_ms = avg;
            g.s.jitter_ms = jitter;
            g.s.loss_pct = loss;
        }
    }

    /// End the session now (Forge stopping); kept if long enough.
    pub fn finish(&mut self) -> Option<Session> {
        let g = self.going.take()?;
        (g.s.ended - g.s.started >= Duration::minutes(MIN_MINUTES)).then_some(g.s)
    }
}

/// One game on the report card.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Card {
    pub game: String,
    pub sessions: usize,
    pub minutes: f64,
    pub fps: f64,
    pub low_fps: f64,
    pub hitches_per_hour: f64,
    pub last_played: DateTime<Utc>,
    /// The last week against the weeks before, when both have sessions.
    pub change: Option<Change>,
    /// Frames a second of each session, oldest first, for a small chart.
    pub trend: Vec<(DateTime<Utc>, f64, f64)>,
}

/// A game that got faster or slower.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Change {
    /// fps or low_fps.
    pub what: String,
    /// Percent, negative for slower.
    pub pct: f64,
    /// Between the last session before and the first one after.
    pub between: (DateTime<Utc>, DateTime<Utc>),
    pub words: String,
}

/// A change counts when it is this many percent or more.
const CHANGE_PCT: f64 = 12.0;

fn weighted(list: &[&Session], f: impl Fn(&Session) -> f64) -> f64 {
    let total: f64 = list.iter().map(|s| s.minutes()).sum();
    if total <= 0.0 {
        return 0.0;
    }
    list.iter().map(|s| f(s) * s.minutes()).sum::<f64>() / total
}

/// The report card: each game in the sessions (newest first or any order),
/// most played first.
pub fn report(sessions: &[Session], now: DateTime<Utc>) -> Vec<Card> {
    let mut by: BTreeMap<String, Vec<&Session>> = BTreeMap::new();
    for s in sessions {
        by.entry(s.game.clone()).or_default().push(s);
    }
    let week = now - Duration::days(7);
    let mut out: Vec<Card> = by
        .into_iter()
        .map(|(game, mut list)| {
            list.sort_by_key(|s| s.started);
            let minutes: f64 = list.iter().map(|s| s.minutes()).sum();
            let hitches: u32 = list.iter().map(|s| s.hitches).sum();
            let (recent, before): (Vec<&Session>, Vec<&Session>) =
                list.iter().partition(|s| s.started >= week);
            let change = compare(&recent, &before);
            Card {
                sessions: list.len(),
                minutes,
                fps: weighted(&list, |s| s.fps),
                low_fps: weighted(&list, |s| s.low_fps),
                hitches_per_hour: if minutes > 0.0 {
                    f64::from(hitches) * 60.0 / minutes
                } else {
                    0.0
                },
                last_played: list.last().map(|s| s.ended).unwrap_or(now),
                trend: list.iter().map(|s| (s.started, s.fps, s.low_fps)).collect(),
                change,
                game,
            }
        })
        .collect();
    out.sort_by(|a, b| b.minutes.total_cmp(&a.minutes));
    out
}

fn compare(recent: &[&Session], before: &[&Session]) -> Option<Change> {
    if recent.is_empty() || before.is_empty() {
        return None;
    }
    let between = (before.last()?.ended, recent.first()?.started);
    let low = pct(
        weighted(before, |s| s.low_fps),
        weighted(recent, |s| s.low_fps),
    );
    let fps = pct(weighted(before, |s| s.fps), weighted(recent, |s| s.fps));
    let (what, p) = if low.abs() >= fps.abs() {
        ("low_fps", low)
    } else {
        ("fps", fps)
    };
    if p.abs() < CHANGE_PCT {
        return None;
    }
    let label = if what == "low_fps" {
        "1% low"
    } else {
        "Frames a second"
    };
    let words = format!(
        "{label} {} {:.0}% this week",
        if p < 0.0 { "down" } else { "up" },
        p.abs()
    );
    Some(Change {
        what: what.into(),
        pct: p,
        between,
        words,
    })
}

fn pct(before: f64, after: f64) -> f64 {
    if before <= 0.0 {
        0.0
    } else {
        100.0 * (after - before) / before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_766_000_000 + s, 0).unwrap()
    }

    fn drawing(app: &str, pid: u32, fps: f64) -> AppFrames {
        AppFrames {
            app: app.into(),
            pid,
            fps,
            low_fps: fps * 0.7,
            hitches_last_minute: 0,
            front: true,
        }
    }

    #[test]
    fn a_full_screen_game_makes_a_session() {
        let mut t = Tracker::default();
        let mut hitch = BTreeMap::new();
        hitch.insert(7, 1);
        let mut done = None;
        for i in 0..200 {
            let h = if i == 10 {
                hitch.clone()
            } else {
                BTreeMap::new()
            };
            done = done.or(t.look(
                at(i * 2),
                &[drawing("Game.exe", 7, 120.0)],
                true,
                (Some(30), Some(70), Some(450.0)),
                &h,
            ));
        }
        assert!(done.is_none());
        assert!(t.playing());
        // Gone for a minute: the session ends.
        for i in 200..240 {
            done = done.or(t.look(at(i * 2), &[], false, (None, None, None), &BTreeMap::new()));
        }
        let s = done.expect("a session");
        assert_eq!(s.game, "Game");
        assert_eq!(s.hitches, 1);
        assert!((s.fps - 120.0).abs() < 0.1);
        assert!((s.low_fps - 84.0).abs() < 0.1);
        assert_eq!(s.max_temp_c, Some(70));
        assert!(!t.playing());
    }

    #[test]
    fn browsers_and_short_sessions_are_not_kept() {
        let mut t = Tracker::default();
        for i in 0..100 {
            t.look(
                at(i * 2),
                &[drawing("msedge.exe", 3, 60.0)],
                false,
                (Some(90), None, None),
                &BTreeMap::new(),
            );
        }
        assert!(!t.playing());
        for i in 0..60 {
            t.look(
                at(i * 2),
                &[drawing("game.exe", 5, 60.0)],
                false,
                (Some(90), None, None),
                &BTreeMap::new(),
            );
        }
        assert!(t.playing());
        assert!(t.finish().is_none(), "two minutes is too short");
        // A windowed program with a quiet GPU is not a game.
        for i in 0..10 {
            t.look(
                at(i * 2),
                &[drawing("editor.exe", 9, 60.0)],
                false,
                (Some(5), None, None),
                &BTreeMap::new(),
            );
        }
        assert!(!t.playing());
    }

    fn session(game: &str, day: i64, fps: f64, low: f64) -> Session {
        let start = at(day * 86_400);
        Session {
            id: 0,
            game: game.into(),
            started: start,
            ended: start + Duration::minutes(60),
            fps,
            low_fps: low,
            hitches: 2,
            ping_ms: None,
            jitter_ms: None,
            loss_pct: None,
            max_temp_c: None,
            max_power_w: None,
        }
    }

    #[test]
    fn the_report_card_finds_a_game_that_got_slower() {
        let list = vec![
            session("Arena", 1, 140.0, 100.0),
            session("Arena", 3, 142.0, 98.0),
            session("Arena", 20, 138.0, 78.0),
            session("Racer", 19, 160.0, 140.0),
            session("Racer", 2, 158.0, 139.0),
        ];
        let cards = report(&list, at(21 * 86_400));
        let arena = cards.iter().find(|c| c.game == "Arena").unwrap();
        let ch = arena.change.as_ref().expect("a change");
        assert_eq!(ch.what, "low_fps");
        assert!(ch.pct < -15.0);
        assert!(ch.words.starts_with("1% low down"));
        assert_eq!(ch.between.1, list[2].started);
        let racer = cards.iter().find(|c| c.game == "Racer").unwrap();
        assert!(racer.change.is_none(), "a 1% change is not a change");
        assert_eq!(arena.trend.len(), 3);
        assert!((arena.hitches_per_hour - 2.0).abs() < 0.01);
    }

    #[test]
    fn programs_in_game_folders_count_but_launchers_do_not() {
        assert!(in_game_folder(
            r"C:\Riot Games\League of Legends\Game\League of Legends.exe"
        ));
        assert!(in_game_folder(
            r"D:\SteamLibrary\steamapps\common\Factorio\bin\x64\factorio.exe"
        ));
        assert!(in_game_folder("C:/XboxGames/Forza/Content/forza.exe"));
        assert!(!in_game_folder(
            r"C:\Riot Games\Riot Client\RiotClientServices.exe"
        ));
        assert!(!in_game_folder(
            r"C:\Riot Games\League of Legends\LeagueClientUx.exe"
        ));
        assert!(!in_game_folder(
            r"C:\Program Files\Mozilla Firefox\firefox.exe"
        ));
    }
}
