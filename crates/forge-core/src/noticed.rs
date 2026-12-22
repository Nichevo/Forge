//! Forge noticed: a look, once a night while the PC is idle, for problems
//! Forge could solve for you. It looks only and never changes anything.
//! What it finds waits on the Noticed page and on Home, at most a few a
//! day, until you start a fix, put it off or say you are not interested;
//! "not interested" teaches it which kinds of finding to stop showing.
//!
//! Where it may look (each one can be turned off, and the last four start
//! off):
//! - Forge's own history: tasks that failed the same way, the same
//!   problem again and again, tasks waiting on you for days, asks you make
//!   most days that could be a schedule.
//! - Project folders: changes left uncommitted for days, many TODO notes,
//!   checks that failed on the last task.
//! - This PC: a drive filling up, models nobody has used for a month.
//! - Apps misbehaving: programs that crashed or hung (from the Windows
//!   event log and crash dump folder) and programs that kept the CPU or RAM
//!   busy for hours.
//! - Watched folders such as Downloads: files piling up.
//! - Memory: facts that may be out of date or clash.
//! - News for you: new releases of software you use, your feeds, and, only
//!   if you turn it on, a web search that sends nothing but your topic
//!   words. A local model ranks what it found against your interests.
//! - Your day: the app in front and its window title once a minute, kept
//!   on this PC for a week, summed up every half hour by a small local
//!   model with one suggestion at most (see `day`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration as StdDuration;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::store::{Store, TaskStatus};

mod apps;
mod history;
mod local;
mod news;
mod pc;
mod projects;
pub use apps::*;
pub use history::*;
pub use local::*;
pub use news::*;
pub use pc::*;
pub use projects::*;

pub mod day;
pub mod openwebui;

/// Store setting with your choices.
pub const SETTING: &str = "noticed";
/// Store setting with what the last look did.
pub const LAST: &str = "noticed_last";
/// Store setting with what you did with each kind of finding.
pub const LEARNED: &str = "noticed_learned";

/// Days a finding put off with "Later" stays away.
pub const LATER_DAYS: i64 = 3;
/// News findings kept on one look, so they never crowd out the rest.
pub const MAX_NEWS: usize = 2;
/// "Not interested" this many times, with nothing started, and that kind
/// of finding is no longer shown.
pub const DROPS_TO_STOP: u32 = 3;

/// Where the look may go. Forge's history, project folders, this PC and
/// apps are on by default since they never leave the PC; the rest wait
/// until you turn them on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sources {
    pub forge: bool,
    pub projects: bool,
    pub pc: bool,
    pub apps: bool,
    pub folders: bool,
    pub memory: bool,
    pub news: bool,
    pub day: bool,
    /// Connections you let Noticed use (Connections page): their feeds
    /// join News for you, and a link that stopped working is shown.
    pub connections: bool,
    /// Open WebUI's built-in tools that let a model change the server
    /// (needs an Open WebUI key saved as the secret `openwebui`).
    pub openwebui: bool,
}

impl Default for Sources {
    fn default() -> Self {
        Self {
            forge: true,
            projects: true,
            pc: true,
            apps: true,
            folders: false,
            memory: false,
            news: false,
            day: false,
            connections: true,
            openwebui: true,
        }
    }
}

/// News: what to read and what you care about.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NewsSettings {
    /// Words for what interests you, e.g. "local LLMs", "Rust".
    pub topics: Vec<String>,
    /// Let a local model pick topics from your memory too. The facts stay
    /// on this PC; only the topic words it picks can reach a search.
    pub topics_from_memory: bool,
    /// Topics the local model picked from memory, and when.
    pub memory_topics: Vec<String>,
    pub memory_topics_at: Option<DateTime<Utc>>,
    /// RSS or Atom feeds to read.
    pub feeds: Vec<String>,
    /// GitHub projects (`owner/name`) whose new releases to tell you about.
    pub releases: Vec<String>,
    /// Search the web for your topics with Brave. Sends the topic words
    /// and nothing else.
    pub search: bool,
}

impl Default for NewsSettings {
    fn default() -> Self {
        Self {
            topics: Vec::new(),
            topics_from_memory: false,
            memory_topics: Vec::new(),
            memory_topics_at: None,
            feeds: Vec::new(),
            releases: vec!["ollama/ollama".into(), "open-webui/open-webui".into()],
            search: false,
        }
    }
}

/// Your choices for Forge noticed (Noticed page, saved in the database).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    /// Hour of the night (your time) after which the look may start.
    pub hour: u32,
    /// Minutes without keyboard or mouse before the look starts.
    pub idle_minutes: u64,
    /// New findings kept per day, at most.
    pub max_per_day: usize,
    /// Local model that ranks news, picks topics and sums up your day.
    /// Unset: the smallest model on this PC.
    pub model: Option<String>,
    pub sources: Sources,
    /// Folders to keep an eye on, such as Downloads.
    pub watched_folders: Vec<String>,
    pub news: NewsSettings,
    pub day: day::DaySettings,
    /// Where Open WebUI answers, for its check.
    pub openwebui_url: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: true,
            hour: 3,
            idle_minutes: 10,
            max_per_day: 5,
            model: None,
            sources: Sources::default(),
            watched_folders: Vec::new(),
            news: NewsSettings::default(),
            day: day::DaySettings::default(),
            openwebui_url: openwebui::DEFAULT_URL.into(),
        }
    }
}

pub fn load(store: &Store) -> Result<Settings> {
    Ok(store
        .get_setting(SETTING)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Check and save your choices. Returns what was saved.
pub fn save(store: &Store, s: &Settings) -> Result<Settings> {
    let mut s = s.clone();
    if s.hour > 23 {
        bail!("the hour must be 0 to 23");
    }
    if !(1..=20).contains(&s.max_per_day) {
        bail!("keep between 1 and 20 suggestions a day");
    }
    s.idle_minutes = s.idle_minutes.clamp(1, 240);
    let tidy = |list: &mut Vec<String>| {
        let mut seen = HashSet::new();
        list.retain(|x| !x.trim().is_empty() && seen.insert(x.trim().to_lowercase()));
        for x in list.iter_mut() {
            *x = x.trim().to_string();
        }
    };
    tidy(&mut s.watched_folders);
    tidy(&mut s.news.topics);
    tidy(&mut s.news.feeds);
    tidy(&mut s.news.releases);
    tidy(&mut s.day.skip_apps);
    tidy(&mut s.day.skip_folders);
    for f in &s.news.feeds {
        if !(f.starts_with("https://") || f.starts_with("http://")) {
            bail!("'{f}' is not a web address; feeds start with https://");
        }
    }
    for r in &s.news.releases {
        let ok = r.split('/').count() == 2 && r.split('/').all(|p| !p.is_empty());
        if !ok {
            bail!("'{r}' should look like owner/name, as in ollama/ollama");
        }
    }
    s.day.every_minutes = s.day.every_minutes.clamp(10, 240);
    s.day.keep_days = s.day.keep_days.clamp(1, 30);
    if s.model.as_deref().is_some_and(|m| m.trim().is_empty()) {
        s.model = None;
    }
    if s.day.model.as_deref().is_some_and(|m| m.trim().is_empty()) {
        s.day.model = None;
    }
    store.set_setting(SETTING, &serde_json::to_value(&s)?)?;
    Ok(s)
}

/// Something a source found, before it is weighed and kept.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    /// The same thing found again has the same key, so it is not shown
    /// twice and "not interested" sticks.
    pub key: String,
    /// forge, projects, pc, apps, folders, memory, news, day.
    pub source: String,
    /// The kind of finding, such as `repeat-failure` or `app-crash`. What
    /// you did with earlier ones of the same kind changes its weight.
    pub kind: String,
    pub title: String,
    pub detail: String,
    /// What a task to fix it should do. Empty when there is nothing for
    /// Forge to run, only something to look at.
    pub fix: String,
    /// Project the fix runs in.
    pub project: Option<String>,
    /// A page in the window (`#/memory`) or on the web.
    pub link: Option<String>,
    /// How long and on what, when known.
    pub estimate: String,
    /// How much it is worth showing, 0 to 1, before learning.
    pub weight: f64,
    /// What it actually saw: the tasks, files, log lines or numbers behind
    /// the finding, each with where to see it when there is a place.
    pub evidence: Vec<Evidence>,
    /// In plain words, what pressing the main button does for you: what
    /// the task does, where, what it leaves alone and what you get back.
    pub outcome: String,
}

/// One thing a look saw that backs up a finding.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    pub text: String,
    /// A page in the window (`#/tasks/12`) or on the web.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// When it happened, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<DateTime<Utc>>,
}

impl Evidence {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }
    pub fn link(mut self, link: impl Into<String>) -> Self {
        self.link = Some(link.into());
        self
    }
    pub fn at(mut self, at: DateTime<Utc>) -> Self {
        self.at = Some(at);
        self
    }
}

/// Something Forge noticed and kept for you.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub id: i64,
    pub key: String,
    pub source: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub fix: String,
    pub project: Option<String>,
    pub link: Option<String>,
    pub estimate: String,
    pub score: f64,
    /// new, later, done, dropped, or gone (a later look no longer saw it).
    pub status: String,
    pub found_at: DateTime<Utc>,
    /// When a finding put off with "Later" shows again.
    pub until: Option<DateTime<Utc>>,
    /// The task "Do it" started.
    pub task_id: Option<i64>,
    pub evidence: Vec<Evidence>,
    pub outcome: String,
    /// When a later look last changed what it says, or found it gone.
    pub updated_at: Option<DateTime<Utc>>,
    /// How many looks have seen it, the first one included.
    pub looks: u32,
    /// Its title before the last change, so you can see what moved.
    pub was: Option<String>,
}

impl Finding {
    /// Shown now: new, or put off and due again.
    pub fn showing(&self, now: DateTime<Utc>) -> bool {
        match self.status.as_str() {
            "new" => true,
            "later" => self.until.is_none_or(|u| u <= now),
            _ => false,
        }
    }
}

/// The findings to show now, best first.
pub fn showing(store: &Store, now: DateTime<Utc>) -> Result<Vec<Finding>> {
    let mut list: Vec<Finding> = store
        .list_findings(now - Duration::days(60))?
        .into_iter()
        .filter(|f| f.showing(now))
        .collect();
    list.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.id.cmp(&a.id))
    });
    Ok(list)
}

/// What you did with each kind of finding.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tally {
    pub done: u32,
    pub dropped: u32,
}

pub fn learned(store: &Store) -> Result<BTreeMap<String, Tally>> {
    Ok(store
        .get_setting(LEARNED)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Weight after what you did with this kind before. `None` when you have
/// said "not interested" to it often enough, and never started one.
pub fn learned_weight(weight: f64, tally: Option<&Tally>) -> Option<f64> {
    let Some(t) = tally else {
        return Some(weight);
    };
    if t.dropped >= DROPS_TO_STOP && t.done == 0 {
        return None;
    }
    Some(weight * (1.0 + 0.25 * f64::from(t.done.min(4))) / (1.0 + 0.5 * f64::from(t.dropped)))
}

/// What you chose to do with a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Start a task with the fix.
    Do,
    /// Show it again in a few days.
    Later,
    /// Not interested: hide it and show fewer like it.
    Drop,
    /// Looked at, nothing to run.
    Done,
}

impl Act {
    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "do" => Act::Do,
            "later" => Act::Later,
            "drop" | "not-interested" => Act::Drop,
            "done" | "seen" => Act::Done,
            other => bail!(
                "'{other}' is not something to do with a finding; use do, later, drop or done"
            ),
        })
    }
}

/// Act on a finding. For `Do` the fix (as you edited it) becomes a queued
/// task; its id is returned.
pub fn act(
    store: &Store,
    id: i64,
    what: Act,
    fix: Option<&str>,
    project: Option<&str>,
) -> Result<Option<i64>> {
    let Some(f) = store.get_finding(id)? else {
        bail!("no finding {id}");
    };
    let mut task = None;
    match what {
        Act::Do => {
            let spec = fix
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&f.fix);
            if spec.trim().is_empty() {
                bail!("this finding has nothing for Forge to run; open it, or say not interested");
            }
            let project = project
                .filter(|p| !p.trim().is_empty())
                .map(str::to_string)
                .or_else(|| f.project.clone())
                .unwrap_or_else(|| "inbox".into());
            let t = store.add_task(&crate::store::NewTask {
                project,
                title: crate::tools::truncate_middle(&f.title, 120),
                spec: spec.to_string(),
                queued: true,
                ..Default::default()
            })?;
            store.add_note(
                t.id,
                "forge",
                "message",
                &format!("Started from Forge noticed: {}", f.title),
            )?;
            store.set_finding_status(id, "done", None, Some(t.id))?;
            task = Some(t.id);
        }
        Act::Later => {
            store.set_finding_status(
                id,
                "later",
                Some(Utc::now() + Duration::days(LATER_DAYS)),
                None,
            )?;
        }
        Act::Drop => store.set_finding_status(id, "dropped", None, None)?,
        Act::Done => store.set_finding_status(id, "done", None, None)?,
    }
    // Learn from starting and from "not interested"; putting off and just
    // looking teach nothing.
    if matches!(what, Act::Do | Act::Drop) {
        let mut l = learned(store)?;
        let t = l.entry(f.kind.clone()).or_default();
        if what == Act::Do {
            t.done += 1;
        } else {
            t.dropped += 1;
        }
        store.set_setting(LEARNED, &serde_json::to_value(&l)?)?;
    }
    Ok(task)
}

/// One source's part of a look, for "What it looked at".
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Checked {
    pub source: String,
    /// What it read, in plain words.
    pub looked_at: Vec<String>,
    pub found: usize,
    /// Why a source was skipped or what went wrong.
    pub note: Option<String>,
}

impl Checked {
    fn new(source: &str) -> Self {
        Self {
            source: source.into(),
            ..Default::default()
        }
    }
}

/// What the last look did.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LastLook {
    pub at: Option<DateTime<Utc>>,
    pub seconds: u64,
    pub checked: Vec<Checked>,
    pub found: usize,
    pub kept: usize,
    /// Started by you rather than at night.
    #[serde(default)]
    pub by_hand: bool,
    /// What it did to the findings already showing.
    #[serde(default)]
    pub refreshed: Refreshed,
}

pub fn last_look(store: &Store) -> Result<LastLook> {
    Ok(store
        .get_setting(LAST)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Whether the nightly look is due: on, past the hour in your time zone,
/// and not already done since that hour.
pub fn due(s: &Settings, last: Option<DateTime<Utc>>, now: DateTime<Utc>, zone: Tz) -> bool {
    if !s.enabled {
        return false;
    }
    let local = now.with_timezone(&zone);
    let Some(start) = local
        .date_naive()
        .and_hms_opt(s.hour, 0, 0)
        .and_then(|t| t.and_local_timezone(zone).earliest())
    else {
        return false;
    };
    let start = start.with_timezone(&Utc);
    // Before the hour, the look due is yesterday's.
    let start = if now < start {
        start - Duration::days(1)
    } else {
        start
    };
    // Give up on a night's look 18 hours after its hour, so it never runs
    // in the middle of your day after the PC was off all night.
    if now - start > Duration::hours(18) {
        return false;
    }
    last.is_none_or(|l| l < start)
}

/// Weigh what the sources found and keep the best, at most what is left
/// of today's allowance. Something found before is kept again only when
/// it was dealt with more than a week ago and is back.
pub fn keep(
    store: &Store,
    s: &Settings,
    found: Vec<Candidate>,
    now: DateTime<Utc>,
    zone: Tz,
) -> Result<Vec<Finding>> {
    let today = now.with_timezone(&zone).date_naive();
    let kept_today = store
        .list_findings(now - Duration::days(2))?
        .iter()
        .filter(|f| f.found_at.with_timezone(&zone).date_naive() == today)
        .count();
    let room = s.max_per_day.saturating_sub(kept_today);
    if room == 0 {
        return Ok(Vec::new());
    }
    let tallies = learned(store)?;
    let mut seen = HashSet::new();
    let mut weighed = Vec::new();
    for c in found {
        if !seen.insert(c.key.clone()) {
            continue;
        }
        let before = store.findings_with_key(&c.key)?;
        let blocked = before.iter().any(|f| match f.status.as_str() {
            "dropped" | "new" | "later" => true,
            // Gone and back: show it again, but not every other night.
            "gone" => now - f.updated_at.unwrap_or(f.found_at) < Duration::days(2),
            _ => now - f.found_at < Duration::days(7),
        });
        if blocked {
            continue;
        }
        let Some(score) = learned_weight(c.weight, tallies.get(&c.kind)) else {
            continue;
        };
        weighed.push((score, c));
    }
    weighed.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = Vec::new();
    let mut news = 0;
    for (score, c) in weighed {
        if out.len() >= room {
            break;
        }
        if c.source == "news" {
            if news >= MAX_NEWS {
                continue;
            }
            news += 1;
        }
        out.push(store.add_finding(&c, score)?);
    }
    Ok(out)
}

/// What a look did to the findings already showing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refreshed {
    /// Seen again with something new to say (a count, a file, a date).
    pub updated: usize,
    /// No longer seen, so moved to "Dealt with lately".
    pub gone: usize,
}

/// Findings about something that is either still so or not. A look that
/// ran cleanly and did not see one again means it is gone. News and
/// suggestions from your day are not like that: they stay until you deal
/// with them, except that a newer summary of your day replaces the old.
fn closes_when_unseen(f: &Finding, found: &[Candidate]) -> bool {
    match f.source.as_str() {
        "news" => false,
        "day" => f.kind == "day-note" && found.iter().any(|c| c.kind == "day-note"),
        _ => true,
    }
}

/// The part of what a finding says that matters when deciding whether it
/// changed: numbers in the evidence move every day ("not confirmed in 31
/// days"), so they are left out; the title keeps them.
fn gist(evidence: &[Evidence]) -> Vec<String> {
    let numbers = regex::Regex::new(r"\d+").expect("regex");
    evidence
        .iter()
        .map(|e| numbers.replace_all(&e.text, "N").into_owned())
        .collect()
}

/// Bring the findings still showing up to date with this look: the same
/// thing seen again takes what this look found (its counts, files and
/// dates), and something a source no longer sees is marked gone. Call it
/// before `keep`. Sources that were off, or that could not finish
/// (`Checked::note`), close nothing.
pub fn refresh(
    store: &Store,
    found: &[Candidate],
    checked: &[Checked],
    now: DateTime<Utc>,
) -> Result<Refreshed> {
    let mut by_key: HashMap<&str, &Candidate> = HashMap::new();
    for c in found {
        by_key.entry(c.key.as_str()).or_insert(c);
    }
    let clean: HashSet<&str> = checked
        .iter()
        .filter(|c| c.note.is_none())
        .map(|c| c.source.as_str())
        .collect();
    let mut out = Refreshed::default();
    for f in store.list_findings(now - Duration::days(60))? {
        if !matches!(f.status.as_str(), "new" | "later") {
            continue;
        }
        if let Some(c) = by_key.get(f.key.as_str()) {
            let changed = c.title != f.title || gist(&c.evidence) != gist(&f.evidence);
            let was = (c.title != f.title).then_some(f.title.as_str());
            store.refresh_finding(f.id, c, changed, was)?;
            if changed {
                out.updated += 1;
            }
        } else if clean.contains(f.source.as_str()) && closes_when_unseen(&f, found) {
            store.finding_gone(f.id)?;
            out.gone += 1;
        }
    }
    Ok(out)
}

/// The smallest model on this PC that is not a cloud model, for the
/// light work here: ranking news and summing up your day.
pub fn smallest_model(store: &Store, cloud_backends: &[String]) -> Result<Option<String>> {
    Ok(store
        .list_models(None)?
        .into_iter()
        .filter(|m| !cloud_backends.contains(&m.backend))
        .filter(|m| !m.capabilities.iter().any(|c| c == "embedding"))
        .filter(|m| !m.name.contains("embed"))
        .filter_map(|m| m.size_mb.map(|s| (s, m.name)))
        .filter(|(s, _)| *s >= 300)
        .min()
        .map(|(_, n)| n))
}

/// A record of what the look did, ready to save.
pub fn finish(
    store: &Store,
    started: DateTime<Utc>,
    checked: Vec<Checked>,
    found: usize,
    kept: usize,
    by_hand: bool,
    refreshed: Refreshed,
) -> Result<LastLook> {
    let last = LastLook {
        at: Some(Utc::now()),
        seconds: (Utc::now() - started).num_seconds().max(0) as u64,
        checked,
        found,
        kept,
        by_hand,
        refreshed,
    };
    store.set_setting(LAST, &serde_json::to_value(&last)?)?;
    Ok(last)
}

/// The local sources, read straight from this PC. Each is skipped when
/// off; a source that fails says why and the others carry on.
pub fn look_local(
    store: &Store,
    s: &Settings,
    data_dir: &Path,
    memory: Option<&crate::memory::Memory>,
    now: DateTime<Utc>,
    zone: Tz,
) -> (Vec<Candidate>, Vec<Checked>) {
    let mut found = Vec::new();
    let mut checked = Vec::new();
    let mut take = |source: &str, r: Result<(Vec<Candidate>, Checked)>| match r {
        Ok((c, k)) => {
            found.extend(c);
            checked.push(k);
        }
        Err(e) => checked.push(Checked {
            source: source.into(),
            note: Some(format!("{e:#}")),
            ..Default::default()
        }),
    };
    if s.sources.forge {
        take("forge", from_history(store, now, zone));
    }
    if s.sources.projects {
        take("projects", from_projects(store, now));
    }
    if s.sources.pc {
        take("pc", from_pc(store, data_dir, now));
    }
    if s.sources.apps {
        take("apps", from_apps(data_dir, now));
    }
    if s.sources.folders && !s.watched_folders.is_empty() {
        take("folders", Ok(from_folders(&s.watched_folders, now)));
    }
    if s.sources.memory {
        if let Some(m) = memory {
            let models: Vec<String> = store
                .list_models(None)
                .unwrap_or_default()
                .into_iter()
                .map(|m| m.name)
                .collect();
            take("memory", from_memory(m, &models));
        }
    }
    if s.sources.day {
        take("day", day::note_for_yesterday(data_dir, s, now, zone));
    }
    (found, checked)
}

/// The titles of news you started and dropped, newest first, for ranking.
pub fn news_taste(store: &Store, now: DateTime<Utc>) -> Result<(Vec<String>, Vec<String>)> {
    let mut liked = Vec::new();
    let mut disliked = Vec::new();
    for f in store.list_findings(now - Duration::days(90))? {
        if f.source != "news" {
            continue;
        }
        match f.status.as_str() {
            "done" if liked.len() < 10 => liked.push(f.title),
            "dropped" if disliked.len() < 10 => disliked.push(f.title),
            _ => {}
        }
    }
    Ok((liked, disliked))
}

/// Settings for the window, with the plain-words names of the sources.
pub fn source_names() -> Value {
    json!([
        ["forge", "Forge's own tasks, problems and asks"],
        ["projects", "Project folders (git, TODOs, checks)"],
        ["pc", "This PC (drives, models)"],
        ["apps", "Apps misbehaving (crashes, hangs, busy programs)"],
        ["folders", "Watched folders"],
        ["memory", "Memory (stale or clashing facts)"],
        ["news", "News for you (releases, feeds, topics)"],
        ["day", "Watch my day (app in front, once a minute)"],
        [
            "connections",
            "Connections you let it use (Connections page)"
        ],
        [
            "openwebui",
            "Open WebUI's built-in tools (needs its key: forge secrets set openwebui)"
        ],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(key: &str, kind: &str, source: &str, weight: f64) -> Candidate {
        Candidate {
            key: key.into(),
            source: source.into(),
            kind: kind.into(),
            title: key.into(),
            fix: "fix it".into(),
            weight,
            ..Default::default()
        }
    }

    #[test]
    fn keep_caps_the_day_and_never_repeats_what_you_dropped() {
        let store = Store::open_in_memory().unwrap();
        let s = Settings {
            max_per_day: 2,
            ..Default::default()
        };
        let now = Utc::now();
        let kept = keep(
            &store,
            &s,
            vec![
                cand("a", "k1", "forge", 0.3),
                cand("b", "k1", "forge", 0.9),
                cand("c", "k2", "pc", 0.6),
            ],
            now,
            Tz::UTC,
        )
        .unwrap();
        let keys: Vec<_> = kept.iter().map(|f| f.key.as_str()).collect();
        assert_eq!(keys, ["b", "c"]);
        // Nothing more today.
        assert!(
            keep(&store, &s, vec![cand("d", "k3", "pc", 1.0)], now, Tz::UTC)
                .unwrap()
                .is_empty()
        );
        // Tomorrow: what is already showing is not added twice.
        let tomorrow = now + Duration::days(1);
        let kept = keep(
            &store,
            &s,
            vec![cand("b", "k1", "forge", 0.9), cand("d", "k3", "pc", 0.5)],
            tomorrow,
            Tz::UTC,
        )
        .unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].key, "d");
        // Dropped stays dropped.
        let b = store.findings_with_key("b").unwrap()[0].id;
        act(&store, b, Act::Drop, None, None).unwrap();
        let later = now + Duration::days(30);
        assert!(keep(
            &store,
            &s,
            vec![cand("b", "k1", "forge", 0.9)],
            later,
            Tz::UTC
        )
        .unwrap()
        .is_empty());
    }

    #[test]
    fn not_interested_three_times_stops_a_kind_and_starting_one_raises_it() {
        let store = Store::open_in_memory().unwrap();
        let s = Settings {
            max_per_day: 20,
            ..Default::default()
        };
        let now = Utc::now();
        let kept = keep(
            &store,
            &s,
            (0..3)
                .map(|i| cand(&format!("n{i}"), "news", "forge", 0.5))
                .collect(),
            now,
            Tz::UTC,
        )
        .unwrap();
        for f in &kept {
            act(&store, f.id, Act::Drop, None, None).unwrap();
        }
        assert_eq!(learned(&store).unwrap()["news"].dropped, 3);
        assert!(keep(
            &store,
            &s,
            vec![cand("n9", "news", "forge", 0.9)],
            now,
            Tz::UTC
        )
        .unwrap()
        .is_empty());

        let f = keep(
            &store,
            &s,
            vec![cand("x", "todos", "projects", 0.4)],
            now,
            Tz::UTC,
        )
        .unwrap();
        let task = act(
            &store,
            f[0].id,
            Act::Do,
            Some("Fix the TODOs, edited"),
            Some("budget"),
        )
        .unwrap()
        .unwrap();
        let t = store.get_task(task).unwrap().unwrap();
        assert_eq!(t.spec, "Fix the TODOs, edited");
        assert_eq!(t.project, "budget");
        assert_eq!(t.status, TaskStatus::Queued);
        assert!(learned_weight(0.4, learned(&store).unwrap().get("todos")).unwrap() > 0.4);
        assert_eq!(
            store.get_finding(f[0].id).unwrap().unwrap().task_id,
            Some(task)
        );
    }

    #[test]
    fn later_hides_a_finding_for_a_few_days() {
        let store = Store::open_in_memory().unwrap();
        let now = Utc::now();
        let f = keep(
            &store,
            &Settings::default(),
            vec![cand("a", "k", "pc", 0.5)],
            now,
            Tz::UTC,
        )
        .unwrap();
        act(&store, f[0].id, Act::Later, None, None).unwrap();
        assert!(showing(&store, now).unwrap().is_empty());
        assert_eq!(
            showing(&store, now + Duration::days(LATER_DAYS + 1))
                .unwrap()
                .len(),
            1
        );
        // Nothing to run: "Do it" says so.
        let g = keep(
            &store,
            &Settings::default(),
            vec![Candidate {
                fix: String::new(),
                ..cand("b", "k", "pc", 0.5)
            }],
            now,
            Tz::UTC,
        )
        .unwrap();
        assert!(act(&store, g[0].id, Act::Do, None, None).is_err());
    }

    #[test]
    fn the_look_is_due_once_a_night_after_the_hour() {
        let zone: Tz = "Pacific/Auckland".parse().unwrap();
        let s = Settings::default();
        let at = |h: u32, d: u32| {
            chrono::NaiveDate::from_ymd_opt(2026, 12, d)
                .unwrap()
                .and_hms_opt(h, 0, 0)
                .unwrap()
                .and_local_timezone(zone)
                .unwrap()
                .with_timezone(&Utc)
        };
        // 2am: the night's hour (3am) has not come; yesterday's has passed
        // by more than 18 hours.
        assert!(!due(&s, None, at(2, 2), zone));
        assert!(due(&s, None, at(4, 2), zone));
        assert!(!due(&s, Some(at(4, 2)), at(5, 2), zone));
        assert!(due(&s, Some(at(4, 2)), at(4, 3), zone));
        // Off all night and turned on at 11pm: too late for that night.
        assert!(!due(&s, Some(at(4, 1)), at(23, 2), zone));
        let off = Settings {
            enabled: false,
            ..Default::default()
        };
        assert!(!due(&off, None, at(4, 2), zone));
    }

    #[test]
    fn tasks_that_fail_the_same_way_are_found() {
        let store = Store::open_in_memory().unwrap();
        let secrets = crate::secrets::Secrets::fixed(&[]);
        let mut ids = Vec::new();
        for n in 0..3 {
            let t = store
                .add_task(&crate::store::NewTask {
                    project: "inbox".into(),
                    title: format!("Report {n}"),
                    spec: "x".into(),
                    ..Default::default()
                })
                .unwrap();
            ids.push(t.id);
            let mut p = crate::problems::NewProblem::new(
                crate::problems::Level::Error,
                "task",
                format!(
                    "ModuleNotFoundError: No module named 'openpyxl' (line {})",
                    10 + n
                ),
            );
            p.task_id = Some(t.id);
            crate::problems::record(&store, &secrets, p).unwrap();
        }
        let (found, checked) = from_history(&store, Utc::now(), Tz::UTC).unwrap();
        let f = found
            .iter()
            .find(|c| c.kind == "repeat-failure")
            .expect("found");
        assert_eq!(f.title, "3 tasks failed the same way this week");
        assert!(f.detail.contains(&format!("#{}", ids[0])), "{}", f.detail);
        assert!(f.fix.contains("openpyxl"));
        assert_eq!(checked.found, found.len());
        // What it saw: the error, then each task with a link to it.
        assert!(f.evidence[0].text.contains("openpyxl"));
        assert_eq!(f.evidence.len(), 4);
        assert_eq!(
            f.evidence[1].link.as_deref(),
            Some(&*format!("#/tasks/{}", ids[0]))
        );
        assert!(f.evidence[1].text.contains("Report 0") && f.evidence[1].at.is_some());
        assert!(f.outcome.contains("does not rerun"), "{}", f.outcome);
    }

    #[test]
    fn a_look_updates_what_is_showing_and_closes_what_is_gone() {
        let store = Store::open_in_memory().unwrap();
        let s = Settings::default();
        let now = Utc::now();
        let ok = |source: &str| Checked {
            source: source.into(),
            ..Default::default()
        };
        let mut a = cand("forge:repeat:x", "repeat-failure", "forge", 0.8);
        a.title = "2 tasks failed the same way this week".into();
        a.evidence = vec![Evidence::new("#1 A"), Evidence::new("#2 B")];
        let b = cand("projects:todo:p", "todos", "projects", 0.5);
        let news = cand("news:1", "news", "news", 0.5);
        let kept = keep(&store, &s, vec![a.clone(), b.clone(), news], now, Tz::UTC).unwrap();
        assert_eq!(kept.len(), 3);
        assert!(kept.iter().all(|f| f.looks == 1 && f.updated_at.is_none()));

        // Next night: a third task failed, the TODOs are gone, and the news
        // source did not run.
        a.title = "3 tasks failed the same way this week".into();
        a.evidence.push(Evidence::new("#3 C"));
        let r = refresh(&store, &[a.clone()], &[ok("forge"), ok("projects")], now).unwrap();
        assert_eq!(
            r,
            Refreshed {
                updated: 1,
                gone: 1
            }
        );
        let all = store.list_findings(now - Duration::days(1)).unwrap();
        let fa = all.iter().find(|f| f.key == a.key).unwrap();
        assert_eq!(fa.title, a.title);
        assert_eq!(
            fa.was.as_deref(),
            Some("2 tasks failed the same way this week")
        );
        assert_eq!((fa.looks, fa.evidence.len()), (2, 3));
        assert!(fa.updated_at.is_some() && fa.status == "new");
        assert_eq!(all.iter().find(|f| f.key == b.key).unwrap().status, "gone");
        assert_eq!(
            all.iter().find(|f| f.key == "news:1").unwrap().status,
            "new"
        );
        // Showing: the updated one and the news, not a duplicate.
        assert_eq!(showing(&store, now).unwrap().len(), 2);

        // Seen again with only a day count moved: counted, not "updated".
        let r = refresh(&store, &[a.clone()], &[ok("forge")], now).unwrap();
        assert_eq!(r, Refreshed::default());
        let fa = store.findings_with_key(&a.key).unwrap().remove(0);
        assert_eq!(fa.looks, 3);

        // A source that could not finish closes nothing.
        let broken = Checked {
            note: Some("could not read".into()),
            ..ok("forge")
        };
        assert_eq!(refresh(&store, &[], &[broken], now).unwrap().gone, 0);

        // Something gone that comes back waits a couple of days.
        assert!(keep(&store, &s, vec![b.clone()], now, Tz::UTC)
            .unwrap()
            .is_empty());
        let later = now + Duration::days(3);
        assert_eq!(keep(&store, &s, vec![b], later, Tz::UTC).unwrap().len(), 1);
    }

    #[test]
    fn asks_on_three_days_suggest_a_schedule() {
        let store = Store::open_in_memory().unwrap();
        for _ in 0..3 {
            store
                .add_task(&crate::store::NewTask {
                    project: "inbox".into(),
                    title: "Weather summary for Auckland today".into(),
                    spec: "Give me the weather summary for today".into(),
                    ..Default::default()
                })
                .unwrap();
        }
        // All asked today: not a habit yet.
        let now = Utc::now();
        let (found, _) = from_history(&store, now, Tz::UTC).unwrap();
        assert!(!found.iter().any(|c| c.kind == "habit"));
        // Asked on three different days: suggest a schedule. The same
        // tasks seen from two days later fall on three days only if they
        // were made apart, so move two of them back in time.
        store
            .set_task_created_at(1, now - Duration::days(2))
            .unwrap();
        store
            .set_task_created_at(2, now - Duration::days(1))
            .unwrap();
        let (found, _) = from_history(&store, now, Tz::UTC).unwrap();
        let habit = found.iter().find(|c| c.kind == "habit").expect("habit");
        assert!(habit.title.contains("on 3 days"), "{}", habit.title);
        assert!(habit.fix.contains("create_schedule"));
        assert_eq!(
            error_shape("Failed at line 12"),
            error_shape("Failed at line 99")
        );
    }

    #[test]
    fn windows_crashes_and_hangs_are_read_from_the_event_log() {
        let text = "Event[0]:\n  Log Name: Application\n  Source: Application Error\n  Event ID: 1000\n  Level: Error\n  Description: \nFaulting application name: Photos.exe, version: 1.0.0.0, time stamp: 0x5f\nFaulting module name: ntdll.dll, version: 10.0, time stamp: 0x1\nException code: 0xc0000005\n\nEvent[1]:\n  Event ID: 1000\n  Description: \nFaulting application name: Photos.exe, version: 1.0.0.0\nFaulting module name: ntdll.dll, version: 10.0\nException code: 0xc0000005\n\nEvent[2]:\n  Event ID: 1002\n  Description: \nThe program Explorer.EXE version 10.0.26100 stopped interacting with Windows and was closed.\n";
        let e = parse_app_events(text);
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].app, "Photos.exe");
        assert_eq!(e[0].module.as_deref(), Some("ntdll.dll"));
        assert_eq!(e[0].code.as_deref(), Some("0xc0000005"));
        assert!(e[2].hang);
        assert_eq!(e[2].app, "Explorer.EXE");
    }

    #[test]
    fn busy_programs_add_up_by_day() {
        let dir = std::env::temp_dir().join(format!("forge-busy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut r = crate::resources::Reading {
            at: Utc::now(),
            cpu_percent: 50.0,
            ram_used_mb: 0,
            ram_total_mb: 0,
            net_down_kbps: 0.0,
            net_up_kbps: 0.0,
            disk_free_mb: None,
            gpus: vec![],
            forge: Default::default(),
            model_server: Default::default(),
            others: Default::default(),
        };
        r.others.top.push(crate::resources::OtherApp {
            name: "Indexer.exe".into(),
            processes: 1,
            cpu_percent: 40.0,
            ram_mb: 100,
            vram_mb: None,
            ..Default::default()
        });
        let today = Utc::now().date_naive();
        for day in [today - Duration::days(1), today] {
            for _ in 0..70 {
                note_busy(&dir, &r, day).unwrap();
            }
        }
        let (found, _) = from_apps(&dir, Utc::now()).unwrap();
        let busy = found.iter().find(|c| c.kind == "app-busy").expect("busy");
        assert!(
            busy.title.starts_with("Indexer.exe used a quarter"),
            "{}",
            busy.title
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn feeds_rss_and_atom_are_read() {
        let rss = r#"<rss><channel><title>Site</title><item><title><![CDATA[Rust 1.90 released]]></title><link>https://blog.example/rust</link><pubDate>Mon, 30 Nov 2026 10:00:00 +0000</pubDate><description>&lt;p&gt;New &amp; shiny&lt;/p&gt;</description></item></channel></rss>"#;
        let items = parse_feed(rss, "feed");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Rust 1.90 released");
        assert_eq!(items[0].link, "https://blog.example/rust");
        assert_eq!(items[0].summary, "New & shiny");
        assert!(items[0].when.is_some());
        let atom = r#"<feed><title>Releases</title><entry><id>1</id><updated>2026-11-30T01:00:00Z</updated><link rel="alternate" type="text/html" href="https://github.com/ollama/ollama/releases/tag/v0.13.0"/><title>v0.13.0</title><content type="html">&lt;p&gt;Faster&lt;/p&gt;</content></entry></feed>"#;
        let items = parse_feed(atom, "ollama/ollama releases");
        assert_eq!(items[0].title, "v0.13.0");
        assert!(items[0].link.ends_with("v0.13.0"));
        assert_eq!(
            topic_match(
                &Item {
                    title: "Local LLMs get faster".into(),
                    link: String::new(),
                    when: None,
                    from: String::new(),
                    summary: String::new()
                },
                &["local LLMs".into()]
            ),
            1.0
        );
    }

    #[test]
    fn settings_are_checked_before_saving() {
        let store = Store::open_in_memory().unwrap();
        let mut s = Settings::default();
        assert!(s.sources.forge && !s.sources.news && !s.sources.day);
        s.news.feeds = vec!["ftp://x".into()];
        assert!(save(&store, &s).is_err());
        s.news.feeds = vec![" https://a/feed ".into(), "https://a/feed".into()];
        s.news.releases = vec!["ollama".into()];
        assert!(save(&store, &s).is_err());
        s.news.releases = vec!["ollama/ollama".into()];
        let saved = save(&store, &s).unwrap();
        assert_eq!(saved.news.feeds, ["https://a/feed"]);
        assert_eq!(load(&store).unwrap(), saved);
    }

    #[test]
    fn json_is_found_in_a_chatty_reply() {
        let v = json_in("Sure!\n```json\n{\"topics\": [\"Rust\"]}\n```").unwrap();
        assert_eq!(v["topics"][0], "Rust");
        assert!(json_in("no").is_err());
    }
}
