//! Slowdowns: moments the PC didn't run well for you, what caused them,
//! and what Forge did about it.
//!
//! Two kinds of signs, both only while you are at the PC:
//! - **Stutters and freezes** in the program in front, from its frame
//!   times (PresentMon, see [`frames`] and [`presentmon`]): a few hitches
//!   in a short while, or one frame long enough to see the picture stop.
//! - **Strain** that makes everything feel slow, from Forge's readings
//!   every two seconds: the CPU flat out, RAM or VRAM nearly full (Windows
//!   then moves memory to the disk or graphics memory to system RAM, which
//!   stutters), or the GPU hot enough to slow itself down.
//!
//! Each slowdown names what was busy at the time ([`blame`]): Forge's own
//! model work, apps Forge can pause (the newsletter helper, Newsdesk…) and
//! other programs by CPU, RAM, VRAM and disk. When Forge or an app it looks
//! after was part of it, Forge reacts: it steps aside and pauses those
//! apps for a while, then checks whether the hitches stopped.

pub mod blame;
pub mod frames;
pub mod presentmon;

use std::collections::VecDeque;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::resources::{fmt_mb, Reading};
pub use blame::{Blame, Culprit};
pub use frames::{AppFrames, FrameWatch, Hitch};

/// Slowdowns are kept this many days.
pub const KEEP_DAYS: i64 = 90;
/// Hitches this close together make one stutter.
const STUTTER_SECS: i64 = 20;
/// Hitches needed within [`STUTTER_SECS`] for a stutter (a freeze is
/// enough by itself).
const STUTTER_HITCHES: usize = 3;
/// A stutter ends once no hitch has come for this long.
const STUTTER_END_SECS: i64 = 60;
/// Strain counts once it has lasted this many readings (two seconds each).
const STRAIN_READINGS: u32 = 4;
/// Strain ends after this many clear readings.
const STRAIN_CLEAR: u32 = 5;
/// You count as at the PC while the keyboard or mouse was used this
/// recently.
pub const HERE_SECS: u64 = 120;

/// What Forge does when a slowdown comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Step aside and pause the apps it looks after when they were part of
    /// it, and tell you.
    #[default]
    Act,
    /// Only tell you, and keep it on the page.
    Tell,
    /// Keep it on the page only.
    Quiet,
}

/// One slowdown, as kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slowdown {
    #[serde(default)]
    pub id: i64,
    pub at: DateTime<Utc>,
    pub ended: DateTime<Utc>,
    /// `stutter`, `freeze`, `cpu`, `ram`, `vram` or `heat`.
    pub kind: String,
    /// The program you were using, where known.
    pub app: Option<String>,
    /// What happened, in plain words.
    pub words: String,
    pub hitches: u32,
    /// The longest frame, in milliseconds.
    pub worst_ms: Option<f64>,
    /// The program's usual frame then.
    pub usual_ms: Option<f64>,
    pub blame: Blame,
    /// What Forge did, in plain words (empty when it did nothing).
    pub reaction: String,
    /// Forge stepped aside or paused apps.
    pub reacted: bool,
    /// Hitches in the program after Forge reacted, while the slowdown went
    /// on: none or one means it helped.
    pub hitches_after: Option<u32>,
}

impl Slowdown {
    pub fn helped(&self) -> Option<bool> {
        if !self.reacted || !matches!(self.kind.as_str(), "stutter" | "freeze") {
            return None;
        }
        self.hitches_after.map(|n| n <= 1)
    }
}

/// A sign of strain in one reading.
#[derive(Debug, Clone, PartialEq)]
pub struct Strain {
    pub kind: &'static str,
    pub words: String,
}

/// The strain in one reading, worst first.
pub fn strain(r: &Reading) -> Vec<Strain> {
    let mut out = Vec::new();
    for g in &r.gpus {
        if g.vram_total_mb > 0 && g.vram_total_mb.saturating_sub(g.vram_used_mb) < 400 {
            out.push(Strain {
                kind: "vram",
                words: format!(
                    "the GPU's memory was full ({} of {} in use), so Windows moves graphics memory into system RAM, which stutters",
                    fmt_mb(g.vram_used_mb),
                    fmt_mb(g.vram_total_mb)
                ),
            });
            break;
        }
    }
    let floor = 2048.max(r.ram_total_mb / 25);
    if r.ram_total_mb > 0 && r.ram_free_mb() < floor {
        out.push(Strain {
            kind: "ram",
            words: format!(
                "RAM was nearly full ({} free of {}), so Windows moves memory to the disk",
                fmt_mb(r.ram_free_mb()),
                fmt_mb(r.ram_total_mb)
            ),
        });
    }
    if r.cpu_percent >= 95.0 {
        out.push(Strain {
            kind: "cpu",
            words: format!("the CPU was flat out ({:.0}%)", r.cpu_percent),
        });
    }
    if let Some(t) = r.gpus.iter().filter_map(|g| g.temperature_c).max() {
        if t >= 88 {
            out.push(Strain {
                kind: "heat",
                words: format!("the GPU was at {t} °C, hot enough to slow itself down"),
            });
        }
    }
    out
}

/// What the watcher found in one look.
#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    /// A slowdown has begun: react to it now. Its blame is filled in by
    /// the caller.
    Began(Slowdown),
    /// It ended: keep it.
    Ended(Slowdown),
}

#[derive(Debug, Clone)]
struct Open {
    s: Slowdown,
    last: DateTime<Utc>,
    clear: u32,
    /// Hitches since Forge reacted.
    after: Option<u32>,
}

/// Follows hitches and strain over time and says when a slowdown begins
/// and ends.
#[derive(Debug, Default)]
pub struct Watcher {
    recent: VecDeque<Hitch>,
    stutter: Option<Open>,
    strain: Option<Open>,
    /// Readings in a row with the same strain.
    strain_seen: (Option<&'static str>, u32),
}

impl Watcher {
    /// Take the hitches found since the last look and the latest reading.
    /// `here`: you were at the PC.
    pub fn look(
        &mut self,
        now: DateTime<Utc>,
        r: &Reading,
        hitches: Vec<Hitch>,
        here: bool,
    ) -> Vec<Found> {
        let mut out = Vec::new();
        self.stutters(now, hitches, &mut out);
        self.strains(now, r, here, &mut out);
        out
    }

    /// Forge reacted to the open slowdown: count hitches from now on.
    pub fn reacted(&mut self, words: &str) {
        for o in [&mut self.stutter, &mut self.strain].into_iter().flatten() {
            if o.after.is_none() {
                o.after = Some(0);
                o.s.reacted = true;
                o.s.reaction = words.to_string();
            }
        }
    }

    /// Fill in the blame of a slowdown that just began.
    pub fn set_blame(&mut self, at: DateTime<Utc>, kind: &str, blame: &Blame) {
        for o in [&mut self.stutter, &mut self.strain].into_iter().flatten() {
            if o.s.at == at && o.s.kind == kind {
                o.s.blame = blame.clone();
            }
        }
    }

    /// The slowdown going on now, if any: its words.
    pub fn now(&self) -> Option<&Slowdown> {
        self.stutter.as_ref().or(self.strain.as_ref()).map(|o| &o.s)
    }

    fn stutters(&mut self, now: DateTime<Utc>, hitches: Vec<Hitch>, out: &mut Vec<Found>) {
        for h in hitches {
            if let Some(o) = self.stutter.as_mut() {
                if o.s.app.as_deref() == Some(h.app.as_str()) {
                    o.s.hitches += 1;
                    o.last = h.at;
                    if h.is_freeze() {
                        o.s.kind = "freeze".into();
                    }
                    o.s.worst_ms = Some(o.s.worst_ms.unwrap_or(0.0).max(h.ms));
                    if let Some(a) = o.after.as_mut() {
                        *a += 1;
                    }
                    continue;
                }
            }
            self.recent.push_back(h);
        }
        while self
            .recent
            .front()
            .is_some_and(|h| (now - h.at).num_seconds() > STUTTER_SECS)
        {
            self.recent.pop_front();
        }
        if self
            .stutter
            .as_ref()
            .is_some_and(|o| (now - o.last).num_seconds() >= STUTTER_END_SECS)
        {
            let mut o = self.stutter.take().expect("open");
            o.s.ended = o.last;
            o.s.hitches_after = o.after;
            out.push(Found::Ended(o.s));
        }
        if self.stutter.is_some() {
            return;
        }
        // The program with the most hitches lately, or one that froze.
        let mut apps: Vec<&str> = self.recent.iter().map(|h| h.app.as_str()).collect();
        apps.dedup();
        let pick = apps.into_iter().find(|a| {
            let mine: Vec<&Hitch> = self.recent.iter().filter(|h| h.app == *a).collect();
            mine.len() >= STUTTER_HITCHES || mine.iter().any(|h| h.is_freeze())
        });
        let Some(app) = pick.map(str::to_string) else {
            return;
        };
        let mine: Vec<Hitch> = self
            .recent
            .iter()
            .filter(|h| h.app == app)
            .cloned()
            .collect();
        self.recent.retain(|h| h.app != app);
        let worst = mine.iter().map(|h| h.ms).fold(0.0, f64::max);
        let usual = mine.iter().map(|h| h.usual_ms).sum::<f64>() / mine.len() as f64;
        let freeze = worst >= frames::FREEZE_MS;
        let first = mine.first().map(|h| h.at).unwrap_or(now);
        let last = mine.last().map(|h| h.at).unwrap_or(now);
        let words = if freeze {
            format!(
                "{} froze for {:.0} ms (it usually draws a frame every {:.0} ms)",
                short(&app),
                worst,
                usual
            )
        } else {
            format!(
                "{} stuttered: {} hitches in {} s, the worst {:.0} ms against its usual {:.0} ms",
                short(&app),
                mine.len(),
                (last - first).num_seconds().max(1),
                worst,
                usual
            )
        };
        let s = Slowdown {
            id: 0,
            at: first,
            ended: last,
            kind: if freeze { "freeze" } else { "stutter" }.into(),
            app: Some(app),
            words,
            hitches: mine.len() as u32,
            worst_ms: Some(worst),
            usual_ms: Some(usual),
            blame: Blame::default(),
            reaction: String::new(),
            reacted: false,
            hitches_after: None,
        };
        self.stutter = Some(Open {
            s: s.clone(),
            last,
            clear: 0,
            after: None,
        });
        out.push(Found::Began(s));
    }

    fn strains(&mut self, now: DateTime<Utc>, r: &Reading, here: bool, out: &mut Vec<Found>) {
        let found = if here { strain(r) } else { Vec::new() };
        if let Some(o) = self.strain.as_mut() {
            if found.iter().any(|s| s.kind == o.s.kind) {
                o.clear = 0;
                o.last = now;
            } else {
                o.clear += 1;
                if o.clear >= STRAIN_CLEAR {
                    let mut o = self.strain.take().expect("open");
                    o.s.ended = o.last;
                    out.push(Found::Ended(o.s));
                }
            }
            return;
        }
        let Some(first) = found.first() else {
            self.strain_seen = (None, 0);
            return;
        };
        if self.strain_seen.0 == Some(first.kind) {
            self.strain_seen.1 += 1;
        } else {
            self.strain_seen = (Some(first.kind), 1);
        }
        if self.strain_seen.1 < STRAIN_READINGS {
            return;
        }
        self.strain_seen = (None, 0);
        let started = now - Duration::seconds(2 * i64::from(STRAIN_READINGS - 1));
        let s = Slowdown {
            id: 0,
            at: started,
            ended: now,
            kind: first.kind.into(),
            app: r.others.fullscreen.clone(),
            words: capital(&first.words),
            hitches: 0,
            worst_ms: None,
            usual_ms: None,
            blame: Blame::default(),
            reaction: String::new(),
            reacted: false,
            hitches_after: None,
        };
        self.strain = Some(Open {
            s: s.clone(),
            last: now,
            clear: 0,
            after: None,
        });
        out.push(Found::Began(s));
    }
}

/// A program's name without `.exe`.
pub fn short(app: &str) -> &str {
    app.strip_suffix(".exe")
        .or_else(|| app.strip_suffix(".EXE"))
        .unwrap_or(app)
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// What Forge does about a slowdown that just began, given its blame.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reaction {
    /// Step aside (Forge's own work was part of it).
    pub step_aside: bool,
    /// Pause the apps Forge looks after.
    pub pause_apps: bool,
    /// In plain words, for the slowdown and the notification.
    pub words: String,
}

/// How long Forge steps aside and pauses apps after a slowdown it was
/// part of, from the last one.
pub const REACT_MINUTES: i64 = 10;

pub fn react(b: &Blame, mode: Mode) -> Reaction {
    let step_aside = b.forge.is_some();
    let pause_apps = !b.apps.is_empty();
    if mode != Mode::Act || !(step_aside || pause_apps) {
        return Reaction::default();
    }
    let mut parts = Vec::new();
    if step_aside {
        parts.push("Forge stepped aside".to_string());
    }
    if pause_apps {
        let names: Vec<&str> = b.apps.iter().map(|a| a.name.as_str()).collect();
        parts.push(format!("paused {}", names.join(", ")));
    }
    Reaction {
        step_aside,
        pause_apps,
        words: format!("{} for {REACT_MINUTES} minutes", parts.join(" and ")),
    }
}

/// The page's look over some days.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Summary {
    pub total: usize,
    pub stutters: usize,
    pub strain: usize,
    /// Slowdowns Forge's own work was part of.
    pub with_forge: usize,
    pub reacted: usize,
    pub helped: usize,
    /// Each day: date, stutters and freezes, strain.
    pub daily: Vec<(String, usize, usize)>,
    /// By program you were using: name, count, with Forge.
    pub by_app: Vec<(String, usize, usize)>,
    /// What was busy most often: name, count.
    pub causes: Vec<(String, usize)>,
    /// Programs that stuttered with Forge at work more than once, and
    /// aren't on the step-aside list yet: worth adding.
    pub suggest_step_aside: Vec<String>,
}

pub fn summarize(
    list: &[Slowdown],
    days: i64,
    now: DateTime<Utc>,
    tz: chrono_tz::Tz,
    step_aside_for: &[String],
) -> Summary {
    use std::collections::BTreeMap;
    let since = now - Duration::days(days);
    let list: Vec<&Slowdown> = list.iter().filter(|s| s.at >= since).collect();
    let mut s = Summary {
        total: list.len(),
        ..Default::default()
    };
    let today = now.with_timezone(&tz).date_naive();
    let mut daily: BTreeMap<chrono::NaiveDate, (usize, usize)> = (0..days.min(90))
        .map(|i| (today - Duration::days(i), (0, 0)))
        .collect();
    let mut apps: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut causes: BTreeMap<String, usize> = BTreeMap::new();
    for x in &list {
        let frames = matches!(x.kind.as_str(), "stutter" | "freeze");
        if frames {
            s.stutters += 1;
        } else {
            s.strain += 1;
        }
        if x.blame.forge.is_some() {
            s.with_forge += 1;
            *causes.entry("Forge's own work".into()).or_default() += 1;
        }
        if x.reacted {
            s.reacted += 1;
        }
        if x.helped() == Some(true) {
            s.helped += 1;
        }
        let day = x.at.with_timezone(&tz).date_naive();
        if let Some(d) = daily.get_mut(&day) {
            if frames {
                d.0 += 1;
            } else {
                d.1 += 1;
            }
        }
        if let Some(a) = &x.app {
            let e = apps.entry(short(a).to_string()).or_default();
            e.0 += 1;
            if x.blame.forge.is_some() {
                e.1 += 1;
            }
        }
        for c in x.blame.apps.iter().chain(x.blame.others.iter()) {
            *causes.entry(c.name.clone()).or_default() += 1;
        }
    }
    s.daily = daily
        .into_iter()
        .map(|(d, (a, b))| (d.format("%Y-%m-%d").to_string(), a, b))
        .collect();
    let mut by_app: Vec<(String, usize, usize)> =
        apps.into_iter().map(|(n, (a, b))| (n, a, b)).collect();
    by_app.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    s.suggest_step_aside = by_app
        .iter()
        .filter(|(n, _, f)| {
            *f >= 2 && !n.starts_with("a full-screen") && !crate::aside::matches(n, step_aside_for)
        })
        .map(|(n, _, _)| n.clone())
        .collect();
    by_app.truncate(10);
    s.by_app = by_app;
    let mut causes: Vec<(String, usize)> = causes.into_iter().collect();
    causes.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    causes.truncate(10);
    s.causes = causes;
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::GpuSnapshot;

    fn t(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_766_000_000 + secs, 0).unwrap()
    }

    pub(crate) fn reading() -> Reading {
        Reading {
            at: t(0),
            cpu_percent: 20.0,
            ram_used_mb: 30_000,
            ram_total_mb: 96_000,
            net_down_kbps: 0.0,
            net_up_kbps: 0.0,
            disk_free_mb: None,
            gpus: vec![GpuSnapshot {
                index: 0,
                name: "GPU".into(),
                vram_used_mb: 10_000,
                vram_total_mb: 32_000,
                util_percent: Some(40),
                temperature_c: Some(60),
                power_w: None,
            }],
            forge: Default::default(),
            model_server: Default::default(),
            others: Default::default(),
        }
    }

    fn hitch(at: i64, ms: f64) -> Hitch {
        Hitch {
            at: t(at),
            app: "game.exe".into(),
            pid: 7,
            ms,
            usual_ms: 8.0,
        }
    }

    #[test]
    fn three_hitches_close_together_are_a_stutter_until_they_stop() {
        let r = reading();
        let mut w = Watcher::default();
        assert!(w.look(t(0), &r, vec![hitch(0, 60.0)], true).is_empty());
        assert!(w.look(t(5), &r, vec![hitch(5, 70.0)], true).is_empty());
        let found = w.look(t(8), &r, vec![hitch(8, 90.0)], true);
        let Found::Began(s) = &found[0] else {
            panic!("{found:?}")
        };
        assert_eq!(s.kind, "stutter");
        assert_eq!(s.hitches, 3);
        assert!(
            s.words.starts_with("game stuttered: 3 hitches in 8 s"),
            "{}",
            s.words
        );
        w.reacted("Forge stepped aside");
        assert!(w.look(t(20), &r, vec![hitch(20, 55.0)], true).is_empty());
        assert!(w.look(t(70), &r, vec![], true).is_empty());
        let found = w.look(t(81), &r, vec![], true);
        let Found::Ended(s) = &found[0] else {
            panic!("{found:?}")
        };
        assert_eq!(s.hitches, 4);
        assert_eq!(s.hitches_after, Some(1));
        assert!(s.reacted);
        assert_eq!(s.helped(), Some(true));
        assert_eq!(s.ended, t(20));
    }

    #[test]
    fn hitches_far_apart_are_not_a_stutter_but_a_freeze_is() {
        let r = reading();
        let mut w = Watcher::default();
        for i in 0..5 {
            assert!(w
                .look(t(i * 30), &r, vec![hitch(i * 30, 60.0)], true)
                .is_empty());
        }
        let found = w.look(t(200), &r, vec![hitch(200, 400.0)], true);
        let Found::Began(s) = &found[0] else {
            panic!("{found:?}")
        };
        assert_eq!(s.kind, "freeze");
        assert!(s.words.contains("froze for 400 ms"), "{}", s.words);
    }

    #[test]
    fn strain_counts_only_once_it_lasts_and_you_are_here() {
        let mut r = reading();
        r.ram_used_mb = 95_000;
        let mut w = Watcher::default();
        for i in 0..6 {
            assert!(w.look(t(i * 2), &r, vec![], false).is_empty());
        }
        for i in 0..3 {
            assert!(w.look(t(20 + i * 2), &r, vec![], true).is_empty());
        }
        let found = w.look(t(26), &r, vec![], true);
        let Found::Began(s) = &found[0] else {
            panic!("{found:?}")
        };
        assert_eq!(s.kind, "ram");
        assert!(
            s.words.starts_with("RAM was nearly full (1000 MB free"),
            "{}",
            s.words
        );
        let ok = reading();
        for i in 0..4 {
            assert!(w.look(t(28 + i * 2), &ok, vec![], true).is_empty());
        }
        assert!(matches!(
            w.look(t(40), &ok, vec![], true)[0],
            Found::Ended(_)
        ));
    }

    #[test]
    fn strain_kinds() {
        let mut r = reading();
        assert!(strain(&r).is_empty());
        r.gpus[0].vram_used_mb = 31_800;
        r.cpu_percent = 99.0;
        r.gpus[0].temperature_c = Some(90);
        let k: Vec<&str> = strain(&r).iter().map(|s| s.kind).collect();
        assert_eq!(k, vec!["vram", "cpu", "heat"]);
    }

    #[test]
    fn forge_reacts_only_when_it_or_its_apps_were_part_of_it() {
        let mut b = Blame::default();
        assert_eq!(react(&b, Mode::Act), Reaction::default());
        b.forge = Some("task #4 was running".into());
        let r = react(&b, Mode::Act);
        assert!(r.step_aside && !r.pause_apps);
        assert_eq!(r.words, "Forge stepped aside for 10 minutes");
        b.apps.push(Culprit {
            name: "Newsdesk".into(),
            what: "at work".into(),
            key: Some("newsdesk".into()),
        });
        assert_eq!(
            react(&b, Mode::Act).words,
            "Forge stepped aside and paused Newsdesk for 10 minutes"
        );
        assert_eq!(react(&b, Mode::Tell), Reaction::default());
    }

    #[test]
    fn summary_suggests_programs_that_keep_stuttering_with_forge() {
        let tz: chrono_tz::Tz = "Pacific/Auckland".parse().unwrap();
        let s = |at: i64, app: &str, forge: bool| Slowdown {
            id: 0,
            at: t(at),
            ended: t(at),
            kind: "stutter".into(),
            app: Some(app.into()),
            words: String::new(),
            hitches: 3,
            worst_ms: None,
            usual_ms: None,
            blame: Blame {
                forge: forge.then(|| "x".into()),
                ..Default::default()
            },
            reaction: String::new(),
            reacted: forge,
            hitches_after: Some(0),
        };
        let list = vec![
            s(0, "game.exe", true),
            s(100, "game.exe", true),
            s(200, "other.exe", true),
            s(300, "chrome.exe", false),
        ];
        let sum = summarize(&list, 7, t(400), tz, &[]);
        assert_eq!(sum.total, 4);
        assert_eq!(sum.with_forge, 3);
        assert_eq!(sum.helped, 3);
        assert_eq!(sum.by_app[0], ("game".into(), 2, 2));
        assert_eq!(sum.suggest_step_aside, vec!["game".to_string()]);
        let sum = summarize(&list, 7, t(400), tz, &["game".into()]);
        assert!(sum.suggest_step_aside.is_empty());
        assert_eq!(sum.daily.len(), 7);
    }
}
