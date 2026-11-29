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
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            dir: None,
            approve_tool_writes: true,
            tidy_cron: "0 3 * * 0".into(),
            tidy_model: None,
            recall: 6,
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
    #[serde(skip)]
    pub body: String,
}

const KINDS: &[&str] = &["user", "preference", "project", "reference", "fact"];

impl Fact {
    pub fn render(&self) -> String {
        format!(
            "---\nid: {}\ntype: {}\nsource: {}\ndate: {}\nconfidence: {}\nstatus: {}\ntags: [{}]\n---\n\n{}\n",
            self.id,
            self.kind,
            self.source.replace('\n', " "),
            self.date,
            self.confidence,
            self.status.as_str(),
            self.tags.join(", "),
            self.body.trim()
        )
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
            body: body.trim_start_matches('-').trim().to_string(),
        };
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
                "status" => {
                    f.status = match v {
                        "pending" => Status::Pending,
                        "archived" => Status::Archived,
                        _ => Status::Active,
                    }
                }
                "tags" => {
                    f.tags = v
                        .trim_matches(['[', ']'])
                        .split(',')
                        .map(|t| t.trim().to_string())
                        .filter(|t| !t.is_empty())
                        .collect()
                }
                _ => {}
            }
        }
        if f.id.is_empty() {
            bail!("the fact has no id");
        }
        Ok(f)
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
}

/// The memory folder.
#[derive(Debug, Clone)]
pub struct Memory {
    pub dir: PathBuf,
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
        if !ignore.exists() {
            let _ = std::fs::write(&ignore, "summary.md\n.last-tidy\n");
        }
        Ok(Self { dir: resolved })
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
        Fact::parse(&text)
    }

    /// Save a new fact. Refuses secrets; returns the stored fact.
    pub fn add(&self, new: &NewFact, secrets: &Secrets) -> Result<Fact> {
        let body = new.body.trim();
        if body.is_empty() {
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
            body: body.to_string(),
        };
        self.save(&fact)?;
        Ok(fact)
    }

    pub fn save(&self, f: &Fact) -> Result<()> {
        let p = self.path_of(&f.id)?;
        std::fs::write(&p, f.render()).with_context(|| format!("writing {}", p.display()))
    }

    pub fn set_status(&self, id: &str, status: Status) -> Result<Fact> {
        let mut f = self.get(id)?;
        f.status = status;
        self.save(&f)?;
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
            .filter(|f| f.status == Status::Active)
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

fn slug(body: &str) -> String {
    let w: Vec<String> = words(body).into_iter().take(6).collect();
    let s = w.join("-");
    let s: String = s.chars().take(60).collect();
    if s.is_empty() {
        format!("fact-{}", Local::now().format("%Y%m%d%H%M%S"))
    } else {
        s
    }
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
          \"archive\": [{\"id\": \"id3\", \"why\": \"out of date because ...\"}]}\n\
         Merge only facts that say the same thing or one adds detail to the other. Archive only facts that a newer fact \
         clearly replaces. Never invent facts. Leave lists empty when nothing needs doing.\n\nFacts:\n",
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
                    ..Default::default()
                },
                secrets,
            ) {
                Ok(f) => notes.push(format!("proposed {} to replace {replaced}", f.id)),
                Err(e) => notes.push(format!("skipped a merge: {e}")),
            }
        }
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

    /// Approve a fact. Approving a merged fact archives the ones it replaces.
    pub fn approve(&self, id: &str) -> Result<Vec<String>> {
        let f = self.set_status(id, Status::Active)?;
        let mut archived = Vec::new();
        if let Some(list) = f.source.strip_prefix("tidy:") {
            for old in list.split(',') {
                if self.set_status(old, Status::Archived).is_ok() {
                    archived.push(old.to_string());
                }
            }
        }
        Ok(archived)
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
    let facts: Vec<Fact> = memory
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
            },
            |_| {},
        )
        .await?;
    let plan = parse_tidy(&reply.content)?;
    let mut notes = memory.apply_tidy(&plan, secrets)?;
    std::fs::write(
        memory.dir.join(".last-tidy"),
        chrono::Utc::now().to_rfc3339(),
    )?;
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
    fn imported_notes_become_pending_facts() {
        let m = mem("import");
        let s = Secrets::fixed(&[]);
        let (n, skipped) = m
            .import("# Notes\n\n- Likes mockups first\n- Has a second PC with an RTX 2080\n\nWorks in plain Windows.", "import:claude", &s)
            .unwrap();
        assert_eq!((n, skipped.len()), (3, 0));
        assert!(m.all().unwrap().iter().all(|f| f.status == Status::Pending));
    }
}
