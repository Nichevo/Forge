//! Done means shown: what Forge looks at itself when a model says it is
//! finished, so an answer stands on what is there and not on what the
//! model says of it.
//!
//! - the quotations and links in the answer, against what the run read
//!   (`citations.rs`);
//! - the web page it built or changed, opened at two widths, light and dark
//!   (`pagecheck.rs`);
//! - the documents it wrote, read back and compared with the request
//!   (`readback.rs`).
//!
//! What is wrong goes back to the model while it still has the work in
//! mind, once or twice. What is still wrong after that is listed under
//! "Not checked"; a page that does not open or a document that can't be
//! read hands the task back.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::backend::Backend;
use crate::chat::{ChatMessage, ChatStats};
use crate::citations::{self, Seen};
use crate::feedback::FeedbackSettings;
use crate::pagecheck::{self, Page};
use crate::readback::{self, Doc};
use crate::store::Task;
use crate::tools::Toolbox;

/// The run event the report is kept in.
pub const EVENT: &str = "shown";
/// How a hand-back from these checks starts, so a task is handed back for
/// them once and not round and round.
pub const HANDED: &str = "Forge looked at the result itself:";

/// Times a run is asked to fix its page, and its documents.
const PAGE_ASKS: usize = 2;
const DOC_ASKS: usize = 1;

/// What Forge saw of one run's result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Report {
    pub sources: citations::Report,
    pub pages: Vec<Page>,
    /// Pages that only work through a server the run never opened.
    pub pages_unseen: Vec<String>,
    pub docs: Vec<Doc>,
}

impl Report {
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
            && self.pages.is_empty()
            && self.pages_unseen.is_empty()
            && self.docs.is_empty()
    }

    /// The newest report among a run's events.
    pub fn of(events: &[crate::store::RunEvent]) -> Option<Report> {
        events
            .iter()
            .rev()
            .find(|e| e.kind == EVENT)
            .and_then(|e| serde_json::from_value(e.data.clone()).ok())
    }

    /// Why the step is not done, if what Forge saw says so: a page that
    /// does not open or work, or a document that can't be read.
    pub fn stops(&self) -> Option<String> {
        let mut why: Vec<String> = self
            .pages
            .iter()
            .filter(|p| p.stops())
            .map(|p| {
                let what: Vec<String> = p
                    .failed
                    .iter()
                    .map(|f| format!("it did not open: {f}"))
                    .chain(p.broken.iter().cloned())
                    .collect();
                format!("{}: {}", p.name, what.join("; "))
            })
            .collect();
        why.extend(
            self.docs
                .iter()
                .filter_map(|d| d.failed.as_ref().map(|f| format!("{}: {f}", d.file))),
        );
        (!why.is_empty()).then(|| format!("{HANDED} {}", why.join(". ")))
    }

    /// Lines for "Not checked".
    pub fn not_checked(&self) -> Vec<String> {
        let mut out = self.sources.not_checked();
        for p in self.pages.iter().filter(|p| !p.fine()) {
            out.push(format!(
                "Forge opened {} and saw: {}.",
                p.name,
                p.faults().join("; ")
            ));
        }
        if !self.pages_unseen.is_empty() {
            out.push(format!(
                "{} only works through its own server, which was not running, so Forge could not look at it.",
                self.pages_unseen.join(", ")
            ));
        }
        for d in self.docs.iter().filter(|d| !d.fine()) {
            match &d.failed {
                Some(f) => out.push(format!("{}: {f}.", d.file)),
                None => out.push(format!(
                    "Read back against what you asked, {} may lack: {}.",
                    d.file,
                    d.missing.join("; ")
                )),
            }
        }
        out
    }

    /// One line for each thing looked at, for the walkthrough.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let s = &self.sources;
        if !s.quotes.is_empty() {
            let found = s.quotes.iter().filter(|q| q.found).count();
            out.push(format!(
                "Quotations found in what it read: {found} of {}",
                s.quotes.len()
            ));
        }
        if !s.links.is_empty() {
            let opened = s.links_at(citations::Standing::Opened).len();
            out.push(format!("Links it opened: {opened} of {}", s.links.len()));
        }
        for p in &self.pages {
            out.push(format!(
                "Opened {} on a phone and a desktop, light and dark: {}",
                p.name,
                if p.fine() {
                    "nothing wrong".to_string()
                } else {
                    p.faults().join("; ")
                }
            ));
        }
        for d in &self.docs {
            let read = if d.compared {
                "read back and compared with the request"
            } else {
                "read back"
            };
            out.push(match (&d.failed, d.missing.is_empty()) {
                (Some(f), _) => format!("{}: {f}", d.file),
                (None, true) => format!("{} ({} words): {read}, nothing missing", d.file, d.words),
                (None, false) => format!(
                    "{} ({} words): {read}; may lack {}",
                    d.file,
                    d.words,
                    d.missing.join("; ")
                ),
            });
        }
        out
    }
}

/// What the checks need to know about the run.
pub struct Place<'a> {
    pub backend: &'a Backend,
    /// The model that did the work.
    pub model: &'a str,
    pub task: &'a Task,
    pub toolbox: &'a Toolbox,
    pub folder: &'a Path,
    pub data_dir: &'a Path,
    pub run_id: i64,
    pub started: SystemTime,
    /// Everything you asked, in your words.
    pub request: &'a str,
}

/// The checks of one run, kept from its start to its end.
#[derive(Debug, Default)]
pub struct Shown {
    sources: bool,
    pages: bool,
    docs: bool,
    seen: Seen,
    /// Pages on this PC's own address the run opened, oldest first.
    visited: Vec<String>,
    sources_asked: bool,
    page_asks: usize,
    doc_asks: usize,
    /// The changed files at the last look, to look again only after a change.
    looked_at: Option<Vec<(PathBuf, SystemTime)>>,
    /// The answer as it was before Forge asked for a fix.
    before: Option<String>,
    /// The last ask was only about words in the answer: no file changes.
    pub words_only: bool,
    pub report: Report,
}

impl Shown {
    /// `on` is false for planning, bench and trial runs, which are left as
    /// they are.
    pub fn new(settings: &FeedbackSettings, on: bool, messages: &[ChatMessage]) -> Self {
        let sources = on && settings.check_sources;
        Self {
            sources,
            pages: on && settings.check_pages,
            docs: on && settings.read_back,
            seen: if sources {
                Seen::from_messages(messages)
            } else {
                Seen::default()
            },
            ..Default::default()
        }
    }

    /// Note a finished tool call.
    pub fn note(&mut self, tool: &str, args: &Value, result: &str) {
        if self.sources {
            self.seen.note(tool, args, result);
        }
        if self.pages && !result.starts_with("Error") && !result.starts_with("Not allowed") {
            if let Some(u) = pagecheck::opened(tool, args) {
                self.visited.retain(|v| *v != u);
                self.visited.push(u);
            }
        }
    }

    /// Look at the result. Gives back what to ask the model to put right,
    /// if anything and if it may still be asked, and what the comparing
    /// model used.
    pub async fn look(
        &mut self,
        p: &Place<'_>,
        answer: &str,
        may_ask: bool,
    ) -> Result<(Option<String>, ChatStats)> {
        let mut stats = ChatStats::default();
        let mut asks: Vec<String> = Vec::new();
        self.words_only = false;
        if self.sources {
            self.report.sources = self.seen.check(answer);
            if !self.sources_asked {
                if let Some(a) = self.report.sources.ask() {
                    self.sources_asked = true;
                    asks.push(a);
                    self.words_only = true;
                }
            }
        }
        if self.pages || self.docs {
            let changed = pagecheck::changed_files(p.folder, p.started);
            let now: Vec<(PathBuf, SystemTime)> = changed
                .iter()
                .filter_map(|f| {
                    let m = std::fs::metadata(p.folder.join(f)).ok()?;
                    Some((f.clone(), m.modified().ok()?))
                })
                .collect();
            let gone = self.report.pages.iter().any(|x| x.failed.is_some());
            if gone || self.looked_at.as_ref() != Some(&now) {
                self.looked_at = Some(now);
                if self.pages {
                    self.look_at_pages(p, &changed).await;
                }
                if self.docs {
                    self.read_docs(p, &changed, &mut stats).await;
                }
            }
            let broken = self.report.pages.iter().any(Page::stops);
            // How it looks is asked about once, what is broken twice.
            if self.page_asks < if broken { PAGE_ASKS } else { 1 } {
                if let Some(a) = pagecheck::ask(&self.report.pages) {
                    self.page_asks += 1;
                    asks.push(a);
                    self.words_only = false;
                }
            }
            if self.doc_asks < DOC_ASKS {
                if let Some(a) = readback::ask(&self.report.docs) {
                    self.doc_asks += 1;
                    asks.push(a);
                    self.words_only = false;
                }
            }
        }
        if asks.is_empty() || !may_ask {
            return Ok((None, stats));
        }
        self.before = Some(answer.to_string());
        Ok((
            Some(format!(
                "[{HANDED}]\n{}\nThen give your whole final answer again, not only what changed.",
                asks.join("\n")
            )),
            stats,
        ))
    }

    /// The finished answer, when the model server failed on the very turn
    /// that asked for a fix. Once the model has begun on the fix, its files
    /// may be half changed, so then the answer no longer stands.
    pub fn stands_without(&mut self, messages: &[ChatMessage]) -> Option<String> {
        let asked = messages
            .last()
            .is_some_and(|m| m.role == "user" && m.content.starts_with(&format!("[{HANDED}]")));
        if asked {
            self.before.take()
        } else {
            None
        }
    }

    /// The answer to keep. A model asked for a fix sometimes answers only
    /// "Fixed": then the answer before it stands, with that under it.
    pub fn whole_answer(&mut self, answer: String) -> String {
        let Some(before) = self.before.take() else {
            return answer;
        };
        let (old, new) = (
            crate::runner::visible(&before),
            crate::runner::visible(&answer),
        );
        if old.chars().count() > 300 && new.chars().count() * 3 < old.chars().count() {
            let whole = format!("{old}\n\n{new}");
            if self.sources {
                self.report.sources = self.seen.check(&whole);
            }
            whole
        } else {
            answer
        }
    }

    async fn look_at_pages(&mut self, p: &Place<'_>, changed: &[PathBuf]) {
        self.report.pages.clear();
        self.report.pages_unseen.clear();
        let Some(browser) = p.toolbox.browser.as_deref() else {
            return;
        };
        let (targets, unseen) = pagecheck::targets(p.folder, changed, &self.visited);
        self.report.pages_unseen = unseen;
        if targets.is_empty() {
            return;
        }
        let shots = crate::walkthrough::path_for(p.data_dir, p.task.id, p.run_id)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| p.data_dir.to_path_buf());
        let profile = p.data_dir.join(format!("page-check-{}", p.run_id));
        self.report.pages = pagecheck::look(
            browser,
            &profile,
            &targets,
            &shots,
            &format!("{}-", p.run_id),
        )
        .await;
    }

    async fn read_docs(&mut self, p: &Place<'_>, changed: &[PathBuf], stats: &mut ChatStats) {
        self.report.docs.clear();
        let Some(reader) = p.toolbox.reader.as_ref() else {
            return;
        };
        for f in readback::documents(changed, p.request) {
            let (mut doc, text) = readback::read(reader, p.folder, &f).await;
            if doc.failed.is_none() && !text.trim().is_empty() {
                let judge = p.task.reviewer.as_deref().unwrap_or(p.model);
                match readback::compare(p.backend, judge, p.request, &mut doc, &text).await {
                    Ok(s) => stats.add(&s),
                    Err(e) => crate::log_err!("could not compare {} with the ask: {e:#}", doc.file),
                }
            }
            self.report.docs.push(doc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_reply_to_a_fix_keeps_the_answer_before_it() {
        let mut s = Shown {
            before: Some("A long and careful answer. ".repeat(20)),
            ..Default::default()
        };
        let a = s.whole_answer("Fixed the page.".into());
        assert!(a.starts_with("A long and careful") && a.ends_with("Fixed the page."));
        assert_eq!(s.whole_answer("Next".into()), "Next");
    }

    #[test]
    fn a_broken_page_stops_the_step_but_looks_do_not() {
        let mut r = Report {
            pages: vec![Page {
                name: "index.html".into(),
                looks: vec!["on a phone it runs off the side".into()],
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(r.stops().is_none());
        assert_eq!(r.not_checked().len(), 1);
        r.pages[0]
            .broken
            .push("script error: x is not defined".into());
        assert!(r.stops().unwrap().starts_with(HANDED));
        let back: Report = serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
        assert_eq!(back, r);
    }
}
