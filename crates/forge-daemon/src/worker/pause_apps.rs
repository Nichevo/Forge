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
    /// Model work apps report in their gpu-state.json that Ollama doesn't
    /// see (Whisper inside the app), going on now, by key.
    pub own_runs: HashMap<String, forge_core::ai_use::AiRun>,
    /// Your order (app keys and Forge's tasks, first first), read again
    /// with the list.
    pub order: Vec<String>,
    /// Since when each app has been at work next to one higher in your
    /// order, by key.
    pub clash_since: HashMap<String, DateTime<Utc>>,
    /// The apps are paused because you paused everything.
    pub for_all: bool,
    /// Apps paused for a block-out time now, by key.
    pub blocked: HashMap<String, Hold>,
}

/// An app waiting for Forge's tasks, or for an app higher in your order.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Hold {
    pub name: String,
    pub since: DateTime<Utc>,
    pub why: String,
    /// The app it waits for (its name), or none for Forge's tasks.
    pub behind: Option<String>,
    #[serde(skip)]
    pub written: DateTime<Utc>,
    /// The app it waits for stopped working at.
    #[serde(skip)]
    pub ahead_idle: Option<DateTime<Utc>>,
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
/// The app a held app waits for must have stopped this long too.
const AHEAD_GONE_SECS: i64 = 60;
/// The end of the reason Forge gives an app it holds for a higher one.
pub(crate) const ORDER_WHY: &str = "(your order under This PC › GPU sharing)";

impl PauseNow {
    /// An app Forge looks after that says it is at work now (and isn't
    /// waiting for Forge): its name, and what it runs.
    pub fn busy_app(&self) -> Option<(String, String)> {
        self.apps
            .iter()
            .filter(|a| a.running && !self.holds.contains_key(&a.app.key()))
            .find_map(|a| {
                let s = a.state.as_ref().filter(|s| s.busy)?;
                let models = s.models_now();
                let m = (!models.is_empty()).then(|| models.join(" and "));
                let what = match (&m, s.engine.as_ref().or(s.provider.as_ref())) {
                    (Some(m), Some(e)) => format!(" with {m} ({e})"),
                    (Some(m), None) => format!(" with {m}"),
                    (None, Some(e)) => format!(" ({e})"),
                    (None, None) => String::new(),
                };
                Some((a.app.name.trim().to_string(), what))
            })
    }

    /// Every app Forge looks after that says it is at work now (and isn't
    /// waiting for Forge): key, name and what it runs.
    pub fn busy_apps(&self) -> Vec<(String, String, String)> {
        self.apps
            .iter()
            .filter(|a| a.running && !self.holds.contains_key(&a.app.key()))
            .filter_map(|a| {
                let s = a.state.as_ref().filter(|s| s.busy)?;
                let models = s.models_now();
                let m = (!models.is_empty()).then(|| models.join(" and "));
                let what = match (&m, s.engine.as_ref().or(s.provider.as_ref())) {
                    (Some(m), _) => format!("at work with {m}"),
                    (None, Some(e)) => format!("at work ({e})"),
                    (None, None) => "at work".to_string(),
                };
                Some((a.app.key(), a.app.name.trim().to_string(), what))
            })
            .collect()
    }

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

/// The store setting with the folders of apps you removed: Forge doesn't
/// add them again by itself.
pub(crate) const PAUSE_APPS_REMOVED_KEY: &str = "ai_use_pause_apps_removed";

/// Where apps that can be paused keep their folder.
pub(crate) fn apps_root(shared: &Shared) -> Option<std::path::PathBuf> {
    shared.apps_root.locked().clone()
}

/// The folders of apps you removed, in lower case.
pub(crate) fn removed_apps(shared: &Shared) -> Vec<String> {
    shared
        .store()
        .ok()
        .and_then(|s| s.get_setting(PAUSE_APPS_REMOVED_KEY).ok().flatten())
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// Look after every app on this PC that can be paused (a folder in
/// `%LOCALAPPDATA%` with a gpu-state.json) without being asked: added as
/// "App goes first", so it is paused for games and renders and Forge
/// steps aside while it works. Apps you removed stay removed.
fn adopt_found(shared: &Shared) {
    let Some(root) = apps_root(shared) else {
        return;
    };
    let found = pause::find_apps(&root);
    if found.is_empty() {
        return;
    }
    let known = pause_apps(shared);
    let removed = removed_apps(shared);
    let mut list = window_pause_apps(shared);
    let mut added = Vec::new();
    for (name, path, state) in found {
        if state.is_none() {
            continue;
        }
        let folder = path.display().to_string();
        let here = folder.to_ascii_lowercase();
        if removed.iter().any(|r| *r == folder.to_ascii_lowercase())
            || known.iter().any(|(a, _)| {
                pause::same_app(&a.name, &name)
                    || a.path().display().to_string().to_ascii_lowercase() == here
            })
        {
            continue;
        }
        list.push(PausableApp {
            name: name.clone(),
            folder,
            on: true,
            first: First::App,
        });
        added.push(name);
    }
    if added.is_empty() {
        return;
    }
    let saved = shared
        .store()
        .and_then(|s| s.set_setting(PAUSE_APPS_KEY, &serde_json::json!(list)));
    if let Err(e) = saved {
        forge_core::log_err!("could not add {}: {e:#}", added.join(", "));
        return;
    }
    forge_core::log_err!(
        "looking after {}: found its gpu-state.json",
        added.join(", ")
    );
    shared.add_notice_as(
        &format!("GPU: Forge now looks after {}", added.join(", ")),
        "Found on this PC by its gpu-state.json. It is paused during games and renders, and Forge's tasks step aside while it works. Change who goes first under This PC › GPU sharing.",
        "swap_horiz",
        None,
    );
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
        adopt_found(shared);
        let list = pause_apps(shared);
        p.apps = list.iter().map(|(a, w)| look(a, *w, now)).collect();
        let stored = shared
            .store()
            .map(|s| pause::load_order(&s))
            .unwrap_or_default();
        let apps: Vec<PausableApp> = list.into_iter().map(|(a, _)| a).collect();
        p.order = pause::effective_order(&apps, &stored);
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
    // A slowdown you felt that the apps were part of: pause them now.
    let slow = any_on
        .then(|| crate::worker::slow_pause(shared, now))
        .flatten();
    if slow.is_some() {
        p.pauser.hurry(now, &rules);
    }
    let heavy = heavy.or(slow);
    // You paused everything: every app waits at once, with no time limit
    // (the pause file is renewed while it lasts), and carries on as soon
    // as it ends rather than five minutes after.
    let all = any_on
        .then(|| crate::pause_all_api::active_at(shared, now))
        .flatten()
        .map(|a| a.why());
    if all.is_some() {
        p.pauser.hurry(now, &rules);
    }
    let all_ended = p.for_all && all.is_none();
    p.for_all = all.is_some();
    let heavy = all.or(heavy);
    if all_ended && heavy.is_none() {
        p.pauser.clear_since =
            Some(now - chrono::Duration::seconds(rules.resume_after_secs as i64 + 1));
    }
    p.heavy = heavy.clone();
    blockouts(shared, p, &rules, now);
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
            let names = write_all(&p.apps, &p.blocked, &why, now, &rules);
            forge_core::log_err!("paused {} for the GPU: {why}", names.join(", "));
            if !names.is_empty() {
                let when = if p.for_all {
                    "Forge lets it carry on when the pause ends.".to_string()
                } else {
                    format!(
                        "Forge lets it carry on once that has stopped for {} minutes.",
                        rules.resume_after_secs / 60
                    )
                };
                shared.add_notice_as(
                    &format!("GPU: paused {}", names.join(", ")),
                    &format!("Because {why}. {when}"),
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
            let names = write_all(&p.apps, &p.blocked, &why, now, &rules);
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
                if let Some(h) = p.blocked.get_mut(&a.app.key()) {
                    // Still in a block-out: write that again.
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
                    if all_ended {
                        "Your pause of everything has ended."
                    } else {
                        "What was using the GPU has stopped."
                    },
                    "arrow_forward",
                    None,
                );
            }
        }
    }
    forge_first(shared, p, wants.as_deref(), &rules, now);
    app_priority(shared, p, &rules, now);
    // A hold that ended or a pause that resumed may have taken a
    // block-out's file away: put it back now, not minutes later.
    blockouts(shared, p, &rules, now);
    keep_own_runs(shared, p, r, now);
    tidy_expired(&p.apps, now);
}

/// A run is kept in pieces of at most this long, so a long one shows in
/// AI use while it goes on.
const OWN_RUN_PIECE_SECS: i64 = 600;

/// Count the model work an app says it is doing in its gpu-state.json
/// when Ollama can't see it (PodcastPlayer's Whisper runs inside the app):
/// kept as AI use runs under the app's name, with the GPU's power.
fn keep_own_runs(shared: &Shared, p: &mut PauseNow, r: &Reading, now: DateTime<Utc>) {
    let watts: f64 = r.gpus.iter().filter_map(|g| g.power_w).sum();
    let mut done = Vec::new();
    let mut busy_keys = Vec::new();
    for a in &p.apps {
        let Some(s) = a.state.as_ref().filter(|s| a.running && s.busy) else {
            continue;
        };
        let engine = s
            .engine
            .clone()
            .or_else(|| s.provider.clone())
            .unwrap_or_default();
        // Ollama's calls are seen through Ollama already.
        if engine.is_empty() || engine.eq_ignore_ascii_case("ollama") {
            continue;
        }
        let key = a.app.key();
        busy_keys.push(key.clone());
        let model = s.model.clone().unwrap_or_default();
        let run = p
            .own_runs
            .entry(key.clone())
            .or_insert_with(|| forge_core::ai_use::AiRun {
                app: format!("app:{}", a.app.name.trim()),
                model: model.clone(),
                source: engine.clone(),
                started_at: now,
                ended_at: now,
                requests: 1,
                what: format!("{engine} in {}", a.app.name.trim()),
                outcome: "running".into(),
                ..Default::default()
            });
        let step = (now - run.ended_at).num_milliseconds().clamp(0, 10_000) as f64 / 1000.0;
        run.energy_wh += watts * step / 3600.0;
        run.ended_at = now;
        if !model.is_empty() && !run.model.split(", ").any(|m| m == model) {
            run.model = format!("{}, {model}", run.model)
                .trim_start_matches(", ")
                .into();
        }
        if (now - run.started_at).num_seconds() >= OWN_RUN_PIECE_SECS {
            done.push(key);
        }
    }
    for key in p.own_runs.keys() {
        if !busy_keys.contains(key) {
            done.push(key.clone());
        }
    }
    for key in done {
        let Some(mut run) = p.own_runs.remove(&key) else {
            continue;
        };
        if run.seconds() < 5 {
            continue;
        }
        run.outcome = "done".into();
        run.ext_key = Some(format!("{}@{}", run.app, run.started_at.timestamp()));
        if let Err(e) = shared.store().and_then(|s| s.add_ai_run(&run)) {
            forge_core::log_err!("could not keep {}'s model work: {e:#}", run.app);
        }
    }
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
        // An app that ignores pause files, or is blocked out, isn't held.
        let wanted = a.app.on
            && pause::first_in(&p.order, &key) == First::Forge
            && a.found
            && a.state.as_ref().is_some_and(|s| !s.pause_ignored)
            && !p.blocked.contains_key(&key);
        let theirs = a
            .pause
            .as_ref()
            .is_some_and(|f| !f.is_forges() && !f.expired(now));
        let held = p.holds.get(&key).cloned();
        if held.as_ref().is_some_and(|h| h.behind.is_some()) {
            // Waiting for another app: see app_priority.
            continue;
        }
        let given = p.turns.contains_key(&key);
        match (held, wants) {
            (Some(h), _)
                if !wanted || theirs || gone || given || (now - h.since).num_seconds() >= max =>
            {
                let turn = wanted && !gone && !theirs && !given;
                if !heavy && !theirs && !p.blocked.contains_key(&key) {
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
                        behind: None,
                        written: now,
                        ahead_idle: None,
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

/// Apps against each other, by your order: when two apps Forge looks
/// after are both at work for `clash_secs`, the one lower down finishes
/// the step it is on and waits. It carries on a minute after the higher
/// one stops, and after waiting `forge_first_max_minutes` in one go it
/// gets `turn_minutes` with nobody holding it.
fn app_priority(shared: &Shared, p: &mut PauseNow, rules: &PauseRules, now: DateTime<Utc>) {
    let heavy = p.pauser.paused.is_some();
    let every = (rules.hold_minutes.max(4) * 60 / 4) as i64;
    let max = rules.forge_first_max_minutes.max(5) as i64 * 60;
    let theirs = |a: &AppNow| {
        a.pause
            .as_ref()
            .is_some_and(|f| !f.is_forges() && !f.expired(now))
    };
    // At work now and not waiting for anyone.
    let busy: Vec<String> = p
        .apps
        .iter()
        .filter(|a| {
            a.app.on
                && a.found
                && a.running
                && a.state.as_ref().is_some_and(|s| s.busy)
                && !theirs(a)
                && !p.holds.contains_key(&a.app.key())
                && !p.blocked.contains_key(&a.app.key())
        })
        .map(|a| a.app.key())
        .collect();
    // Apps on their turn come first.
    fn rank(p: &PauseNow, k: &str) -> i64 {
        if p.turns.contains_key(k) {
            -1
        } else {
            pause::rank_in(&p.order, k) as i64
        }
    }
    let name_of = |k: &str| {
        p.apps
            .iter()
            .find(|a| a.app.key() == k)
            .map(|a| a.app.name.trim().to_string())
            .unwrap_or_else(|| k.to_string())
    };
    // Holds that end or carry on.
    let mut ended: Vec<(Hold, bool)> = Vec::new();
    for a in &p.apps {
        let key = a.app.key();
        let Some(mut h) = p.holds.get(&key).cloned() else {
            continue;
        };
        let Some(ahead) = h.behind.clone() else {
            continue;
        };
        let ahead_key = ahead.trim().to_ascii_lowercase();
        if busy.contains(&ahead_key) {
            h.ahead_idle = None;
        } else {
            h.ahead_idle.get_or_insert(now);
        }
        let ahead_gone = h
            .ahead_idle
            .is_some_and(|t| (now - t).num_seconds() >= AHEAD_GONE_SECS);
        let wanted = a.app.on
            && a.found
            && a.state.as_ref().is_some_and(|s| !s.pause_ignored)
            && !p.blocked.contains_key(&key);
        let given = p.turns.contains_key(&key);
        let moved = rank(p, &ahead_key) >= rank(p, &key);
        let long = (now - h.since).num_seconds() >= max;
        if !wanted || theirs(a) || ahead_gone || given || moved || long {
            let turn = long && wanted && !theirs(a) && !given && !ahead_gone && !moved;
            if !heavy && !theirs(a) && !p.blocked.contains_key(&key) {
                let _ = pause::clear_pause(std::path::Path::new(&a.path));
            }
            if turn {
                let until = now + chrono::Duration::minutes(rules.turn_minutes.max(5) as i64);
                p.turns.insert(key.clone(), until);
            }
            p.holds.remove(&key);
            ended.push((h, turn));
            continue;
        }
        if !heavy && (now - h.written).num_seconds() >= every {
            if let Err(e) = pause::write_hold(std::path::Path::new(&a.path), &h.why, now, rules) {
                forge_core::log_err!("could not hold {}: {e:#}", a.app.name);
            }
            h.written = now;
        }
        p.holds.insert(key, h);
    }
    // New clashes: a busy app with a busier, higher one.
    let mut clashing = Vec::new();
    if !heavy {
        for k in &busy {
            if p.turns.contains_key(k) || p.holds.contains_key(k) {
                continue;
            }
            let Some(top) = busy
                .iter()
                .filter(|o| *o != k && !p.holds.contains_key(*o) && rank(p, o) < rank(p, k))
                .min_by_key(|o| rank(p, o))
                .cloned()
            else {
                continue;
            };
            clashing.push(k.clone());
            let since = *p.clash_since.entry(k.clone()).or_insert(now);
            if (now - since).num_seconds() < rules.clash_secs as i64 {
                continue;
            }
            let Some(a) = p
                .apps
                .iter()
                .find(|a| a.app.key() == *k)
                .filter(|a| !a.state.as_ref().is_some_and(|s| s.pause_ignored))
            else {
                continue;
            };
            let higher = name_of(&top);
            let why = format!("{higher} goes first {ORDER_WHY}");
            if let Err(e) = pause::write_hold(std::path::Path::new(&a.path), &why, now, rules) {
                forge_core::log_err!("could not hold {}: {e:#}", a.app.name);
                continue;
            }
            forge_core::log_err!("{} waits for {higher}: both were at work", a.app.name);
            p.holds.insert(
                k.clone(),
                Hold {
                    name: a.app.name.trim().to_string(),
                    since: now,
                    why,
                    behind: Some(higher),
                    written: now,
                    ahead_idle: None,
                },
            );
        }
    }
    p.clash_since.retain(|k, _| clashing.contains(k));
    for (h, turn) in ended {
        let ahead = h.behind.clone().unwrap_or_default();
        let span = PauseSpan {
            from: h.since,
            to: now,
            why: h.why.clone(),
            apps: vec![h.name.clone()],
            kind: "app".into(),
        };
        if let Err(e) = shared.store().and_then(|s| pause::keep(&s, span)) {
            forge_core::log_err!("could not keep the hold: {e:#}");
        }
        if turn {
            forge_core::log_err!("{} gets its turn after waiting for {ahead}", h.name);
            shared.add_notice_as(
                &format!("GPU: {}'s turn", h.name),
                &format!(
                    "It waited {} minutes for {ahead}, so it gets {} minutes now with nobody holding it.",
                    (now - h.since).num_minutes(),
                    rules.turn_minutes
                ),
                "swap_horiz",
                None,
            );
        } else {
            forge_core::log_err!("{} carries on: {ahead} is done with the GPU", h.name);
        }
    }
}

/// Write the pause file of every app that is on and whose folder is
/// there, unless someone else has paused it. Returns their names.
fn write_all(
    apps: &[AppNow],
    blocked: &HashMap<String, Hold>,
    why: &str,
    now: DateTime<Utc>,
    rules: &forge_core::ai_use::pause::PauseRules,
) -> Vec<String> {
    let mut names = Vec::new();
    // An app in a block-out keeps that pause and its reason.
    for a in apps
        .iter()
        .filter(|a| a.app.on && a.found && !blocked.contains_key(&a.app.key()))
    {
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
        let hold = f.reason.as_deref().is_some_and(|r| {
            r.starts_with(HOLD_WHY)
                || r.ends_with(ORDER_WHY)
                || r.ends_with(forge_core::ai_use::blockout::WHY_END)
        });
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

/// Block-out times: every app in one that is on now is paused (as for a
/// game: its call stops and its models are unloaded), whatever else is
/// going on, and carries on when it ends. The pause file is renewed every
/// few minutes, so if Forge stops the app carries on by itself.
fn blockouts(shared: &Shared, p: &mut PauseNow, rules: &PauseRules, now: DateTime<Utc>) {
    let list = crate::blockout_api::list(shared);
    let local = crate::blockout_api::local(now);
    let every = (rules.hold_minutes.max(4) * 60 / 4) as i64;
    let mut ended = Vec::new();
    for a in &p.apps {
        let key = a.app.key();
        let path = std::path::Path::new(&a.path);
        let theirs = a
            .pause
            .as_ref()
            .is_some_and(|f| !f.is_forges() && !f.expired(now));
        let why = forge_core::ai_use::blockout::app_why(&list, &key, local)
            .filter(|_| a.found && !theirs);
        match (why, p.blocked.get(&key).cloned()) {
            (Some(why), held) => {
                let fresh = held
                    .as_ref()
                    .is_some_and(|h| h.why == why && (now - h.written).num_seconds() < every);
                // Its file as Forge last wrote it, unless a hold or the
                // end of a pause took it away.
                let there = a
                    .pause
                    .as_ref()
                    .is_some_and(|f| f.is_forges() && f.reason.as_deref() == Some(why.as_str()));
                if fresh && there {
                    continue;
                }
                if let Err(e) = pause::write_pause(path, &why, now, rules) {
                    forge_core::log_err!("could not pause {} for a block-out: {e:#}", a.app.name);
                    continue;
                }
                p.holds.remove(&key);
                let since = held.as_ref().map_or(now, |h| h.since);
                if held.is_none() {
                    forge_core::log_err!("paused {}: {why}", a.app.name);
                    shared.add_notice_as(
                        &format!("GPU: paused {}", a.app.name.trim()),
                        &format!("For your {why}. It carries on when that ends."),
                        "event_busy",
                        None,
                    );
                }
                p.blocked.insert(
                    key,
                    Hold {
                        name: a.app.name.trim().to_string(),
                        since,
                        why,
                        behind: None,
                        written: now,
                        ahead_idle: None,
                    },
                );
            }
            (None, Some(h)) => {
                // A game or your pause of everything still keeps it paused.
                if p.pauser.paused.is_none() && !theirs {
                    let _ = pause::clear_pause(path);
                }
                p.blocked.remove(&key);
                ended.push(h);
            }
            (None, None) => {}
        }
    }
    // Apps no longer looked after.
    let keys: Vec<String> = p.apps.iter().map(|a| a.app.key()).collect();
    p.blocked.retain(|k, _| keys.contains(k));
    for h in ended {
        forge_core::log_err!("{} carries on: its block-out ended", h.name);
        let span = PauseSpan {
            from: h.since,
            to: now,
            why: h.why.clone(),
            apps: vec![h.name.clone()],
            kind: "blockout".into(),
        };
        if let Err(e) = shared.store().and_then(|s| pause::keep(&s, span)) {
            forge_core::log_err!("could not keep the block-out: {e:#}");
        }
        shared.add_notice_as(
            &format!("GPU: {} carries on", h.name),
            "Its block-out time has ended.",
            "arrow_forward",
            None,
        );
    }
}
