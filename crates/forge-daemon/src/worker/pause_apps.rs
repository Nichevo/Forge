//! Pausing apps that run models on a timer (a newsletter helper that
//! checks every hour, say) while a game or other heavy GPU work is going
//! on, and letting them carry on afterwards. See
//! `forge_core::ai_use::pause` for the files and the rules.

use chrono::{DateTime, Utc};
use forge_core::ai_use::pause::{
    self, AppState, First, PausableApp, PauseFile, PauseRules, PauseSpan, Pauser, Step,
};
use forge_core::ai_use::sharing::AsideTuning;
use forge_core::resources::Reading;
use serde::Serialize;
use std::collections::HashMap;

use super::*;

/// The store setting with the apps added in the window.
pub(crate) const PAUSE_APPS_KEY: &str = "ai_use_pause_apps";

/// What the pauser knows now, for the window.
#[derive(Debug, Default)]
pub(crate) struct PauseNow {
    pub pauser: Pauser,
    /// Each app, as last looked at.
    pub apps: Vec<AppNow>,
    /// The heavy use seen now, if any (paused or not yet).
    pub heavy: Option<String>,
    /// An app was added, changed or removed in the window.
    pub reload: bool,
    /// The pause files have been looked at since Forge started.
    pub started: bool,
    /// Readings since the list was last read.
    pub ticks: u32,
    /// The apps paused in the current pause.
    pub paused_apps: Vec<String>,
    /// The current pause's reason and start, for the history.
    pub open: Option<(String, DateTime<Utc>)>,
    /// The rules in force (forge.toml's with the window's changes), read
    /// again after a change.
    pub rules: Option<PauseRules>,
    /// Forge's own step-aside limits changed in the window.
    pub tuning: Option<AsideTuning>,
    /// Apps set to "Forge goes first" that wait now for Forge's tasks, by
    /// key.
    pub holds: HashMap<String, Hold>,
    /// Apps having their turn after a long wait, until when, by key.
    pub turns: HashMap<String, DateTime<Utc>>,
    /// Forge's tasks stopped wanting the GPU at.
    pub wants_gone: Option<DateTime<Utc>>,
    /// What Forge saw at the last reading, for the window's Right now.
    pub seen: Seen,
}

/// An app waiting for Forge's tasks.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Hold {
    pub name: String,
    pub since: DateTime<Utc>,
    pub why: String,
    #[serde(skip)]
    pub written: DateTime<Utc>,
}

/// What the sampler saw at the last reading.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Seen {
    /// Forge's own model is generating.
    pub generating: bool,
    /// Another app's model work Forge can name, and whether it is firm.
    pub app_work: Option<String>,
    /// A model is at work anywhere (for the apps' render check).
    pub model_work: bool,
    pub making_images: bool,
    /// Forge's tasks want the GPU: the first one, in words.
    pub wants: Option<String>,
}

/// The start of the reason Forge gives an app it holds for its tasks.
pub(crate) const HOLD_WHY: &str = "Forge's tasks need the GPU";
/// Forge's tasks must have stopped this long before a held app carries on.
const WANTS_GONE_SECS: i64 = 60;

impl PauseNow {
    /// The names of apps held for Forge now: Forge doesn't step aside for
    /// the step they are finishing.
    pub fn held_names(&self) -> Vec<String> {
        self.holds.values().map(|h| h.name.clone()).collect()
    }
}

/// Forge's own step-aside limits changed in the window (read once, then
/// again after a change).
pub(crate) fn aside_tuning(shared: &Shared) -> AsideTuning {
    if let Some(t) = shared.pausing.locked().tuning.clone() {
        return t;
    }
    let t = shared
        .store()
        .map(|s| AsideTuning::load(&s))
        .unwrap_or_default();
    shared.pausing.locked().tuning = Some(t.clone());
    t
}

/// The pause rules in force.
pub(crate) fn pause_rules(shared: &Shared) -> PauseRules {
    if let Some(r) = shared.pausing.locked().rules.clone() {
        return r;
    }
    let store = shared.store().ok();
    let r = pause::rules_in_force(store.as_ref(), &shared.env.config.ai_use.pause);
    shared.pausing.locked().rules = Some(r.clone());
    r
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AppNow {
    pub app: PausableApp,
    /// Set in forge.toml (false) or added in the window (true).
    pub from_window: bool,
    pub path: String,
    pub found: bool,
    pub state: Option<AppState>,
    /// The app wrote its state in the last couple of minutes.
    pub running: bool,
    pub pause: Option<PauseFile>,
}

/// Every app Forge may pause: from forge.toml, then the ones added in
/// the window (true).
pub(crate) fn pause_apps(shared: &Shared) -> Vec<(PausableApp, bool)> {
    let mut out: Vec<(PausableApp, bool)> = shared
        .env
        .config
        .ai_use
        .pause_apps
        .iter()
        .filter(|a| !a.name.trim().is_empty() && !a.folder.trim().is_empty())
        .map(|a| (a.clone(), false))
        .collect();
    for a in window_pause_apps(shared) {
        if !out.iter().any(|(o, _)| o.key() == a.key()) {
            out.push((a, true));
        }
    }
    out
}

pub(crate) fn window_pause_apps(shared: &Shared) -> Vec<PausableApp> {
    shared
        .store()
        .ok()
        .and_then(|s| s.get_setting(PAUSE_APPS_KEY).ok().flatten())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

fn look(app: &PausableApp, from_window: bool, now: DateTime<Utc>) -> AppNow {
    let path = app.path();
    let state = pause::read_state(&path);
    AppNow {
        app: app.clone(),
        from_window,
        found: path.is_dir(),
        running: state.as_ref().is_some_and(|s| s.running(now)),
        state,
        pause: pause::read_pause(&path),
        path: path.display().to_string(),
    }
}

/// A model at work right now, anywhere Forge can see: Forge itself, an
/// app through Ollama, an app's own AI log, or a paused-for app's state.
fn model_work(shared: &Shared, generating: bool, apps: &[AppNow]) -> (bool, bool) {
    let recent = Utc::now() - chrono::Duration::seconds(15);
    let now = shared.ai_now.locked();
    let ollama = now
        .runs
        .iter()
        .any(|r| r.source == "Ollama" && r.ended_at >= recent);
    let images = now
        .runs
        .iter()
        .any(|r| r.source == "InvokeAI" && r.ended_at >= recent);
    let logs = now.log_busy.iter().any(|(r, _)| r.ended_at >= recent);
    let apps_busy = apps
        .iter()
        .any(|a| a.running && a.state.as_ref().is_some_and(|s| s.busy));
    (generating || ollama || logs || apps_busy, images)
}

/// Called with each reading (every 2 seconds) from the sampler: pause the
/// apps once heavy GPU use has kept up, and let them carry on once it has
/// gone.
pub(crate) fn pause_for_heavy_use(
    shared: &Shared,
    r: &Reading,
    generating: bool,
    wants: Option<String>,
) {
    pause_for_heavy_use_at(shared, r, generating, wants, Utc::now());
}

/// [`pause_for_heavy_use`] at a given time: for tests.
pub(crate) fn pause_for_heavy_use_at(
    shared: &Shared,
    r: &Reading,
    generating: bool,
    wants: Option<String>,
    now: DateTime<Utc>,
) {
    let rules = pause_rules(shared);
    let limits = &shared.env.config.limits;
    let mut guard = shared.pausing.locked();
    let p = &mut *guard;
    p.seen.generating = generating;
    p.seen.wants = wants.clone();
    p.ticks += 1;
    // The list from the store every minute, or at once after a change.
    if p.reload || !p.started || p.ticks.is_multiple_of(30) {
        p.reload = false;
        let list = pause_apps(shared);
        p.apps = list.iter().map(|(a, w)| look(a, *w, now)).collect();
    } else {
        let apps: Vec<(PausableApp, bool)> = p
            .apps
            .iter()
            .map(|a| (a.app.clone(), a.from_window))
            .collect();
        p.apps = apps.iter().map(|(a, w)| look(a, *w, now)).collect();
    }
    if p.apps.is_empty() {
        p.heavy = None;
        p.started = true;
        return;
    }
    if !p.started {
        p.started = true;
        adopt_or_tidy(p, now);
    }
    let (work, images) = model_work(shared, generating, &p.apps);
    p.seen.model_work = work;
    p.seen.making_images = images;
    let cx = pause::Context {
        model_work: work,
        making_images: images,
    };
    let any_on = p.apps.iter().any(|a| a.app.on);
    let heavy = any_on
        .then(|| pause::heavy_use(r, limits, &rules, &cx))
        .flatten();
    p.heavy = heavy.clone();
    let step = p.pauser.step(now, heavy.as_deref(), &rules);
    if let Some((why, at, seconds)) = p.pauser.missed.take() {
        let m = pause::NearMiss { at, seconds, why };
        if let Err(e) = shared.store().and_then(|s| pause::keep_miss(&s, m)) {
            forge_core::log_err!("could not keep a near miss: {e:#}");
        }
    }
    match step {
        Step::Stay => {}
        Step::Pause(why) => {
            let names = write_all(&p.apps, &why, now, &rules);
            forge_core::log_err!("paused {} for the GPU: {why}", names.join(", "));
            if !names.is_empty() {
                shared.add_notice_as(
                    &format!("GPU: paused {}", names.join(", ")),
                    &format!("Because {why}. Forge lets it carry on once that has stopped for {} minutes.", rules.resume_after_secs / 60),
                    "pause_button",
                    None,
                );
            }
            if !names.is_empty() {
                p.open = Some((why, now));
            }
            p.paused_apps = names;
        }
        Step::Extend => {
            let why = p
                .pauser
                .paused
                .as_ref()
                .map(|(w, _)| w.clone())
                .unwrap_or_default();
            let names = write_all(&p.apps, &why, now, &rules);
            if !names.is_empty() && p.open.is_none() {
                p.open = Some((why.clone(), now));
            }
            for n in names {
                if !p.paused_apps.contains(&n) {
                    p.paused_apps.push(n);
                }
            }
        }
        Step::Resume => {
            for a in &p.apps {
                if let Some(h) = p.holds.get_mut(&a.app.key()) {
                    // Still waiting for Forge: write it as Forge's hold.
                    h.written = now - chrono::Duration::hours(1);
                    continue;
                }
                if let Err(e) = pause::clear_pause(std::path::Path::new(&a.path)) {
                    forge_core::log_err!("could not let {} carry on: {e:#}", a.app.name);
                }
            }
            let names = std::mem::take(&mut p.paused_apps);
            if let Some((why, from)) = p.open.take() {
                let span = PauseSpan {
                    from,
                    to: now,
                    why,
                    apps: names.clone(),
                    kind: "heavy".into(),
                };
                if let Err(e) = shared.store().and_then(|s| pause::keep(&s, span)) {
                    forge_core::log_err!("could not keep the pause: {e:#}");
                }
            }
            forge_core::log_err!("let {} carry on: the GPU is free again", names.join(", "));
            if !names.is_empty() {
                shared.add_notice_as(
                    &format!("GPU: {} carries on", names.join(", ")),
                    "What was using the GPU has stopped.",
                    "arrow_forward",
                    None,
                );
            }
        }
    }
    forge_first(shared, p, wants.as_deref(), &rules, now);
    tidy_expired(&p.apps, now);
}

/// Apps set to "Forge goes first": while Forge's tasks want the GPU, the
/// app finishes the step it is on and waits; it carries on a minute after
/// they stop, and after waiting `forge_first_max_minutes` in one go it
/// gets `turn_minutes` to catch up.
fn forge_first(
    shared: &Shared,
    p: &mut PauseNow,
    wants: Option<&str>,
    rules: &PauseRules,
    now: DateTime<Utc>,
) {
    let heavy = p.pauser.paused.is_some();
    p.turns.retain(|_, until| *until > now);
    match wants {
        Some(_) => p.wants_gone = None,
        None => {
            p.wants_gone.get_or_insert(now);
        }
    }
    let gone = p
        .wants_gone
        .is_some_and(|g| (now - g).num_seconds() >= WANTS_GONE_SECS);
    let every = (rules.hold_minutes.max(4) * 60 / 4) as i64;
    let max = rules.forge_first_max_minutes.max(5) as i64 * 60;
    let mut ended: Vec<(Hold, bool)> = Vec::new();
    for a in &p.apps {
        let key = a.app.key();
        let wanted = a.app.on && a.app.first == First::Forge && a.found && a.state.is_some();
        let theirs = a
            .pause
            .as_ref()
            .is_some_and(|f| !f.is_forges() && !f.expired(now));
        let held = p.holds.get(&key).cloned();
        let given = p.turns.contains_key(&key);
        match (held, wants) {
            (Some(h), _)
                if !wanted || theirs || gone || given || (now - h.since).num_seconds() >= max =>
            {
                let turn = wanted && !gone && !theirs && !given;
                if !heavy && !theirs {
                    let _ = pause::clear_pause(std::path::Path::new(&a.path));
                }
                if turn {
                    let until = now + chrono::Duration::minutes(rules.turn_minutes.max(5) as i64);
                    p.turns.insert(key.clone(), until);
                }
                p.holds.remove(&key);
                ended.push((h, turn));
            }
            (Some(mut h), _) => {
                if !heavy && (now - h.written).num_seconds() >= every {
                    if let Err(e) =
                        pause::write_hold(std::path::Path::new(&a.path), &h.why, now, rules)
                    {
                        forge_core::log_err!("could not hold {}: {e:#}", a.app.name);
                    }
                    h.written = now;
                }
                p.holds.insert(key, h);
            }
            (None, Some(w)) if wanted && !theirs && !p.turns.contains_key(&key) => {
                let why = format!("{HOLD_WHY} ({w})");
                if !heavy {
                    if let Err(e) =
                        pause::write_hold(std::path::Path::new(&a.path), &why, now, rules)
                    {
                        forge_core::log_err!("could not hold {}: {e:#}", a.app.name);
                        continue;
                    }
                }
                forge_core::log_err!("{} waits for Forge: {why}", a.app.name);
                p.holds.insert(
                    key,
                    Hold {
                        name: a.app.name.trim().to_string(),
                        since: now,
                        why,
                        written: now,
                    },
                );
            }
            _ => {}
        }
    }
    for (h, turn) in ended {
        let span = PauseSpan {
            from: h.since,
            to: now,
            why: h.why.clone(),
            apps: vec![h.name.clone()],
            kind: "forge".into(),
        };
        if let Err(e) = shared.store().and_then(|s| pause::keep(&s, span)) {
            forge_core::log_err!("could not keep the hold: {e:#}");
        }
        if turn {
            forge_core::log_err!("{} gets its turn after waiting for Forge", h.name);
            shared.add_notice_as(
                &format!("GPU: {}'s turn", h.name),
                &format!(
                    "It waited {} minutes for Forge's tasks, so it gets {} minutes now. Forge steps aside while it works.",
                    (now - h.since).num_minutes(),
                    rules.turn_minutes
                ),
                "swap_horiz",
                None,
            );
        } else {
            forge_core::log_err!("{} carries on: Forge's tasks are done with the GPU", h.name);
        }
    }
}

/// Write the pause file of every app that is on and whose folder is
/// there, unless someone else has paused it. Returns their names.
fn write_all(
    apps: &[AppNow],
    why: &str,
    now: DateTime<Utc>,
    rules: &forge_core::ai_use::pause::PauseRules,
) -> Vec<String> {
    let mut names = Vec::new();
    for a in apps.iter().filter(|a| a.app.on && a.found) {
        if a.pause
            .as_ref()
            .is_some_and(|f| !f.is_forges() && !f.expired(now))
        {
            continue;
        }
        match pause::write_pause(std::path::Path::new(&a.path), why, now, rules) {
            Ok(()) => names.push(a.app.name.trim().to_string()),
            Err(e) => forge_core::log_err!("could not pause {}: {e:#}", a.app.name),
        }
    }
    names
}

/// After a restart: carry on a pause Forge wrote before that hasn't run
/// out (so the app doesn't start and stop again), and remove ones that
/// have.
fn adopt_or_tidy(p: &mut PauseNow, now: DateTime<Utc>) {
    let mut adopted: Option<(String, DateTime<Utc>)> = None;
    let mut names = Vec::new();
    for a in &p.apps {
        let Some(f) = a.pause.as_ref().filter(|f| f.is_forges()) else {
            continue;
        };
        let hold = f.reason.as_deref().is_some_and(|r| r.starts_with(HOLD_WHY));
        if f.expired(now) || !a.app.on || hold {
            let _ = pause::clear_pause(std::path::Path::new(&a.path));
            continue;
        }
        names.push(a.app.name.trim().to_string());
        if adopted.is_none() {
            adopted = Some((
                f.reason.clone().unwrap_or_else(|| "heavy GPU use".into()),
                f.since.unwrap_or(now),
            ));
        }
    }
    if let Some((why, since)) = adopted {
        p.pauser.adopt(why.clone(), since, now);
        p.open = Some((why, since));
        p.paused_apps = names;
    }
}

/// A pause file of Forge's whose end time has passed: the app already
/// carries on, so take the file away as the app asks.
fn tidy_expired(apps: &[AppNow], now: DateTime<Utc>) {
    for a in apps {
        let expired = a
            .pause
            .as_ref()
            .is_some_and(|f| f.is_forges() && f.expired(now))
            || a.state.as_ref().is_some_and(|s| s.pause_file_expired)
                && a.pause.as_ref().is_some_and(PauseFile::is_forges);
        if expired {
            let _ = pause::clear_pause(std::path::Path::new(&a.path));
        }
    }
}
