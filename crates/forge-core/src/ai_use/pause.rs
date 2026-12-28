//! Pausing other apps' AI work while you need the GPU.
//!
//! An app that runs local models on a timer (a helper that checks every
//! hour, say) can agree to step aside on request. It does so through two
//! small files in a folder of its own:
//!
//! - `gpu-pause.json`: Forge writes it to pause the app and deletes it to
//!   let the app carry on. `{ "by": "Forge", "reason": "…", "until":
//!   "<ISO time>", "now": true, "unload": true }`. `until` makes the pause
//!   end by itself, so a pause Forge leaves behind (a crash, the PC turned
//!   off) never lasts long: Forge writes a short `until` and pushes it on
//!   while the pause still holds.
//! - `gpu-state.json`: the app writes it, Forge reads it. Whether the app
//!   is busy, on which model, whether it is paused and by whom, and `ts`,
//!   when it was written (older than about 2 minutes: the app isn't
//!   running).
//!
//! Forge only pauses an app for real, lasting use of the GPU by something
//! that isn't a model: a game or a render holding gigabytes of VRAM for
//! minutes, a program on your step-aside list, InvokeAI making a batch of
//! images. Not for a moment's spike, not for a full-screen video, and not
//! for the app's own model calls (or Forge's, or another app's through
//! Ollama). The pause starts once the use has kept up for a couple of
//! minutes and ends once it has been gone for five, so one evening's game
//! means one pause, not dozens.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::resources::{fmt_mb, LimitsConfig, Reading};

/// The file Forge writes to pause an app.
pub const PAUSE_FILE: &str = "gpu-pause.json";
/// The file the app writes about itself.
pub const STATE_FILE: &str = "gpu-state.json";
/// The name Forge signs its pauses with. A pause file signed by anyone
/// else is theirs, and Forge never removes it.
pub const BY: &str = "Forge";

/// An app Forge may pause, from `[[ai_use.pause_apps]]` in forge.toml or
/// added in the window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PausableApp {
    /// What to call the app.
    pub name: String,
    /// The folder with its `gpu-pause.json` and `gpu-state.json`.
    /// `%VAR%`, `$VAR` and `~` are filled in.
    pub folder: String,
    /// Pause it while the GPU is in heavy use. Off keeps it listed (and
    /// its state shown) without Forge ever pausing it.
    pub on: bool,
    /// Who goes first when the app and Forge's tasks both want the GPU.
    pub first: First,
}

/// Who goes first when an app and Forge's tasks both want the GPU. You
/// (a game, a render) always come before both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum First {
    /// The app: Forge steps aside while it works (as before).
    #[default]
    App,
    /// Forge: while Forge's tasks run, the app finishes the step it is on
    /// and then waits, though never longer than
    /// [`PauseRules::forge_first_max_minutes`] in one go.
    Forge,
}

impl Default for PausableApp {
    fn default() -> Self {
        Self {
            name: String::new(),
            folder: String::new(),
            on: true,
            first: First::App,
        }
    }
}

impl PausableApp {
    pub fn key(&self) -> String {
        self.name.trim().to_ascii_lowercase()
    }

    pub fn path(&self) -> PathBuf {
        super::applog::expand(&self.folder)
    }
}

/// When Forge pauses apps: `[ai_use.pause]` in forge.toml.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PauseRules {
    /// Heavy use must keep up this long before Forge pauses an app.
    pub after_secs: u64,
    /// And be gone this long before Forge lets it carry on.
    pub resume_after_secs: u64,
    /// Programs that aren't models must hold at least this much VRAM for
    /// a busy GPU to count: a render does, a browser or the desktop
    /// doesn't.
    pub min_other_vram_mb: u64,
    /// With a full-screen app (a game), this much is enough: the desktop
    /// alone holds 2 to 3 GB, a game 4 GB and up.
    pub min_fullscreen_vram_mb: u64,
    /// With no model at work, the GPU busier than this counts as heavy
    /// use (when those programs also hold `min_other_vram_mb`).
    pub min_gpu_percent: u32,
    /// Each pause file ends by itself this many minutes after Forge last
    /// wrote it; Forge pushes it on every few minutes while the pause
    /// holds. If Forge stops, the app carries on by itself.
    pub hold_minutes: u64,
    /// Stop a model call the app is in the middle of (true), or let it
    /// finish first (false).
    pub stop_now: bool,
    /// Ask the app to unload its models so their VRAM is free.
    pub unload: bool,
    /// An app asked to wait (for Forge's tasks or for an app higher in
    /// your order) waits at most this long in one go...
    pub forge_first_max_minutes: u64,
    /// ...then gets this long to catch up, with Forge stepping aside for
    /// it, before Forge may hold it again.
    pub turn_minutes: u64,
    /// Two apps Forge looks after must both be at work this long before
    /// the one lower in your order is asked to wait.
    pub clash_secs: u64,
}

impl Default for PauseRules {
    fn default() -> Self {
        Self {
            after_secs: 120,
            resume_after_secs: 300,
            min_other_vram_mb: 6144,
            min_fullscreen_vram_mb: 4096,
            min_gpu_percent: 40,
            hold_minutes: 20,
            stop_now: true,
            unload: true,
            forge_first_max_minutes: 120,
            turn_minutes: 30,
            clash_secs: 30,
        }
    }
}

/// What else is going on, besides the reading itself.
#[derive(Debug, Clone, Default)]
pub struct Context {
    /// A model is at work through Ollama or in Forge right now (Forge's
    /// tasks, the app itself, Open WebUI…): a busy GPU may be that, so
    /// it isn't counted by itself.
    pub model_work: bool,
    /// InvokeAI has an image in progress.
    pub making_images: bool,
}

/// Why apps should be paused now: lasting, heavy GPU use by something
/// that isn't a model. `None` when nothing is.
pub fn heavy_use(
    r: &Reading,
    limits: &LimitsConfig,
    rules: &PauseRules,
    cx: &Context,
) -> Option<String> {
    let o = &r.others;
    let here = o
        .idle_secs
        .is_none_or(|s| s < limits.away_minutes.max(1) * 60);
    let util = r.gpus.iter().filter_map(|g| g.util_percent).max();
    let vram = o.vram_mb.unwrap_or(0);
    let about = if o.vram_estimated { "about " } else { "" };
    if let Some(name) = o.listed.first() {
        if here || util.is_some_and(|u| u >= rules.min_gpu_percent) {
            return Some(format!("{name} is running (it is on your step-aside list)"));
        }
    }
    if cx.making_images {
        return Some("InvokeAI is making images".into());
    }
    if let Some(what) = &o.fullscreen {
        let busy = util.is_some_and(|u| u >= rules.min_gpu_percent);
        if what != "a presentation" && vram >= rules.min_fullscreen_vram_mb && (here || busy) {
            return Some(format!(
                "{what} is running and holds {about}{} of VRAM",
                fmt_mb(vram)
            ));
        }
    }
    if !cx.model_work && vram >= rules.min_other_vram_mb {
        if let Some(u) = util.filter(|u| *u >= rules.min_gpu_percent) {
            return Some(format!(
                "other programs keep the GPU {u}% busy and hold {about}{} of VRAM",
                fmt_mb(vram)
            ));
        }
    }
    None
}

/// What to do with the pause files after a reading.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Nothing changes.
    Stay,
    /// Pause the apps, for this reason.
    Pause(String),
    /// Still paused: push the end time on.
    Extend,
    /// Let them carry on.
    Resume,
}

/// Follows heavy use over time and decides when to pause and resume, so
/// a short spike never pauses anything and a short dip never resumes.
#[derive(Debug, Clone, Default)]
pub struct Pauser {
    /// Heavy use first seen (in the current stretch).
    pub seen_since: Option<DateTime<Utc>>,
    /// Last reading with heavy use.
    pub last_seen: Option<DateTime<Utc>>,
    /// Heavy use gone since.
    pub clear_since: Option<DateTime<Utc>>,
    /// The pause in force, with its reason and when it started.
    pub paused: Option<(String, DateTime<Utc>)>,
    /// When Forge last wrote the pause files.
    pub written: Option<DateTime<Utc>>,
    /// The reason last seen, for a stretch that ends too soon.
    pub last_why: Option<String>,
    /// A stretch of heavy use that ended before it paused anything: what
    /// it was and how long it lasted. The caller takes it.
    pub missed: Option<(String, DateTime<Utc>, i64)>,
}

/// A gap in heavy use shorter than this (a loading screen, a menu) keeps
/// the stretch going.
const GAP_SECS: i64 = 20;
/// Heavy use shorter than this isn't kept as a near miss: a moment.
const MISS_SECS: i64 = 20;

impl Pauser {
    pub fn step(&mut self, now: DateTime<Utc>, why: Option<&str>, rules: &PauseRules) -> Step {
        match why {
            Some(w) => {
                self.clear_since = None;
                if self
                    .last_seen
                    .is_none_or(|l| (now - l).num_seconds() > GAP_SECS)
                {
                    self.note_missed();
                    self.seen_since = Some(now);
                }
                self.last_seen = Some(now);
                self.last_why = Some(w.to_string());
                if self.paused.is_some() {
                    return self.extend(now, rules);
                }
                let since = self.seen_since.unwrap_or(now);
                if (now - since).num_seconds() >= rules.after_secs as i64 {
                    self.paused = Some((w.to_string(), now));
                    self.written = Some(now);
                    return Step::Pause(w.to_string());
                }
                Step::Stay
            }
            None => {
                if self
                    .last_seen
                    .is_some_and(|l| (now - l).num_seconds() > GAP_SECS)
                {
                    self.note_missed();
                    self.seen_since = None;
                }
                if self.paused.is_none() {
                    return Step::Stay;
                }
                let clear = *self.clear_since.get_or_insert(now);
                if (now - clear).num_seconds() >= rules.resume_after_secs as i64 {
                    self.paused = None;
                    self.written = None;
                    self.clear_since = None;
                    return Step::Resume;
                }
                self.extend(now, rules)
            }
        }
    }

    /// The stretch just ended: if it never paused anything and lasted at
    /// least [`MISS_SECS`], keep it as a near miss.
    fn note_missed(&mut self) {
        if let (None, Some(from), Some(to)) = (&self.paused, self.seen_since, self.last_seen) {
            let secs = (to - from).num_seconds();
            if secs >= MISS_SECS {
                let why = self.last_why.clone().unwrap_or_default();
                self.missed = Some((why, from, secs));
            }
        }
        self.seen_since = None;
    }

    /// Push the pause's end on once a quarter of it has gone by.
    fn extend(&mut self, now: DateTime<Utc>, rules: &PauseRules) -> Step {
        let every = (rules.hold_minutes.max(4) * 60 / 4) as i64;
        if self
            .written
            .is_none_or(|w| (now - w).num_seconds() >= every)
        {
            self.written = Some(now);
            return Step::Extend;
        }
        Step::Stay
    }

    /// Pause at the next step rather than wait for heavy use to keep up:
    /// for a slowdown you already felt.
    pub fn hurry(&mut self, now: DateTime<Utc>, rules: &PauseRules) {
        if self.paused.is_none() {
            self.seen_since = Some(now - Duration::seconds(rules.after_secs as i64 + 1));
            self.last_seen = Some(now);
        }
    }

    /// Carry on a pause Forge wrote before it restarted, rather than let
    /// the app start and stop again.
    pub fn adopt(&mut self, reason: String, since: DateTime<Utc>, now: DateTime<Utc>) {
        self.paused = Some((reason, since));
        self.written = Some(now - Duration::hours(1));
    }
}

/// The pause file's contents.
pub fn pause_body(reason: &str, until: DateTime<Utc>, rules: &PauseRules) -> Value {
    let reason: String = reason.chars().take(200).collect();
    json!({
        "by": BY,
        "reason": reason,
        "until": until.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "now": rules.stop_now,
        "unload": rules.unload,
    })
}

/// Pause an app: write its pause file (through a temporary file, so the
/// app never reads half of one).
pub fn write_pause(
    folder: &Path,
    reason: &str,
    now: DateTime<Utc>,
    rules: &PauseRules,
) -> anyhow::Result<()> {
    let until = now + Duration::minutes(rules.hold_minutes.max(4) as i64);
    write_body(folder, &pause_body(reason, until, rules))
}

/// Pause an app for Forge's own tasks: it finishes the step it is on
/// first (`now: false`), then frees its VRAM.
pub fn write_hold(
    folder: &Path,
    reason: &str,
    now: DateTime<Utc>,
    rules: &PauseRules,
) -> anyhow::Result<()> {
    let until = now + Duration::minutes(rules.hold_minutes.max(4) as i64);
    let mut body = pause_body(reason, until, rules);
    body["now"] = json!(false);
    body["unload"] = json!(true);
    write_body(folder, &body)
}

fn write_body(folder: &Path, body: &Value) -> anyhow::Result<()> {
    let body = serde_json::to_vec_pretty(body)?;
    let tmp = folder.join(format!("{PAUSE_FILE}.forge-tmp"));
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, folder.join(PAUSE_FILE))?;
    Ok(())
}

/// A pause file as it is now.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PauseFile {
    /// Who wrote it; `None` when it doesn't say (or doesn't parse).
    pub by: Option<String>,
    pub reason: Option<String>,
    pub until: Option<DateTime<Utc>>,
    /// The file's last change.
    pub since: Option<DateTime<Utc>>,
}

impl PauseFile {
    pub fn is_forges(&self) -> bool {
        self.by.as_deref() == Some(BY)
    }

    pub fn expired(&self, now: DateTime<Utc>) -> bool {
        self.until.is_some_and(|u| u <= now)
    }
}

/// Read an app's pause file, if there is one.
pub fn read_pause(folder: &Path) -> Option<PauseFile> {
    let path = folder.join(PAUSE_FILE);
    let meta = std::fs::metadata(&path).ok()?;
    let since = meta.modified().ok().map(DateTime::<Utc>::from);
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or(Value::Null);
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    Some(PauseFile {
        by: s("by"),
        reason: s("reason"),
        until: v.get("until").and_then(parse_until),
        since,
    })
}

/// `until` as an ISO time, or epoch seconds or milliseconds.
fn parse_until(v: &Value) -> Option<DateTime<Utc>> {
    if let Some(s) = v.as_str() {
        return DateTime::parse_from_rfc3339(s.trim())
            .ok()
            .map(|t| t.with_timezone(&Utc));
    }
    let n = v.as_f64()?;
    let ms = if n > 1e11 { n } else { n * 1000.0 };
    DateTime::from_timestamp_millis(ms as i64)
}

/// Let an app carry on: remove its pause file, but only one Forge wrote.
/// True when a file was removed.
pub fn clear_pause(folder: &Path) -> anyhow::Result<bool> {
    match read_pause(folder) {
        Some(p) if p.is_forges() => {
            std::fs::remove_file(folder.join(PAUSE_FILE))?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// What the app says about itself in `gpu-state.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AppState {
    pub v: u32,
    pub helper: Option<String>,
    /// The app's name (Newsdesk) or its version (PodcastPlayer).
    pub app: Option<String>,
    pub pid: Option<u32>,
    pub busy: bool,
    pub busy_since: Option<String>,
    pub provider: Option<String>,
    /// What runs: `whisper` or `ollama` (PodcastPlayer).
    pub engine: Option<String>,
    pub model: Option<String>,
    /// Every model it has at work now, when it can run more than one
    /// at once (Worldmodel); `model` is the newest.
    pub models: Vec<String>,
    /// How many model calls it has going now (Worldmodel).
    pub calls: Option<u32>,
    pub paused: bool,
    pub paused_by: Option<String>,
    pub paused_since: Option<String>,
    pub paused_until: Option<String>,
    pub pause_file_expired: bool,
    /// The app's own setting to let other programs pause it is off: a
    /// pause file is there but not obeyed (Worldmodel).
    pub pause_ignored: bool,
    pub ts: Option<String>,
}

impl AppState {
    /// When the app last wrote it.
    pub fn written(&self) -> Option<DateTime<Utc>> {
        self.ts
            .as_deref()
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.with_timezone(&Utc))
    }

    /// The app's version: `helper`, or `app` when that is a version.
    pub fn version(&self) -> Option<String> {
        self.helper.clone().or_else(|| {
            self.app
                .clone()
                .filter(|a| a.chars().next().is_some_and(|c| c.is_ascii_digit()))
        })
    }

    /// The app's own name for itself, when `app` is a name.
    pub fn name(&self) -> Option<String> {
        self.app
            .clone()
            .filter(|a| !a.chars().next().is_some_and(|c| c.is_ascii_digit()))
    }

    /// The models it has at work now: `models`, or `model` when it only
    /// names one.
    pub fn models_now(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .models
            .iter()
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
            .collect();
        if let Some(m) = self
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
        {
            if !out.iter().any(|o| o == m) {
                out.push(m.to_string());
            }
        }
        out
    }

    /// The app is running: it rewrites the file at least once a minute.
    pub fn running(&self, now: DateTime<Utc>) -> bool {
        self.written()
            .is_some_and(|t| (now - t).num_seconds() < 150)
    }
}

/// Read an app's state file; `None` when it isn't there or doesn't parse.
pub fn read_state(folder: &Path) -> Option<AppState> {
    let text = std::fs::read_to_string(folder.join(STATE_FILE)).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// One pause, for the window's history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PauseSpan {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub why: String,
    /// The apps paused.
    pub apps: Vec<String>,
    /// `heavy` (a game, a render: you came first) or `forge` (the app was
    /// set to let Forge's tasks go first).
    #[serde(default = "heavy")]
    pub kind: String,
}

fn heavy() -> String {
    "heavy".into()
}

/// Heavy GPU use that stopped before it paused anything, for the window:
/// so you can see what Forge chose not to act on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NearMiss {
    pub at: DateTime<Utc>,
    pub seconds: i64,
    pub why: String,
}

/// Settings key of the near misses.
pub const MISS_KEY: &str = "app_pause_near_misses";

pub fn load_misses(store: &crate::store::Store) -> Vec<NearMiss> {
    store
        .get_setting(MISS_KEY)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

pub fn keep_miss(store: &crate::store::Store, m: NearMiss) -> anyhow::Result<()> {
    let mut log = load_misses(store);
    log.push(m);
    let over = log.len().saturating_sub(KEEP);
    log.drain(..over);
    store.set_setting(MISS_KEY, &serde_json::to_value(&log)?)
}

/// Settings key of the rules changed in the window (over `[ai_use.pause]`).
pub const RULES_KEY: &str = "gpu_sharing_rules";

/// The rules in force: forge.toml's, with the window's changes on top.
pub fn rules_in_force(store: Option<&crate::store::Store>, config: &PauseRules) -> PauseRules {
    let Some(over) = store.and_then(|s| s.get_setting(RULES_KEY).ok().flatten()) else {
        return config.clone();
    };
    let mut v = serde_json::to_value(config).unwrap_or(Value::Null);
    if let (Some(base), Some(over)) = (v.as_object_mut(), over.as_object()) {
        for (k, x) in over {
            if base.contains_key(k) {
                base.insert(k.clone(), x.clone());
            }
        }
    }
    serde_json::from_value(v).unwrap_or_else(|_| config.clone())
}

/// Settings key of your order: app keys and [`FORGE_KEY`], first first.
pub const ORDER_KEY: &str = "gpu_sharing_order";
/// Forge's tasks in the order.
pub const FORGE_KEY: &str = "forge";

/// Everyone in order, first first: the order you set, with apps it
/// doesn't name yet placed by their own setting (App goes first: just
/// above Forge; Forge goes first: at the end). Apps no longer there are
/// left out.
pub fn effective_order(apps: &[PausableApp], stored: &[String]) -> Vec<String> {
    let keys: Vec<String> = apps.iter().map(PausableApp::key).collect();
    let mut out: Vec<String> = stored
        .iter()
        .filter(|k| *k == FORGE_KEY || keys.contains(k))
        .cloned()
        .collect();
    out.dedup();
    if !out.iter().any(|k| k == FORGE_KEY) {
        out.push(FORGE_KEY.into());
    }
    for a in apps {
        let k = a.key();
        if out.contains(&k) {
            continue;
        }
        if a.first == First::App {
            let at = out.iter().position(|x| x == FORGE_KEY).unwrap_or(out.len());
            out.insert(at, k);
        } else {
            out.push(k);
        }
    }
    out
}

/// Who goes first between an app and Forge, by the order.
pub fn first_in(order: &[String], key: &str) -> First {
    let at = |k: &str| order.iter().position(|x| x == k);
    match (at(key), at(FORGE_KEY)) {
        (Some(a), Some(f)) if a > f => First::Forge,
        _ => First::App,
    }
}

/// Your order as saved (keys, first first); empty when never set.
pub fn load_order(store: &crate::store::Store) -> Vec<String> {
    store
        .get_setting(ORDER_KEY)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

/// Move an app just above Forge's tasks ([`First::App`]) or just below
/// them ([`First::Forge`]), keeping the rest of the order.
pub fn place(order: &mut Vec<String>, key: &str, first: First) {
    order.retain(|k| k != key);
    let f = order
        .iter()
        .position(|k| k == FORGE_KEY)
        .unwrap_or_else(|| {
            order.push(FORGE_KEY.into());
            order.len() - 1
        });
    let at = match first {
        First::App => f,
        First::Forge => f + 1,
    };
    order.insert(at, key.to_string());
}

/// Where an app stands in the order: 0 is first.
pub fn rank_in(order: &[String], key: &str) -> usize {
    order.iter().position(|x| x == key).unwrap_or(order.len())
}

/// Two names for one app ("Newsletter helper", "Newsletterhelper",
/// "newsletter-helper.exe"): letters and digits only, one inside the other.
pub fn same_app(a: &str, b: &str) -> bool {
    let norm = |s: &str| -> String {
        let s = s.trim().to_ascii_lowercase();
        let s = s.strip_suffix(".exe").unwrap_or(&s).to_string();
        s.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
    };
    let (a, b) = (norm(a), norm(b));
    a.len() >= 3 && b.len() >= 3 && (a.contains(&b) || b.contains(&a))
}

/// Folders under `root` (one level down) with a `gpu-state.json`: apps
/// that can be paused, found without being told where they are.
pub fn find_apps(root: &Path) -> Vec<(String, PathBuf, Option<AppState>)> {
    let Ok(dir) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in dir.flatten() {
        let path = e.path();
        if !path.join(STATE_FILE).is_file() {
            continue;
        }
        let state = read_state(&path);
        // The folder's name: the app's own is often a lower-case id.
        let name = e.file_name().to_string_lossy().to_string();
        out.push((name, path, state));
    }
    out.sort_by_key(|a| a.0.to_ascii_lowercase());
    out
}

/// Settings key of the history.
pub const LOG_KEY: &str = "app_pause_log";
/// Pauses kept.
const KEEP: usize = 200;

pub fn load_log(store: &crate::store::Store) -> Vec<PauseSpan> {
    store
        .get_setting(LOG_KEY)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

pub fn keep(store: &crate::store::Store, span: PauseSpan) -> anyhow::Result<()> {
    let mut log = load_log(store);
    log.push(span);
    let over = log.len().saturating_sub(KEEP);
    log.drain(..over);
    store.set_setting(LOG_KEY, &serde_json::to_value(&log)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::GpuSnapshot;

    fn reading(util: u32, other_vram: u64, fullscreen: Option<&str>) -> Reading {
        Reading {
            at: Utc::now(),
            cpu_percent: 5.0,
            ram_used_mb: 30_000,
            ram_total_mb: 96_000,
            net_down_kbps: 0.0,
            net_up_kbps: 0.0,
            disk_free_mb: None,
            gpus: vec![GpuSnapshot {
                index: 0,
                name: "GPU".into(),
                vram_used_mb: other_vram,
                vram_total_mb: 32_000,
                util_percent: Some(util),
                temperature_c: None,
                power_w: None,
            }],
            forge: Default::default(),
            model_server: Default::default(),
            others: crate::resources::Others {
                vram_mb: Some(other_vram),
                vram_estimated: true,
                fullscreen: fullscreen.map(str::to_string),
                idle_secs: Some(5),
                ..Default::default()
            },
        }
    }

    #[test]
    fn heavy_use_is_a_game_or_render_not_a_model_or_a_video() {
        let l = LimitsConfig::default();
        let p = PauseRules::default();
        let idle = Context::default();
        let models = Context {
            model_work: true,
            ..Default::default()
        };
        // A game: full screen and holding 9 GB.
        let why = heavy_use(
            &reading(95, 9_000, Some("a full-screen app")),
            &l,
            &p,
            &idle,
        )
        .unwrap();
        assert!(
            why.contains("full-screen app is running and holds about 8.8 GB"),
            "{why}"
        );
        // Still a game while a model is at work: VRAM excludes Ollama's.
        assert!(heavy_use(
            &reading(95, 9_000, Some("a full-screen app")),
            &l,
            &p,
            &models
        )
        .is_some());
        // A lighter game: full screen with 5 GB.
        assert!(heavy_use(
            &reading(28, 5_100, Some("a full-screen app")),
            &l,
            &p,
            &idle
        )
        .is_some());
        // A full-screen video: little VRAM.
        assert_eq!(
            heavy_use(
                &reading(20, 3_000, Some("a full-screen app")),
                &l,
                &p,
                &idle
            ),
            None
        );
        // A game left open while you are away and the GPU is quiet.
        let mut away = reading(3, 5_100, Some("a full-screen app"));
        away.others.idle_secs = Some(3600);
        assert_eq!(heavy_use(&away, &l, &p, &idle), None);
        // A render, not full screen, nothing else at work.
        assert!(heavy_use(&reading(90, 12_000, None), &l, &p, &idle)
            .unwrap()
            .contains("90% busy"));
        // The same busy GPU while the app's own model runs: may be the model.
        assert_eq!(heavy_use(&reading(90, 12_000, None), &l, &p, &models), None);
        // A busy GPU with little VRAM held by others: a model, or nothing big.
        assert_eq!(heavy_use(&reading(99, 2_000, None), &l, &p, &idle), None);
        // InvokeAI making images.
        let images = Context {
            making_images: true,
            ..Default::default()
        };
        assert!(heavy_use(&reading(99, 2_000, None), &l, &p, &images).is_some());
        // A program on your list.
        let mut r = reading(10, 1_000, None);
        r.others.listed = vec!["Resolve".into()];
        assert!(heavy_use(&r, &l, &p, &idle)
            .unwrap()
            .starts_with("Resolve is running"));
    }

    #[test]
    fn a_pause_starts_after_two_minutes_and_ends_five_minutes_after() {
        let p = PauseRules::default();
        let t0 = Utc::now();
        let at = |s: i64| t0 + Duration::seconds(s);
        let mut x = Pauser::default();
        // A minute of use, a minute off: never paused.
        for s in (0..60).step_by(2) {
            assert_eq!(x.step(at(s), Some("game"), &p), Step::Stay);
        }
        for s in (60..120).step_by(2) {
            assert_eq!(x.step(at(s), None, &p), Step::Stay);
        }
        // Two minutes in a row, with a short dip (a loading screen).
        let mut paused_at = None;
        for s in (120..260).step_by(2) {
            let why = if (180..190).contains(&s) {
                None
            } else {
                Some("game")
            };
            if let Step::Pause(w) = x.step(at(s), why, &p) {
                assert_eq!(w, "game");
                paused_at = Some(s);
                break;
            }
        }
        assert_eq!(paused_at, Some(240));
        // Still playing: the end time is pushed on every 5 minutes.
        let mut extends = 0;
        for s in (242..1500).step_by(2) {
            match x.step(at(s), Some("game"), &p) {
                Step::Extend => extends += 1,
                Step::Stay => {}
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(extends, 4);
        // Stopped playing: a minute's break doesn't end it, five do.
        let mut resumed = None;
        for s in (1500..2000).step_by(2) {
            let why = if (1560..1570).contains(&s) {
                Some("game")
            } else {
                None
            };
            if x.step(at(s), why, &p) == Step::Resume {
                resumed = Some(s);
                break;
            }
        }
        assert_eq!(resumed, Some(1570 + 300));
        assert!(x.paused.is_none());
    }

    #[test]
    fn place_moves_an_app_either_side_of_forge() {
        let mut o: Vec<String> = ["a", "forge", "b"].iter().map(|s| s.to_string()).collect();
        place(&mut o, "b", First::App);
        assert_eq!(o, ["a", "b", "forge"]);
        place(&mut o, "a", First::Forge);
        assert_eq!(o, ["b", "forge", "a"]);
        let mut e = Vec::new();
        place(&mut e, "x", First::Forge);
        assert_eq!(e, ["forge", "x"]);
    }

    #[test]
    fn the_order_places_new_apps_by_their_setting() {
        let app = |n: &str, first: First| PausableApp {
            name: n.into(),
            folder: "x".into(),
            on: true,
            first,
        };
        let apps = vec![
            app("Podcasts", First::App),
            app("Newsdesk", First::Forge),
            app("Helper", First::App),
        ];
        let o = effective_order(&apps, &[]);
        assert_eq!(o, ["podcasts", "helper", "forge", "newsdesk"]);
        assert_eq!(first_in(&o, "newsdesk"), First::Forge);
        assert_eq!(first_in(&o, "helper"), First::App);
        // Your order wins; a gone app drops out; a new one is placed.
        let o = effective_order(
            &apps[..2],
            &["newsdesk".into(), "gone".into(), "forge".into()],
        );
        assert_eq!(o, ["newsdesk", "podcasts", "forge"]);
        assert_eq!(first_in(&o, "newsdesk"), First::App);
        assert!(rank_in(&o, "newsdesk") < rank_in(&o, "podcasts"));
    }

    #[test]
    fn pause_files_round_trip_and_only_forges_is_removed() {
        let dir = std::env::temp_dir().join(format!("forge-pause-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = PauseRules::default();
        let now = Utc::now();
        write_pause(&dir, "a game", now, &p).unwrap();
        let f = read_pause(&dir).unwrap();
        assert!(f.is_forges());
        assert_eq!(f.reason.as_deref(), Some("a game"));
        let until = f.until.unwrap();
        assert!((until - now).num_minutes() >= 19 && !f.expired(now));
        assert!(clear_pause(&dir).unwrap());
        assert!(read_pause(&dir).is_none());
        // Someone else's pause (with a BOM, epoch ms) stays.
        std::fs::write(
            dir.join(PAUSE_FILE),
            "\u{feff}{\"by\":\"Render tool\",\"until\":1800000000000}",
        )
        .unwrap();
        let f = read_pause(&dir).unwrap();
        assert_eq!(f.by.as_deref(), Some("Render tool"));
        assert_eq!(f.until.unwrap().timestamp(), 1_800_000_000);
        assert!(!clear_pause(&dir).unwrap());
        assert!(dir.join(PAUSE_FILE).exists());
        // An empty file still counts as a pause, and isn't Forge's.
        std::fs::write(dir.join(PAUSE_FILE), "").unwrap();
        assert!(!read_pause(&dir).unwrap().is_forges());
        // The app's state file.
        std::fs::write(
            dir.join(STATE_FILE),
            format!(
                "{{\"v\":1,\"helper\":\"0.19.0\",\"busy\":true,\"model\":\"devstral:24b\",\"paused\":false,\"pausedBy\":null,\"pauseFileExpired\":false,\"ts\":\"{}\"}}",
                now.to_rfc3339()
            ),
        )
        .unwrap();
        let s = read_state(&dir).unwrap();
        assert!(s.busy && s.running(now) && !s.running(now + Duration::minutes(5)));
        assert_eq!(s.model.as_deref(), Some("devstral:24b"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn worldmodels_state_with_its_extra_fields_is_read() {
        let dir = std::env::temp_dir().join(format!("forge-wm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let wm = dir.join("Worldmodel");
        std::fs::create_dir_all(&wm).unwrap();
        std::fs::write(
            wm.join(STATE_FILE),
            r#"{"v": 1, "helper": "0.1.0", "app": "worldmodel", "pid": 12345, "busy": true,
 "busySince": "2026-12-28T00:19:00.000Z", "provider": "ollama", "model": "qwen3.6:35b",
 "models": ["gemma4:12b", "qwen3.6:35b"], "calls": 2, "paused": false, "pausedBy": null,
 "pausedSince": null, "pausedUntil": null, "pauseFileExpired": false,
 "pauseIgnored": true, "ts": "2026-12-28T00:20:01.000Z"}"#,
        )
        .unwrap();
        let found = find_apps(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "Worldmodel");
        let s = found[0].2.clone().expect("parses");
        assert_eq!(s.name().as_deref(), Some("worldmodel"));
        assert_eq!(s.version().as_deref(), Some("0.1.0"));
        assert_eq!(s.calls, Some(2));
        assert!(s.pause_ignored && s.busy);
        assert_eq!(s.models_now(), ["gemma4:12b", "qwen3.6:35b"]);
        // Newsdesk's state, with only `model`, still gives that one.
        let one = AppState {
            model: Some("qwen3.8:14b".into()),
            ..Default::default()
        };
        assert_eq!(one.models_now(), ["qwen3.8:14b"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
