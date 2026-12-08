//! Docs library: reference documents a model can look things up in while it
//! works, such as the Python guide for a Python task.
//!
//! A doc pack is a named set of sources (a folder, a file, a web page or a
//! whole docs site fetched once). Forge cuts them into short sections and
//! keeps a local search index for each pack. Packs are linked to every task,
//! to a project, to a role or to one task; a task with packs gets the
//! `search_docs` and `read_doc` tools, so the model searches the docs rather
//! than having them pasted in whole.
//!
//! Everything stays on this PC. A pack made from your own files is private
//! and is not searched by cloud models.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use forge_files::html::decode_entities as decode;
pub use forge_files::html::html_to_text;

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use regex::Regex;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::store::Store;

/// Roughly how long one section is, in characters.
const CHUNK_CHARS: usize = 1500;
/// Most pages fetched from one docs site, unless the pack says otherwise.
pub const DEFAULT_MAX_PAGES: usize = 300;
/// Largest file read from a folder.
const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
/// Most files read from one folder.
const MAX_FOLDER_FILES: usize = 5000;
/// Files a folder pack reads.
const DOC_EXTENSIONS: &[&str] = &[
    "md", "markdown", "txt", "rst", "html", "htm", "pdf", "docx", "pptx", "odt", "odp", "rtf",
    "epub",
];
const SETTING: &str = "docs_links";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    /// Every document in a folder on this PC, and its subfolders.
    Folder,
    /// One file on this PC.
    File,
    /// One web page.
    Url,
    /// A docs site: the page and the pages under it, fetched once.
    Site,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub kind: SourceKind,
    pub location: String,
}

impl Source {
    /// Guess the kind from what was typed: a link, a folder or a file.
    pub fn guess(location: &str) -> Self {
        let l = location.trim().to_string();
        let kind = if l.starts_with("http://") || l.starts_with("https://") {
            if l.ends_with('/') {
                SourceKind::Site
            } else {
                SourceKind::Url
            }
        } else if Path::new(&l).is_dir() {
            SourceKind::Folder
        } else {
            SourceKind::File
        };
        Self { kind, location: l }
    }

    fn is_web(&self) -> bool {
        matches!(self.kind, SourceKind::Url | SourceKind::Site)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PackState {
    /// Not built yet.
    #[default]
    New,
    Building,
    Ready,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pack {
    /// Short name used in links and tool calls, e.g. `python`.
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub sources: Vec<Source>,
    /// Most pages fetched from a docs site.
    #[serde(default = "default_max_pages")]
    pub max_pages: usize,
    #[serde(default)]
    pub state: PackState,
    /// Documents read and sections indexed by the last build.
    #[serde(default)]
    pub documents: usize,
    #[serde(default)]
    pub sections: usize,
    /// While building: what it is reading now.
    #[serde(default)]
    pub progress: Option<String>,
    #[serde(default)]
    pub built_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub error: Option<String>,
    /// Problems with single documents that did not stop the build.
    #[serde(default)]
    pub skipped: Vec<String>,
    /// From the ready-made list.
    #[serde(default)]
    pub catalog: bool,
}

fn default_max_pages() -> usize {
    DEFAULT_MAX_PAGES
}

impl Pack {
    /// Made from your own files: not searched by cloud models.
    pub fn private(&self) -> bool {
        self.sources.iter().any(|s| !s.is_web())
    }
}

/// A ready-made pack: one click fetches and indexes it.
#[derive(Debug, Clone, Serialize)]
pub struct CatalogEntry {
    pub slug: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub url: &'static str,
    pub max_pages: usize,
    /// Roles it suits, offered as links when it is added.
    pub roles: &'static [&'static str],
}

pub const CATALOG: &[CatalogEntry] = &[
    CatalogEntry {
        slug: "python",
        name: "Python standard library",
        description: "The official reference for Python 3's built-in modules: os, pathlib, json, csv, datetime, re, subprocess and the rest.",
        url: "https://docs.python.org/3/library/",
        max_pages: 400,
        roles: &["coder"],
    },
    CatalogEntry {
        slug: "python-tutorial",
        name: "Python tutorial",
        description: "The official Python tutorial: the language itself, step by step.",
        url: "https://docs.python.org/3/tutorial/",
        max_pages: 40,
        roles: &[],
    },
    CatalogEntry {
        slug: "pandas",
        name: "pandas user guide",
        description: "How to load, clean, join, group and reshape tables with pandas.",
        url: "https://pandas.pydata.org/docs/user_guide/",
        max_pages: 80,
        roles: &[],
    },
    CatalogEntry {
        slug: "numpy",
        name: "NumPy user guide",
        description: "Arrays, broadcasting, indexing and the basics of NumPy.",
        url: "https://numpy.org/doc/stable/user/",
        max_pages: 80,
        roles: &[],
    },
];

pub fn catalog_entry(slug: &str) -> Option<&'static CatalogEntry> {
    CATALOG.iter().find(|c| c.slug == slug)
}

/// Turn a name into a short slug: `My Python notes` → `my-python-notes`.
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_string();
    out.chars().take(40).collect()
}

/// Where packs are kept: `<data>/docs/<slug>/pack.json` and `index.db`.
#[derive(Debug, Clone)]
pub struct Library {
    dir: PathBuf,
    /// Reads Word, PowerPoint and scanned PDFs (see `reading.rs`).
    reader: Option<crate::reading::Reader>,
}

impl Library {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join("docs"),
            reader: None,
        }
    }

    /// Read Word, PowerPoint, OpenDocument, RTF and EPUB files, and scanned
    /// PDFs, with this reader.
    pub fn with_reader(mut self, reader: crate::reading::Reader) -> Self {
        self.reader = Some(reader);
        self
    }

    fn pack_dir(&self, slug: &str) -> PathBuf {
        self.dir.join(slug)
    }

    fn index_path(&self, slug: &str) -> PathBuf {
        self.pack_dir(slug).join("index.db")
    }

    /// A pack's folder, for what is kept beside its index.
    pub(crate) fn pack_path(&self, slug: &str) -> PathBuf {
        self.pack_dir(slug)
    }

    /// A pack's word index.
    pub(crate) fn index_file(&self, slug: &str) -> PathBuf {
        self.index_path(slug)
    }

    pub fn list(&self) -> Result<Vec<Pack>> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Ok(out);
        };
        for e in entries.flatten() {
            if let Ok(p) = self.read(&e.path().join("pack.json")) {
                out.push(p);
            }
        }
        out.sort_by_key(|p| p.name.to_lowercase());
        Ok(out)
    }

    fn read(&self, path: &Path) -> Result<Pack> {
        Ok(serde_json::from_slice(&std::fs::read(path)?)?)
    }

    pub fn get(&self, slug: &str) -> Result<Pack> {
        self.read(&self.pack_dir(slug).join("pack.json"))
            .map_err(|_| anyhow!("there is no doc pack called {slug}"))
    }

    pub fn save(&self, pack: &Pack) -> Result<()> {
        let dir = self.pack_dir(&pack.slug);
        std::fs::create_dir_all(&dir)?;
        let tmp = dir.join("pack.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(pack)?)?;
        std::fs::rename(&tmp, dir.join("pack.json"))?;
        Ok(())
    }

    /// Add a new pack (not built yet).
    pub fn create(&self, name: &str, description: &str, sources: Vec<Source>) -> Result<Pack> {
        let name = name.trim();
        if name.is_empty() {
            bail!("give the pack a name");
        }
        if sources.is_empty() {
            bail!("add at least one folder, file or link");
        }
        for s in &sources {
            if s.location.trim().is_empty() {
                bail!("a source has no location");
            }
            if s.is_web() && reqwest::Url::parse(&s.location).is_err() {
                bail!("{} is not a web link", s.location);
            }
            if !s.is_web() && !Path::new(&s.location).exists() {
                bail!("{} was not found on this PC", s.location);
            }
        }
        // Full paths, so the pack builds the same from anywhere.
        let sources: Vec<Source> = sources
            .into_iter()
            .map(|mut s| {
                if !s.is_web() {
                    if let Ok(full) = std::fs::canonicalize(&s.location) {
                        let full = full.display().to_string();
                        s.location = full
                            .strip_prefix(r"\\?\")
                            .map(str::to_string)
                            .unwrap_or(full);
                    }
                }
                s
            })
            .collect();
        let slug = slugify(name);
        if slug.is_empty() {
            bail!("use some letters or numbers in the name");
        }
        if self.pack_dir(&slug).join("pack.json").exists() {
            bail!("there is already a pack called {slug}");
        }
        let pack = Pack {
            slug,
            name: name.to_string(),
            description: description.trim().to_string(),
            sources,
            max_pages: DEFAULT_MAX_PAGES,
            state: PackState::New,
            documents: 0,
            sections: 0,
            progress: None,
            built_at: None,
            error: None,
            skipped: Vec::new(),
            catalog: false,
        };
        self.save(&pack)?;
        Ok(pack)
    }

    /// Add a ready-made pack. Already there: returns it as it is.
    pub fn add_from_catalog(&self, slug: &str) -> Result<Pack> {
        let c = catalog_entry(slug).ok_or_else(|| anyhow!("there is no ready-made pack {slug}"))?;
        if let Ok(p) = self.get(c.slug) {
            return Ok(p);
        }
        let pack = Pack {
            slug: c.slug.to_string(),
            name: c.name.to_string(),
            description: c.description.to_string(),
            sources: vec![Source {
                kind: SourceKind::Site,
                location: c.url.to_string(),
            }],
            max_pages: c.max_pages,
            state: PackState::New,
            documents: 0,
            sections: 0,
            progress: None,
            built_at: None,
            error: None,
            skipped: Vec::new(),
            catalog: true,
        };
        self.save(&pack)?;
        Ok(pack)
    }

    pub fn remove(&self, slug: &str) -> Result<()> {
        self.get(slug)?;
        std::fs::remove_dir_all(self.pack_dir(slug))?;
        Ok(())
    }

    /// Mark a pack as building, so two builds don't run at once.
    pub fn start_build(&self, slug: &str) -> Result<Pack> {
        let mut p = self.get(slug)?;
        if p.state == PackState::Building {
            bail!("{} is already being built", p.name);
        }
        p.state = PackState::Building;
        p.progress = Some("starting".into());
        p.error = None;
        self.save(&p)?;
        Ok(p)
    }

    /// A pack left "building" when Forge stopped is built again from scratch
    /// next time; mark it failed so the window says so.
    pub fn recover(&self) -> Result<()> {
        for mut p in self.list()? {
            if p.state == PackState::Building {
                p.state = PackState::Failed;
                p.progress = None;
                p.error = Some("Forge stopped while this was being built; build it again".into());
                self.save(&p)?;
            }
        }
        Ok(())
    }

    /// Read every source, cut it into sections and index them. Call
    /// [`Library::start_build`] first.
    pub async fn build(&self, slug: &str, http: &reqwest::Client) -> Result<Pack> {
        let result = self.build_inner(slug, http).await;
        let mut p = self.get(slug)?;
        p.progress = None;
        match result {
            Ok((documents, sections, skipped)) => {
                p.state = PackState::Ready;
                p.documents = documents;
                p.sections = sections;
                p.skipped = skipped;
                p.built_at = Some(Utc::now());
                p.error = None;
            }
            Err(e) => {
                p.state = PackState::Failed;
                p.error = Some(format!("{e:#}"));
            }
        }
        self.save(&p)?;
        Ok(p)
    }

    async fn build_inner(
        &self,
        slug: &str,
        http: &reqwest::Client,
    ) -> Result<(usize, usize, Vec<String>)> {
        let pack = self.get(slug)?;
        let mut docs: Vec<Document> = Vec::new();
        let mut skipped: Vec<String> = Vec::new();
        for s in &pack.sources {
            match s.kind {
                SourceKind::Folder => {
                    let files = folder_files(Path::new(&s.location))?;
                    for (i, f) in files.iter().enumerate() {
                        if i % 20 == 0 {
                            self.progress(
                                slug,
                                &format!("reading file {} of {}", i + 1, files.len()),
                            );
                        }
                        match read_file(f, self.reader.as_ref()).await {
                            Ok(d) => docs.extend(d),
                            Err(e) => skipped.push(format!("{}: {e:#}", f.display())),
                        }
                    }
                }
                SourceKind::File => {
                    docs.extend(read_file(Path::new(&s.location), self.reader.as_ref()).await?);
                }
                SourceKind::Url => {
                    self.progress(slug, &format!("fetching {}", s.location));
                    let (d, _) = fetch_page(http, &s.location).await?;
                    docs.push(d);
                }
                SourceKind::Site => {
                    let got = crawl(http, &s.location, pack.max_pages.max(1), |n, url| {
                        self.progress(slug, &format!("fetched {n} page(s); now {url}"));
                    })
                    .await?;
                    if got.0.is_empty() {
                        bail!("no pages could be fetched from {}", s.location);
                    }
                    docs.extend(got.0);
                    skipped.extend(got.1);
                }
            }
        }
        if docs.is_empty() {
            bail!("no documents were found to index");
        }
        self.progress(slug, &format!("indexing {} document(s)", docs.len()));
        let dir = self.pack_dir(slug);
        let index = self.index_path(slug);
        let documents = docs.len();
        let sections = tokio::task::spawn_blocking(move || write_index(&dir, &index, &docs))
            .await
            .map_err(|e| anyhow!("indexing stopped: {e}"))??;
        skipped.truncate(50);
        Ok((documents, sections, skipped))
    }

    fn progress(&self, slug: &str, what: &str) {
        if let Ok(mut p) = self.get(slug) {
            p.progress = Some(what.to_string());
            let _ = self.save(&p);
        }
    }

    /// Search the given packs. Packs not built yet are left out.
    pub fn search(&self, slugs: &[String], query: &str, limit: usize) -> Result<Vec<Hit>> {
        let words = query_words(query);
        if words.is_empty() {
            bail!("say what to look for");
        }
        let mut hits = Vec::new();
        for slug in slugs {
            let path = self.index_path(slug);
            if !path.exists() {
                continue;
            }
            let db = Connection::open(&path)?;
            // Every word first; if that finds nothing, any of them.
            let all = words
                .iter()
                .map(|w| format!("\"{w}\""))
                .collect::<Vec<_>>()
                .join(" ");
            let any = words
                .iter()
                .map(|w| format!("\"{w}\""))
                .collect::<Vec<_>>()
                .join(" OR ");
            let mut found = search_one(&db, slug, &all, limit)?;
            if found.is_empty() {
                found = search_one(&db, slug, &any, limit)?;
            }
            hits.extend(found);
        }
        hits.sort_by(|a, b| {
            a.rank
                .partial_cmp(&b.rank)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        hits.truncate(limit);
        Ok(hits)
    }

    /// One section and the next few after it, by its reference
    /// (`python#120`).
    pub fn read_section(&self, reference: &str, following: usize) -> Result<Vec<Hit>> {
        let (slug, id) = reference
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .split_once('#')
            .ok_or_else(|| anyhow!("give a reference such as python#120, as search_docs shows"))?;
        let id: i64 = id
            .trim()
            .parse()
            .map_err(|_| anyhow!("{reference} is not a section reference"))?;
        let path = self.index_path(slug.trim());
        if !path.exists() {
            bail!("there is no built doc pack called {slug}");
        }
        let db = Connection::open(&path)?;
        let mut stmt = db.prepare(
            "SELECT rowid, title, heading, location, body FROM sections
             WHERE rowid >= ?1 AND rowid <= ?2 ORDER BY rowid",
        )?;
        let first: Option<String> = db
            .query_row(
                "SELECT location FROM sections WHERE rowid = ?1",
                [id],
                |r| r.get(0),
            )
            .ok();
        let Some(first) = first else {
            bail!("{reference} was not found; search again");
        };
        let rows = stmt.query_map(params![id, id + following as i64], |r| {
            Ok(Hit {
                pack: slug.trim().to_string(),
                id: r.get(0)?,
                title: r.get(1)?,
                heading: r.get(2)?,
                location: r.get(3)?,
                text: r.get(4)?,
                rank: 0.0,
            })
        })?;
        // Only sections from the same document.
        Ok(rows
            .filter_map(|r| r.ok())
            .take_while(|h| h.location == first)
            .collect())
    }
}

/// A section that matched a search.
#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub pack: String,
    pub id: i64,
    pub title: String,
    pub heading: String,
    /// The file or web page it came from.
    pub location: String,
    pub text: String,
    #[serde(skip)]
    pub rank: f64,
}

impl Hit {
    pub fn reference(&self) -> String {
        format!("{}#{}", self.pack, self.id)
    }

    /// The file or page it came from, with the page of a PDF in words:
    /// `guide.pdf, page 12`.
    pub fn where_from(&self) -> String {
        match page_of(&self.location) {
            Some((file, page)) => format!("{file}, page {page}"),
            None => self.location.clone(),
        }
    }

    /// The page of a PDF it is on, when known.
    pub fn page(&self) -> Option<u32> {
        page_of(&self.location).map(|(_, p)| p)
    }

    /// Where it is, for citing: `Title › Heading`.
    pub fn place(&self) -> String {
        if self.heading.is_empty() || self.heading == self.title {
            self.title.clone()
        } else {
            format!("{} › {}", self.title, self.heading)
        }
    }
}

/// `file.pdf#page=12` as the file and the page.
pub fn page_of(location: &str) -> Option<(&str, u32)> {
    let (file, page) = location.rsplit_once("#page=")?;
    Some((file, page.parse().ok()?))
}

fn search_one(db: &Connection, slug: &str, q: &str, limit: usize) -> Result<Vec<Hit>> {
    let mut stmt = db.prepare(
        "SELECT rowid, title, heading, location, body, bm25(sections, 4.0, 3.0, 0.0, 1.0)
         FROM sections WHERE sections MATCH ?1 ORDER BY 6 LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![q, limit as i64], |r| {
        Ok(Hit {
            pack: slug.to_string(),
            id: r.get(0)?,
            title: r.get(1)?,
            heading: r.get(2)?,
            location: r.get(3)?,
            text: r.get(4)?,
            rank: r.get(5)?,
        })
    })?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

fn query_words(q: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "the", "a", "an", "of", "to", "in", "on", "for", "and", "or", "is", "how", "what", "do",
        "i", "with", "by", "from", "it", "use",
    ];
    let mut out: Vec<String> = Vec::new();
    for w in q.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        let w = w.to_lowercase();
        if w.is_empty() || STOP.contains(&w.as_str()) || out.contains(&w) {
            continue;
        }
        out.push(w);
    }
    out.truncate(12);
    out
}

/// One document, read and turned into text.
#[derive(Debug, Clone)]
struct Document {
    title: String,
    location: String,
    /// Markdown-like text: headings start with `#`.
    text: String,
}

/// A section of a document, the unit that is searched.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub heading: String,
    pub body: String,
}

fn write_index(dir: &Path, index: &Path, docs: &[Document]) -> Result<usize> {
    let tmp = dir.join("index.db.tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut db = Connection::open(&tmp)?;
    db.execute_batch(
        "CREATE VIRTUAL TABLE sections USING fts5(
            title, heading, location UNINDEXED, body, tokenize = 'porter unicode61');",
    )?;
    let mut n = 0;
    {
        let tx = db.transaction()?;
        {
            let mut ins = tx.prepare(
                "INSERT INTO sections (title, heading, location, body) VALUES (?1, ?2, ?3, ?4)",
            )?;
            for d in docs {
                for s in sections(&d.text) {
                    ins.execute(params![d.title, s.heading, d.location, s.body])?;
                    n += 1;
                }
            }
        }
        tx.commit()?;
    }
    db.execute_batch("INSERT INTO sections(sections) VALUES('optimize');")?;
    drop(db);
    std::fs::rename(&tmp, index)?;
    Ok(n)
}

/// Cut text into sections of about [`CHUNK_CHARS`], each under the heading
/// it belongs to. Long sections are split on paragraphs.
pub fn sections(text: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    let mut heading = String::new();
    let mut paras: Vec<String> = Vec::new();
    let mut para = String::new();
    let mut in_code = false;
    let flush_para = |para: &mut String, paras: &mut Vec<String>| {
        if !para.trim().is_empty() {
            paras.push(para.trim_end().to_string());
        }
        para.clear();
    };
    let flush = |heading: &str, paras: &mut Vec<String>, out: &mut Vec<Section>| {
        let mut body = String::new();
        for p in paras.drain(..) {
            if !body.is_empty() && body.len() + p.len() > CHUNK_CHARS {
                out.push(Section {
                    heading: heading.to_string(),
                    body: std::mem::take(&mut body),
                });
            }
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            // A single huge paragraph is cut at line ends.
            if p.len() > CHUNK_CHARS * 2 {
                for line in p.lines() {
                    if body.len() + line.len() > CHUNK_CHARS && !body.is_empty() {
                        out.push(Section {
                            heading: heading.to_string(),
                            body: std::mem::take(&mut body),
                        });
                    }
                    body.push_str(line);
                    body.push('\n');
                }
            } else {
                body.push_str(&p);
            }
        }
        if !body.trim().is_empty() {
            out.push(Section {
                heading: heading.to_string(),
                body,
            });
        }
    };
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("```") {
            in_code = !in_code;
        }
        let is_heading = !in_code
            && t.starts_with('#')
            && t.trim_start_matches('#').starts_with(' ')
            && t.len() < 200;
        if is_heading {
            flush_para(&mut para, &mut paras);
            flush(&heading, &mut paras, &mut out);
            heading = t
                .trim_start_matches('#')
                .trim()
                .trim_end_matches('¶')
                .trim()
                .to_string();
            continue;
        }
        if line.trim().is_empty() && !in_code {
            flush_para(&mut para, &mut paras);
        } else {
            para.push_str(line);
            para.push('\n');
        }
    }
    flush_para(&mut para, &mut paras);
    flush(&heading, &mut paras, &mut out);
    out
}

fn folder_files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        let entries =
            std::fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))?;
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.')
                || ["node_modules", "target", "__pycache__", ".venv", "venv"]
                    .contains(&name.as_str())
            {
                continue;
            }
            if p.is_dir() {
                todo.push(p);
            } else if is_doc_file(&p) {
                out.push(p);
                if out.len() >= MAX_FOLDER_FILES {
                    return Ok(out);
                }
            }
        }
    }
    out.sort();
    Ok(out)
}

fn is_doc_file(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| DOC_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Read one file as a document. `None` for a file that is not a document.
/// Word, PowerPoint and other office files, and scanned PDFs, need a
/// reader.
/// A file as documents: one, or one a page for a PDF with text inside, so
/// a section found in it can say its page (`file.pdf#page=12`).
async fn read_file(path: &Path, reader: Option<&crate::reading::Reader>) -> Result<Vec<Document>> {
    if !is_doc_file(path) {
        return Ok(Vec::new());
    }
    let meta = std::fs::metadata(path).with_context(|| format!("reading {}", path.display()))?;
    if meta.len() > MAX_FILE_BYTES {
        bail!("larger than {} MB", MAX_FILE_BYTES / 1024 / 1024);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let bytes = std::fs::read(path)?;
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let (title, text) = match ext.as_str() {
        "html" | "htm" => html_to_text(&String::from_utf8_lossy(&bytes)),
        "pdf" => {
            let b = bytes.clone();
            let pages = tokio::task::spawn_blocking(move || forge_files::pdf::text_pages(&b))
                .await
                .map_err(|_| anyhow!("this PDF could not be read"))?
                .unwrap_or_default();
            let text = pages.join("\n\n");
            if text.split_whitespace().count() >= 20 {
                let title = first_heading(&text).unwrap_or(stem);
                let at = path.display().to_string();
                return Ok(pages
                    .into_iter()
                    .enumerate()
                    .filter(|(_, t)| !t.trim().is_empty())
                    .map(|(i, t)| Document {
                        title: title.clone(),
                        location: format!("{at}#page={}", i + 1),
                        text: t,
                    })
                    .collect());
            }
            // Little or no text inside: a scan, read with OCR.
            if text.split_whitespace().count() < 20 {
                match reader {
                    Some(r) => {
                        let name = format!("{stem}.pdf");
                        (
                            String::new(),
                            r.read_bytes(&name, bytes, Some(path), 0).await?.text,
                        )
                    }
                    None if text.trim().is_empty() => {
                        bail!("this PDF has no text inside (a scan); OCR is not available here")
                    }
                    None => (String::new(), text),
                }
            } else {
                (String::new(), text)
            }
        }
        "rst" => (
            String::new(),
            rst_headings(&String::from_utf8_lossy(&bytes)),
        ),
        "md" | "markdown" | "txt" => (String::new(), String::from_utf8_lossy(&bytes).into_owned()),
        _ => {
            let r = reader.ok_or_else(|| anyhow!("Forge can't read .{ext} files here"))?;
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            (
                String::new(),
                r.read_bytes(&name, bytes, Some(path), 0).await?.text,
            )
        }
    };
    let title = if title.is_empty() {
        first_heading(&text).unwrap_or(stem)
    } else {
        title
    };
    Ok(vec![Document {
        title,
        location: path.display().to_string(),
        text,
    }])
}

fn first_heading(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|l| l.starts_with("# "))
        .map(|l| {
            l.trim_start_matches('#')
                .trim()
                .trim_end_matches('¶')
                .trim()
                .to_string()
        })
}

/// reStructuredText headings are underlined; turn them into `#` headings.
fn rst_headings(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        let next = lines.get(i + 1).copied().unwrap_or("");
        let underline = next.len() >= 3
            && next.len() >= l.trim().len()
            && !l.trim().is_empty()
            && next.chars().all(|c| "=-~^\"'*+#".contains(c));
        if underline {
            out.push_str("## ");
            out.push_str(l.trim());
            out.push('\n');
            i += 2;
            continue;
        }
        out.push_str(l);
        out.push('\n');
        i += 1;
    }
    out
}

async fn fetch_page(http: &reqwest::Client, url: &str) -> Result<(Document, Vec<String>)> {
    let resp = http
        .get(url)
        .send()
        .await
        .with_context(|| format!("fetching {url}"))?;
    if !resp.status().is_success() {
        bail!("{url} answered {}", resp.status());
    }
    let final_url = resp.url().to_string();
    let ct = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let bytes = resp.bytes().await?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        bail!("{url} is too large");
    }
    if ct.contains("pdf") {
        let b = bytes.to_vec();
        let text = tokio::task::spawn_blocking(move || forge_files::pdf::text(&b))
            .await
            .map_err(|_| anyhow!("{url}: this PDF could not be read"))?
            .map_err(|e| anyhow!("{url}: this PDF could not be read: {e}"))?;
        let title = final_url
            .rsplit('/')
            .next()
            .unwrap_or(&final_url)
            .to_string();
        return Ok((
            Document {
                title,
                location: final_url,
                text,
            },
            Vec::new(),
        ));
    }
    let raw = String::from_utf8_lossy(&bytes).into_owned();
    if ct.contains("html") || raw.trim_start().starts_with('<') {
        let links = links(&raw, &final_url);
        let (title, text) = html_to_text(&raw);
        let title = if title.is_empty() {
            first_heading(&text).unwrap_or_else(|| final_url.clone())
        } else {
            title
        };
        Ok((
            Document {
                title,
                location: final_url,
                text,
            },
            links,
        ))
    } else {
        let title = first_heading(&raw).unwrap_or_else(|| final_url.clone());
        Ok((
            Document {
                title,
                location: final_url,
                text: raw,
            },
            Vec::new(),
        ))
    }
}

/// Links on a page, made absolute, without `#part` or `?query`.
fn links(html: &str, base: &str) -> Vec<String> {
    let Ok(base) = reqwest::Url::parse(base) else {
        return Vec::new();
    };
    let re = Regex::new(r#"(?i)href\s*=\s*["']([^"'#]+)"#).expect("valid pattern");
    let mut out = Vec::new();
    for c in re.captures_iter(html) {
        if let Ok(mut u) = base.join(&decode(&c[1])) {
            u.set_fragment(None);
            u.set_query(None);
            out.push(u.to_string());
        }
    }
    out
}

/// A link the crawl stays on: the same site, under the starting folder, and
/// a page rather than a picture or download.
fn in_scope(url: &str, start: &reqwest::Url) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else {
        return false;
    };
    let prefix = match start.path().rfind('/') {
        Some(i) => &start.path()[..=i],
        None => "/",
    };
    if u.host_str() != start.host_str()
        || u.scheme() != start.scheme()
        || !u.path().starts_with(prefix)
    {
        return false;
    }
    let last = u.path().rsplit('/').next().unwrap_or("");
    match last.rsplit_once('.') {
        Some((_, ext)) => ["html", "htm", "md", "txt"].contains(&ext.to_ascii_lowercase().as_str()),
        None => true,
    }
}

/// Fetch a docs site: the start page and the pages it links to under the
/// same folder, up to `max` pages. Returns the documents and the pages that
/// could not be fetched.
async fn crawl(
    http: &reqwest::Client,
    start: &str,
    max: usize,
    progress: impl Fn(usize, &str),
) -> Result<(Vec<Document>, Vec<String>)> {
    let start_url = reqwest::Url::parse(start).map_err(|_| anyhow!("{start} is not a web link"))?;
    let mut seen: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    let mut docs = Vec::new();
    let mut failed = Vec::new();
    seen.insert(start_url.to_string());
    queue.push_back(start_url.to_string());
    while let Some(url) = queue.pop_front() {
        if docs.len() >= max {
            break;
        }
        progress(docs.len(), &url);
        match fetch_page(http, &url).await {
            Ok((doc, found)) => {
                for l in found {
                    // index.html and the folder are the same page.
                    let l = l
                        .strip_suffix("index.html")
                        .map(str::to_string)
                        .unwrap_or(l);
                    if in_scope(&l, &start_url) && seen.insert(l.clone()) {
                        queue.push_back(l);
                    }
                }
                if !doc.text.trim().is_empty() {
                    docs.push(doc);
                }
            }
            Err(e) => failed.push(format!("{e:#}")),
        }
    }
    Ok((docs, failed))
}

/// Which packs go with which work. Saved as a setting.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Links {
    /// Packs every task can search.
    pub all: Vec<String>,
    /// Packs for every task in a project.
    pub projects: BTreeMap<String, Vec<String>>,
    /// Packs for every task handed to a role, e.g. `coder`.
    pub roles: BTreeMap<String, Vec<String>>,
    /// Packs picked for one task.
    pub tasks: BTreeMap<i64, Vec<String>>,
}

impl Links {
    pub fn load(store: &Store) -> Result<Self> {
        Ok(store
            .get_setting(SETTING)?
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default())
    }

    pub fn save(&self, store: &Store) -> Result<()> {
        store.set_setting(SETTING, &serde_json::to_value(self)?)
    }

    /// The packs a task can search, in order, each once.
    pub fn for_task(&self, task_id: i64, project: &str, role: Option<&str>) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let lists = [
            self.tasks.get(&task_id),
            role.and_then(|r| self.roles.get(r)),
            self.projects.get(project),
            Some(&self.all),
        ];
        for l in lists.into_iter().flatten() {
            for s in l {
                if !out.contains(s) {
                    out.push(s.clone());
                }
            }
        }
        out
    }

    /// Set what a pack is used for: everywhere, and which projects and roles.
    pub fn set_for_pack(&mut self, slug: &str, all: bool, projects: &[String], roles: &[String]) {
        let slug = slug.to_string();
        self.all.retain(|s| *s != slug);
        if all {
            self.all.push(slug.clone());
        }
        for (map, wanted) in [(&mut self.projects, projects), (&mut self.roles, roles)] {
            for l in map.values_mut() {
                l.retain(|s| *s != slug);
            }
            for w in wanted {
                let w = w.trim();
                if !w.is_empty() {
                    map.entry(w.to_string()).or_default().push(slug.clone());
                }
            }
            map.retain(|_, l| !l.is_empty());
        }
    }

    /// Where a pack is used, for the window.
    pub fn used_for(&self, slug: &str) -> Value {
        let pick = |m: &BTreeMap<String, Vec<String>>| -> Vec<String> {
            m.iter()
                .filter(|(_, l)| l.iter().any(|s| s == slug))
                .map(|(k, _)| k.clone())
                .collect()
        };
        serde_json::json!({
            "all": self.all.iter().any(|s| s == slug),
            "projects": pick(&self.projects),
            "roles": pick(&self.roles),
        })
    }

    pub fn set_for_task(&mut self, task_id: i64, packs: Vec<String>) {
        let packs: Vec<String> = packs
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if packs.is_empty() {
            self.tasks.remove(&task_id);
        } else {
            self.tasks.insert(task_id, packs);
        }
    }

    /// Forget a removed pack everywhere.
    pub fn forget(&mut self, slug: &str) {
        self.set_for_pack(slug, false, &[], &[]);
        for l in self.tasks.values_mut() {
            l.retain(|s| s != slug);
        }
        self.tasks.retain(|_, l| !l.is_empty());
    }
}

/// The packs one task can search, handed to its toolbox.
#[derive(Debug, Clone)]
pub struct Attached {
    pub library: Library,
    /// (slug, name, description) of each ready pack.
    pub packs: Vec<(String, String, String)>,
    /// Search by meaning and re-rank, when set up (see `docs_meaning.rs`).
    pub meaning: Option<crate::docs_meaning::Meaning>,
}

impl Attached {
    /// The ready packs among `slugs`. Private packs are left out for a cloud
    /// model. `None` when nothing is left.
    pub fn for_task(data_dir: &Path, slugs: &[String], cloud: bool) -> Option<Self> {
        let library = Library::new(data_dir);
        let packs: Vec<(String, String, String)> = slugs
            .iter()
            .filter_map(|s| library.get(s).ok())
            .filter(|p| {
                p.state == PackState::Ready
                    || (p.built_at.is_some() && p.state == PackState::Building)
            })
            .filter(|p| !(cloud && p.private()))
            .map(|p| (p.slug, p.name, p.description))
            .collect();
        (!packs.is_empty()).then_some(Self {
            library,
            packs,
            meaning: None,
        })
    }

    pub fn slugs(&self) -> Vec<String> {
        self.packs.iter().map(|p| p.0.clone()).collect()
    }

    /// A line for the model's instructions naming the packs.
    pub fn note(&self) -> String {
        let names: Vec<String> = self
            .packs
            .iter()
            .map(|(s, n, _)| format!("{n} ({s})"))
            .collect();
        format!(
            "Reference docs you can search with search_docs: {}. Look things up there \
             rather than guessing at an API, and cite each section you used by its reference \
             in brackets, right after the claim it supports, e.g. [python#120].",
            names.join(", ")
        )
    }

    /// The packs a search covers: the one asked for, or all of them.
    fn search_slugs(&self, pack: Option<&str>) -> Result<Vec<String>> {
        Ok(match pack.map(str::trim).filter(|p| !p.is_empty()) {
            Some(p) => {
                if !self.packs.iter().any(|x| x.0 == p) {
                    bail!(
                        "there is no pack {p} for this task; use one of: {}",
                        self.slugs().join(", ")
                    );
                }
                vec![p.to_string()]
            }
            None => self.slugs(),
        })
    }

    /// The `search_docs` answer by words alone: the best sections, each
    /// with where it is from, cut short so a few fit.
    pub fn search_text(&self, query: &str, pack: Option<&str>) -> Result<String> {
        let slugs = self.search_slugs(pack)?;
        let hits = self.library.search(&slugs, query, 5)?;
        Ok(hits_text(&hits, &slugs, query))
    }

    /// The `search_docs` answer: by words and meaning, re-ranked when a
    /// re-rank model is set, and how the passages were found.
    pub async fn search_text_ranked(
        &self,
        query: &str,
        pack: Option<&str>,
    ) -> Result<(String, crate::docs_meaning::HowFound)> {
        let slugs = self.search_slugs(pack)?;
        let (hits, how) =
            crate::docs_meaning::search(&self.library, &slugs, query, 5, self.meaning.as_ref())
                .await?;
        Ok((hits_text(&hits, &slugs, query), how))
    }

    pub fn read_text(&self, reference: &str) -> Result<String> {
        let slug = reference
            .trim()
            .trim_start_matches('[')
            .split('#')
            .next()
            .unwrap_or("");
        if !self.packs.iter().any(|x| x.0 == slug) {
            bail!(
                "{reference} is not in this task's docs ({})",
                self.slugs().join(", ")
            );
        }
        let secs = self.library.read_section(reference, 3)?;
        let mut out = String::new();
        for h in secs {
            out.push_str(&format!(
                "[{}] {}\n{}\n\n",
                h.reference(),
                h.place(),
                h.text.trim()
            ));
        }
        Ok(cut(&out, 8000))
    }
}

/// Found sections for the model, the first two longer. Each starts with
/// its reference in brackets, the way the answer should cite it, and says
/// the page of a PDF when it is known.
fn hits_text(hits: &[Hit], slugs: &[String], query: &str) -> String {
    if hits.is_empty() {
        return format!(
            "Nothing in {} matched \"{query}\". Try other words, such as a module or function name.",
            slugs.join(", ")
        );
    }
    let mut out = String::new();
    for (i, h) in hits.iter().enumerate() {
        let limit = if i < 2 { 1500 } else { 600 };
        out.push_str(&format!(
            "[{}] {}\n{}\n{}\n\n",
            h.reference(),
            h.place(),
            h.where_from(),
            cut(&h.text, limit)
        ));
    }
    out.push_str("Cite a section where you use it by its reference in brackets, e.g. [");
    out.push_str(&hits[0].reference());
    out.push_str("]. Use read_doc with a reference, e.g. read_doc(ref=\"");
    out.push_str(&hits[0].reference());
    out.push_str("\"), to read a section in full and what follows it.");
    out
}

fn cut(s: &str, n: usize) -> String {
    if s.len() <= n {
        return s.trim().to_string();
    }
    let mut end = n;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", s[..end].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_short_and_plain() {
        assert_eq!(slugify("My Python notes!"), "my-python-notes");
        assert_eq!(slugify("  pandas  "), "pandas");
        assert_eq!(slugify("***"), "");
    }

    #[test]
    fn text_is_cut_under_headings() {
        let text = "# Guide\nIntro line.\n\n## pathlib\nPath objects.\n\nMore about paths.\n\n## json\nLoads and dumps.\n";
        let s = sections(text);
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].heading, "Guide");
        assert_eq!(s[1].heading, "pathlib");
        assert!(s[1].body.contains("More about paths."));
        assert_eq!(s[2].heading, "json");
    }

    #[test]
    fn long_sections_are_split() {
        let para = "word ".repeat(200);
        let text = format!("# Big\n{para}\n\n{para}\n\n{para}\n");
        let s = sections(&text);
        assert!(s.len() >= 2);
        assert!(s.iter().all(|x| x.heading == "Big"));
        assert!(s.iter().all(|x| x.body.len() <= CHUNK_CHARS * 2 + 10));
    }

    #[test]
    fn code_blocks_keep_their_hash_lines() {
        let text = "# Shell\n```\n# not a heading\necho hi\n```\n";
        let s = sections(text);
        assert_eq!(s.len(), 1);
        assert!(s[0].body.contains("# not a heading"));
    }

    #[test]
    fn rst_underlines_become_headings() {
        let t = rst_headings("Title\n=====\n\nText.\n\nPart\n----\nMore.\n");
        assert!(t.contains("## Title"));
        assert!(t.contains("## Part"));
    }

    #[test]
    fn pages_lose_their_menus() {
        let html = r#"<html><head><title>pathlib — Object-oriented paths</title></head><body>
            <nav>Home Index Modules</nav>
            <div class="body" role="main"><h1>pathlib</h1><p>Classes for paths.</p></div>
            <footer>Copyright</footer></body></html>"#;
        let (title, text) = html_to_text(html);
        assert_eq!(title, "pathlib");
        assert!(text.contains("Classes for paths."));
        assert!(!text.contains("Modules"));
        assert!(!text.contains("Copyright"));
    }

    #[test]
    fn crawl_stays_under_the_start() {
        let start = reqwest::Url::parse("https://docs.python.org/3/library/").unwrap();
        assert!(in_scope(
            "https://docs.python.org/3/library/os.html",
            &start
        ));
        assert!(in_scope("https://docs.python.org/3/library/", &start));
        assert!(!in_scope(
            "https://docs.python.org/3/tutorial/index.html",
            &start
        ));
        assert!(!in_scope("https://example.com/3/library/os.html", &start));
        assert!(!in_scope(
            "https://docs.python.org/3/library/logo.png",
            &start
        ));
    }

    #[test]
    fn links_are_made_absolute() {
        let l = links(
            r##"<a href="os.html#module-os">os</a> <a href='../tutorial/'>t</a> <a href="#top">top</a>"##,
            "https://docs.python.org/3/library/index.html",
        );
        assert_eq!(
            l,
            vec![
                "https://docs.python.org/3/library/os.html".to_string(),
                "https://docs.python.org/3/tutorial/".to_string()
            ]
        );
    }

    #[test]
    fn links_collect_packs_for_a_task() {
        let mut l = Links::default();
        l.set_for_pack("python", false, &[], &["coder".into()]);
        l.set_for_pack("house", true, &[], &[]);
        l.set_for_pack("pandas", false, &["budget".into()], &[]);
        l.set_for_task(7, vec!["numpy".into()]);
        assert_eq!(
            l.for_task(7, "budget", Some("coder")),
            vec!["numpy", "python", "pandas", "house"]
        );
        assert_eq!(l.for_task(8, "other", None), vec!["house"]);
        l.forget("python");
        assert_eq!(l.for_task(8, "x", Some("coder")), vec!["house"]);
        assert!(l.roles.is_empty());
        assert_eq!(
            l.used_for("pandas")["projects"],
            serde_json::json!(["budget"])
        );
    }

    #[tokio::test]
    async fn a_folder_pack_is_built_and_searched() {
        let data = std::env::temp_dir().join(format!("forge-docs-{}", std::process::id()));
        let src = data.join("notes");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(
            src.join("paths.md"),
            "# Paths\nUse pathlib.Path for paths.\n\n## Reading files\nPath.read_text() reads a whole file as a string.\n",
        )
        .unwrap();
        std::fs::write(
            src.join("sub").join("json.txt"),
            "JSON\n\njson.loads parses a string; json.dumps writes one.\n",
        )
        .unwrap();
        std::fs::write(src.join("image.png"), [0u8, 1, 2]).unwrap();
        let lib = Library::new(&data);
        let p = lib
            .create(
                "My notes",
                "",
                vec![Source::guess(&src.display().to_string())],
            )
            .unwrap();
        assert_eq!(p.sources[0].kind, SourceKind::Folder);
        assert!(p.private());
        assert!(lib
            .create(
                "My notes",
                "",
                vec![Source::guess(&src.display().to_string())]
            )
            .is_err());
        lib.start_build(&p.slug).unwrap();
        assert!(lib.start_build(&p.slug).is_err());
        let built = lib.build(&p.slug, &reqwest::Client::new()).await.unwrap();
        assert_eq!(built.state, PackState::Ready, "{:?}", built.error);
        assert_eq!(built.documents, 2);
        assert!(built.sections >= 3);

        let hits = lib
            .search(std::slice::from_ref(&p.slug), "how do I read a file", 5)
            .unwrap();
        assert_eq!(hits[0].heading, "Reading files");
        assert_eq!(hits[0].title, "Paths");
        // Porter stemming: "parsing" finds "parses".
        let hits = lib
            .search(std::slice::from_ref(&p.slug), "parsing json", 5)
            .unwrap();
        assert!(hits[0].text.contains("json.loads"));

        let a = Attached::for_task(&data, std::slice::from_ref(&p.slug), false).unwrap();
        let text = a.search_text("read_text", None).unwrap();
        assert!(text.contains("[my-notes#"), "{text}");
        assert!(text.contains("paths.md"));
        let r = hits[0].reference();
        assert!(a.read_text(&r).unwrap().contains("json.dumps"));
        assert!(a.search_text("x", Some("other")).is_err());
        // Your own files are not searched by cloud models.
        assert!(Attached::for_task(&data, std::slice::from_ref(&p.slug), true).is_none());

        lib.remove(&p.slug).unwrap();
        assert!(lib.list().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&data);
    }
}
#[cfg(test)]
mod sphinx {
    /// A page shaped like docs.python.org's.
    #[test]
    fn sphinx_pages_keep_only_their_text() {
        let html = r##"<!DOCTYPE html><html><head><title>pathlib — Object-oriented filesystem paths &#8212; Python 3.13 documentation</title></head><body>
<div class="related" role="navigation"><ul><li><a href="../index.html">Python</a></li></ul></div>
<div class="document"><div class="documentwrapper"><div class="bodywrapper"><div class="body" role="main">
<section id="module-pathlib"><h1><code>pathlib</code> — Object-oriented filesystem paths<a class="headerlink" href="#module-pathlib" title="Link to this heading">¶</a></h1>
<p><strong>Source code:</strong> <a href="https://github.com/python/cpython/tree/3.13/Lib/pathlib/">Lib/pathlib/</a></p>
<section id="basic-use"><h2>Basic use<a class="headerlink" href="#basic-use">¶</a></h2>
<p>Importing the main class:</p>
<div class="highlight-python3"><pre><span>&gt;&gt;&gt; </span>from pathlib import Path</pre></div>
<dl class="py method"><dt class="sig" id="pathlib.Path.read_text"><span class="sig-prename">Path.</span><span class="sig-name">read_text</span>(<em>encoding=None</em>)</dt><dd><p>Return the decoded contents of the pointed-to file as a string.</p></dd></dl>
</section></section></div></div></div>
<div class="sphinxsidebar" role="navigation"><h3>Table of Contents</h3><ul><li>Basic use</li></ul></div></div>
<div class="footer">© Copyright 2001 Python Software Foundation.</div></body></html>"##;
        let (t, text) = super::html_to_text(html);
        assert_eq!(t, "pathlib — Object-oriented filesystem paths");
        assert!(text.contains("Return the decoded contents"));
        assert!(text.contains("Source code:** Lib/pathlib/"), "{text}");
        assert!(!text.contains("Table of Contents"));
        assert!(!text.contains("Copyright"));
        assert!(!text.contains('¶'));
        let s = super::sections(&text);
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].heading, "Basic use");
    }
}
