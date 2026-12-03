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

pub mod day;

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
            "later" => self.until.map_or(true, |u| u <= now),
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
    last.map_or(true, |l| l < start)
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

// ---------- Forge's own history ----------

fn list_ids(ids: &[i64]) -> String {
    let names: Vec<String> = ids.iter().map(|i| format!("#{i}")).collect();
    match names.len() {
        0 => String::new(),
        1 => names[0].clone(),
        n => format!("{} and {}", names[..n - 1].join(", "), names[n - 1]),
    }
}

/// The part of an error that stays the same between tasks: numbers,
/// paths and quoted bits taken out.
pub fn error_shape(summary: &str) -> String {
    let line = summary.lines().next().unwrap_or_default();
    let numbers = regex::Regex::new(r"\d+").expect("regex");
    let line = numbers.replace_all(line, "N");
    let short: String = line.chars().take(120).collect();
    short.trim().to_lowercase()
}

fn short_key(s: &str) -> String {
    use sha2::Digest;
    let d = sha2::Sha256::digest(s.as_bytes());
    d.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// Tasks that failed the same way, problems that keep coming back, tasks
/// waiting on you for days, and asks you repeat that could be a schedule.
pub fn from_history(
    store: &Store,
    now: DateTime<Utc>,
    zone: Tz,
) -> Result<(Vec<Candidate>, Checked)> {
    let mut checked = Checked::new("forge");
    let mut out = Vec::new();
    let week = now - Duration::days(7);
    let problems: Vec<_> = store
        .list_problems(500, true)?
        .into_iter()
        .filter(|p| p.last_at >= week)
        .collect();
    checked
        .looked_at
        .push(format!("{} problems from the last week", problems.len()));
    let tasks = store.list_tasks(None)?;
    let titles: HashMap<i64, &str> = tasks.iter().map(|t| (t.id, t.title.as_str())).collect();
    let task_line = |id: i64, what: &str| {
        let title = titles.get(&id).copied().unwrap_or("(task removed)");
        let title: String = title.chars().take(70).collect();
        Evidence::new(format!("#{id} {title}: {what}")).link(format!("#/tasks/{id}"))
    };
    // Tasks that stopped at the same error.
    type Failed = Vec<(i64, DateTime<Utc>)>;
    let mut by_shape: BTreeMap<String, (String, Failed)> = BTreeMap::new();
    for p in problems.iter().filter(|p| p.source == "task") {
        let Some(task) = p.task_id else { continue };
        let e = by_shape.entry(error_shape(&p.summary)).or_insert_with(|| {
            (
                p.summary.lines().next().unwrap_or_default().to_string(),
                vec![],
            )
        });
        match e.1.iter_mut().find(|x| x.0 == task) {
            Some(x) => x.1 = x.1.max(p.last_at),
            None => e.1.push((task, p.last_at)),
        }
    }
    for (shape, (summary, mut failed)) in by_shape {
        if failed.len() < 2 {
            continue;
        }
        failed.sort_unstable();
        let tasks: Vec<i64> = failed.iter().map(|x| x.0).collect();
        let summary: String = summary.chars().take(160).collect();
        let shown = list_ids(&tasks[..tasks.len().min(5)]);
        let mut evidence = vec![Evidence::new(format!("The error: {summary}")).link("#/problems")];
        evidence.extend(
            failed
                .iter()
                .take(8)
                .map(|(id, at)| task_line(*id, "stopped at this error").at(*at)),
        );
        out.push(Candidate {
            key: format!("forge:repeat:{}", short_key(&shape)),
            source: "forge".into(),
            kind: "repeat-failure".into(),
            title: format!("{} tasks failed the same way this week", tasks.len()),
            detail: format!("{shown} all stopped at \u{201c}{summary}\u{201d}."),
            fix: format!(
                "Tasks {shown} all failed this week with the same error:\n\n{summary}\n\nFind the cause. If it is in Forge's setup (for example a missing Python package in the shared container, a missing tool or a setting), fix that and say what you changed. Do not rerun the tasks; say which ones should be run again."
            ),
            link: Some("#/problems".into()),
            estimate: "About 5 min".into(),
            weight: 0.6 + 0.1 * (tasks.len().min(4) as f64),
            evidence,
            outcome: "Starts a task that works out why these tasks hit the same error. If the cause is in Forge's setup (a missing package in the shared container, a tool, a setting) it fixes that and tells you what it changed. It does not rerun your tasks; it tells you which ones to run again.".into(),
            ..Default::default()
        });
    }
    // The same problem outside tasks, again and again.
    for p in problems
        .iter()
        .filter(|p| p.source != "task" && p.count >= 5)
    {
        out.push(Candidate {
            key: format!("forge:again:{}:{}", p.source, short_key(&error_shape(&p.summary))),
            source: "forge".into(),
            kind: "repeat-problem".into(),
            title: format!("\u{201c}{}\u{201d} keeps going wrong", p.source),
            detail: format!(
                "It happened {} times since {}: {}",
                p.count,
                p.first_at.with_timezone(&zone).format("%a %-d %b"),
                p.summary.lines().next().unwrap_or_default()
            ),
            fix: format!(
                "Forge's {} keeps failing with this problem ({} times):\n\n{}\n\n{}\n\nWork out why and suggest a fix. Change nothing outside Forge's own settings without asking.",
                p.source, p.count, p.summary, p.detail
            ),
            link: Some("#/problems".into()),
            weight: 0.6,
            evidence: vec![
                Evidence::new(format!(
                    "{} times, first {}, last {}",
                    p.count,
                    p.first_at.with_timezone(&zone).format("%a %-d %b %H:%M"),
                    p.last_at.with_timezone(&zone).format("%a %-d %b %H:%M")
                ))
                .link("#/problems")
                .at(p.last_at),
                Evidence::new(format!(
                    "The problem: {}",
                    p.summary.lines().next().unwrap_or_default().chars().take(200).collect::<String>()
                )),
            ],
            outcome: format!(
                "Starts a task that reads this problem's log and works out why Forge's {} keeps failing. It suggests a fix and changes nothing outside Forge's own settings without asking you.",
                p.source
            ),
            ..Default::default()
        });
    }
    checked.looked_at.push(format!("{} tasks", tasks.len()));
    // Tasks waiting on you for days.
    let waiting: Vec<&crate::store::Task> = tasks
        .iter()
        .filter(|t| t.status == TaskStatus::Waiting && now - t.updated_at > Duration::days(2))
        .collect();
    let stuck: Vec<i64> = waiting.iter().map(|t| t.id).collect();
    if !stuck.is_empty() {
        out.push(Candidate {
            key: "forge:stuck".into(),
            source: "forge".into(),
            kind: "waiting-on-you".into(),
            title: if stuck.len() == 1 {
                format!("Task #{} has waited for you for days", stuck[0])
            } else {
                format!("{} tasks have waited for you for days", stuck.len())
            },
            detail: format!(
                "{} wait for an answer or a decision. Answer them on Home, or cancel the ones you no longer need.",
                list_ids(&stuck[..stuck.len().min(6)])
            ),
            link: Some("#/".into()),
            weight: 0.5,
            evidence: waiting
                .iter()
                .take(8)
                .map(|t| task_line(t.id, "waiting for you since").at(t.updated_at))
                .collect(),
            outcome: "Nothing to run. Show me opens Home, where these tasks wait for your answer; this card goes away once none has waited for days.".into(),
            ..Default::default()
        });
    }
    // Asks you make on several days that could be a schedule.
    let mut asks: BTreeMap<String, Vec<&crate::store::Task>> = BTreeMap::new();
    for t in tasks.iter().filter(|t| {
        t.batch.is_none()
            && t.parent_id.is_none()
            && t.epic_id.is_none()
            && now - t.created_at < Duration::days(14)
    }) {
        let words: Vec<String> = t
            .title
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 2)
            .take(6)
            .map(str::to_string)
            .collect();
        if words.len() >= 2 {
            asks.entry(words.join(" ")).or_default().push(t);
        }
    }
    for (words, list) in asks {
        let days: HashSet<NaiveDate> = list
            .iter()
            .map(|t| t.created_at.with_timezone(&zone).date_naive())
            .collect();
        if days.len() < 3 {
            continue;
        }
        let mut hours: Vec<u32> = list
            .iter()
            .map(|t| {
                use chrono::Timelike;
                t.created_at.with_timezone(&zone).hour()
            })
            .collect();
        hours.sort_unstable();
        let hour = hours[hours.len() / 2];
        let example = list[0];
        let evidence = list
            .iter()
            .take(8)
            .map(|t| task_line(t.id, "asked").at(t.created_at))
            .collect();
        out.push(Candidate {
            key: format!("forge:habit:{}", short_key(&words)),
            source: "forge".into(),
            kind: "habit".into(),
            title: format!("You asked for \u{201c}{}\u{201d} on {} days", example.title.trim(), days.len()),
            detail: format!(
                "Make it a schedule at {hour}:00 every day, so it is ready when you look?"
            ),
            fix: format!(
                "Make a schedule that runs this every day at {hour}:00, using the create_schedule tool:\n\n{}",
                example.spec.trim()
            ),
            project: Some(example.project.clone()),
            estimate: "About 1 min".into(),
            weight: 0.55,
            evidence,
            outcome: format!(
                "Makes a schedule in {} that runs this ask every day at {hour}:00, the way you last asked it. Nothing else changes; you can edit or stop it on the Schedules page.",
                example.project
            ),
            ..Default::default()
        });
    }
    checked.found = out.len();
    Ok((out, checked))
}

// ---------- project folders ----------

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C").arg(root).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    let out = cmd.output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Uncommitted changes left for days, many TODO notes, and the last
/// task's checks failing, in each project folder.
pub fn from_projects(store: &Store, now: DateTime<Utc>) -> Result<(Vec<Candidate>, Checked)> {
    let mut checked = Checked::new("projects");
    let mut out = Vec::new();
    let tasks = store.list_tasks(None)?;
    for p in store.list_projects()? {
        let Some(root) = p.root.as_deref().map(PathBuf::from) else {
            continue;
        };
        if !root.join(".git").exists() {
            continue;
        }
        checked
            .looked_at
            .push(format!("{} ({})", p.name, root.display()));
        // Changes nobody committed.
        if let Some(status) = git(&root, &["status", "--porcelain"]) {
            let files: Vec<&str> = status
                .lines()
                .filter_map(|l| l.get(3..))
                .filter(|f| !f.is_empty())
                .collect();
            let changed: Vec<(&str, &str, Option<DateTime<Utc>>)> = status
                .lines()
                .filter(|l| l.len() > 3)
                .map(|l| {
                    let file = &l[3..];
                    let at = std::fs::metadata(root.join(file.trim_matches('"')))
                        .and_then(|m| m.modified())
                        .ok()
                        .map(DateTime::<Utc>::from);
                    (l[..2].trim(), file, at)
                })
                .collect();
            let newest = changed.iter().filter_map(|c| c.2).max();
            if let Some(newest) = newest {
                let age = now - newest;
                if files.len() >= 3 && age > Duration::days(3) {
                    let mut evidence: Vec<Evidence> = changed
                        .iter()
                        .take(10)
                        .map(|(code, file, at)| {
                            let what = match *code {
                                "??" => "new, never committed",
                                "D" => "deleted",
                                "A" => "added",
                                "R" => "renamed",
                                _ => "changed",
                            };
                            let e = Evidence::new(format!("{file}: {what}"));
                            match at {
                                Some(t) => e.at(*t),
                                None => e,
                            }
                        })
                        .collect();
                    if changed.len() > 10 {
                        evidence.push(Evidence::new(format!("and {} more", changed.len() - 10)));
                    }
                    out.push(Candidate {
                        key: format!("projects:uncommitted:{}", p.name),
                        source: "projects".into(),
                        kind: "uncommitted".into(),
                        title: format!("{}: {} files changed and not committed for {} days", p.name, files.len(), age.num_days()),
                        detail: "Work left half done, or forgotten? A task can sort the changes into commits for you to check.".into(),
                        fix: format!(
                            "In {}, look at the uncommitted changes. Group them into sensible commits and suggest a message for each; point out anything that looks unfinished or accidental. Do not commit or discard anything.",
                            root.display()
                        ),
                        project: Some(p.name.clone()),
                        estimate: "About 5 min".into(),
                        weight: 0.45,
                        evidence,
                        outcome: format!(
                            "Starts a task in {} that reads the uncommitted changes, groups them into sensible commits with a message for each, and points out anything that looks unfinished or accidental. It commits nothing and discards nothing; you get the list to act on.",
                            p.name
                        ),
                        ..Default::default()
                    });
                }
            }
        }
        // TODO notes.
        if let Some(todos) = git(&root, &["grep", "-I", "-n", "-E", r"\b(TODO|FIXME)\b"]) {
            let n = todos.lines().count();
            if n >= 5 {
                let mut evidence: Vec<Evidence> = todos
                    .lines()
                    .take(10)
                    .map(|l| {
                        // file:line:text
                        let mut parts = l.splitn(3, ':');
                        let (f, n, text) = (
                            parts.next().unwrap_or_default(),
                            parts.next().unwrap_or_default(),
                            parts.next().unwrap_or_default().trim(),
                        );
                        let text: String = text.chars().take(100).collect();
                        Evidence::new(format!("{f}:{n}: {text}"))
                    })
                    .collect();
                if n > 10 {
                    evidence.push(Evidence::new(format!("and {} more", n - 10)));
                }
                out.push(Candidate {
                    key: format!("projects:todo:{}", p.name),
                    source: "projects".into(),
                    kind: "todos".into(),
                    title: format!("{}: {n} TODO notes", p.name),
                    detail: "Some are probably quick. A task can fix the small ones on a new branch and list the rest.".into(),
                    fix: format!(
                        "Go through the TODO and FIXME notes in {}. Fix the small, clear ones on a new branch, run the checks, and list the rest with a line on what each needs.",
                        root.display()
                    ),
                    project: Some(p.name.clone()),
                    estimate: "About 15 min · on a branch, nothing merged".into(),
                    weight: 0.35,
                    evidence,
                    outcome: format!(
                        "Starts a task in {} that fixes the small, clear TODO notes on a new branch and runs the project's checks. Nothing is merged: you review the changes, and it lists the bigger ones with what each needs.",
                        p.name
                    ),
                    ..Default::default()
                });
            }
        }
        // The project's last checked task.
        let last = tasks
            .iter()
            .filter(|t| t.project == p.name)
            .filter_map(|t| {
                store
                    .list_runs(Some(t.id))
                    .ok()
                    .and_then(|r| r.into_iter().last())
                    .map(|r| (t, r))
            })
            .filter(|(_, r)| matches!(store.run_checks(r.id), Ok((Some(_), _))))
            .max_by_key(|(_, r)| r.started_at);
        if let Some((t, r)) = last {
            if let Ok((Some(false), _)) = store.run_checks(r.id) {
                if !matches!(
                    t.status,
                    TaskStatus::Running | TaskStatus::Queued | TaskStatus::HandedBack
                ) {
                    let mut evidence = vec![Evidence::new(format!(
                        "#{} {}: checks failed on its last run",
                        t.id, t.title
                    ))
                    .link(format!("#/tasks/{}", t.id))
                    .at(r.started_at)];
                    if let Some(c) = &p.check_cmd {
                        evidence.push(Evidence::new(format!("The check: {c}")));
                    }
                    let since = tasks
                        .iter()
                        .filter(|x| x.project == p.name && x.id > t.id)
                        .count();
                    if since == 0 {
                        evidence.push(Evidence::new("No newer task in this project yet"));
                    }
                    out.push(Candidate {
                        key: format!("projects:checks:{}", p.name),
                        source: "projects".into(),
                        kind: "failing-checks".into(),
                        title: format!("{}: checks fail since task #{}", p.name, t.id),
                        detail: format!(
                            "The project's check{} failed on the last checked run ({}). Fix it on a new branch; you review the diff.",
                            p.check_cmd.as_deref().map(|c| format!(" ({c})")).unwrap_or_default(),
                            t.title
                        ),
                        fix: format!(
                            "The checks{} fail in {} since task #{} \"{}\". Find out why and fix them on a new branch. Change only what the fix needs.",
                            p.check_cmd.as_deref().map(|c| format!(" ({c})")).unwrap_or_default(),
                            root.display(),
                            t.id,
                            t.title
                        ),
                        project: Some(p.name.clone()),
                        estimate: "About 15 min · on a branch, nothing merged".into(),
                        weight: 0.75,
                        evidence,
                        outcome: format!(
                            "Starts a task in {} that runs the checks, finds why they fail and fixes only that, on a new branch. Nothing is merged: you get the diff to review on the task page.",
                            p.name
                        ),
                        ..Default::default()
                    });
                }
            }
        }
    }
    if checked.looked_at.is_empty() {
        checked.note = Some("no project has a git folder set".into());
    }
    checked.found = out.len();
    Ok((out, checked))
}

// ---------- this PC ----------

/// A drive filling up, and models nobody has used for a month.
pub fn from_pc(
    store: &Store,
    data_dir: &Path,
    now: DateTime<Utc>,
) -> Result<(Vec<Candidate>, Checked)> {
    let mut checked = Checked::new("pc");
    let mut out = Vec::new();
    // Models with no run for 30 days.
    let runs = store.list_runs(None)?;
    let mut last_used: HashMap<String, DateTime<Utc>> = HashMap::new();
    for r in &runs {
        let e = last_used.entry(r.model.clone()).or_insert(r.started_at);
        if r.started_at > *e {
            *e = r.started_at;
        }
    }
    let month = now - Duration::days(30);
    let mut unused: Vec<(String, u64)> = store
        .list_models(None)?
        .into_iter()
        .filter(|m| m.first_seen < month && last_used.get(&m.name).map_or(true, |t| *t < month))
        .filter_map(|m| m.size_mb.map(|s| (m.name, s)))
        .collect();
    let model_line = |(name, mb): &(String, u64)| {
        let e = Evidence::new(format!(
            "{name}: {}, {}",
            crate::resources::fmt_mb(*mb),
            if last_used.contains_key(name) {
                "last ran"
            } else {
                "never ran in Forge"
            }
        ))
        .link("#/models");
        match last_used.get(name) {
            Some(t) => e.at(*t),
            None => e,
        }
    };
    unused.sort_by_key(|u| std::cmp::Reverse(u.1));
    checked
        .looked_at
        .push("models and when each last ran".into());
    let unused_mb: u64 = unused.iter().map(|u| u.1).sum();
    // Drives.
    let disks = sysinfo::Disks::new_with_refreshed_list();
    checked.looked_at.push("free space on each drive".into());
    for d in disks.list() {
        let total = d.total_space();
        if total < 10 << 30 {
            continue;
        }
        let used = total.saturating_sub(d.available_space());
        let pct = (used as f64 * 100.0 / total as f64).round() as u64;
        if pct < 90 {
            continue;
        }
        let name = d.mount_point().display().to_string();
        let holds_data = data_dir.starts_with(d.mount_point());
        let mut detail = format!(
            "{} GB free of {} GB.",
            d.available_space() >> 30,
            total >> 30
        );
        let mut evidence = vec![Evidence::new(format!(
            "{name}: {} GB used, {} GB free, {} GB in all",
            used >> 30,
            d.available_space() >> 30,
            total >> 30
        ))];
        if holds_data {
            evidence.push(Evidence::new("Forge's data and models are on this drive"));
            evidence.extend(unused.iter().take(5).map(model_line));
        }
        if holds_data && unused_mb > 0 {
            detail.push_str(&format!(
                " {} models unused for 30+ days take {}. Remove them from the Models page; it shows the list first.",
                unused.len(),
                crate::resources::fmt_mb(unused_mb)
            ));
        }
        out.push(Candidate {
            key: format!("pc:disk:{name}"),
            source: "pc".into(),
            kind: "disk".into(),
            title: format!("{name} is {pct}% full"),
            detail,
            link: Some(if holds_data { "#/models" } else { "#/system" }.into()),
            weight: if pct >= 95 { 0.85 } else { 0.6 },
            evidence,
            outcome: if holds_data && unused_mb > 0 {
                "Nothing to run. Show me opens the Models page, which lists what each unused model takes before you remove any. Forge deletes nothing by itself.".into()
            } else {
                "Nothing to run. Show me opens This PC with the drives. Forge deletes nothing by itself.".into()
            },
            ..Default::default()
        });
    }
    if !unused.is_empty() && unused_mb >= 4096 {
        let names: Vec<String> = unused.iter().take(5).map(|u| u.0.clone()).collect();
        out.push(Candidate {
            key: "pc:unused-models".into(),
            source: "pc".into(),
            kind: "unused-models".into(),
            title: format!(
                "{} models unused for 30+ days take {}",
                unused.len(),
                crate::resources::fmt_mb(unused_mb)
            ),
            detail: format!(
                "{}. Remove them from the Models page; it shows the list first.",
                names.join(", ")
            ),
            link: Some("#/models".into()),
            weight: 0.35,
            evidence: unused.iter().take(10).map(model_line).collect(),
            outcome: "Nothing to run. Show me opens the Models page, which lists these with their sizes; you choose what to remove there.".into(),
            ..Default::default()
        });
    }
    checked.found = out.len();
    Ok((out, checked))
}

// ---------- apps misbehaving ----------

/// One crash or hang of a program.
#[derive(Debug, Clone, PartialEq)]
pub struct AppEvent {
    pub app: String,
    pub hang: bool,
    /// The part that failed, for a crash (a DLL), when known.
    pub module: Option<String>,
    pub code: Option<String>,
}

/// Crashes and hangs in the text `wevtutil qe Application /f:text` prints
/// (events 1000 "Application Error" and 1002 "Application Hang").
pub fn parse_app_events(text: &str) -> Vec<AppEvent> {
    let mut out = Vec::new();
    for block in text.split("Event[").skip(1) {
        let field = |name: &str| {
            block.lines().find_map(|l| {
                let l = l.trim();
                l.strip_prefix(name).map(|v| v.trim().to_string())
            })
        };
        let id = field("Event ID:").unwrap_or_default();
        let desc_start = block
            .find("Description:")
            .map(|i| &block[i + 12..])
            .unwrap_or("");
        let desc_field = |name: &str| {
            desc_start.lines().find_map(|l| {
                let l = l.trim();
                l.strip_prefix(name)
                    .map(|v| v.trim().trim_end_matches(',').to_string())
            })
        };
        match id.as_str() {
            "1000" => {
                if let Some(app) = desc_field("Faulting application name:") {
                    let app = app.split(',').next().unwrap_or_default().trim().to_string();
                    let module = desc_field("Faulting module name:")
                        .map(|m| m.split(',').next().unwrap_or_default().trim().to_string());
                    out.push(AppEvent {
                        app,
                        hang: false,
                        module,
                        code: desc_field("Exception code:"),
                    });
                }
            }
            "1002" => {
                let line = desc_start
                    .lines()
                    .map(str::trim)
                    .find(|l| l.starts_with("The program "));
                if let Some(l) = line {
                    let app = l["The program ".len()..]
                        .split_whitespace()
                        .next()
                        .unwrap_or_default();
                    if !app.is_empty() {
                        out.push(AppEvent {
                            app: app.to_string(),
                            hang: true,
                            module: None,
                            code: None,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Crash and hang events from the last week, from the Windows event log.
#[cfg(windows)]
fn app_events() -> Result<Vec<AppEvent>> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("wevtutil")
        .args([
            "qe",
            "Application",
            "/q:*[System[(EventID=1000 or EventID=1002) and TimeCreated[timediff(@SystemTime) <= 604800000]]]",
            "/f:text",
            "/c:300",
            "/rd:true",
        ])
        .creation_flags(0x0800_0000)
        .output()
        .context("could not read the Windows event log")?;
    Ok(parse_app_events(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(not(windows))]
fn app_events() -> Result<Vec<AppEvent>> {
    Ok(Vec::new())
}

/// Crash dumps Windows kept in the last week, by program.
fn crash_dumps(now: DateTime<Utc>) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    let Some(dir) = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("CrashDumps"))
    else {
        return out;
    };
    let Ok(read) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in read.flatten() {
        let Ok(m) = e.metadata() else { continue };
        let recent = m
            .modified()
            .map(|t| now - DateTime::<Utc>::from(t) < Duration::days(7))
            .unwrap_or(false);
        if !recent {
            continue;
        }
        // Dumps are named like app.exe.1234.dmp.
        let name = e.file_name().to_string_lossy().to_string();
        if let Some(i) = name.to_lowercase().find(".exe") {
            *out.entry(name[..i + 4].to_string()).or_insert(0) += 1;
        }
    }
    out
}

/// Programs that kept the PC busy, a day at a time (written by the
/// service once a minute, see `note_busy`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BusyLog {
    /// Day (YYYY-MM-DD) → program → minutes it used a lot.
    pub days: BTreeMap<String, BTreeMap<String, BusyApp>>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BusyApp {
    /// Minutes above a quarter of the CPU.
    pub cpu_minutes: u32,
    /// Minutes holding more than 8 GB of RAM.
    pub ram_minutes: u32,
    pub peak_ram_mb: u64,
}

/// A quarter of the whole CPU.
const BUSY_CPU: f32 = 25.0;
/// 8 GB.
const BUSY_RAM_MB: u64 = 8192;

fn busy_path(data_dir: &Path) -> PathBuf {
    data_dir.join("noticed").join("busy.json")
}

/// Note which programs are busy now. Called once a minute; keeps a week.
pub fn note_busy(
    data_dir: &Path,
    reading: &crate::resources::Reading,
    today: NaiveDate,
) -> Result<()> {
    let busy: Vec<_> = reading
        .others
        .top
        .iter()
        .filter(|a| a.cpu_percent >= BUSY_CPU || a.ram_mb >= BUSY_RAM_MB)
        .collect();
    if busy.is_empty() {
        return Ok(());
    }
    let path = busy_path(data_dir);
    let mut log: BusyLog = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let day = log.days.entry(today.to_string()).or_default();
    for a in busy {
        let e = day.entry(a.name.clone()).or_default();
        if a.cpu_percent >= BUSY_CPU {
            e.cpu_minutes += 1;
        }
        if a.ram_mb >= BUSY_RAM_MB {
            e.ram_minutes += 1;
        }
        e.peak_ram_mb = e.peak_ram_mb.max(a.ram_mb);
    }
    let oldest = (today - Duration::days(7)).to_string();
    log.days.retain(|d, _| *d >= oldest);
    std::fs::create_dir_all(path.parent().expect("has a parent"))?;
    std::fs::write(&path, serde_json::to_vec(&log)?)?;
    Ok(())
}

/// Programs that crashed or hung, and programs that kept the CPU or RAM
/// busy for hours.
pub fn from_apps(data_dir: &Path, now: DateTime<Utc>) -> Result<(Vec<Candidate>, Checked)> {
    let mut checked = Checked::new("apps");
    let mut out = Vec::new();
    let events = match app_events() {
        Ok(e) => e,
        Err(e) => {
            checked.note = Some(format!("{e:#}"));
            Vec::new()
        }
    };
    if cfg!(windows) {
        checked
            .looked_at
            .push("Windows event log: crashes and hangs in the last week".into());
        checked
            .looked_at
            .push("crash dumps in the last week".into());
    }
    let mut crashes = crash_dumps(now);
    let mut hangs: HashMap<String, usize> = HashMap::new();
    let mut modules: HashMap<String, HashMap<String, usize>> = HashMap::new();
    let dumps = crashes.clone();
    let mut codes: HashMap<String, String> = HashMap::new();
    let mut from_log: HashMap<String, usize> = HashMap::new();
    for e in &events {
        if e.hang {
            *hangs.entry(e.app.clone()).or_insert(0) += 1;
        } else {
            *from_log.entry(e.app.clone()).or_insert(0) += 1;
            if let Some(m) = &e.module {
                *modules
                    .entry(e.app.clone())
                    .or_default()
                    .entry(m.clone())
                    .or_insert(0) += 1;
            }
            if let Some(c) = &e.code {
                codes.insert(e.app.clone(), c.clone());
            }
        }
    }
    // A crash is usually both logged and dumped; count the larger.
    for (app, n) in &from_log {
        let e = crashes.entry(app.clone()).or_insert(0);
        *e = (*e).max(*n);
    }
    for (app, n) in crashes {
        if n < 2 {
            continue;
        }
        let module = modules
            .get(&app)
            .and_then(|m| m.iter().max_by_key(|x| x.1))
            .map(|x| x.0.clone());
        let code = codes.get(&app).cloned();
        let mut what = Vec::new();
        if let Some(m) = &module {
            what.push(format!("failing part {m}"));
        }
        if let Some(c) = &code {
            what.push(format!("code {c}"));
        }
        let what = if what.is_empty() {
            String::new()
        } else {
            format!(" ({})", what.join(", "))
        };
        let mut evidence = Vec::new();
        if let Some(n) = from_log.get(&app) {
            evidence.push(Evidence::new(format!(
                "Windows event log: {n} \u{201c}Application Error\u{201d} events (ID 1000) in the last 7 days"
            )));
        }
        if let Some(n) = dumps.get(&app) {
            evidence.push(Evidence::new(format!(
                "{n} crash dump file(s) in %LOCALAPPDATA%\\CrashDumps from the last 7 days"
            )));
        }
        if let Some(m) = modules.get(&app) {
            let mut m: Vec<_> = m.iter().collect();
            m.sort_by_key(|x| std::cmp::Reverse(*x.1));
            for (part, k) in m.into_iter().take(3) {
                evidence.push(Evidence::new(format!("Failing part {part}: {k} time(s)")));
            }
        }
        if let Some(c) = &code {
            evidence.push(Evidence::new(format!("Last exception code {c}")));
        }
        out.push(Candidate {
            key: format!("apps:crash:{}", app.to_lowercase()),
            source: "apps".into(),
            kind: "app-crash".into(),
            title: format!("{app} crashed {n} times this week"),
            detail: format!("Windows logged the crashes{what}. A task can look up known causes and safe fixes; it changes nothing on the PC."),
            fix: format!(
                "{app} crashed {n} times on this Windows PC in the last week{what}. Search for known causes of this crash and list safe steps to fix it, most likely first (updates, drivers, settings, add-ons). Do not change anything on the PC; I will choose what to try."
            ),
            estimate: "About 5 min · reads the web".into(),
            weight: 0.5 + 0.05 * (n.min(6) as f64),
            evidence,
            outcome: format!("Starts a task that searches the web for known causes of {app} crashing this way and lists safe fixes, most likely first. It changes nothing on the PC; you pick what to try."),
            ..Default::default()
        });
    }
    for (app, n) in hangs {
        if n < 3 {
            continue;
        }
        out.push(Candidate {
            key: format!("apps:hang:{}", app.to_lowercase()),
            source: "apps".into(),
            kind: "app-hang".into(),
            title: format!("{app} stopped responding {n} times this week"),
            detail: "A task can look up why it freezes and what usually helps; it changes nothing on the PC.".into(),
            fix: format!(
                "{app} stopped responding {n} times on this Windows PC in the last week. Search for known causes of it freezing and list safe steps to fix it, most likely first. Do not change anything on the PC."
            ),
            estimate: "About 5 min · reads the web".into(),
            weight: 0.45,
            evidence: vec![Evidence::new(format!(
                "Windows event log: {n} \u{201c}Application Hang\u{201d} events (ID 1002) in the last 7 days"
            ))],
            outcome: format!("Starts a task that searches the web for why {app} freezes and lists what usually helps, most likely first. It changes nothing on the PC."),
            ..Default::default()
        });
    }
    // Programs that kept the PC busy.
    let log: BusyLog = std::fs::read(busy_path(data_dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    checked
        .looked_at
        .push(format!("busy programs on {} day(s)", log.days.len()));
    let mut totals: BTreeMap<String, (u32, u32, u64, usize)> = BTreeMap::new();
    let mut per_day: BTreeMap<String, Vec<Evidence>> = BTreeMap::new();
    for (date, day) in &log.days {
        for (app, b) in day {
            let mut parts = Vec::new();
            if b.cpu_minutes > 0 {
                parts.push(format!("{} min above a quarter of the CPU", b.cpu_minutes));
            }
            if b.ram_minutes > 0 {
                parts.push(format!("{} min holding over 8 GB of RAM", b.ram_minutes));
            }
            parts.push(format!("peak {}", crate::resources::fmt_mb(b.peak_ram_mb)));
            per_day
                .entry(app.clone())
                .or_default()
                .push(Evidence::new(format!("{date}: {}", parts.join(", "))));
            let t = totals.entry(app.clone()).or_default();
            t.0 += b.cpu_minutes;
            t.1 += b.ram_minutes;
            t.2 = t.2.max(b.peak_ram_mb);
            if b.cpu_minutes >= 60 || b.ram_minutes >= 120 {
                t.3 += 1;
            }
        }
    }
    for (app, (cpu, ram, peak, days)) in totals {
        if days < 2 {
            continue;
        }
        let what = if cpu >= 60 {
            format!("used a quarter or more of the CPU for {} h", cpu / 60)
        } else {
            format!(
                "held {} of RAM for {} h",
                crate::resources::fmt_mb(peak),
                ram / 60
            )
        };
        out.push(Candidate {
            key: format!("apps:busy:{}", app.to_lowercase()),
            source: "apps".into(),
            kind: "app-busy".into(),
            title: format!("{app} {what} this week"),
            detail: format!("On {days} days. If it should be idle, a task can find out what it is doing and how to calm it down."),
            fix: format!(
                "On this Windows PC, {app} {what} over the last week, on {days} days. Find out what this program does in the background, whether that is normal, and safe settings that make it use less. Do not change anything on the PC."
            ),
            estimate: "About 5 min · reads the web".into(),
            weight: 0.4,
            evidence: per_day.remove(&app).unwrap_or_default(),
            outcome: format!("Starts a task that finds out what {app} does in the background, whether this much is normal, and which safe settings make it use less. It changes nothing on the PC."),
            ..Default::default()
        });
    }
    checked.found = out.len();
    Ok((out, checked))
}

// ---------- watched folders ----------

/// Files piling up in folders you watch, such as Downloads.
pub fn from_folders(folders: &[String], now: DateTime<Utc>) -> (Vec<Candidate>, Checked) {
    let mut checked = Checked::new("folders");
    let mut out = Vec::new();
    for f in folders {
        let dir = PathBuf::from(f);
        let Ok(read) = std::fs::read_dir(&dir) else {
            checked.note = Some(format!("could not open {f}"));
            continue;
        };
        checked.looked_at.push(f.clone());
        let (mut all, mut new, mut bytes) = (0usize, 0usize, 0u64);
        let mut files: Vec<(String, u64, Option<DateTime<Utc>>)> = Vec::new();
        for e in read.flatten().take(5000) {
            let Ok(m) = e.metadata() else { continue };
            if !m.is_file() {
                continue;
            }
            all += 1;
            bytes += m.len();
            files.push((
                e.file_name().to_string_lossy().into_owned(),
                m.len(),
                m.modified().ok().map(DateTime::<Utc>::from),
            ));
            let recent = m
                .modified()
                .map(|t| now - DateTime::<Utc>::from(t) < Duration::days(7))
                .unwrap_or(false);
            if recent {
                new += 1;
            }
        }
        if all >= 40 || new >= 15 {
            let mut evidence = vec![Evidence::new(format!(
                "{all} files, {} in all; {new} arrived in the last 7 days",
                crate::resources::fmt_mb(bytes >> 20)
            ))];
            files.sort_by_key(|x| std::cmp::Reverse(x.1));
            evidence.extend(files.iter().take(5).map(|(name, size, at)| {
                let e = Evidence::new(format!(
                    "Big: {name} ({})",
                    crate::resources::fmt_mb(size >> 20)
                ));
                match at {
                    Some(t) => e.at(*t),
                    None => e,
                }
            }));
            out.push(Candidate {
                key: format!("folders:{}", f.to_lowercase()),
                source: "folders".into(),
                kind: "folder-pile".into(),
                title: format!("{f} has {all} files ({})", crate::resources::fmt_mb(bytes >> 20)),
                detail: format!("{new} arrived this week. A task can suggest where each belongs and point out duplicates and old installers; it moves nothing."),
                fix: format!(
                    "Look at the files in {f}. Suggest folders and clearer names, and list duplicates and old installers that are probably not needed, with their sizes. Do not move, rename or delete anything; I will choose."
                ),
                estimate: "About 5 min".into(),
                weight: 0.3,
                evidence,
                outcome: format!("Starts a task that looks through {f} and suggests folders and clearer names, and lists duplicates and old installers with their sizes. It moves, renames and deletes nothing; you choose."),
                ..Default::default()
            });
        }
    }
    checked.found = out.len();
    (out, checked)
}

// ---------- memory ----------

/// Facts that may be out of date, and facts that clash.
pub fn from_memory(
    memory: &crate::memory::Memory,
    models: &[String],
) -> Result<(Vec<Candidate>, Checked)> {
    let mut checked = Checked::new("memory");
    let mut out = Vec::new();
    let all = memory.all()?.len();
    checked.looked_at.push(format!("{all} memory facts"));
    let stale = memory.stale(models)?;
    if stale.len() >= 2 {
        out.push(Candidate {
            key: "memory:stale".into(),
            source: "memory".into(),
            kind: "memory-stale".into(),
            title: format!("{} memory facts may be out of date", stale.len()),
            detail: stale
                .iter()
                .take(3)
                .map(|(f, why)| {
                    format!(
                        "\u{201c}{}\u{201d}: {}",
                        f.body.chars().take(80).collect::<String>(),
                        why.join("; ")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
            link: Some("#/memory".into()),
            weight: 0.35,
            evidence: stale
                .iter()
                .take(8)
                .map(|(f, why)| {
                    Evidence::new(format!(
                        "\u{201c}{}\u{201d}: {}",
                        f.body.chars().take(100).collect::<String>(),
                        why.join("; ")
                    ))
                    .link("#/memory")
                })
                .collect(),
            outcome:
                "Nothing to run. Show me opens Memory, where you confirm, fix or retire each fact."
                    .into(),
            ..Default::default()
        });
    }
    let clashes = memory.conflicts();
    if !clashes.is_empty() {
        out.push(Candidate {
            key: "memory:clash".into(),
            source: "memory".into(),
            kind: "memory-clash".into(),
            title: format!("{} memory facts disagree", clashes.len() * 2),
            detail: "Tasks may get mixed messages until you settle which is right.".into(),
            link: Some("#/memory".into()),
            weight: 0.45,
            evidence: clashes
                .iter()
                .take(5)
                .map(|(c, facts)| {
                    let said: Vec<String> = facts
                        .iter()
                        .map(|f| {
                            format!(
                                "\u{201c}{}\u{201d}",
                                f.body.chars().take(70).collect::<String>()
                            )
                        })
                        .collect();
                    Evidence::new(format!("{} {}", c.question, said.join(" vs "))).link("#/memory")
                })
                .collect(),
            outcome: "Nothing to run. Show me opens Memory, where you pick which fact is right."
                .into(),
            ..Default::default()
        });
    }
    checked.found = out.len();
    Ok((out, checked))
}

// ---------- connections ----------

/// A connection Noticed read on its look that did not work: the link
/// changed, the key expired or the service is down.
pub fn from_connection_reads(
    reads: &[(
        crate::connections::Connection,
        std::result::Result<usize, String>,
    )],
) -> (Vec<Candidate>, Checked) {
    let mut checked = Checked::new("connections");
    let mut out = Vec::new();
    for (c, r) in reads {
        checked
            .looked_at
            .push(format!("{} ({})", c.title(), c.kind.label()));
        let Err(why) = r else { continue };
        let fix_hint = match &c.kind {
            crate::connections::Kind::WebApi { secret, .. } if why.contains("refused") => format!(
                "The key in {secret} may have expired: make a new one and save it with forge secrets set {}.",
                secret.trim_start_matches("secret:")
            ),
            _ => "Open it on the Connections page and press Test it; if the address changed, paste the new one.".into(),
        };
        out.push(Candidate {
            key: format!("connections:broken:{}", c.name),
            source: "connections".into(),
            kind: "connection-broken".into(),
            title: format!("Your {} connection stopped working", c.title()),
            detail: format!("Tasks and Noticed that use it get nothing from it until it is fixed. {fix_hint}"),
            link: Some("#/connections".into()),
            weight: 0.65,
            evidence: vec![Evidence::new(format!("Tonight's read: {why}")).link("#/connections")],
            outcome: "Nothing to run. Show me opens the Connections page, where Test it tries again and shows what came back.".into(),
            ..Default::default()
        });
    }
    checked.found = out.len();
    (out, checked)
}

// ---------- news ----------

/// A headline from a feed, a release page or a search.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub title: String,
    pub link: String,
    pub when: Option<DateTime<Utc>>,
    /// Where it came from, in plain words.
    pub from: String,
    pub summary: String,
}

fn tag<'a>(block: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}");
    let start = block.find(&open)?;
    let rest = &block[start + open.len()..];
    // `<title>` and not `<titles>`.
    if !rest.starts_with('>') && !rest.starts_with(' ') && !rest.starts_with('/') {
        return None;
    }
    let gt = rest.find('>')?;
    if rest[..gt].ends_with('/') {
        return Some(&rest[..gt]);
    }
    let body = &rest[gt + 1..];
    let close = format!("</{name}>");
    let end = body.find(&close)?;
    Some(&body[..end])
}

fn text_of(s: &str) -> String {
    let s = s.trim();
    let s = s
        .strip_prefix("<![CDATA[")
        .and_then(|x| x.strip_suffix("]]>"))
        .unwrap_or(s);
    // Feeds often escape the HTML inside: unescape, then drop the tags.
    let unescaped = s.replace("&lt;", "<").replace("&gt;", ">");
    let no_tags = regex::Regex::new(r"<[^>]+>")
        .expect("regex")
        .replace_all(&unescaped, " ");
    let decoded = no_tags
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_when(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    DateTime::parse_from_rfc3339(s)
        .or_else(|_| DateTime::parse_from_rfc2822(s))
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

/// Items in an RSS or Atom feed.
pub fn parse_feed(xml: &str, from: &str) -> Vec<Item> {
    let atom = xml.contains("<feed");
    let (open, close) = if atom {
        ("<entry", "</entry>")
    } else {
        ("<item", "</item>")
    };
    let href = regex::Regex::new(r#"<link[^>]*href="([^"]+)""#).expect("regex");
    let mut out = Vec::new();
    for chunk in xml.split(open).skip(1) {
        let block = chunk.split(close).next().unwrap_or_default();
        let block = format!("<x{block}");
        let Some(title) = tag(&block, "title").map(text_of).filter(|t| !t.is_empty()) else {
            continue;
        };
        let link = if atom {
            href.captures(&block)
                .map(|c| c[1].replace("&amp;", "&"))
                .unwrap_or_default()
        } else {
            tag(&block, "link").map(text_of).unwrap_or_default()
        };
        let when = ["updated", "published", "pubDate", "dc:date"]
            .iter()
            .find_map(|t| tag(&block, t).and_then(|v| parse_when(&text_of(v))));
        let summary = ["summary", "description", "content"]
            .iter()
            .find_map(|t| tag(&block, t).map(text_of))
            .unwrap_or_default();
        out.push(Item {
            title,
            link,
            when,
            from: from.to_string(),
            summary: summary.chars().take(300).collect(),
        });
    }
    out
}

/// How well a headline matches your topics, 0 to 1, by shared words.
pub fn topic_match(item: &Item, topics: &[String]) -> f64 {
    let text = format!("{} {}", item.title, item.summary).to_lowercase();
    let mut best: f64 = 0.0;
    for t in topics {
        let words: Vec<String> = t
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() > 1)
            .map(str::to_string)
            .collect();
        if words.is_empty() {
            continue;
        }
        let hit = words.iter().filter(|w| text.contains(w.as_str())).count();
        best = best.max(hit as f64 / words.len() as f64);
    }
    best
}

/// What the news part needs to reach the web and a local model.
pub struct NewsCtx<'a> {
    pub http: reqwest::Client,
    /// The Brave key, when you have one and turned search on.
    pub brave_key: Option<String>,
    pub brave_url: String,
    pub github_url: String,
    /// A local model to rank with, if any.
    pub model: Option<(&'a crate::backend::Backend, String)>,
    /// Titles of news you started or dropped before, to rank by.
    pub liked: Vec<String>,
    pub disliked: Vec<String>,
}

async fn fetch_text(http: &reqwest::Client, url: &str) -> Result<String> {
    let resp = http
        .get(url)
        .timeout(StdDuration::from_secs(20))
        .send()
        .await
        .with_context(|| format!("could not open {url}"))?;
    if !resp.status().is_success() {
        bail!("{url} returned {}", resp.status());
    }
    let bytes = resp.bytes().await?;
    Ok(String::from_utf8_lossy(&bytes[..bytes.len().min(2 << 20)]).into_owned())
}

#[derive(Deserialize)]
struct BraveNews {
    #[serde(default)]
    results: Vec<BraveNewsItem>,
}

#[derive(Deserialize)]
struct BraveNewsItem {
    title: String,
    url: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    page_age: Option<String>,
}

/// New releases of software you use, your feeds, and (only if on) a
/// search for your topics. A local model ranks them when there is one.
pub async fn from_news(
    s: &NewsSettings,
    ctx: &NewsCtx<'_>,
    now: DateTime<Utc>,
) -> (Vec<Candidate>, Checked) {
    let mut checked = Checked::new("news");
    let mut items: Vec<Item> = Vec::new();
    let mut problems = Vec::new();
    for repo in &s.releases {
        let url = format!(
            "{}/{repo}/releases.atom",
            ctx.github_url.trim_end_matches('/')
        );
        checked.looked_at.push(format!("new releases of {repo}"));
        match fetch_text(&ctx.http, &url).await {
            Ok(xml) => items.extend(
                parse_feed(&xml, &format!("{repo} releases"))
                    .into_iter()
                    .take(3)
                    .map(|mut i| {
                        i.title = format!("{repo} {}", i.title);
                        i
                    }),
            ),
            Err(e) => problems.push(format!("{e:#}")),
        }
    }
    for feed in &s.feeds {
        checked.looked_at.push(format!("feed {feed}"));
        match fetch_text(&ctx.http, feed).await {
            Ok(xml) => items.extend(parse_feed(&xml, feed).into_iter().take(30)),
            Err(e) => problems.push(format!("{e:#}")),
        }
    }
    let topics: Vec<String> = s.topics.iter().chain(&s.memory_topics).cloned().collect();
    if s.search {
        match &ctx.brave_key {
            None => {
                problems.push("web search is on, but no Brave key is set (secret 'brave')".into())
            }
            Some(key) => {
                for t in topics.iter().take(6) {
                    checked.looked_at.push(format!(
                        "web search for \u{201c}{t}\u{201d} (only these words were sent)"
                    ));
                    let resp = ctx
                        .http
                        .get(format!("{}/res/v1/news/search", ctx.brave_url))
                        .query(&[("q", t.as_str()), ("count", "8"), ("freshness", "pw")])
                        .header("X-Subscription-Token", key)
                        .header("Accept", "application/json")
                        .timeout(StdDuration::from_secs(20))
                        .send()
                        .await;
                    match resp {
                        Ok(r) if r.status().is_success() => {
                            if let Ok(b) = r.json::<BraveNews>().await {
                                items.extend(b.results.into_iter().map(|x| Item {
                                    title: text_of(&x.title),
                                    link: x.url,
                                    when: x.page_age.as_deref().and_then(parse_when),
                                    from: format!("search: {t}"),
                                    summary: text_of(&x.description),
                                }));
                            }
                        }
                        Ok(r) => problems.push(format!("Brave Search returned {}", r.status())),
                        Err(e) => problems.push(format!("could not reach Brave Search: {e}")),
                    }
                }
            }
        }
    }
    // Only fresh items, once each.
    let mut seen = HashSet::new();
    items.retain(|i| {
        i.when.map_or(true, |w| now - w < Duration::days(7))
            && seen.insert(i.link.clone())
            && !i.link.is_empty()
    });
    // Rank: releases of software you use always count; the rest by your
    // topics, then by a local model when there is one.
    let mut ranked: Vec<(f64, Item)> = items
        .into_iter()
        .map(|i| {
            let release = i.from.ends_with(" releases");
            let score = if release {
                0.55
            } else {
                0.25 + 0.4 * topic_match(&i, &topics)
            };
            (score, i)
        })
        .collect();
    if let Some((backend, model)) = &ctx.model {
        let rated =
            rate_with_model(backend, model, &ranked, &topics, &ctx.liked, &ctx.disliked).await;
        match rated {
            Ok(scores) => {
                for (i, r) in scores {
                    if let Some(x) = ranked.get_mut(i) {
                        x.0 = 0.3 * x.0 + 0.7 * r;
                    }
                }
                checked
                    .looked_at
                    .push(format!("ranked by {model} on this PC"));
            }
            Err(e) => problems.push(format!("ranking with {model}: {e:#}")),
        }
    }
    ranked.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let out: Vec<Candidate> = ranked
        .into_iter()
        .filter(|(score, _)| *score >= 0.4)
        .take(6)
        .map(|(score, i)| {
            let release = i.from.ends_with(" releases");
            Candidate {
                key: format!("news:{}", short_key(&i.link)),
                source: "news".into(),
                kind: if release { "release".into() } else { "news".into() },
                title: i.title.clone(),
                detail: if i.summary.is_empty() { format!("From {}.", i.from) } else { format!("{} ({})", i.summary.chars().take(220).collect::<String>(), i.from) },
                fix: if release {
                    format!(
                        "Read the release notes at {} and tell me in a few lines what changed that matters for how I use it, and whether I should update now. Do not install anything.",
                        i.link
                    )
                } else {
                    String::new()
                },
                evidence: vec![{
                    let e = Evidence::new(format!("{}: {}", i.from, i.title)).link(i.link.clone());
                    match i.when {
                        Some(t) => e.at(t),
                        None => e,
                    }
                }],
                outcome: if release {
                    "Starts a task that reads the release notes and tells you in a few lines what changed that matters to you, and whether to update now. It installs nothing.".into()
                } else {
                    "Nothing to run. Open goes to the article.".into()
                },
                link: Some(i.link),
                weight: score.min(1.0) * 0.8,
                ..Default::default()
            }
        })
        .collect();
    if !problems.is_empty() {
        checked.note = Some(problems.join("; "));
    }
    checked.found = out.len();
    (out, checked)
}

/// Ask a local model how interesting each headline is, 0 to 10.
async fn rate_with_model(
    backend: &crate::backend::Backend,
    model: &str,
    items: &[(f64, Item)],
    topics: &[String],
    liked: &[String],
    disliked: &[String],
) -> Result<Vec<(usize, f64)>> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let list: Vec<String> = items
        .iter()
        .take(40)
        .enumerate()
        .map(|(n, (_, i))| format!("{n}. {}", i.title))
        .collect();
    let prompt = format!(
        "Rate how interesting each headline is for this person, 0 (not at all) to 10 (must read).\n\nTheir interests: {}\nThey liked news like: {}\nThey were not interested in: {}\n\nHeadlines:\n{}\n\nReply with JSON only: {{\"scores\": [[number, score], ...]}}",
        if topics.is_empty() { "not given".to_string() } else { topics.join(", ") },
        if liked.is_empty() { "nothing yet".to_string() } else { liked.join("; ") },
        if disliked.is_empty() { "nothing yet".to_string() } else { disliked.join("; ") },
        list.join("\n")
    );
    let reply = backend
        .chat(
            model,
            &[
                crate::chat::ChatMessage::system(
                    "You rank news headlines. Reply with JSON only.".to_string(),
                ),
                crate::chat::ChatMessage::user(prompt),
            ],
            &[],
            &crate::chat::ChatOptions {
                num_ctx: Some(8192),
                temperature: Some(0.1),
                ..Default::default()
            },
            |_| {},
        )
        .await?;
    let v = json_in(&reply.content)?;
    let mut out = Vec::new();
    for pair in v
        .get("scores")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(n), Some(s)) = (
            pair.get(0).and_then(Value::as_u64),
            pair.get(1).and_then(Value::as_f64),
        ) else {
            continue;
        };
        out.push((n as usize, (s / 10.0).clamp(0.0, 1.0)));
    }
    Ok(out)
}

/// The JSON object in a model's reply, even with words or a code fence
/// around it.
pub fn json_in(text: &str) -> Result<Value> {
    let start = text.find('{').context("the model's reply had no JSON")?;
    let end = text.rfind('}').context("the model's reply had no JSON")?;
    if end < start {
        bail!("the model's reply had no JSON");
    }
    serde_json::from_str(&text[start..=end]).context("the model's reply was not valid JSON")
}

/// Topics a local model picks from your memory, for news. The facts stay on
/// this PC; only these words may reach a search.
pub async fn topics_from_memory(
    backend: &crate::backend::Backend,
    model: &str,
    facts: &[String],
) -> Result<Vec<String>> {
    if facts.is_empty() {
        return Ok(Vec::new());
    }
    let prompt = format!(
        "From these notes about a person, list up to 8 short, general news topics they would want to hear about (2 to 4 words each, such as \"local LLMs\" or \"Rust language\"). Never include names, places, addresses or anything private.\n\nNotes:\n{}\n\nReply with JSON only: {{\"topics\": [\"...\"]}}",
        facts.iter().take(80).map(|f| format!("- {f}")).collect::<Vec<_>>().join("\n")
    );
    let reply = backend
        .chat(
            model,
            &[
                crate::chat::ChatMessage::system(
                    "You pick news topics. Reply with JSON only.".to_string(),
                ),
                crate::chat::ChatMessage::user(prompt),
            ],
            &[],
            &crate::chat::ChatOptions {
                num_ctx: Some(8192),
                temperature: Some(0.2),
                ..Default::default()
            },
            |_| {},
        )
        .await?;
    let v = json_in(&reply.content)?;
    Ok(v.get("topics")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|t| t.trim().chars().take(40).collect::<String>())
        .filter(|t| !t.is_empty() && t.split_whitespace().count() <= 5)
        .take(8)
        .collect())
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
