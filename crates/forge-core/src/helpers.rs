//! Helpers inside a run: a task hands a look-up to a helper with a fresh,
//! empty window (`look_into`). The helper reads files, searches and fetches
//! with the task's own tools (reading only, each call through the task's
//! permission check), then hands back a short report. The task's window
//! gets the report, not the pages of results behind it, and carries on.
//!
//! The helper's model is set per kind of work in Settings (`helper_models`,
//! e.g. a small fast model, or one on your second PC); left unset, it is
//! the task's own model. Cloud models are never helpers.

use std::collections::BTreeMap;
use std::sync::Arc;

use anyhow::Result;
use serde::Serialize;
use serde_json::Value;

use crate::backend::{Backend, ForgeConfig};
use crate::chat::ChatStats;
use crate::secrets::Secrets;
use crate::store::Store;

pub const SETTING: &str = "helper_models";
/// The key for every kind of work without its own.
pub const DEFAULT_KEY: &str = "default";
/// Most tool calls one helper makes.
pub const MAX_CALLS: usize = 12;
/// Most model turns one helper takes (calls can come several to a turn).
pub const MAX_TURNS: usize = 10;
/// The report handed back is cut at this many characters.
pub const MAX_REPORT_CHARS: usize = 4000;
/// A helper's window: fresh each time, so it need not be big.
pub const HELPER_CTX: u32 = 24_576;

/// The tools a helper may use: they only read.
pub const READ_ONLY: &[&str] = &[
    "list_dir",
    "read_file",
    "read_document",
    "look_at",
    "search_files",
    "web_search",
    "web_fetch",
    "search_docs",
    "read_doc",
    "recall",
    "read_connection",
];

pub const PROMPT: &str = "You are a helper for another model that is doing a task. It handed you one question to look into so its own context window stays clear. \
Use your tools to find the answer: read files, search, fetch pages. You can only read: you cannot change files, run commands or ask the person. \
When you know enough, stop calling tools and write a short report (at most about 300 words): the answer first, then the facts behind it, \
each with where it came from (a file and line, or a web address). Say plainly what you could not find or were unsure of. \
Do not pad the report: the other model reads every word.";

/// Which model helps, per kind of work (`coding`, `research`, ... or
/// `default`): a model name, or `backend/model` for one on a given backend
/// (your second PC). Empty or missing: the task's own model.
pub fn load(store: &Store) -> BTreeMap<String, String> {
    store
        .get_setting(SETTING)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default()
}

pub fn save(store: &Store, map: &BTreeMap<String, String>) -> Result<()> {
    let clean: BTreeMap<String, String> = map
        .iter()
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect();
    store.set_setting(SETTING, &serde_json::to_value(clean)?)
}

/// The model set for a kind of work: its own, else the default, else none.
pub fn wanted<'a>(map: &'a BTreeMap<String, String>, skill: &str) -> Option<&'a str> {
    map.get(skill)
        .or_else(|| map.get(DEFAULT_KEY))
        .map(String::as_str)
        .filter(|m| !m.trim().is_empty())
}

/// Split `backend/model` into its parts, when the part before the slash is
/// one of the backends (model names such as `hf.co/x/y:q4` have slashes too).
pub fn split_choice<'a>(choice: &'a str, backends: &[&str]) -> (Option<&'a str>, &'a str) {
    if let Some((b, m)) = choice.split_once('/') {
        if backends.contains(&b) && !m.is_empty() {
            return (Some(b), m);
        }
    }
    (None, choice)
}

/// The model a task's helpers use, and where it runs.
#[derive(Clone)]
pub struct Pick {
    pub backend: Arc<Backend>,
    pub model: String,
    /// Why this one, in words.
    pub why: String,
}

/// Find the helper model for a kind of work. `own` is the task's own
/// backend and model, used when none is set or the one set can't be used.
pub fn pick(
    store: &Store,
    cfg: &ForgeConfig,
    secrets: &Secrets,
    skill: &str,
    own: (Arc<Backend>, &str),
) -> Option<Pick> {
    let mine = || {
        (!own.0.config().cloud).then(|| Pick {
            backend: own.0.clone(),
            model: own.1.to_string(),
            why: "the task's own model (no helper model is set)".into(),
        })
    };
    let map = load(store);
    let Some(choice) = wanted(&map, skill) else {
        return mine();
    };
    let names: Vec<&str> = cfg.backends.iter().map(|b| b.name.as_str()).collect();
    let (backend, model) = split_choice(choice, &names);
    let installed = store.list_models(None).unwrap_or_default();
    let found = installed
        .iter()
        .find(|m| m.name == model && backend.is_none_or(|b| m.backend == b));
    let Some(rec) = found else {
        return mine();
    };
    let bc = cfg.find(&rec.backend)?;
    if bc.cloud {
        return mine();
    }
    let b = Backend::connect_with(bc, Some(secrets)).ok()?;
    let key = if map.contains_key(skill) {
        skill
    } else {
        "every kind of work"
    };
    Some(Pick {
        backend: Arc::new(b),
        model: model.to_string(),
        why: format!("set as the helper for {key} on {}", bc.name),
    })
}

/// One helper's work, for the task's log and the folded step in the window.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Run {
    pub question: String,
    pub model: String,
    pub backend: String,
    /// Each call: name, short args, short result, or why it wasn't run.
    pub calls: Vec<Value>,
    pub report: String,
    #[serde(skip)]
    pub stats: ChatStats,
    pub tokens: u64,
    pub secs: f64,
    /// It ran out of calls or turns before writing a report by itself.
    pub cut_short: bool,
}

/// The report as the task's model gets it.
pub fn handed_back(run: &Run) -> String {
    let mut report = run.report.trim().to_string();
    if report.chars().count() > MAX_REPORT_CHARS {
        report = report
            .chars()
            .take(MAX_REPORT_CHARS - 1)
            .collect::<String>()
            + "…";
    }
    if report.is_empty() {
        report = "(the helper found nothing to report)".into();
    }
    format!(
        "Helper report ({}, {} tool call{}{}):\n{report}",
        run.model,
        run.calls.len(),
        if run.calls.len() == 1 { "" } else { "s" },
        if run.cut_short {
            ", stopped at its limit"
        } else {
            ""
        }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_of_work_falls_back_to_the_default() {
        let mut m = BTreeMap::new();
        assert_eq!(wanted(&m, "coding"), None);
        m.insert(DEFAULT_KEY.to_string(), "qwen3:4b".to_string());
        assert_eq!(wanted(&m, "coding"), Some("qwen3:4b"));
        m.insert("research".to_string(), "pc2080/gemma3:12b".to_string());
        assert_eq!(wanted(&m, "research"), Some("pc2080/gemma3:12b"));
    }

    #[test]
    fn backend_prefix_only_when_it_names_a_backend() {
        let b = ["local", "pc2080"];
        assert_eq!(
            split_choice("pc2080/gemma3:12b", &b),
            (Some("pc2080"), "gemma3:12b")
        );
        assert_eq!(split_choice("hf.co/x/y:q4", &b), (None, "hf.co/x/y:q4"));
        assert_eq!(split_choice("qwen3:4b", &b), (None, "qwen3:4b"));
    }

    #[test]
    fn the_report_says_who_and_how_much() {
        let r = Run {
            model: "qwen3:4b".into(),
            calls: vec![Value::Null, Value::Null],
            report: "The config is in forge.toml.".into(),
            cut_short: true,
            ..Default::default()
        };
        let t = handed_back(&r);
        assert!(t.starts_with("Helper report (qwen3:4b, 2 tool calls, stopped at its limit):"));
        assert!(t.ends_with("forge.toml."));
        assert!(handed_back(&Run::default()).contains("found nothing"));
    }
}
