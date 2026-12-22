//! Slowdowns you felt: stutters from frame times (PresentMon, on its own
//! thread) and strain from the readings, what was busy, and Forge's
//! reaction: stepping aside and pausing the apps it looks after. See
//! `forge_core::slowdown`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};

use chrono::{DateTime, Utc};
use forge_core::quiet::NoWindow;
use forge_core::resources::{AsideWhy, Reading};
use forge_core::slowdown::{
    self, blame, presentmon, AppFrames, Found, FrameWatch, Hitch, Mode, Slowdown, Watcher,
};

use super::*;

/// The page's choice: what Forge does when a slowdown comes.
pub(crate) const MODE_KEY: &str = "slowdown_mode";
/// The page's switch for watching frames with PresentMon.
pub(crate) const FRAMES_KEY: &str = "slowdown_frames";
/// When you allowed Forge to add you to Performance Log Users.
pub(crate) const ALLOWED_KEY: &str = "slowdown_allowed_at";

/// Tell you about the same kind of slowdown in the same program at most
/// this often.
const TELL_EVERY_MINUTES: i64 = 30;

#[derive(Default)]
pub(crate) struct SlowNow {
    pub watcher: Watcher,
    /// Hitches found since the sampler last looked.
    pub pending: Vec<Hitch>,
    /// How each program is drawing now.
    pub live: Vec<AppFrames>,
    pub frames: presentmon::Status,
    /// Forge steps aside until then, and why.
    pub aside_until: Option<(DateTime<Utc>, String)>,
    /// The apps Forge looks after are paused until then, and why.
    pub pause_until: Option<(DateTime<Utc>, String)>,
    told: HashMap<String, DateTime<Utc>>,
    /// Settings read again every minute.
    mode: Option<Mode>,
    ticks: u32,
}

pub(crate) fn mode(shared: &Shared) -> Mode {
    shared
        .store()
        .ok()
        .and_then(|s| s.get_setting(MODE_KEY).ok().flatten())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

pub(crate) fn frames_on(shared: &Shared) -> bool {
    shared
        .store()
        .ok()
        .and_then(|s| s.get_setting(FRAMES_KEY).ok().flatten())
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// Forge steps aside after a slowdown its work was part of: a firm reason
/// until the time runs out.
pub(crate) fn slow_aside(shared: &Shared, now: DateTime<Utc>) -> Option<AsideWhy> {
    let s = shared.slow.locked();
    let (until, why) = s.aside_until.as_ref().filter(|(u, _)| *u > now)?;
    let left = (*until - now).num_minutes() + 1;
    Some(AsideWhy {
        why: format!("{why} (for {left} more min)"),
        firm: true,
        gpu_busy: false,
    })
}

/// The apps Forge looks after are paused after a slowdown they were part
/// of: the reason, until the time runs out.
pub(crate) fn slow_pause(shared: &Shared, now: DateTime<Utc>) -> Option<String> {
    let s = shared.slow.locked();
    s.pause_until
        .as_ref()
        .filter(|(u, _)| *u > now)
        .map(|(_, w)| w.clone())
}

/// What Forge knows about its own work and its apps now, for the blame.
fn context(shared: &Shared, generating: bool) -> blame::Context {
    let forge_work = generating.then(|| {
        forge_wants(shared)
            .map(|w| format!("Forge's task {w}"))
            .unwrap_or_else(|| "Forge's own model work (a score, quick chat or the bench)".into())
    });
    let others_use = models_others_use(shared);
    let forge_vram_mb = if others_use.is_empty() {
        shared.ai_now.locked().ollama_vram_mb.unwrap_or(0)
    } else {
        0
    };
    let busy_apps = shared.pausing.locked().busy_apps();
    blame::Context {
        forge_work,
        forge_vram_mb,
        busy_apps,
    }
}

/// Called with each reading (every 2 s) from the sampler.
pub(crate) fn check_slowdowns(shared: &Shared, r: &Reading, generating: bool) {
    let now = Utc::now();
    let here =
        r.others.idle_secs.is_none_or(|s| s < slowdown::HERE_SECS) || r.others.fullscreen.is_some();
    let mode = {
        let mut s = shared.slow.locked();
        s.ticks += 1;
        if s.ticks.is_multiple_of(30) {
            s.mode = None;
        }
        s.mode
    };
    let mode = mode.unwrap_or_else(|| {
        let m = self::mode(shared);
        shared.slow.locked().mode = Some(m);
        m
    });
    let found = {
        let mut s = shared.slow.locked();
        let hitches = std::mem::take(&mut s.pending);
        s.watcher.look(now, r, hitches, here)
    };
    if found.is_empty() {
        return;
    }
    // Read outside the slowdown lock: these take other locks.
    let cx = context(shared, generating);
    for f in found {
        match f {
            Found::Began(s) => began(shared, r, &cx, mode, s, now),
            Found::Ended(s) => {
                if let Err(e) = shared.store().and_then(|st| st.add_slowdown(&s)) {
                    forge_core::log_err!("could not keep a slowdown: {e:#}");
                }
            }
        }
    }
}

fn began(
    shared: &Shared,
    r: &Reading,
    cx: &blame::Context,
    mode: Mode,
    s: Slowdown,
    now: DateTime<Utc>,
) {
    let b = blame::blame(r, &s.kind, s.app.as_deref(), cx);
    let reaction = slowdown::react(&b, mode);
    let until = now + chrono::Duration::minutes(slowdown::REACT_MINUTES);
    let what = s.app.as_deref().map(slowdown::short).unwrap_or("your PC");
    let tell = {
        let mut st = shared.slow.locked();
        st.watcher.set_blame(s.at, &s.kind, &b);
        if reaction.step_aside {
            st.aside_until = Some((until, format!("{what} slowed down while Forge was working")));
        }
        if reaction.pause_apps {
            st.pause_until = Some((until, format!("{what} slowed down while they were at work")));
        }
        if !reaction.words.is_empty() {
            st.watcher.reacted(&reaction.words);
        }
        let key = format!("{}|{what}", s.kind);
        let due = st
            .told
            .get(&key)
            .is_none_or(|t| (now - *t).num_minutes() >= TELL_EVERY_MINUTES);
        if due {
            st.told.insert(key, now);
        }
        due && mode != Mode::Quiet
    };
    forge_core::log_err!(
        "slowdown: {} | {}{}",
        s.words,
        b.summary,
        if reaction.words.is_empty() {
            String::new()
        } else {
            format!(" | {}", reaction.words)
        }
    );
    if !tell {
        return;
    }
    let mut body = format!("{}. {}", s.words, b.summary);
    if !reaction.words.is_empty() {
        body.push_str(&format!(" {}.", reaction.words));
    }
    let title = match s.kind.as_str() {
        "stutter" => format!("Slowdown: {what} stuttered"),
        "freeze" => format!("Slowdown: {what} froze"),
        "vram" => "Slowdown: the GPU's memory is full".into(),
        "ram" => "Slowdown: RAM is nearly full".into(),
        "cpu" => "Slowdown: the CPU is flat out".into(),
        "heat" => "Slowdown: the GPU is running hot".into(),
        _ => "Slowdown".into(),
    };
    // Pops up only when Forge did something about it; the rest wait in the
    // history and on This PC › Slowdowns.
    shared.add_notice_as(&title, &body, "hourglass", Some(!reaction.words.is_empty()));
}

/// Watch frame times with PresentMon while you are at the PC, on its own
/// thread. Nothing runs on other systems, while it is switched off, or
/// until PresentMon is downloaded and Windows allows it.
pub(crate) fn start_frames(shared: Arc<Shared>) {
    if !cfg!(windows) {
        shared.slow.locked().frames = presentmon::Status::new(
            "not_windows",
            "Frame times are read with PresentMon, which is for Windows only.",
        );
        return;
    }
    let _ = std::thread::Builder::new()
        .name("forge-frames".into())
        .spawn(move || frames_loop(shared));
}

/// Whether this sign-in may read frame times, asked of Windows again every
/// five minutes until it may.
fn may_trace(last: &mut Option<(std::time::Instant, bool)>) -> bool {
    if let Some((at, ok)) = last {
        if *ok || at.elapsed() < Duration::from_secs(300) {
            return *ok;
        }
    }
    let ok = std::process::Command::new("whoami")
        .args(["/groups", "/fo", "csv"])
        .no_window()
        .output()
        .map(|o| presentmon::may_trace(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or(false);
    *last = Some((std::time::Instant::now(), ok));
    ok
}

fn set_status(shared: &Shared, state: &str, note: &str) {
    let mut s = shared.slow.locked();
    if s.frames.state != "downloading" || state == "watching" {
        s.frames = presentmon::Status::new(state, note);
    }
}

fn frames_loop(shared: Arc<Shared>) {
    let exe = presentmon::exe(&shared.paths.data_dir);
    let mut child: Option<std::process::Child> = None;
    let mut errors = Arc::new(std::sync::Mutex::new(String::new()));
    let mut permission: Option<(std::time::Instant, bool)> = None;
    loop {
        std::thread::sleep(Duration::from_secs(3));
        if Arc::strong_count(&shared) == 1 {
            if let Some(mut c) = child.take() {
                let _ = c.kill();
            }
            return;
        }
        let here = forge_core::resources::idle_seconds().is_none_or(|s| s < 600)
            || forge_core::resources::fullscreen().is_some();
        let want = if !frames_on(&shared) {
            Err(("off", "Watching frames is switched off.".to_string()))
        } else if !exe.exists() {
            Err((
                "missing",
                "PresentMon isn't on this PC yet. Press Get PresentMon to download it (about 2 MB, free and open source from Intel).".to_string(),
            ))
        } else if !may_trace(&mut permission) {
            let asked = shared
                .store()
                .ok()
                .and_then(|s| s.get_setting(ALLOWED_KEY).ok().flatten())
                .is_some();
            if asked {
                Err((
                    "sign_in_again",
                    "You're added to Performance Log Users. Sign out of Windows and back in once (or restart), and Forge starts watching frames.".to_string(),
                ))
            } else {
                Err((
                    "needs_permission",
                    "Windows lets PresentMon read frame times once your account is in its Performance Log Users group. Press Allow: Windows asks you to OK it, then sign out and back in once.".to_string(),
                ))
            }
        } else if !here {
            Err((
                "away",
                "Resting while you're away from the PC; it starts again when you're back."
                    .to_string(),
            ))
        } else {
            Ok(())
        };
        // A run that ended by itself: what it said.
        if let Some(c) = child.as_mut() {
            if let Ok(Some(code)) = c.try_wait() {
                child = None;
                let text = errors.lock().map(|e| e.clone()).unwrap_or_default();
                let st = presentmon::read_error(&text).unwrap_or_else(|| {
                    presentmon::Status::new(
                        "failed",
                        format!(
                            "PresentMon stopped ({code}){}. Forge tries again in a minute.",
                            text.lines()
                                .rev()
                                .find(|l| !l.trim().is_empty())
                                .map(|l| format!(": {}", l.trim()))
                                .unwrap_or_default()
                        ),
                    )
                });
                forge_core::log_err!("frames: {}", st.note);
                let state = st.state.clone();
                shared.slow.locked().frames = st;
                if state == "needs_permission" {
                    permission = Some((std::time::Instant::now(), false));
                }
                std::thread::sleep(Duration::from_secs(60));
                continue;
            }
        }
        match want {
            Err((state, note)) => {
                if let Some(mut c) = child.take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                set_status(&shared, state, &note);
                shared.slow.locked().live.clear();
            }
            Ok(()) if child.is_none() => {
                errors = Arc::new(std::sync::Mutex::new(String::new()));
                match spawn(&shared, &exe, errors.clone()) {
                    Ok(c) => {
                        child = Some(c);
                        set_status(
                            &shared,
                            "watching",
                            "Watching the frames of the program in front for stutters.",
                        );
                        shared.slow.locked().frames.version =
                            presentmon::version(&shared.paths.data_dir);
                    }
                    Err(e) => {
                        set_status(
                            &shared,
                            "failed",
                            &format!(
                                "Couldn't start PresentMon: {e:#}. Forge tries again in a minute."
                            ),
                        );
                        std::thread::sleep(Duration::from_secs(60));
                    }
                }
            }
            Ok(()) => {}
        }
    }
}

fn spawn(
    shared: &Arc<Shared>,
    exe: &std::path::Path,
    errors: Arc<std::sync::Mutex<String>>,
) -> anyhow::Result<std::process::Child> {
    let mut c = std::process::Command::new(exe)
        .args(presentmon::args())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .no_window()
        .spawn()?;
    forge_core::resources::lower_priority(Some(c.id()));
    let out = c.stdout.take().expect("piped");
    let err = c.stderr.take().expect("piped");
    std::thread::spawn(move || {
        let mut buf = [0u8; 1024];
        let mut r = err;
        while let Ok(n) = r.read(&mut buf) {
            if n == 0 {
                break;
            }
            if let Ok(mut e) = errors.lock() {
                e.push_str(&String::from_utf8_lossy(&buf[..n]));
                if e.len() > 4096 {
                    let cut = e.len() - 4096;
                    let cut = (cut..e.len()).find(|i| e.is_char_boundary(*i)).unwrap_or(0);
                    e.drain(..cut);
                }
            }
        }
    });
    let shared = shared.clone();
    std::thread::spawn(move || read_frames(&shared, out));
    Ok(c)
}

/// Read PresentMon's lines until it stops: hitches to the sampler, and
/// how each program draws, every second.
fn read_frames(shared: &Shared, out: std::process::ChildStdout) {
    let mut cols: Option<slowdown::frames::Columns> = None;
    let mut watch = FrameWatch::default();
    let mut tick = std::time::Instant::now();
    let mut found: Vec<Hitch> = Vec::new();
    for line in BufReader::new(out).lines() {
        let Ok(line) = line else { break };
        let Some(c) = &cols else {
            cols = slowdown::frames::Columns::from_header(&line);
            continue;
        };
        let now = Utc::now();
        if let Some(f) = c.frame(&line) {
            found.extend(watch.push(&f, now));
        } else if let Some(h) = slowdown::frames::Columns::from_header(&line) {
            cols = Some(h);
        }
        if tick.elapsed() >= Duration::from_secs(1) {
            tick = std::time::Instant::now();
            watch.front = forge_core::resources::foreground_pid();
            watch.tidy(now);
            let live = watch.live(now);
            let mut s = shared.slow.locked();
            s.pending.append(&mut found);
            s.live = live;
        }
    }
    let mut s = shared.slow.locked();
    s.pending.append(&mut found);
    s.live.clear();
}
