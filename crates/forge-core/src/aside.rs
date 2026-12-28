//! Time lost to stepping aside: each stretch Forge stepped aside for
//! another program, why, and whether your work waited meanwhile. Kept as a
//! short log in the settings, summed for the window ("Forge waited 6 h
//! today: GPU busy 4 h, a full-screen app 2 h"), with the program to stop
//! stepping aside for when it is one program's doing.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::resources::Reading;
use crate::store::Store;

/// Settings key of the log.
pub const LOG_KEY: &str = "step_aside_log";
/// Settings key of the programs Forge never steps aside for.
pub const NEVER_KEY: &str = "never_step_aside_for";
/// Stretches kept: about a month of a busy PC.
const KEEP: usize = 600;

/// One stretch of stepping aside.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Span {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    /// Why, as Forge said it at the start.
    pub why: String,
    /// full-screen, listed, cpu, gpu, vram, battery or other.
    pub kind: String,
    /// The program behind it, when one program was.
    #[serde(default)]
    pub program: Option<String>,
    /// A task was running or queued while Forge stood aside.
    #[serde(default)]
    pub work_waited: bool,
}

impl Span {
    pub fn seconds(&self) -> i64 {
        (self.to - self.from).num_seconds().max(0)
    }
}

/// The kind of reason, and the program behind it, from Forge's words.
pub fn kind_of(why: &str) -> (&'static str, Option<String>) {
    let w = why.to_ascii_lowercase();
    if w.contains("on battery") {
        return ("battery", None);
    }
    if w.contains("block-out") {
        return ("blockout", None);
    }
    if w.contains("step-aside list") {
        return (
            "listed",
            why.split(" is running")
                .next()
                .map(|s| s.trim().to_string()),
        );
    }
    if w.contains("of the cpu") {
        let program = why
            .split("mostly ")
            .nth(1)
            .and_then(|r| r.split(" ([limits]").next())
            .map(|s| s.trim().to_string());
        return ("cpu", program);
    }
    if w.contains("of vram") || w.contains("room on the gpu") {
        return ("vram", None);
    }
    if w.contains("gpu") && w.contains("busy") {
        // "Open WebUI (gemma3:27b) is keeping the GPU 80% busy ..."
        let program = why
            .split(" is keeping the GPU")
            .next()
            .filter(|p| *p != why && !p.starts_with("something else"))
            .map(|p| p.split(" (").next().unwrap_or(p).trim().to_string());
        return ("gpu", program);
    }
    if let Some(name) = why.strip_suffix(" is running") {
        return ("full-screen", Some(name.trim().to_string()));
    }
    ("other", None)
}

/// The kind in plain words.
pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        "full-screen" => "a full-screen app",
        "listed" => "programs on your list",
        "cpu" => "other programs using the CPU",
        "gpu" => "the GPU busy with something else",
        "vram" => "other programs holding VRAM",
        "battery" => "running on battery",
        "blockout" => "your block-out times",
        _ => "other reasons",
    }
}

/// The stretch in progress.
#[derive(Debug, Clone)]
pub struct Open {
    pub from: DateTime<Utc>,
    pub why: String,
    pub work: bool,
}

/// Follows stepping aside as it starts and ends, and keeps each stretch.
#[derive(Debug, Default)]
pub struct Tracker {
    pub open: Option<Open>,
}

impl Tracker {
    /// Called on each reading with why Forge is stepping aside now, and
    /// whether any task is running or queued. Returns a finished stretch.
    pub fn note(&mut self, now: DateTime<Utc>, why: Option<&str>, work: bool) -> Option<Span> {
        match (&mut self.open, why) {
            (None, Some(w)) => {
                self.open = Some(Open {
                    from: now,
                    why: w.to_string(),
                    work,
                });
                None
            }
            (Some(o), Some(_)) => {
                o.work |= work;
                None
            }
            (Some(_), None) => {
                let o = self.open.take()?;
                let (kind, program) = kind_of(&o.why);
                Some(Span {
                    from: o.from,
                    to: now,
                    why: o.why,
                    kind: kind.into(),
                    program,
                    work_waited: o.work || work,
                })
            }
            (None, None) => None,
        }
    }

    /// The stretch in progress as a span ending now, for the window.
    pub fn so_far(&self, now: DateTime<Utc>) -> Option<Span> {
        self.open.as_ref().map(|o| {
            let (kind, program) = kind_of(&o.why);
            Span {
                from: o.from,
                to: now,
                why: o.why.clone(),
                kind: kind.into(),
                program,
                work_waited: o.work,
            }
        })
    }
}

pub fn load(store: &Store) -> Vec<Span> {
    store
        .get_setting(LOG_KEY)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// Add a finished stretch. Stretches under 20 seconds are left out.
pub fn keep(store: &Store, span: Span) -> anyhow::Result<()> {
    if span.seconds() < 20 {
        return Ok(());
    }
    let mut log = load(store);
    log.push(span);
    let over = log.len().saturating_sub(KEEP);
    log.drain(..over);
    store.set_setting(LOG_KEY, &serde_json::to_value(&log)?)
}

/// Time stepped aside since `since`, by reason, and how much of it held
/// up work, longest first. Also the programs behind it.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Summary {
    pub since: Option<DateTime<Utc>>,
    pub seconds: i64,
    /// Of which a task was running or queued.
    pub work_seconds: i64,
    pub by_kind: Vec<Part>,
    pub programs: Vec<Part>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Part {
    pub name: String,
    pub label: String,
    pub seconds: i64,
    pub work_seconds: i64,
}

fn add(parts: &mut Vec<Part>, name: &str, label: &str, secs: i64, work: bool) {
    let p = match parts.iter_mut().find(|p| p.name == name) {
        Some(p) => p,
        None => {
            parts.push(Part {
                name: name.into(),
                label: label.into(),
                seconds: 0,
                work_seconds: 0,
            });
            parts.last_mut().unwrap()
        }
    };
    p.seconds += secs;
    if work {
        p.work_seconds += secs;
    }
}

pub fn summarise(spans: &[Span], since: DateTime<Utc>) -> Summary {
    let mut s = Summary {
        since: Some(since),
        ..Default::default()
    };
    for sp in spans {
        if sp.to <= since {
            continue;
        }
        let from = sp.from.max(since);
        let secs = (sp.to - from).num_seconds().max(0);
        s.seconds += secs;
        if sp.work_waited {
            s.work_seconds += secs;
        }
        add(
            &mut s.by_kind,
            &sp.kind,
            kind_label(&sp.kind),
            secs,
            sp.work_waited,
        );
        if let Some(p) = sp.program.as_deref().filter(|p| !p.is_empty()) {
            add(&mut s.programs, p, p, secs, sp.work_waited);
        }
    }
    s.by_kind.sort_by_key(|p| -p.seconds);
    s.programs.sort_by_key(|p| -p.seconds);
    s.programs.truncate(8);
    s
}

/// Today (from local midnight) and the last 7 days.
pub fn today_and_week(spans: &[Span], now: DateTime<Utc>) -> (Summary, Summary) {
    let local = now.with_timezone(&chrono::Local);
    let midnight = local
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|m| m.and_local_timezone(chrono::Local).earliest())
        .map(|m| m.with_timezone(&Utc))
        .unwrap_or(now - Duration::hours(24));
    (
        summarise(spans, midnight),
        summarise(spans, now - Duration::days(7)),
    )
}

/// Does `name` match an entry of `list` (case-insensitive, `.exe` ignored)?
pub fn matches(name: &str, list: &[String]) -> bool {
    let norm = |s: &str| {
        let s = s.trim().to_ascii_lowercase();
        s.strip_suffix(".exe").map(str::to_string).unwrap_or(s)
    };
    let n = norm(name);
    !n.is_empty()
        && list.iter().any(|l| {
            let l = norm(l);
            !l.is_empty() && (n == l || n.contains(&l))
        })
}

/// Leave out programs you said Forge need not step aside for: a full-screen
/// one no longer counts, and their CPU and VRAM are taken off the totals.
pub fn ignore(r: &mut Reading, never: &[String]) {
    if never.is_empty() {
        return;
    }
    let o = &mut r.others;
    if o.fullscreen.as_deref().is_some_and(|f| matches(f, never)) {
        o.fullscreen = None;
    }
    o.listed.retain(|l| !matches(l, never));
    let (skip, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut o.top)
        .into_iter()
        .partition(|a| matches(&a.name, never));
    o.top = keep;
    for a in skip {
        o.cpu_percent = (o.cpu_percent - a.cpu_percent).max(0.0);
        o.ram_mb = o.ram_mb.saturating_sub(a.ram_mb);
        if let (Some(v), Some(av)) = (o.vram_mb.as_mut(), a.vram_mb) {
            *v = v.saturating_sub(av);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_are_sorted_into_kinds_with_their_program() {
        assert_eq!(
            kind_of("Cyberpunk2077 is running"),
            ("full-screen", Some("Cyberpunk2077".into()))
        );
        assert_eq!(
            kind_of("obs64 is running, and it is on your step-aside list"),
            ("listed", Some("obs64".into()))
        );
        assert_eq!(
            kind_of("other programs are using 75% of the CPU, mostly Resolve ([limits] max_other_cpu_percent is 60%)"),
            ("cpu", Some("Resolve".into()))
        );
        assert_eq!(
            kind_of("something else is keeping the GPU 90% busy ([limits] max_other_gpu_percent is 50%)"),
            ("gpu", None)
        );
        assert_eq!(
            kind_of("Open WebUI (gemma3:27b) is keeping the GPU 90% busy ([limits] max_other_gpu_percent is 50%)"),
            ("gpu", Some("Open WebUI".into()))
        );
        assert_eq!(
            kind_of("this PC is running on battery; work waits for mains power").0,
            "battery"
        );
    }

    #[test]
    fn stretches_are_tracked_and_summed_by_reason() {
        let t0 = Utc::now() - Duration::hours(3);
        let mut tr = Tracker::default();
        assert!(tr.note(t0, Some("Game is running"), false).is_none());
        assert!(tr
            .note(t0 + Duration::minutes(30), Some("Game is running"), true)
            .is_none());
        let a = tr.note(t0 + Duration::hours(2), None, false).unwrap();
        assert_eq!(a.kind, "full-screen");
        assert!(a.work_waited);
        let b = Span {
            from: t0 + Duration::hours(2),
            to: t0 + Duration::hours(3),
            why: "something else is keeping the GPU 90% busy".into(),
            kind: "gpu".into(),
            program: None,
            work_waited: false,
        };
        let s = summarise(&[a, b], t0 - Duration::hours(1));
        assert_eq!(s.seconds, 3 * 3600);
        assert_eq!(s.work_seconds, 2 * 3600);
        assert_eq!(s.by_kind[0].name, "full-screen");
        assert_eq!(s.programs[0].name, "Game");
        // Only the part after `since` counts.
        assert_eq!(
            summarise(&s_spans(t0), t0 + Duration::minutes(90)).seconds,
            30 * 60
        );
    }

    fn s_spans(t0: DateTime<Utc>) -> Vec<Span> {
        vec![Span {
            from: t0,
            to: t0 + Duration::hours(2),
            why: "x is running".into(),
            kind: "full-screen".into(),
            program: Some("x".into()),
            work_waited: true,
        }]
    }

    #[test]
    fn programs_you_named_are_not_stepped_aside_for() {
        use crate::resources::{OtherApp, Others};
        let mut r = Reading {
            at: Utc::now(),
            cpu_percent: 80.0,
            ram_used_mb: 0,
            ram_total_mb: 0,
            net_down_kbps: 0.0,
            net_up_kbps: 0.0,
            disk_free_mb: None,
            gpus: vec![],
            forge: Default::default(),
            model_server: Default::default(),
            others: Others {
                cpu_percent: 70.0,
                ram_mb: 0,
                vram_mb: Some(6000),
                top: vec![OtherApp {
                    name: "Steam.exe".into(),
                    processes: 1,
                    cpu_percent: 50.0,
                    ram_mb: 0,
                    vram_mb: Some(5000),
                    ..Default::default()
                }],
                fullscreen: Some("steam".into()),
                listed: vec![],
                on_battery: false,
                idle_secs: None,
                vram_estimated: false,
                disk_kb_s: 0.0,
                gpu_users: None,
            },
        };
        ignore(&mut r, &["Steam".into()]);
        assert!(r.others.fullscreen.is_none());
        assert!(r.others.top.is_empty());
        assert_eq!(r.others.cpu_percent, 20.0);
        assert_eq!(r.others.vram_mb, Some(1000));
        assert!(matches("Resolve.exe", &["resolve".into()]));
        assert!(!matches("Resolve", &[]));
    }
}
