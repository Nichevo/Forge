//! Memory: facts worth keeping between tasks, and between tools.
//!
//! Each fact is one Markdown file with a small header (type, source, date,
//! confidence, status), so you can read and edit them by hand, keep them in
//! their own private git repository, and give them to other tools: the
//! memory server (`forge memory serve`) lets opencode, Open WebUI or the
//! Claude apps search and add facts, and `forge memory export` writes one
//! file to paste into claude.ai.
//!
//! Memory is private. It lives in Forge's data folder unless `[memory] dir`
//! says otherwise, and Forge refuses a folder inside a project, so it is
//! never committed with your code. Text that looks like a secret is refused.
//! Facts that came from the web, from a task that read the web, or from
//! another tool start as `pending` and are only used once you approve them.
//!
//! A fact is `shared` or `private`. Private facts (by default, facts about
//! you) are used only by models on your own PCs: never by a cloud model,
//! never through the memory server, and never in an export.
//!
//! When git is installed, the folder is its own local git repository and
//! every change is committed, so each fact's history can be read and any
//! earlier version brought back.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::secrets::Secrets;

/// Memory settings (`[memory]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct MemoryConfig {
    /// Folder for the facts. Defaults to `memory` in Forge's data folder.
    pub dir: Option<String>,
    /// Facts added through the memory server need your approval first.
    pub approve_tool_writes: bool,
    /// When the background service has a local model tidy the memory
    /// (cron form). Empty turns it off.
    pub tidy_cron: String,
    /// Model for tidying; the router or default_model if unset.
    pub tidy_model: Option<String>,
    /// How many facts to put in a task's prompt.
    pub recall: usize,
    /// Also tidy once this many facts were added since the last tidy
    /// (0 turns it off).
    pub tidy_after_new: usize,
    /// Keep this PC's memory in step with Forge on another of your PCs:
    /// its address, such as `https://main-pc.tailnet.ts.net`. Off when
    /// unset.
    pub sync_from: Option<String>,
    /// The memory key that PC gave this one (access `pc`), as a secret
    /// reference such as `secret:memory-sync`.
    pub sync_key: Option<String>,
    /// How often to sync, in minutes.
    pub sync_minutes: u64,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            dir: None,
            approve_tool_writes: true,
            tidy_cron: "0 3 * * 0".into(),
            tidy_model: None,
            recall: 6,
            tidy_after_new: 50,
            sync_from: None,
            sync_key: None,
            sync_minutes: 15,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Active,
    /// Waiting for your approval before it is used.
    Pending,
    /// Kept for the record but no longer used.
    Archived,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Pending => "pending",
            Self::Archived => "archived",
        }
    }
}

/// Who may see a fact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Privacy {
    /// Any model may use it, and it is exported.
    #[default]
    Shared,
    /// Only models on your own PCs, and your other PCs through sync; never
    /// cloud models, other tools or exports.
    Private,
    /// Only models on this PC: never synced, served or exported.
    Local,
}

impl Privacy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Private => "private",
            Self::Local => "local",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "shared" => Some(Self::Shared),
            "private" => Some(Self::Private),
            "local" => Some(Self::Local),
            _ => None,
        }
    }

    /// The default for a new fact: facts about you are private.
    pub fn default_for(kind: &str, tags: &[String]) -> Self {
        if kind == "user" || tags.iter().any(|t| t == "about-you") {
            Self::Private
        } else {
            Self::Shared
        }
    }
}

/// One remembered fact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fact {
    pub id: String,
    /// `user`, `preference`, `project`, `reference` or `fact`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Where it came from: `you`, `task:12`, `web:<url>`, `tool:<name>`, `tidy`.
    pub source: String,
    pub date: NaiveDate,
    /// `high`, `medium` or `low`.
    pub confidence: String,
    #[serde(default)]
    pub status: Status,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub privacy: Privacy,
    /// When you last said it is still true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed: Option<NaiveDate>,
    /// The project it belongs to: only that project's tasks are given it.
    /// Empty for a fact every task may use.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project: String,
    /// For a fact Forge noticed: the words it came from.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub said: String,
    /// The facts it takes the place of once you keep it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replaces: Vec<String>,
    #[serde(skip)]
    pub body: String,
}

const KINDS: &[&str] = &["user", "preference", "project", "reference", "fact"];

/// A fact not confirmed for this many days is flagged for a look.
pub const STALE_DAYS: i64 = 90;

/// Absolute file and folder paths a fact names: `C:\\...`, `D:/...`,
/// `/home/...` or `~/...`. Windows paths are only checked on Windows.
fn mentioned_paths(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in body.split(|c: char| c.is_whitespace() || "`'\"()<>,;".contains(c)) {
        let w = raw.trim_end_matches(['.', ':', '!', '?']);
        let b = w.as_bytes();
        let windows = b.len() > 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b[2] == b'\\' || b[2] == b'/');
        let unix = (w.starts_with('/') && w[1..].contains('/') && !w.starts_with("//"))
            || w.starts_with("~/");
        if ((windows && cfg!(windows)) || (unix && !w.contains("://")))
            && !out.contains(&w.to_string())
        {
            out.push(w.to_string());
        }
    }
    out
}

/// Model names a fact names, written as Ollama does: `name:tag`, such as
/// `qwen3:30b` or `llama3.1:8b-instruct`.
fn mentioned_models(body: &str) -> Vec<String> {
    let re =
        regex::Regex::new(r"\b([a-z][a-z0-9._-]*[a-z0-9]):([0-9][a-z0-9._-]*[a-z0-9]|latest)\b")
            .expect("model pattern");
    let mut out: Vec<String> = Vec::new();
    for c in re.captures_iter(&body.to_lowercase()) {
        let m = c[0].to_string();
        // Times, ratios and addresses are not models.
        if c[1].chars().all(|ch| ch.is_ascii_digit() || ch == '.') || c[1].starts_with("http") {
            continue;
        }
        // Nor is a host and its port: "localhost:11434", "nas:8080".
        let port = c[2].len() >= 4 && c[2].chars().all(|ch| ch.is_ascii_digit());
        if port || &c[1] == "localhost" {
            continue;
        }
        if !out.contains(&m) {
            out.push(m);
        }
    }
    out
}

/// A header's `[a, b]` list.
fn list_of(v: &str) -> Vec<String> {
    v.trim_matches(['[', ']'])
        .split(',')
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Fact {
    pub fn render(&self) -> String {
        format!(
            "---\nid: {}\ntype: {}\nsource: {}\ndate: {}\n{}{}{}{}confidence: {}\nstatus: {}\nprivacy: {}\ntags: [{}]\n---\n\n{}\n",
            self.id,
            self.kind,
            self.source.replace('\n', " "),
            self.date,
            self.confirmed
                .map(|d| format!("confirmed: {d}\n"))
                .unwrap_or_default(),
            if self.project.trim().is_empty() {
                String::new()
            } else {
                format!("project: {}\n", self.project.replace('\n', " ").trim())
            },
            if self.said.trim().is_empty() {
                String::new()
            } else {
                format!("said: {}\n", one_line(&self.said))
            },
            if self.replaces.is_empty() {
                String::new()
            } else {
                format!("replaces: [{}]\n", self.replaces.join(", "))
            },
            self.confidence,
            self.status.as_str(),
            self.privacy.as_str(),
            self.tags.join(", "),
            self.body.trim()
        )
    }

    /// The day it was last known to be true: when you confirmed it, else
    /// when it was written.
    pub fn checked_on(&self) -> NaiveDate {
        self.confirmed.unwrap_or(self.date).max(self.date)
    }

    /// Why this fact may be out of date, if it may be: not confirmed in
    /// `STALE_DAYS`, or it names a file or folder that is gone, or a model
    /// that is no longer installed (`models`, when known).
    pub fn stale_reasons(&self, today: NaiveDate, models: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        let days = (today - self.checked_on()).num_days();
        if days > STALE_DAYS {
            out.push(format!("not confirmed in {days} days"));
        }
        for path in mentioned_paths(&self.body) {
            if !Path::new(&expand_home(&path)).exists() {
                out.push(format!("refers to {path}, which is not there any more"));
            }
        }
        if !models.is_empty() {
            for m in mentioned_models(&self.body) {
                let base = |n: &str| n.split(':').next().unwrap_or(n).to_lowercase();
                let installed = models.iter().any(|x| {
                    x.eq_ignore_ascii_case(&m)
                        || (!m.contains(':') && base(x) == m.to_lowercase())
                        || (m.ends_with(":latest") && base(x) == base(&m))
                });
                if !installed {
                    out.push(format!("refers to the model {m}, which is not installed"));
                }
            }
        }
        out
    }

    pub fn parse(text: &str) -> Result<Self> {
        let text = text.replace("\r\n", "\n");
        let rest = text
            .strip_prefix("---\n")
            .ok_or_else(|| anyhow!("a fact file starts with a --- header"))?;
        let (head, body) = rest
            .split_once("\n---")
            .ok_or_else(|| anyhow!("the fact's header has no closing ---"))?;
        let mut f = Fact {
            id: String::new(),
            kind: "fact".into(),
            source: "you".into(),
            date: Local::now().date_naive(),
            confidence: "medium".into(),
            status: Status::Active,
            tags: Vec::new(),
            privacy: Privacy::Shared,
            confirmed: None,
            project: String::new(),
            said: String::new(),
            replaces: Vec::new(),
            body: body.trim_start_matches('-').trim().to_string(),
        };
        let mut privacy = None;
        for line in head.lines() {
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            let v = v.trim();
            match k.trim() {
                "id" => f.id = v.into(),
                "type" => f.kind = v.into(),
                "source" => f.source = v.into(),
                "date" => f.date = v.parse().context("date must look like 2026-11-30")?,
                "confidence" => f.confidence = v.into(),
                "confirmed" => f.confirmed = v.parse().ok(),
                "project" => f.project = v.to_string(),
                "status" => {
                    f.status = match v {
                        "pending" => Status::Pending,
                        "archived" => Status::Archived,
                        _ => Status::Active,
                    }
                }
                "privacy" => privacy = Some(Privacy::parse(v).unwrap_or(Privacy::Private)),
                "tags" => f.tags = list_of(v),
                "said" => f.said = v.to_string(),
                "replaces" => f.replaces = list_of(v),
                _ => {}
            }
        }
        if f.id.is_empty() {
            bail!("the fact has no id");
        }
        // Facts written before privacy existed get the default.
        f.privacy = privacy.unwrap_or_else(|| Privacy::default_for(&f.kind, &f.tags));
        Ok(f)
    }

    /// The facts it takes the place of: a merge the gardener proposed, or
    /// one that corrects what was kept.
    pub fn replaced(&self) -> Vec<String> {
        match self.source.strip_prefix("tidy:") {
            Some(list) => list.split(',').map(|s| s.trim().to_string()).collect(),
            None => self.replaces.clone(),
        }
    }

    /// One line for lists and prompts.
    pub fn line(&self) -> String {
        let first = self.body.lines().next().unwrap_or("").trim();
        format!("[{}] {} ({}, {})", self.kind, first, self.source, self.date)
    }
}

/// What to remember.
#[derive(Debug, Clone, Default)]
pub struct NewFact {
    pub body: String,
    pub kind: String,
    pub source: String,
    pub confidence: String,
    pub tags: Vec<String>,
    /// Hold it for your approval.
    pub pending: bool,
    /// Who may see it; the default for its kind if unset.
    pub privacy: Option<Privacy>,
    /// The project it belongs to; empty for every task.
    pub project: String,
    /// The words it came from, for a fact Forge noticed.
    pub said: String,
    /// Facts it takes the place of once you keep it.
    pub replaces: Vec<String>,
}

/// Which project is reading memory: facts kept to other projects are left
/// out, and with `only_own` (a project set to keep to its own memory) so
/// are facts for every task.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProjectView {
    pub project: String,
    pub only_own: bool,
}

impl ProjectView {
    pub fn sees(&self, fact_project: &str) -> bool {
        let p = fact_project.trim();
        if p.is_empty() {
            !self.only_own
        } else {
            p.eq_ignore_ascii_case(self.project.trim())
        }
    }
}

/// Who is reading memory, which decides the facts they see.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Reach {
    /// A model on this PC: every fact.
    #[default]
    ThisPc,
    /// A model on your second PC, or your other PC syncing: shared and
    /// private facts.
    OwnPcs,
    /// Another tool or an export: shared facts only.
    Everyone,
}

impl Reach {
    pub fn sees(self, p: Privacy) -> bool {
        match self {
            Self::ThisPc => true,
            Self::OwnPcs => p != Privacy::Local,
            Self::Everyone => p == Privacy::Shared,
        }
    }
}

/// The memory folder.
#[derive(Debug, Clone)]
pub struct Memory {
    pub dir: PathBuf,
    /// Who is reading: facts they may not see are left out.
    pub reach: Reach,
    /// The project reading, for a task: facts kept to other projects are
    /// left out. None (the window, the memory server) sees them all.
    pub view: Option<ProjectView>,
}

/// One fact as sent between your PCs: its file and when it last changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncFact {
    pub id: String,
    /// Seconds since 1970 when the file last changed.
    pub modified: i64,
    pub text: String,
}

/// What a sync changed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncResult {
    /// Facts brought here.
    pub received: Vec<String>,
    /// Facts sent there.
    pub sent: Vec<String>,
    /// Facts not taken, with why.
    pub skipped: Vec<String>,
}

/// One saved version of a fact, or one change to the memory.
#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub commit: String,
    pub date: String,
    pub message: String,
}

/// Is this text fit to keep: short, and with no secret in it?
fn may_be_kept(body: &str, secrets: &Secrets) -> Result<()> {
    if body.trim().is_empty() {
        bail!("there is nothing to remember");
    }
    if body.len() > 4000 {
        bail!("a fact should be short (under 4000 characters); split it up");
    }
    if let Some(name) = secrets.contains_secret(body) {
        bail!("that text contains the secret '{name}'; secrets are never stored in memory");
    }
    if crate::secrets::has_key_shape(body) {
        bail!("that text looks like it contains a key or password; secrets are never stored in memory");
    }
    Ok(())
}

impl Memory {
    /// The memory folder from settings. `project_roots` are refused, so
    /// facts never end up committed with a project's code.
    pub fn open(cfg: &MemoryConfig, data_dir: &Path, project_roots: &[PathBuf]) -> Result<Self> {
        let dir = match cfg.dir.as_deref().filter(|d| !d.trim().is_empty()) {
            Some(d) => PathBuf::from(expand_home(d)),
            None => data_dir.join("memory"),
        };
        let resolved = crate::permissions::resolve(Path::new("."), &dir);
        for root in project_roots {
            let root = crate::permissions::resolve(Path::new("."), root);
            if resolved.starts_with(&root) {
                bail!(
                    "the memory folder {} is inside a project ({}), where it could be committed and published. Pick a folder outside your projects for [memory] dir",
                    resolved.display(),
                    root.display()
                );
            }
        }
        std::fs::create_dir_all(resolved.join("facts"))
            .with_context(|| format!("creating {}", resolved.display()))?;
        let ignore = resolved.join(".gitignore");
        let have = std::fs::read_to_string(&ignore).unwrap_or_default();
        if !have.contains(".tidy-count") {
            let mut text = if have.is_empty() {
                "summary.md\n.last-tidy\n".to_string()
            } else {
                have
            };
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(".tidy-count\n");
            let _ = std::fs::write(&ignore, text);
        }
        let m = Self {
            dir: resolved,
            reach: Reach::ThisPc,
            view: None,
        };
        m.start_history();
        Ok(m)
    }

    /// The same memory, seen by a cloud model or another tool.
    pub fn shared_only(self) -> Self {
        self.reached_by(Reach::Everyone)
    }

    /// The same memory, seen by `reach`.
    pub fn reached_by(mut self, reach: Reach) -> Self {
        self.reach = reach;
        self
    }

    /// The same memory, as a task in `project` sees it.
    pub fn for_project(mut self, project: &str, only_own: bool) -> Self {
        self.view = Some(ProjectView {
            project: project.to_string(),
            only_own,
        });
        self
    }

    fn visible(&self, f: &Fact) -> bool {
        self.reach.sees(f.privacy) && self.view.as_ref().is_none_or(|v| v.sees(&f.project))
    }

    fn git(&self, args: &[&str]) -> Option<std::process::Output> {
        let mut cmd = std::process::Command::new("git");
        cmd.arg("-C")
            .arg(&self.dir)
            .args([
                "-c",
                "user.name=Forge",
                "-c",
                "user.email=forge@localhost",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.autocrlf=false",
            ])
            .args(args)
            .stdin(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.output().ok()
    }

    /// Whether every change is kept (git is installed and the folder is a
    /// repository).
    pub fn has_history(&self) -> bool {
        self.dir.join(".git").exists()
    }

    /// Make the folder a local git repository, keeping what is there, if
    /// git is installed. Never adds a remote.
    fn start_history(&self) {
        if self.has_history() {
            return;
        }
        let ok = self
            .git(&["init", "-q"])
            .is_some_and(|o| o.status.success());
        if ok {
            self.commit("Memory as it was when history started");
        }
    }

    /// Commit every change in the folder with this message.
    fn commit(&self, message: &str) {
        if !self.has_history() {
            return;
        }
        let _ = self.git(&["add", "-A"]);
        let _ = self.git(&["commit", "-q", "--allow-empty-message", "-m", message]);
    }

    /// The saved versions of a fact, newest first.
    pub fn history(&self, id: &str) -> Result<Vec<Change>> {
        self.path_of(id)?;
        Ok(self.log(&[&format!("facts/{id}.md")], 50))
    }

    /// The latest changes to the memory, newest first.
    pub fn changes(&self, limit: usize) -> Vec<Change> {
        self.log(&[], limit)
    }

    fn log(&self, paths: &[&str], limit: usize) -> Vec<Change> {
        if !self.has_history() {
            return Vec::new();
        }
        let n = format!("-n{limit}");
        let mut args = vec!["log", &n, "--format=%H%x1f%cI%x1f%s", "--"];
        args.extend_from_slice(paths);
        let Some(out) = self.git(&args).filter(|o| o.status.success()) else {
            return Vec::new();
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| {
                let mut p = l.split('\x1f');
                Some(Change {
                    commit: p.next()?.to_string(),
                    date: p.next()?.to_string(),
                    message: p.next().unwrap_or("").to_string(),
                })
            })
            .collect()
    }

    /// A fact as it was at `commit`.
    pub fn version(&self, id: &str, commit: &str) -> Result<Fact> {
        self.path_of(id)?;
        if commit.is_empty() || !commit.chars().all(|c| c.is_ascii_hexdigit()) {
            bail!("'{commit}' is not a version");
        }
        let spec = format!("{commit}:facts/{id}.md");
        let out = self
            .git(&["show", &spec])
            .filter(|o| o.status.success())
            .ok_or_else(|| anyhow!("there is no such version of '{id}'"))?;
        Fact::parse(&String::from_utf8_lossy(&out.stdout))
    }

    /// Bring back a fact as it was at `commit`.
    pub fn restore(&self, id: &str, commit: &str) -> Result<Fact> {
        let f = self.version(id, commit)?;
        let short: String = commit.chars().take(7).collect();
        self.write(&f, &format!("Brought back {id} as it was in {short}"))?;
        Ok(f)
    }

    /// Make a fact private or shared.
    pub fn set_privacy(&self, id: &str, privacy: Privacy) -> Result<Fact> {
        let mut f = self.get(id)?;
        f.privacy = privacy;
        self.write(&f, &format!("Made {id} {}", privacy.as_str()))?;
        Ok(f)
    }

    fn facts_dir(&self) -> PathBuf {
        self.dir.join("facts")
    }

    fn path_of(&self, id: &str) -> Result<PathBuf> {
        if !valid_id(id) {
            bail!("'{id}' is not a fact id");
        }
        Ok(self.facts_dir().join(format!("{id}.md")))
    }

    /// Keep a fact to one project's tasks; empty gives it to every task.
    pub fn set_project(&self, id: &str, project: &str) -> Result<Fact> {
        let mut f = self.get(id)?;
        f.project = project.trim().to_string();
        // The project's name stays out of the commit message: it is typed
        // text, and the fact file already records it.
        let what = if f.project.is_empty() {
            "every task"
        } else {
            "one project"
        };
        self.write(&f, &format!("Kept {} to {what}", f.id))?;
        Ok(f)
    }

    /// Every fact, newest first.
    pub fn all(&self) -> Result<Vec<Fact>> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(self.facts_dir())?.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("md") {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&p) {
                match Fact::parse(&text) {
                    Ok(f) if !self.visible(&f) => {}
                    Ok(f) => out.push(f),
                    Err(e) => eprintln!("skipping {}: {e:#}", p.display()),
                }
            }
        }
        out.sort_by(|a, b| b.date.cmp(&a.date).then(a.id.cmp(&b.id)));
        Ok(out)
    }

    pub fn get(&self, id: &str) -> Result<Fact> {
        let p = self.path_of(id)?;
        let text = std::fs::read_to_string(&p).with_context(|| format!("no fact '{id}'"))?;
        let f = Fact::parse(&text)?;
        if !self.visible(&f) {
            bail!("no fact '{id}'");
        }
        Ok(f)
    }

    /// Save a new fact. Refuses secrets; returns the stored fact.
    pub fn add(&self, new: &NewFact, secrets: &Secrets) -> Result<Fact> {
        let body = new.body.trim();
        may_be_kept(body, secrets)?;
        if !new.said.is_empty() {
            may_be_kept(&new.said, secrets)?;
        }
        let kind = if KINDS.contains(&new.kind.as_str()) {
            new.kind.clone()
        } else {
            "fact".into()
        };
        let confidence = match new.confidence.as_str() {
            "high" | "low" => new.confidence.clone(),
            _ => "medium".into(),
        };
        let web = new.source.starts_with("web:");
        let mut id = slug(body);
        let mut n = 2;
        while self.facts_dir().join(format!("{id}.md")).exists() {
            id = format!("{}-{n}", slug(body));
            n += 1;
        }
        let fact = Fact {
            id,
            kind,
            source: if new.source.is_empty() {
                "you".into()
            } else {
                new.source.clone()
            },
            date: Local::now().date_naive(),
            confidence,
            status: if new.pending || web {
                Status::Pending
            } else {
                Status::Active
            },
            tags: new.tags.clone(),
            privacy: new
                .privacy
                .unwrap_or_else(|| Privacy::default_for(&new.kind, &new.tags)),
            confirmed: None,
            project: new.project.trim().to_string(),
            said: new.said.trim().to_string(),
            replaces: new.replaces.clone(),
            body: body.to_string(),
        };
        self.write(
            &fact,
            &format!("Remembered {} (from {})", fact.id, fact.source),
        )?;
        Ok(fact)
    }

    /// Put a fact in your own words.
    pub fn reword(&self, id: &str, body: &str, secrets: &Secrets) -> Result<Fact> {
        let body = body.trim();
        may_be_kept(body, secrets)?;
        let mut f = self.get(id)?;
        if f.body != body {
            f.body = body.to_string();
            self.save(&f)?;
        }
        Ok(f)
    }

    /// Save a fact as it is now (an edit).
    pub fn save(&self, f: &Fact) -> Result<()> {
        self.write(f, &format!("Changed {}", f.id))
    }

    fn write(&self, f: &Fact, message: &str) -> Result<()> {
        let p = self.path_of(&f.id)?;
        std::fs::write(&p, f.render()).with_context(|| format!("writing {}", p.display()))?;
        self.commit(message);
        Ok(())
    }

    pub fn set_status(&self, id: &str, status: Status) -> Result<Fact> {
        let mut f = self.get(id)?;
        f.status = status;
        let verb = match status {
            Status::Active => "Approved",
            Status::Pending => "Held back",
            Status::Archived => "Archived",
        };
        self.write(&f, &format!("{verb} {id}"))?;
        Ok(f)
    }

    /// Active facts that best match `query`, best first.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Fact>> {
        let terms = words(query);
        let mut scored: Vec<(usize, Fact)> = self
            .all()?
            .into_iter()
            .filter(|f| f.status == Status::Active)
            .map(|f| {
                let hay = words(&format!("{} {} {}", f.body, f.tags.join(" "), f.kind));
                let score = terms.iter().filter(|t| hay.contains(t)).count();
                (score, f)
            })
            .filter(|(s, _)| terms.is_empty() || *s > 0)
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.date.cmp(&a.1.date)));
        Ok(scored.into_iter().take(limit).map(|(_, f)| f).collect())
    }

    /// Everything active, as one Markdown file to give to Claude or another
    /// assistant.
    pub fn export(&self) -> Result<String> {
        let facts: Vec<Fact> = self
            .all()?
            .into_iter()
            .filter(|f| f.status == Status::Active && f.privacy == Privacy::Shared)
            .collect();
        let mut out = String::from(
            "# What I want you to remember about me and my work\n\n\
             Exported from Forge. Each line says what kind of fact it is, where it came from and when.\n",
        );
        for kind in KINDS {
            let group: Vec<&Fact> = facts.iter().filter(|f| f.kind == *kind).collect();
            if group.is_empty() {
                continue;
            }
            out.push_str(&format!("\n## {}\n\n", heading(kind)));
            for f in group {
                let body = f.body.trim().replace('\n', " ");
                out.push_str(&format!(
                    "- {body} _({}, {}, {} confidence)_\n",
                    f.source, f.date, f.confidence
                ));
            }
        }
        Ok(out)
    }

    /// Facts from a Markdown or text file: each bullet or paragraph becomes
    /// a pending fact for you to approve.
    pub fn import(
        &self,
        text: &str,
        source: &str,
        secrets: &Secrets,
    ) -> Result<(usize, Vec<String>)> {
        let mut added = 0;
        let mut skipped = Vec::new();
        for chunk in text.split("\n\n").flat_map(|p| {
            let bullets: Vec<&str> = p
                .lines()
                .filter(|l| l.trim_start().starts_with(['-', '*']))
                .collect();
            if bullets.is_empty() {
                vec![p.to_string()]
            } else {
                bullets.into_iter().map(str::to_string).collect()
            }
        }) {
            let body = chunk
                .trim()
                .trim_start_matches(['-', '*'])
                .trim()
                .to_string();
            if body.is_empty() || body.starts_with('#') {
                continue;
            }
            match self.add(
                &NewFact {
                    body: body.clone(),
                    kind: "fact".into(),
                    source: source.into(),
                    confidence: "medium".into(),
                    pending: true,
                    ..Default::default()
                },
                secrets,
            ) {
                Ok(_) => added += 1,
                Err(e) => {
                    skipped.push(format!("{}: {e}", crate::tools::truncate_middle(&body, 60)))
                }
            }
        }
        Ok((added, skipped))
    }
}

impl Memory {
    /// Every fact that may go to your other PCs (never `local` ones), with
    /// when each last changed.
    pub fn sync_list(&self) -> Result<Vec<SyncFact>> {
        let mut out = Vec::new();
        for f in self.all()? {
            if f.privacy == Privacy::Local || !self.reach.sees(f.privacy) {
                continue;
            }
            let p = self.path_of(&f.id)?;
            let Ok(text) = std::fs::read_to_string(&p) else {
                continue;
            };
            out.push(SyncFact {
                id: f.id,
                modified: modified_secs(&p),
                text,
            });
        }
        Ok(out)
    }

    /// Take facts from another of your PCs: new ones, and newer versions
    /// of ones here. A fact that is `local` here stays as it is. Returns
    /// the ids taken and what was skipped.
    pub fn take_synced(
        &self,
        incoming: &[SyncFact],
        from: &str,
        secrets: &Secrets,
    ) -> Result<(Vec<String>, Vec<String>)> {
        let mut taken = Vec::new();
        let mut skipped = Vec::new();
        for s in incoming {
            let f = match Fact::parse(&s.text) {
                Ok(f) if f.id == s.id && valid_id(&f.id) => f,
                _ => {
                    skipped.push(format!("{}: not a fact file", s.id));
                    continue;
                }
            };
            if f.privacy == Privacy::Local {
                skipped.push(format!("{}: kept on its own PC", f.id));
                continue;
            }
            if secrets.contains_secret(&f.body).is_some() || crate::secrets::has_key_shape(&f.body)
            {
                skipped.push(format!("{}: looks like it holds a secret", f.id));
                continue;
            }
            let p = self.path_of(&f.id)?;
            if let Ok(here) = std::fs::read_to_string(&p) {
                if here.replace("\r\n", "\n") == s.text.replace("\r\n", "\n") {
                    continue;
                }
                if Fact::parse(&here).is_ok_and(|h| h.privacy == Privacy::Local) {
                    skipped.push(format!("{}: this PC only here", f.id));
                    continue;
                }
                if modified_secs(&p) >= s.modified {
                    continue;
                }
            }
            std::fs::write(&p, f.render()).with_context(|| format!("writing {}", p.display()))?;
            set_modified(&p, s.modified);
            taken.push(f.id);
        }
        if !taken.is_empty() {
            let n = taken.len();
            self.commit(&format!(
                "Synced {n} fact{} from {from}",
                if n == 1 { "" } else { "s" }
            ));
        }
        Ok((taken, skipped))
    }

    /// The facts the other PC should get: those it lacks, and those that
    /// changed here since its copy.
    pub fn to_send(&self, theirs: &[SyncFact]) -> Result<Vec<SyncFact>> {
        Ok(self
            .sync_list()?
            .into_iter()
            .filter(|mine| match theirs.iter().find(|t| t.id == mine.id) {
                None => true,
                Some(t) => {
                    t.text.replace("\r\n", "\n") != mine.text.replace("\r\n", "\n")
                        && mine.modified > t.modified
                }
            })
            .collect())
    }
}

fn modified_secs(p: &Path) -> i64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

fn set_modified(p: &Path, secs: i64) {
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs.max(0) as u64);
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(p) {
        let _ = f.set_modified(t);
    }
}

fn heading(kind: &str) -> &'static str {
    match kind {
        "user" => "About me",
        "preference" => "How I like to work",
        "project" => "My projects",
        "reference" => "Where things are",
        _ => "Other facts",
    }
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2 && !STOP.contains(w))
        .map(str::to_string)
        .collect()
}

const STOP: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "are", "was", "from", "you", "your", "not", "but",
    "have", "has", "can", "will", "into", "about", "what", "when", "how", "use",
];

/// A short id from a fact's first words. Ids are plain letters and digits
/// (see [`valid_id`]), so an accented letter loses its accent and a word in
/// another script is left out.
fn slug(body: &str) -> String {
    let w: Vec<String> = words(body)
        .iter()
        .map(|w| w.chars().filter_map(plain_letter).collect::<String>())
        .filter(|w| !w.is_empty())
        .take(6)
        .collect();
    let s = w.join("-");
    let s: String = s.chars().take(60).collect();
    if s.is_empty() {
        format!("fact-{}", Local::now().format("%Y%m%d%H%M%S"))
    } else {
        s
    }
}

/// A letter without its accent, for ids: `ā` is `a`. None for a letter
/// with no plain form.
fn plain_letter(c: char) -> Option<char> {
    if c.is_ascii_alphanumeric() {
        return Some(c);
    }
    Some(match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'ď' | 'đ' => 'd',
        'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
        'ğ' => 'g',
        'ì'..='ï' | 'ī' | 'į' | 'ı' => 'i',
        'ł' => 'l',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => 'o',
        'ř' => 'r',
        'ś' | 'š' | 'ş' | 'ș' => 's',
        'ť' | 'ț' => 't',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        _ => return None,
    })
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn expand_home(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        if let Some(home) = directories::UserDirs::new() {
            return home.home_dir().join(rest).to_string_lossy().into_owned();
        }
    }
    p.to_string()
}

/// The prompt that asks a model to tidy the memory.
pub fn tidy_prompt(facts: &[Fact]) -> String {
    let mut p = String::from(
        "You look after a person's memory file: short facts about them, how they like to work, and their projects. \
         Read the facts below and reply with JSON only, in this shape:\n\
         {\"summary\": \"a short Markdown overview of what matters most, under 300 words\",\n \
          \"merge\": [{\"ids\": [\"id1\", \"id2\"], \"into\": \"one clearer fact that keeps everything true in both\"}],\n \
          \"archive\": [{\"id\": \"id3\", \"why\": \"out of date because ...\"}],\n \
          \"conflicts\": [{\"ids\": [\"id4\", \"id5\"], \"question\": \"one short question that asks the person which is right\"}]}\n\
         Merge only facts that say the same thing or one adds detail to the other. Archive only facts that a newer fact \
         clearly replaces. List as conflicts facts that cannot both be true when you cannot tell which is right; \
         the person is asked. Never invent facts. Leave lists empty when nothing needs doing.\n\nFacts:\n",
    );
    for f in facts {
        p.push_str(&format!(
            "- id={} type={} date={} source={}: {}\n",
            f.id,
            f.kind,
            f.date,
            f.source,
            f.body.trim().replace('\n', " ")
        ));
    }
    p
}

/// A model's tidy-up proposal.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct TidyPlan {
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub merge: Vec<Merge>,
    #[serde(default)]
    pub archive: Vec<ArchiveItem>,
    #[serde(default)]
    pub conflicts: Vec<ConflictItem>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct ConflictItem {
    pub ids: Vec<String>,
    #[serde(default)]
    pub question: String,
}

/// Facts that disagree, waiting for you to say which is right.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct Conflict {
    /// Stable id from the facts it is about.
    pub id: String,
    pub ids: Vec<String>,
    pub question: String,
    pub found: NaiveDate,
    /// Set once you answered; kept so the same clash is not asked again.
    #[serde(default)]
    pub settled: bool,
}

fn conflict_id(ids: &[String]) -> String {
    let mut v = ids.to_vec();
    v.sort();
    v.join("+")
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct Merge {
    pub ids: Vec<String>,
    pub into: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct ArchiveItem {
    pub id: String,
    #[serde(default)]
    pub why: String,
}

pub fn parse_tidy(reply: &str) -> Result<TidyPlan> {
    let start = reply
        .find('{')
        .ok_or_else(|| anyhow!("the reply has no JSON"))?;
    let end = reply
        .rfind('}')
        .ok_or_else(|| anyhow!("the reply has no JSON"))?;
    Ok(serde_json::from_str(&reply[start..=end])?)
}

impl Memory {
    /// Apply a tidy-up: write the summary, add merged facts as pending (you
    /// approve them), and archive what they replace or what the model says
    /// is out of date only once the merged fact is approved. Returns notes
    /// on what changed.
    pub fn apply_tidy(&self, plan: &TidyPlan, secrets: &Secrets) -> Result<Vec<String>> {
        let mut notes = Vec::new();
        if !plan.summary.trim().is_empty() {
            let text = secrets.redact(plan.summary.trim());
            std::fs::write(
                self.dir.join("summary.md"),
                format!(
                    "# Memory summary\n\n_Written by a local model on {}._\n\n{text}\n",
                    Local::now().date_naive()
                ),
            )?;
            notes.push("wrote summary.md".into());
        }
        let known: Vec<String> = self.all()?.into_iter().map(|f| f.id).collect();
        for m in &plan.merge {
            let ids: Vec<&String> = m.ids.iter().filter(|i| known.contains(i)).collect();
            if ids.len() < 2 || m.into.trim().is_empty() {
                continue;
            }
            let replaced = ids.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(",");
            // A merged fact stays with the project its facts belong to.
            // Facts of different projects are not merged: the result would
            // show one project's facts to another's tasks.
            let mut projects: Vec<String> = ids
                .iter()
                .filter_map(|i| self.get(i).ok().map(|f| f.project))
                .collect();
            projects.sort();
            projects.dedup();
            if projects.len() > 1 {
                notes.push(format!(
                    "skipped a merge of {replaced}: they belong to different projects"
                ));
                continue;
            }
            let project = projects.pop().unwrap_or_default();
            // A merge keeps the most private of what it merges.
            let privacy = ids
                .iter()
                .filter_map(|i| self.get(i).ok().map(|f| f.privacy))
                .max_by_key(|p| match p {
                    Privacy::Shared => 0,
                    Privacy::Private => 1,
                    Privacy::Local => 2,
                })
                .filter(|p| *p != Privacy::Shared);
            match self.add(
                &NewFact {
                    body: m.into.clone(),
                    kind: self
                        .get(ids[0])
                        .map(|f| f.kind)
                        .unwrap_or_else(|_| "fact".into()),
                    source: format!("tidy:{replaced}"),
                    confidence: "medium".into(),
                    pending: true,
                    privacy,
                    project,
                    ..Default::default()
                },
                secrets,
            ) {
                Ok(f) => notes.push(format!("proposed {} to replace {replaced}", f.id)),
                Err(e) => notes.push(format!("skipped a merge: {e}")),
            }
        }
        let mut conflicts = self.all_conflicts();
        for c in &plan.conflicts {
            let ids: Vec<String> = c
                .ids
                .iter()
                .filter(|i| known.contains(i))
                .cloned()
                .collect();
            if ids.len() < 2 {
                continue;
            }
            let id = conflict_id(&ids);
            if conflicts.iter().any(|x| x.id == id) {
                continue;
            }
            let question = match c.question.trim() {
                "" => "These facts disagree. Which is right?".to_string(),
                q => secrets.redact(q).chars().take(300).collect(),
            };
            notes.push(format!("asked about a clash between {}", ids.join(", ")));
            conflicts.push(Conflict {
                id,
                ids,
                question,
                found: Local::now().date_naive(),
                settled: false,
            });
        }
        self.save_conflicts(&conflicts)?;
        for a in &plan.archive {
            if known.contains(&a.id) {
                let mut f = self.get(&a.id)?;
                if !f.tags.iter().any(|t| t == "suggest-archive") {
                    f.tags.push("suggest-archive".into());
                    self.save(&f)?;
                    notes.push(format!("suggested archiving {} ({})", a.id, a.why));
                }
            }
        }
        Ok(notes)
    }

    /// Approve a fact. Approving a merged fact, or one that corrects
    /// others, archives the ones it replaces.
    pub fn approve(&self, id: &str) -> Result<Vec<String>> {
        let f = self.set_status(id, Status::Active)?;
        let mut archived = Vec::new();
        for old in f.replaced() {
            if self.set_status(&old, Status::Archived).is_ok() {
                archived.push(old);
            }
        }
        Ok(archived)
    }
}

impl Memory {
    fn conflicts_file(&self) -> PathBuf {
        self.dir.join(".conflicts.json")
    }

    fn all_conflicts(&self) -> Vec<Conflict> {
        std::fs::read_to_string(self.conflicts_file())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    fn save_conflicts(&self, list: &[Conflict]) -> Result<()> {
        if list.is_empty() && !self.conflicts_file().exists() {
            return Ok(());
        }
        std::fs::write(self.conflicts_file(), serde_json::to_string_pretty(list)?)?;
        Ok(())
    }

    /// Clashes still waiting for you, with the facts they are about. A
    /// clash whose facts were archived or removed since is left out.
    pub fn conflicts(&self) -> Vec<(Conflict, Vec<Fact>)> {
        self.all_conflicts()
            .into_iter()
            .filter(|c| !c.settled)
            .filter_map(|c| {
                let facts: Vec<Fact> = c
                    .ids
                    .iter()
                    .filter_map(|i| self.get(i).ok())
                    .filter(|f| f.status == Status::Active)
                    .collect();
                (facts.len() >= 2).then_some((c, facts))
            })
            .collect()
    }

    /// Answer a clash: `keep` is the fact that is right (the others are
    /// archived), or `None` when they are all right.
    pub fn settle(&self, conflict: &str, keep: Option<&str>) -> Result<Vec<String>> {
        let mut list = self.all_conflicts();
        let c = list
            .iter_mut()
            .find(|c| c.id == conflict)
            .ok_or_else(|| anyhow!("no such clash"))?;
        let mut archived = Vec::new();
        if let Some(keep) = keep {
            if !c.ids.iter().any(|i| i == keep) {
                bail!("{keep} is not one of the facts in this clash");
            }
            for id in c.ids.iter().filter(|i| *i != keep) {
                if self.set_status(id, Status::Archived).is_ok() {
                    archived.push(id.clone());
                }
            }
            self.confirm(keep)?;
        } else {
            for id in &c.ids {
                let _ = self.confirm(id);
            }
        }
        c.settled = true;
        self.save_conflicts(&list)?;
        Ok(archived)
    }

    /// Say a fact is still true: it is not flagged as stale again for a while.
    pub fn confirm(&self, id: &str) -> Result<Fact> {
        let mut f = self.get(id)?;
        f.confirmed = Some(Local::now().date_naive());
        self.write(&f, &format!("Confirmed {id}"))?;
        Ok(f)
    }

    /// Active facts that may be out of date, with why.
    pub fn stale(&self, models: &[String]) -> Result<Vec<(Fact, Vec<String>)>> {
        let today = Local::now().date_naive();
        Ok(self
            .all()?
            .into_iter()
            .filter(|f| f.status == Status::Active)
            .filter_map(|f| {
                let why = f.stale_reasons(today, models);
                (!why.is_empty()).then_some((f, why))
            })
            .collect())
    }

    /// How many fact files there are, archived ones too.
    fn count(&self) -> usize {
        std::fs::read_dir(self.facts_dir())
            .map(|d| {
                d.flatten()
                    .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("md"))
                    .count()
            })
            .unwrap_or(0)
    }

    /// Facts added since the last tidy.
    pub fn added_since_tidy(&self) -> usize {
        let at_tidy: usize = std::fs::read_to_string(self.dir.join(".tidy-count"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        self.count().saturating_sub(at_tidy)
    }

    fn mark_tidied(&self) -> Result<()> {
        std::fs::write(self.dir.join(".last-tidy"), chrono::Utc::now().to_rfc3339())?;
        std::fs::write(self.dir.join(".tidy-count"), self.count().to_string())?;
        Ok(())
    }
}

/// Have a model tidy the memory: it writes `summary.md` and proposes
/// merges and archives, which wait for your approval. Returns what changed.
pub async fn tidy(
    memory: &Memory,
    backend: &crate::backend::Backend,
    model: &str,
    secrets: &Secrets,
) -> Result<Vec<String>> {
    // A cloud model tidies only the shared facts.
    let seen = if backend.config().cloud {
        memory.clone().shared_only()
    } else {
        memory.clone()
    };
    let facts: Vec<Fact> = seen
        .all()?
        .into_iter()
        .filter(|f| f.status == Status::Active)
        .take(400)
        .collect();
    if facts.len() < 2 {
        return Ok(vec!["fewer than two facts; nothing to tidy".into()]);
    }
    let messages = vec![
        crate::chat::ChatMessage::system(
            "You tidy a memory file. Reply with JSON only.".to_string(),
        ),
        crate::chat::ChatMessage::user(tidy_prompt(&facts)),
    ];
    let reply = backend
        .chat(
            model,
            &messages,
            &[],
            &crate::chat::ChatOptions {
                num_ctx: Some(32768),
                temperature: Some(0.2),
                ..Default::default()
            },
            |_| {},
        )
        .await?;
    let plan = parse_tidy(&reply.content)?;
    let mut notes = memory.apply_tidy(&plan, secrets)?;
    memory.mark_tidied()?;
    notes.insert(0, format!("tidied {} facts with {model}", facts.len()));
    Ok(notes)
}

impl Memory {
    /// When the memory was last tidied.
    pub fn last_tidy(&self) -> Option<chrono::DateTime<chrono::Utc>> {
        std::fs::read_to_string(self.dir.join(".last-tidy"))
            .ok()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s.trim()).ok())
            .map(|d| d.with_timezone(&chrono::Utc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(name: &str) -> Memory {
        let d = std::env::temp_dir().join(format!("forge-mem-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        Memory::open(&MemoryConfig::default(), &d, &[]).unwrap()
    }

    fn fact(body: &str) -> NewFact {
        NewFact {
            body: body.into(),
            kind: "preference".into(),
            source: "you".into(),
            confidence: "high".into(),
            ..Default::default()
        }
    }

    #[test]
    fn facts_round_trip_and_are_found() {
        let m = mem("roundtrip");
        let s = Secrets::fixed(&[]);
        let f = m
            .add(&fact("Prefers simple Windows-first tools"), &s)
            .unwrap();
        assert_eq!(f.status, Status::Active);
        assert_eq!(m.get(&f.id).unwrap(), f);
        m.add(&fact("Has an RTX 5090 with 32 GB of VRAM"), &s)
            .unwrap();
        let hits = m.search("which GPU VRAM", 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].body.contains("5090"));
        let export = m.export().unwrap();
        assert!(export.contains("## How I like to work"));
        assert!(export.contains("Windows-first"));
    }

    #[test]
    fn secrets_are_refused_and_web_facts_wait_for_approval() {
        let m = mem("rules");
        let s = Secrets::fixed(&[("brave", "BSAsecretvalue123456")]);
        assert!(m.add(&fact("the key is BSAsecretvalue123456"), &s).is_err());
        assert!(m
            .add(
                &fact("api key sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789"),
                &s
            )
            .is_err());
        let mut web = fact("Ollama 0.9 added tool streaming");
        web.source = "web:https://example.com/notes".into();
        let f = m.add(&web, &s).unwrap();
        assert_eq!(f.status, Status::Pending);
        assert!(m.search("ollama streaming", 5).unwrap().is_empty());
        m.approve(&f.id).unwrap();
        assert_eq!(m.search("ollama streaming", 5).unwrap().len(), 1);
    }

    #[test]
    fn memory_inside_a_project_is_refused() {
        let d = std::env::temp_dir().join(format!("forge-mem-proj-{}", std::process::id()));
        let cfg = MemoryConfig {
            dir: Some(d.join("repo").join("memory").to_string_lossy().into_owned()),
            ..Default::default()
        };
        std::fs::create_dir_all(d.join("repo")).unwrap();
        let err = Memory::open(&cfg, &d, &[d.join("repo")]).unwrap_err();
        assert!(format!("{err:#}").contains("inside a project"));
    }

    #[test]
    fn a_tidy_up_proposes_merges_you_approve() {
        let m = mem("tidy");
        let s = Secrets::fixed(&[]);
        let a = m.add(&fact("Uses Bitwarden"), &s).unwrap();
        let b = m
            .add(&fact("Keeps API keys in Bitwarden's Forge folder"), &s)
            .unwrap();
        let reply = format!(
            "Here you go: {{\"summary\": \"Uses Bitwarden for keys.\", \"merge\": [{{\"ids\": [\"{}\", \"{}\"], \"into\": \"Uses Bitwarden; API keys are in its Forge folder\"}}], \"archive\": []}}",
            a.id, b.id
        );
        let plan = parse_tidy(&reply).unwrap();
        let notes = m.apply_tidy(&plan, &s).unwrap();
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(m.dir.join("summary.md").exists());
        let merged = m
            .all()
            .unwrap()
            .into_iter()
            .find(|f| f.status == Status::Pending)
            .unwrap();
        // Nothing changes until you approve.
        assert_eq!(m.get(&a.id).unwrap().status, Status::Active);
        let archived = m.approve(&merged.id).unwrap();
        assert_eq!(archived.len(), 2);
        assert_eq!(m.get(&a.id).unwrap().status, Status::Archived);
    }

    #[test]
    fn a_merge_keeps_its_project_and_never_mixes_two() {
        let m = mem("tidy-projects");
        let s = Secrets::fixed(&[]);
        let add = |body: &str, project: &str| {
            let new = NewFact {
                project: project.into(),
                ..fact(body)
            };
            m.add(&new, &s).unwrap().id
        };
        let a = add("Prices live in prices.csv", "shop");
        let b = add("The price file has two columns", "shop");
        let c = add("Posts are in Markdown", "blog");
        let merge = |ids: [&String; 2], into: &str| Merge {
            ids: ids.iter().map(|i| i.to_string()).collect(),
            into: into.into(),
        };
        let plan = TidyPlan {
            merge: vec![
                merge([&a, &b], "Prices live in prices.csv, in two columns"),
                merge([&a, &c], "Prices are in a file and posts in Markdown"),
            ],
            ..Default::default()
        };
        let notes = m.apply_tidy(&plan, &s).unwrap();
        assert!(notes[1].contains("different projects"), "{notes:?}");
        let made: Vec<Fact> = m
            .all()
            .unwrap()
            .into_iter()
            .filter(|f| f.status == Status::Pending)
            .collect();
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].project, "shop");
    }

    #[test]
    fn facts_can_start_with_any_letters() {
        let m = mem("letters");
        let s = Secrets::fixed(&[]);
        let f = m.add(&fact("Māori place names keep macrons"), &s).unwrap();
        assert_eq!(f.id, "maori-place-names-keep-macrons");
        assert_eq!(m.get(&f.id).unwrap().body, "Māori place names keep macrons");
        // No plain letters at all: an id from the time.
        let f = m.add(&fact("東京に住んでいる"), &s).unwrap();
        assert!(f.id.starts_with("fact-"), "{}", f.id);
        assert!(m.get(&f.id).is_ok());
    }

    #[test]
    fn a_port_is_not_a_model() {
        let body =
            "Ollama is at localhost:11434 and the NAS at nas:8080; use qwen3:30b, llama3:latest";
        assert_eq!(mentioned_models(body), vec!["qwen3:30b", "llama3:latest"]);
    }

    #[test]
    fn imported_notes_become_pending_facts() {
        let m = mem("import");
        let s = Secrets::fixed(&[]);
        let (n, skipped) = m
            .import("# Notes\n\n- Likes mockups first\n- Has a second PC with an RTX 2080\n\nWorks in plain Windows.", "import:claude", &s)
            .unwrap();
        assert_eq!((n, skipped.len()), (3, 0));
        assert!(m.all().unwrap().iter().all(|f| f.status == Status::Pending));
    }

    #[test]
    fn local_facts_stay_on_this_pc_and_sync_moves_the_rest() {
        let s = Secrets::fixed(&[]);
        let main = mem("sync-main");
        let laptop = mem("sync-laptop");
        let shared = main
            .add(&fact("Builds run on the RTX 5090 PC"), &s)
            .unwrap();
        let private = main
            .add(
                &NewFact {
                    privacy: Some(Privacy::Private),
                    ..fact("The PC upgrade budget is tight this year")
                },
                &s,
            )
            .unwrap();
        let local = main
            .add(
                &NewFact {
                    privacy: Some(Privacy::Local),
                    ..fact("The spare SSD is in the bottom drawer")
                },
                &s,
            )
            .unwrap();
        assert!(main
            .get(&local.id)
            .unwrap()
            .render()
            .contains("privacy: local"));
        // Who sees what.
        let own = main.clone().reached_by(Reach::OwnPcs);
        assert!(own.get(&private.id).is_ok() && own.get(&local.id).is_err());
        assert!(main.clone().shared_only().get(&local.id).is_err());
        assert!(!main.export().unwrap().contains("SSD"));

        // The laptop takes what the main PC sends: never the local fact.
        let theirs = main.clone().reached_by(Reach::OwnPcs).sync_list().unwrap();
        assert_eq!(theirs.len(), 2);
        let (taken, skipped) = laptop.take_synced(&theirs, "main-pc", &s).unwrap();
        assert_eq!(taken.len(), 2, "{skipped:?}");
        assert_eq!(
            laptop.get(&shared.id).unwrap().body,
            "Builds run on the RTX 5090 PC"
        );
        // Nothing to send back, and taking the same again changes nothing.
        assert!(laptop.to_send(&theirs).unwrap().is_empty());
        assert!(laptop
            .take_synced(&theirs, "main-pc", &s)
            .unwrap()
            .0
            .is_empty());

        // A change on the laptop is newer, so it goes back.
        let mut f = laptop.get(&shared.id).unwrap();
        f.body = "Builds run on the RTX 5090 PC, tests on the 2080".into();
        laptop.save(&f).unwrap();
        set_modified(
            &laptop.path_of(&f.id).unwrap(),
            modified_secs(&main.path_of(&f.id).unwrap()) + 10,
        );
        let back = laptop.to_send(&theirs).unwrap();
        assert_eq!(back.len(), 1);
        let (taken, _) = main.take_synced(&back, "laptop", &s).unwrap();
        assert_eq!(taken, vec![shared.id.clone()]);
        assert!(main
            .get(&shared.id)
            .unwrap()
            .body
            .ends_with("tests on the 2080"));
        // An older copy does not overwrite a newer one.
        let mut stale = back[0].clone();
        stale.modified -= 1000;
        stale.text = stale.text.replace("tests on the 2080", "nothing else");
        assert!(main
            .take_synced(&[stale], "laptop", &s)
            .unwrap()
            .0
            .is_empty());
        // A local fact or a secret is never taken.
        let mut sneaky = theirs[0].clone();
        sneaky.text = sneaky.text.replace("privacy: shared", "privacy: local");
        let mut keyed = theirs[0].clone();
        keyed.text = keyed.text.replace(
            "RTX 5090 PC",
            "PC, key ghp_abcdefghijklmnopqrstuvwxyz0123456789",
        );
        keyed.modified += 100_000;
        let (taken, skipped) = laptop.take_synced(&[sneaky, keyed], "x", &s).unwrap();
        assert!(taken.is_empty() && skipped.len() == 2, "{skipped:?}");
    }

    #[test]
    fn private_facts_stay_off_other_tools_and_exports() {
        let m = mem("privacy");
        let s = Secrets::fixed(&[]);
        let about = m
            .add(
                &NewFact {
                    kind: "user".into(),
                    ..fact("Lives in Auckland and has two PCs")
                },
                &s,
            )
            .unwrap();
        assert_eq!(
            about.privacy,
            Privacy::Private,
            "facts about you are private"
        );
        let tool = m.add(&fact("Builds run on the RTX 5090 PC"), &s).unwrap();
        assert_eq!(tool.privacy, Privacy::Shared);
        let secret_plan = m
            .add(
                &NewFact {
                    privacy: Some(Privacy::Private),
                    ..fact("The PC upgrade budget is tight this year")
                },
                &s,
            )
            .unwrap();
        let export = m.export().unwrap();
        assert!(
            export.contains("RTX 5090")
                && !export.contains("Auckland")
                && !export.contains("budget")
        );
        // Another tool sees only shared facts.
        let other = m.clone().shared_only();
        assert_eq!(other.all().unwrap().len(), 1);
        assert!(other.get(&secret_plan.id).is_err());
        assert!(other
            .search("Auckland PCs", 5)
            .unwrap()
            .iter()
            .all(|f| f.id == tool.id));
        // A file written before privacy existed gets the default for its kind.
        let old = Fact::parse("---\nid: x\ntype: user\n---\nOld").unwrap();
        assert_eq!(old.privacy, Privacy::Private);
        assert_eq!(
            m.set_privacy(&tool.id, Privacy::Private).unwrap().privacy,
            Privacy::Private
        );
        assert!(m
            .get(&tool.id)
            .unwrap()
            .render()
            .contains("privacy: private"));
    }

    #[test]
    fn every_change_is_kept_and_can_be_brought_back() {
        let m = mem("history");
        if !m.has_history() {
            eprintln!("git is not installed; skipping");
            return;
        }
        let s = Secrets::fixed(&[]);
        let f = m.add(&fact("Prefers dark mode"), &s).unwrap();
        let mut changed = f.clone();
        changed.body = "Prefers light mode".into();
        m.save(&changed).unwrap();
        m.set_status(&f.id, Status::Archived).unwrap();
        let h = m.history(&f.id).unwrap();
        assert_eq!(h.len(), 3, "{h:?}");
        assert!(h[0].message.starts_with("Archived"));
        assert_eq!(
            m.version(&f.id, &h[2].commit).unwrap().body,
            "Prefers dark mode"
        );
        let back = m.restore(&f.id, &h[2].commit).unwrap();
        assert_eq!(back.status, Status::Active);
        assert_eq!(m.get(&f.id).unwrap().body, "Prefers dark mode");
        assert!(m.changes(10)[0].message.starts_with("Brought back"));
        assert!(m.version(&f.id, "not-a-commit").is_err());
    }

    #[test]
    fn stale_facts_are_flagged_and_confirmed() {
        let m = mem("stale");
        let secrets = Secrets::fixed(&[]);
        let gone = m.dir.join("no-such-folder").join("notes.md");
        let here = m.dir.join("facts");
        let f = m
            .add(
                &fact(&format!("Notes live in {}", gone.display())),
                &secrets,
            )
            .unwrap();
        let g = m
            .add(
                &fact(&format!("Facts are kept in {}.", here.display())),
                &secrets,
            )
            .unwrap();
        let h = m
            .add(&fact("Use qwen3:30b for code; meetings at 10:30"), &secrets)
            .unwrap();
        let today = Local::now().date_naive();
        let models = vec!["llama3.1:8b".to_string()];
        let why = m.get(&f.id).unwrap().stale_reasons(today, &models);
        assert!(why.iter().any(|w| w.contains("not there")), "{why:?}");
        assert!(m
            .get(&g.id)
            .unwrap()
            .stale_reasons(today, &models)
            .is_empty());
        let why = m.get(&h.id).unwrap().stale_reasons(today, &models);
        assert_eq!(
            why,
            vec!["refers to the model qwen3:30b, which is not installed"]
        );
        assert!(m
            .get(&h.id)
            .unwrap()
            .stale_reasons(today, &["qwen3:30b".into()])
            .is_empty());
        // Old and never confirmed.
        let mut old = m.get(&g.id).unwrap();
        old.date = today - chrono::Duration::days(STALE_DAYS + 5);
        m.save(&old).unwrap();
        let why = m.get(&g.id).unwrap().stale_reasons(today, &[]);
        assert_eq!(
            why,
            vec![format!("not confirmed in {} days", STALE_DAYS + 5)]
        );
        assert_eq!(m.stale(&models).unwrap().len(), 3);
        let c = m.confirm(&g.id).unwrap();
        assert_eq!(c.confirmed, Some(today));
        assert!(m
            .get(&g.id)
            .unwrap()
            .render()
            .contains(&format!("confirmed: {today}")));
        assert!(m.get(&g.id).unwrap().stale_reasons(today, &[]).is_empty());
    }

    #[test]
    fn clashing_facts_are_asked_about() {
        let m = mem("clash");
        let secrets = Secrets::fixed(&[]);
        let a = m.add(&fact("Builds run on the 5090 PC"), &secrets).unwrap();
        let b = m.add(&fact("Builds run on the 2080 PC"), &secrets).unwrap();
        let plan = parse_tidy(&format!(
            r#"{{"summary":"","conflicts":[{{"ids":["{}","{}"],"question":"Which PC runs builds?"}},{{"ids":["{}","nope"]}}]}}"#,
            a.id, b.id, a.id
        ))
        .unwrap();
        m.apply_tidy(&plan, &secrets).unwrap();
        // Asked once, even if the gardener finds it again.
        m.apply_tidy(&plan, &secrets).unwrap();
        let open = m.conflicts();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].0.question, "Which PC runs builds?");
        assert_eq!(open[0].1.len(), 2);
        let archived = m.settle(&open[0].0.id, Some(&a.id)).unwrap();
        assert_eq!(archived, vec![b.id.clone()]);
        assert_eq!(m.get(&b.id).unwrap().status, Status::Archived);
        assert!(m.get(&a.id).unwrap().confirmed.is_some());
        assert!(m.conflicts().is_empty());
        m.apply_tidy(&plan, &secrets).unwrap();
        assert!(
            m.conflicts().is_empty(),
            "a settled clash is not asked again"
        );
    }

    #[test]
    fn new_facts_since_the_last_tidy_are_counted() {
        let m = mem("growth");
        let secrets = Secrets::fixed(&[]);
        m.add(&fact("one thing to keep"), &secrets).unwrap();
        m.add(&fact("another thing to keep"), &secrets).unwrap();
        assert_eq!(m.added_since_tidy(), 2);
        m.mark_tidied().unwrap();
        assert_eq!(m.added_since_tidy(), 0);
        m.add(&fact("a third thing to keep"), &secrets).unwrap();
        assert_eq!(m.added_since_tidy(), 1);
        assert!(std::fs::read_to_string(m.dir.join(".gitignore"))
            .unwrap()
            .contains(".tidy-count"));
    }

    #[test]
    fn project_facts_stay_with_their_project() {
        let m = mem("projects");
        let secrets = Secrets::fixed(&[]);
        let everywhere = m
            .add(&fact("Costs show in NZD everywhere"), &secrets)
            .unwrap();
        let shop = m
            .add(
                &NewFact {
                    project: "shop".into(),
                    ..fact("The shop's prices live in prices.csv")
                },
                &secrets,
            )
            .unwrap();
        assert_eq!(shop.project, "shop");
        let read_back = m.get(&shop.id).unwrap();
        assert_eq!(read_back.project, "shop", "kept in the file");
        // The window sees everything.
        assert_eq!(m.all().unwrap().len(), 2);
        // Another project's task sees only facts for every task.
        let other = m.clone().for_project("blog", false);
        let ids: Vec<String> = other.all().unwrap().into_iter().map(|f| f.id).collect();
        assert_eq!(ids, vec![everywhere.id.clone()]);
        assert!(other.get(&shop.id).is_err());
        assert!(other.search("prices csv", 5).unwrap().is_empty());
        // The shop's tasks see both; kept to its own, only its own.
        assert_eq!(m.clone().for_project("shop", false).all().unwrap().len(), 2);
        let own = m.clone().for_project("shop", true);
        let ids: Vec<String> = own.all().unwrap().into_iter().map(|f| f.id).collect();
        assert_eq!(ids, vec![shop.id.clone()]);
        // Given to every task again.
        m.set_project(&shop.id, "").unwrap();
        assert_eq!(other.all().unwrap().len(), 2);
    }
}
