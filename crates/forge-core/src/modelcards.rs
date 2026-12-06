//! Model cards and arena votes.
//!
//! A model card says, in plain words, what a model is good for, what not,
//! any special skill, how to use it and its limits, with the evidence
//! behind each line. Forge fills it from the model's details (capabilities,
//! size, window), its scorecards, the bench and your arena votes. Anything
//! you write on the card wins over what Forge worked out.
//!
//! Specialists (see `lineup`) are named by their card's `kind`: `browser`
//! (drives a web page by looking at it, like MolmoWeb), `vision` (reads
//! pictures) or `general` (anything else). The planner is told which
//! specialists are on hand, and tasks call them with `use_specialist`.
//!
//! Arena votes: when two models answered the same task (Two minds), you
//! can say which answer was better. Wins count as evidence on the cards
//! and in promote cards.
//!
//! Kept as settings, so it needs no database change.

use std::collections::BTreeMap;

use anyhow::{bail, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::lineup::{self, Group};
use crate::store::{ModelRecord, Score, Store};

const CARDS_KEY: &str = "model_cards";
const VOTES_KEY: &str = "arena_votes";
/// Votes kept; the oldest go first.
const MAX_VOTES: usize = 500;
/// Scored runs a kind of work needs before the card calls it good or weak.
const MIN_RUNS: i64 = 3;

/// What a specialist does for other models.
pub const KINDS: [&str; 3] = ["browser", "vision", "general"];

/// What you wrote on a card. Empty fields fall back to Forge's own.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Edits {
    pub good_for: String,
    pub not_for: String,
    pub special: String,
    pub how_to_use: String,
    pub limits: String,
    /// For a specialist: browser, vision or general.
    pub kind: String,
}

fn load_edits(store: &Store) -> Result<BTreeMap<String, Edits>> {
    Ok(store
        .get_setting(CARDS_KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Save your words for `model`'s card (all empty: forget them).
pub fn save_edits(store: &Store, model: &str, e: Edits) -> Result<()> {
    if !e.kind.is_empty() && !KINDS.contains(&e.kind.as_str()) {
        bail!("kind is one of {}", KINDS.join(", "));
    }
    let mut all = load_edits(store)?;
    if e == Edits::default() {
        all.remove(model);
    } else {
        all.insert(model.to_string(), e);
    }
    store.set_setting(CARDS_KEY, &serde_json::to_value(all)?)
}

/// One line of a card: the words and whether they are yours.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Line {
    pub text: String,
    pub yours: bool,
}

fn line(mine: &str, forge: String) -> Line {
    if mine.trim().is_empty() {
        Line {
            text: forge,
            yours: false,
        }
    } else {
        Line {
            text: mine.trim().to_string(),
            yours: true,
        }
    }
}

/// A model's card.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Card {
    pub model: String,
    pub good_for: Line,
    pub not_for: Line,
    pub special: Line,
    pub how_to_use: Line,
    pub limits: Line,
    /// browser, vision or general.
    pub kind: String,
    pub kind_yours: bool,
    /// What the lines are based on, one fact each.
    pub evidence: Vec<String>,
}

/// What a model can do for others, from its name and capabilities.
pub fn guess_kind(m: &ModelRecord) -> &'static str {
    let n = m.name.to_ascii_lowercase();
    if n.contains("molmoweb") || n.contains("webagent") || n.contains("ui-tars") {
        "browser"
    } else if m.has_vision() {
        "vision"
    } else {
        "general"
    }
}

fn skill_text(s: &str) -> &str {
    match s {
        "coding" => "coding",
        "reasoning" => "reasoning and maths",
        "writing" => "writing",
        "research" => "research",
        "vision" => "reading pictures",
        _ => "everyday questions",
    }
}

/// Wins, losses and ties in arena votes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Tally {
    pub wins: u32,
    pub losses: u32,
    pub ties: u32,
}

/// Build `m`'s card.
pub fn card(store: &Store, m: &ModelRecord, scores: &[Score]) -> Result<Card> {
    let edits = load_edits(store)?.remove(&m.name).unwrap_or_default();
    let mine: Vec<&Score> = scores.iter().filter(|s| s.model == m.name).collect();
    let mut evidence = Vec::new();
    let (mut good, mut weak) = (Vec::new(), Vec::new());
    for skill in crate::reputation::SKILLS {
        let owned: Vec<Score> = mine.iter().map(|s| (*s).clone()).collect();
        let per = crate::reputation::scores_for_skill(&owned, skill);
        let runs: i64 = per.iter().map(|s| s.runs).sum();
        if runs < MIN_RUNS {
            continue;
        }
        let value = per.iter().map(|s| s.value() * s.runs as f64).sum::<f64>() / runs as f64;
        let done: i64 = per.iter().map(|s| s.done).sum();
        evidence.push(format!(
            "{}: {done} of {runs} tasks done, estimate {:.0}%",
            skill_text(skill),
            value * 100.0
        ));
        if value >= 0.7 {
            good.push(skill_text(skill));
        } else if value < 0.45 {
            weak.push(skill_text(skill));
        }
    }
    let l = lineup::load(store)?;
    if let Some(p) = l.placed.get(&m.name) {
        for s in &p.promoted_for {
            let t = skill_text(s);
            if !good.contains(&t) {
                good.push(t);
            }
        }
        if !p.promoted_for.is_empty() {
            evidence.push(format!("You promoted it for {}", p.promoted_for.join(", ")));
        }
    }
    for r in crate::bench::rounds(store)?
        .iter()
        .rev()
        .filter(|r| r.done() && r.model.as_deref() == Some(m.name.as_str()) && r.tuning.is_none())
        .take(2)
    {
        evidence.push(format!(
            "Bench {}: {} of {} passed",
            r.started_at.format("%-d %b"),
            r.passed(),
            r.judged()
        ));
    }
    let t = tally(&load_votes(store)?)
        .remove(&m.name)
        .unwrap_or_default();
    if t.wins + t.losses + t.ties > 0 {
        evidence.push(format!(
            "Your votes: better {} times, worse {}, same {}",
            t.wins, t.losses, t.ties
        ));
    }
    if let Some(w) = crate::reputation::known_weak(m) {
        weak.push("Forge's tasks");
        evidence.push(format!("Known: {w}"));
    }
    let kind = guess_kind(m);
    let special = match kind {
        "browser" => {
            "Drives a web browser by looking at the screen and clicking, like a person.".to_string()
        }
        "vision" => "Reads pictures: screenshots, photos, charts and scanned pages.".to_string(),
        _ if m.capabilities.iter().any(|c| c == "thinking") => {
            "Thinks before answering, which helps with hard problems.".to_string()
        }
        _ => String::new(),
    };
    let how = match kind {
        "browser" => "As a specialist: other models hand it a web page and a goal with use_specialist, and it reports back.".to_string(),
        "vision" => "Give it a picture with the task, or make it a specialist so other models can ask it what a picture shows.".to_string(),
        _ => "Forge picks it when it is the best fit for the kind of work.".to_string(),
    };
    let mut limits = Vec::new();
    if let Some(b) = crate::reputation::billions(m) {
        limits.push(format!("{:.0}B parameters", b));
    }
    if let Some(c) = m.context_length {
        limits.push(format!("reads up to {}k tokens", c / 1000));
    }
    if !m.can_use_tools() {
        limits.push("cannot call tools".into());
    }
    if let Some(mb) = m.size_mb {
        limits.push(format!("{:.1} GB on disk", mb as f64 / 1024.0));
    }
    let list = |v: &[&str], none: &str| {
        if v.is_empty() {
            none.to_string()
        } else {
            v.join(", ")
        }
    };
    Ok(Card {
        model: m.name.clone(),
        good_for: line(
            &edits.good_for,
            list(&good, "Not known yet: too few scored tasks."),
        ),
        not_for: line(&edits.not_for, list(&weak, "Nothing known.")),
        special: line(&edits.special, special),
        how_to_use: line(&edits.how_to_use, how),
        limits: line(&edits.limits, limits.join(", ")),
        kind_yours: !edits.kind.is_empty(),
        kind: if edits.kind.is_empty() {
            kind.to_string()
        } else {
            edits.kind
        },
        evidence,
    })
}

/// A specialist other models can call.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Specialist {
    pub model: String,
    pub kind: String,
    /// The card's special skill, for the planner.
    pub skill: String,
}

/// The specialists on hand: line-up group Specialist, still installed.
pub fn specialists(store: &Store) -> Result<Vec<Specialist>> {
    let l = lineup::load(store)?;
    let names: Vec<&String> = l
        .placed
        .iter()
        .filter(|(_, p)| p.group == Group::Specialist)
        .map(|(m, _)| m)
        .collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let installed = store.list_models(None)?;
    let scores = store.scorecards(None)?;
    let mut out = Vec::new();
    for name in names {
        let Some(m) = installed.iter().find(|m| &m.name == name) else {
            continue;
        };
        let c = card(store, m, &scores)?;
        out.push(Specialist {
            model: c.model,
            kind: c.kind,
            skill: c.special.text,
        });
    }
    Ok(out)
}

/// The first specialist of `kind`.
pub fn specialist_for(store: &Store, kind: &str) -> Result<Option<Specialist>> {
    Ok(specialists(store)?.into_iter().find(|s| s.kind == kind))
}

/// A line for the planner and the task prompt, or nothing.
pub fn on_hand_note(store: &Store) -> String {
    let list = specialists(store).unwrap_or_default();
    if list.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = list
        .iter()
        .map(|s| format!("{} ({}): {}", s.model, s.kind, s.skill))
        .collect();
    format!(
        "Specialists on hand (call them with use_specialist, kind = the word in brackets): {}",
        parts.join("; ")
    )
}

/// One arena vote: which of two answers to the same task was better.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Vote {
    pub task_id: i64,
    pub a: String,
    pub b: String,
    /// `a`, `b` or `same`.
    pub better: String,
    pub at: DateTime<Utc>,
}

pub fn load_votes(store: &Store) -> Result<Vec<Vote>> {
    Ok(store
        .get_setting(VOTES_KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Record your vote for task `task_id` (a later vote replaces it).
pub fn vote(store: &Store, task_id: i64, a: &str, b: &str, better: &str) -> Result<Vote> {
    if !matches!(better, "a" | "b" | "same") {
        bail!("better is a, b or same");
    }
    if a == b {
        bail!("both answers came from {a}: nothing to compare");
    }
    let mut votes = load_votes(store)?;
    votes.retain(|v| v.task_id != task_id);
    let v = Vote {
        task_id,
        a: a.to_string(),
        b: b.to_string(),
        better: better.to_string(),
        at: Utc::now(),
    };
    votes.push(v.clone());
    if votes.len() > MAX_VOTES {
        let extra = votes.len() - MAX_VOTES;
        votes.drain(..extra);
    }
    store.set_setting(VOTES_KEY, &serde_json::to_value(&votes)?)?;
    Ok(v)
}

/// Wins, losses and ties per model.
pub fn tally(votes: &[Vote]) -> BTreeMap<String, Tally> {
    let mut out: BTreeMap<String, Tally> = BTreeMap::new();
    for v in votes {
        let (w, l) = match v.better.as_str() {
            "a" => (&v.a, &v.b),
            "b" => (&v.b, &v.a),
            _ => {
                out.entry(v.a.clone()).or_default().ties += 1;
                out.entry(v.b.clone()).or_default().ties += 1;
                continue;
            }
        };
        out.entry(w.clone()).or_default().wins += 1;
        out.entry(l.clone()).or_default().losses += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(name: &str, caps: &[&str]) -> ModelRecord {
        ModelRecord {
            backend: "local".into(),
            name: name.into(),
            size_mb: Some(9000),
            family: None,
            parameter_size: Some("14B".into()),
            quantization: None,
            context_length: Some(32768),
            capabilities: caps.iter().map(|s| s.to_string()).collect(),
            first_seen: Utc::now(),
            last_seen: Utc::now(),
            kv_per_token: None,
        }
    }

    #[test]
    fn kinds_from_name_and_capabilities() {
        assert_eq!(guess_kind(&rec("molmoweb2:4b", &["vision"])), "browser");
        assert_eq!(
            guess_kind(&rec("qwen3-vl:8b", &["vision", "tools"])),
            "vision"
        );
        assert_eq!(guess_kind(&rec("qwen3.8:27b", &["tools"])), "general");
    }

    #[test]
    fn votes_tally_and_replace() {
        let store = Store::open_in_memory().unwrap();
        vote(&store, 1, "x", "y", "a").unwrap();
        vote(&store, 2, "x", "y", "same").unwrap();
        vote(&store, 1, "x", "y", "b").unwrap();
        assert!(vote(&store, 3, "x", "x", "a").is_err());
        assert!(vote(&store, 3, "x", "y", "both").is_err());
        let t = tally(&load_votes(&store).unwrap());
        assert_eq!(
            t["y"],
            Tally {
                wins: 1,
                losses: 0,
                ties: 1
            }
        );
        assert_eq!(
            t["x"],
            Tally {
                wins: 0,
                losses: 1,
                ties: 1
            }
        );
    }

    #[test]
    fn your_words_win_and_specialists_are_listed() {
        let store = Store::open_in_memory().unwrap();
        let m = rec("molmoweb2:4b", &["vision"]);
        store
            .upsert_model("local", &m.name, m.size_mb, None)
            .unwrap();
        let c = card(&store, &m, &[]).unwrap();
        assert_eq!(c.kind, "browser");
        assert!(!c.special.yours);
        save_edits(
            &store,
            &m.name,
            Edits {
                special: "Fills in web forms".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let c = card(&store, &m, &[]).unwrap();
        assert!(c.special.yours);
        assert_eq!(c.special.text, "Fills in web forms");
        assert!(save_edits(
            &store,
            &m.name,
            Edits {
                kind: "dance".into(),
                ..Default::default()
            }
        )
        .is_err());
        assert!(specialists(&store).unwrap().is_empty());
        lineup::place(&store, &m.name, Group::Specialist, vec![], "").unwrap();
        let s = specialist_for(&store, "browser").unwrap().unwrap();
        assert_eq!(s.model, m.name);
        assert!(on_hand_note(&store).contains("molmoweb2:4b (browser)"));
    }
}
