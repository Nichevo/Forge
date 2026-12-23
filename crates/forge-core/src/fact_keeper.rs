//! The fact keeper: a second look at finished work for facts the working
//! model let slip.
//!
//! Models have a `remember` tool and mostly forget it while they work. So
//! once a task you asked for is done and the PC is quiet, a model on this
//! PC reads what you wrote, what the task did and what it answered, next to
//! the facts Forge holds already, and names what is worth knowing next
//! time. Forge then checks each one itself: it must come with the words it
//! rests on, and those must really be yours, or something a tool on this PC
//! showed. A web page or the model's own answer is never enough. A fact
//! held already, or one you turned down before, is dropped.
//!
//! What is left waits for you as a suggestion, on the task's page and in
//! Memory. No task is given it before you keep it. A run whose own model
//! used `remember` is left alone.

use std::collections::BTreeSet;

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::memory::{Fact, NewFact, Status};
use crate::store::{Run, Store, Task, TaskStatus};

/// The tag its suggestions carry.
pub const TAG: &str = "noticed";
/// The event on a run that lists the facts noticed in it.
pub const EVENT: &str = "facts_noticed";
/// Most facts suggested from one run.
pub const MAX_FACTS: usize = 3;
/// It stops looking while this many suggestions wait for you.
pub const MAX_WAITING: usize = 12;
/// Work that finished longer ago than this is not looked at.
const LOOK_BACK_HOURS: i64 = 24;
/// Setting: when the last run looked at had finished.
const LOOKED: &str = "fact_keeper_looked";

/// Characters of the exchange a model is given.
const MAX_YOURS: usize = 12_000;
const MAX_ANSWER: usize = 6_000;
const MAX_CALLS: usize = 40;
/// Shortest words a fact may rest on.
const MIN_SAID_WORDS: usize = 3;

/// Tools whose results come from outside this PC: never what a fact rests
/// on, whatever they say.
const OUTSIDE: &[&str] = &[
    "web_search",
    "web_fetch",
    "use_browser",
    "use_specialist",
    "get_repo",
    "look_into",
    "read_connection",
    "http_request",
    "read_document",
    "search_docs",
    "read_doc",
];

/// Forge's own bookkeeping: not work, and not evidence.
const OWN: &[&str] = &[
    "recall",
    "remember",
    "update_checklist",
    "more_tools",
    "recall_steps",
    "remind_me",
];

/// One run as the keeper reads it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Exchange {
    /// What you wrote: the ask, and your replies and corrections since the
    /// run before.
    pub yours: Vec<String>,
    /// What the task did: each tool call with the start of its result.
    pub did: Vec<String>,
    /// The parts of `did` a fact may rest on: what tools on this PC showed.
    pub shown: Vec<String>,
    pub answer: String,
    /// The model used `remember` itself.
    pub remembered: bool,
}

/// Is this work you asked for yourself? Steps of an epic, parts of a split,
/// schedules, bench and trial runs hold other people's words, not yours.
pub fn yours(t: &Task) -> bool {
    !["plan", "replan", "verify", "docs"].contains(&t.kind.as_str())
        && t.epic_id.is_none()
        && t.parent_id.is_none()
        && t.batch.is_none()
        && t.minds != 2
        && t.minds != 4
        && !t.spec.trim().is_empty()
}

/// Runs to look at, oldest first: finished well, on work of yours, since
/// the last look and within a day.
pub fn due(store: &Store, now: DateTime<Utc>) -> Result<Vec<(Run, Task)>> {
    let floor = now - Duration::hours(LOOK_BACK_HOURS);
    let looked: Option<DateTime<Utc>> = store
        .get_setting(LOOKED)?
        .and_then(|v| serde_json::from_value(v).ok());
    // The first time, start from now: old work is not dug through.
    let Some(looked) = looked else {
        set_looked(store, now)?;
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for run in store.runs_finished_since(looked.max(floor), 50)? {
        if run.outcome.as_deref() != Some("done") {
            continue;
        }
        if let Some(t) = store.get_task(run.task_id)? {
            if t.status == TaskStatus::Done && yours(&t) {
                out.push((run, t));
            }
        }
    }
    Ok(out)
}

/// Remember how far the keeper has looked.
pub fn set_looked(store: &Store, at: DateTime<Utc>) -> Result<()> {
    store.set_setting(LOOKED, &json!(at))
}

fn flat(text: &str, max: usize) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > max {
        format!("{}…", one.chars().take(max).collect::<String>())
    } else {
        one
    }
}

/// Read a run back: your words, what it did, what it answered.
pub fn exchange(store: &Store, task: &Task, run: &Run) -> Result<Exchange> {
    let before = store
        .list_runs(Some(task.id))?
        .into_iter()
        .filter(|r| r.id < run.id)
        .filter_map(|r| r.finished_at)
        .max();
    let mut ex = Exchange::default();
    if before.is_none() {
        ex.yours.push(format!("{}\n{}", task.title, task.spec));
    }
    let until = run.finished_at.unwrap_or_else(Utc::now);
    for n in store.list_notes(task.id)? {
        if n.author == "you"
            && matches!(n.kind.as_str(), "message" | "correction" | "answer")
            && before.is_none_or(|b| n.at > b)
            && n.at <= until
        {
            ex.yours.push(n.body);
        }
    }
    let messages = store.messages_until(run.id, None)?;
    for m in &messages {
        for c in &m.tool_calls {
            if c.name == "remember" {
                ex.remembered = true;
            }
            if OWN.contains(&c.name.as_str()) {
                continue;
            }
            let result = messages
                .iter()
                .find(|r| r.role == "tool" && r.tool_call_id.as_deref() == Some(&c.id))
                .map(|r| r.content.as_str())
                .unwrap_or("");
            let line = format!(
                "{} {} -> {}",
                c.name,
                flat(&c.arguments.to_string(), 200),
                flat(result, 400)
            );
            if !OUTSIDE.contains(&c.name.as_str()) && !c.name.starts_with("mcp_") {
                ex.shown.push(line.clone());
            }
            ex.did.push(line);
        }
    }
    // The end of a long run says more than its start.
    if ex.did.len() > MAX_CALLS {
        ex.did.drain(..ex.did.len() - MAX_CALLS);
    }
    ex.answer = crate::variety::strip_thinking(&run.output)
        .trim()
        .to_string();
    Ok(ex)
}

impl Exchange {
    /// Is there enough in it to look at?
    pub fn worth_a_look(&self) -> bool {
        let words: usize = self
            .yours
            .iter()
            .map(|y| y.split_whitespace().count())
            .sum();
        !self.remembered && (words >= 6 || !self.shown.is_empty())
    }

    fn rests_on(&self, said: &str, about_you: bool) -> bool {
        let want = crate::citations::plain_words(said);
        let want = want.trim();
        if want.split_whitespace().count() < MIN_SAID_WORDS {
            return false;
        }
        let has = |text: &String| {
            let text = format!(" {} ", crate::citations::plain_words(text).trim());
            text.contains(&format!(" {want} "))
        };
        self.yours.iter().any(has) || (!about_you && self.shown.iter().any(has))
    }
}

const SYSTEM: &str = "You read one finished exchange between a person and an assistant that works on their PC, and \
pick out what is worth knowing in later work. You only suggest: the person decides.\n\n\
Worth keeping: how the person wants work done or answers written; their PC, tools and versions; a decision they made \
and why; how their project is built, run or tested; where something is kept; what was tried and failed, and why.\n\
Not worth keeping: that something was asked or done; anything true only today; general knowledge; what a web page \
said; what the assistant only claims; health, money, beliefs or other people; passwords, keys or numbers of cards and \
documents.\n\n\
Each fact is one plain sentence that reads right on its own a year from now, in the third person (\"The person \
prefers...\", \"The tests run with...\"). With each, give \"said\": 3 to 25 words copied exactly from the person's \
words or from what a tool showed, that the fact rests on. Never copy them from the assistant's answer. A fact without \
such words is left out.\n\
A fact held already, in any words, is not given again. If the exchange changes one that is held, give the new fact \
with that one's id in \"replaces\".\n\n\
\"kind\" is \"preference\" (how they want things), \"user\" (about them and their PC), \"project\" (true for this \
project only) or \"reference\" (where something is).\n\
Most exchanges hold nothing to keep: then the list is empty. At most 3.\n\
Answer with JSON only: {\"facts\":[{\"fact\":\"...\",\"kind\":\"project\",\"said\":\"...\",\"replaces\":\"\"}]}";

/// What the model is asked, given the facts that bear on the exchange.
pub fn prompt(task: &Task, ex: &Exchange, held: &[Fact]) -> (String, String) {
    let held = if held.is_empty() {
        "(none)".to_string()
    } else {
        held.iter()
            .map(|f| format!("[{}] {}", f.id, flat(&f.body, 240)))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let did = if ex.did.is_empty() {
        "(no tools used)".to_string()
    } else {
        ex.did.join("\n")
    };
    let user = format!(
        "Project: {}\n\nFacts held already:\n{held}\n\nThe person wrote:\n{}\n\nWhat the assistant did (tool, what it \
         was given -> what came back):\n{did}\n\nThe assistant's answer (never copy \"said\" from here):\n{}",
        task.project,
        crate::tools::truncate_middle(&ex.yours.join("\n\n"), MAX_YOURS),
        crate::tools::truncate_middle(&ex.answer, MAX_ANSWER),
    );
    (SYSTEM.to_string(), user)
}

/// The reply's shape, for a server that can keep a model to it.
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {"facts": {"type": "array", "items": {
            "type": "object",
            "properties": {
                "fact": {"type": "string"},
                "kind": {"type": "string", "enum": ["preference", "user", "project", "reference"]},
                "said": {"type": "string"},
                "replaces": {"type": "string"},
            },
            "required": ["fact", "kind", "said"],
        }}},
        "required": ["facts"],
    })
}

/// One fact as the model gave it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Found {
    pub fact: String,
    pub kind: String,
    pub said: String,
    pub replaces: Option<String>,
}

/// The facts in a reply. One that isn't JSON holds none.
pub fn parse(reply: &str) -> Vec<Found> {
    #[derive(Deserialize)]
    struct Reply {
        #[serde(default)]
        facts: Vec<Value>,
    }
    let text = crate::variety::strip_thinking(reply);
    let (Some(from), Some(to)) = (text.find('{'), text.rfind('}')) else {
        return Vec::new();
    };
    if to < from {
        return Vec::new();
    }
    serde_json::from_str::<Reply>(&text[from..=to])
        .map(|r| {
            r.facts
                .into_iter()
                .filter_map(|v| serde_json::from_value(v).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Words that carry a sentence's meaning.
fn key_words(text: &str) -> BTreeSet<String> {
    const STOP: &[&str] = &[
        "the", "and", "for", "with", "that", "this", "are", "was", "from", "has", "have", "their",
        "they", "them", "its", "person", "user", "project", "uses", "use", "used", "prefers",
        "prefer", "wants", "want", "should", "always", "when", "not", "into", "than", "instead",
    ];
    crate::citations::plain_words(text)
        .split_whitespace()
        .filter(|w| w.len() > 2 && !STOP.contains(w))
        .map(|w| w.trim_end_matches('s').to_string())
        .collect()
}

/// Do two facts say much the same thing?
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (key_words(a), key_words(b));
    if a.is_empty() || b.is_empty() {
        return a == b;
    }
    let shared = a.intersection(&b).count() as f64;
    // Of the longer one, so "uses pytest" does not hide a fact that says
    // more about it.
    shared / a.len().max(b.len()) as f64 >= 0.7
}

/// The facts worth suggesting: each rests on words that are really there,
/// and says something not held, waiting or turned down already. `all` is
/// every fact in memory, archived ones too.
pub fn keep(task: &Task, ex: &Exchange, found: Vec<Found>, all: &[Fact]) -> Vec<NewFact> {
    let mut out: Vec<NewFact> = Vec::new();
    for f in found {
        let body = flat(&f.fact, 400);
        let about_you = !matches!(f.kind.as_str(), "project" | "reference");
        if body.split_whitespace().count() < 3 || !ex.rests_on(&f.said, about_you) {
            continue;
        }
        let replaces = f
            .replaces
            .as_deref()
            .map(|r| r.trim().trim_matches(['[', ']']).to_string())
            .filter(|r| all.iter().any(|o| &o.id == r && o.status == Status::Active));
        let held = all
            .iter()
            .filter(|o| Some(&o.id) != replaces.as_ref())
            .any(|o| same(&o.body, &body))
            || out.iter().any(|o| same(&o.body, &body));
        if held {
            continue;
        }
        let project = match f.kind.as_str() {
            "project" if task.project != crate::project_notes::UNSORTED => task.project.clone(),
            _ => String::new(),
        };
        out.push(NewFact {
            body,
            kind: match f.kind.as_str() {
                k @ ("preference" | "user" | "project" | "reference") => k.to_string(),
                _ => "fact".into(),
            },
            source: format!("task:{}", task.id),
            confidence: "medium".into(),
            tags: vec![TAG.into()],
            pending: true,
            project,
            said: flat(&f.said, 240),
            replaces: replaces.into_iter().collect(),
            ..Default::default()
        });
        if out.len() == MAX_FACTS {
            break;
        }
    }
    out
}

/// The facts that bear on an exchange, for the prompt.
pub fn bearing(ex: &Exchange, task: &Task, all: &[Fact], most: usize) -> Vec<Fact> {
    let words = key_words(&format!("{} {}", ex.yours.join(" "), ex.answer));
    let mut scored: Vec<(usize, &Fact)> = all
        .iter()
        .filter(|f| f.status == Status::Active)
        .filter(|f| f.project.is_empty() || f.project == task.project)
        .map(|f| (key_words(&f.body).intersection(&words).count(), f))
        .filter(|(n, _)| *n > 0)
        .collect();
    scored.sort_by_key(|(n, f)| (std::cmp::Reverse(*n), std::cmp::Reverse(f.date)));
    scored
        .into_iter()
        .take(most)
        .map(|(_, f)| f.clone())
        .collect()
}

/// How many of its suggestions wait for you.
pub fn waiting(all: &[Fact]) -> usize {
    all.iter()
        .filter(|f| f.status == Status::Pending && f.tags.iter().any(|t| t == TAG))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(project: &str) -> Task {
        let store = Store::open_in_memory().unwrap();
        store
            .add_task(&crate::store::NewTask {
                project: project.into(),
                title: "Fix the tests".into(),
                spec: "Please run them with uv, never plain pip.".into(),
                ..Default::default()
            })
            .unwrap()
    }

    fn held(id: &str, body: &str, status: Status) -> Fact {
        let mut f = Fact::parse(&format!(
            "---\nid: {id}\ntype: fact\nsource: you\ndate: 2026-12-01\n---\n{body}\n"
        ))
        .unwrap();
        f.status = status;
        f
    }

    fn ex() -> Exchange {
        Exchange {
            yours: vec!["Please run them with uv, never plain pip. I like short answers.".into()],
            did: vec![],
            shown: vec![
                "run_command {\"command\":\"uv run pytest -q\"} -> 12 passed in 3.1s".into(),
            ],
            answer: "The store keeps its data in Postgres.".into(),
            remembered: false,
        }
    }

    fn found(fact: &str, kind: &str, said: &str) -> Found {
        Found {
            fact: fact.into(),
            kind: kind.into(),
            said: said.into(),
            replaces: None,
        }
    }

    #[test]
    fn a_fact_must_rest_on_your_words_or_what_a_tool_showed() {
        let t = task("shop");
        let got = keep(
            &t,
            &ex(),
            vec![
                found(
                    "The person wants Python run with uv, not pip.",
                    "preference",
                    "run them with uv, never plain pip",
                ),
                found(
                    "The tests run with uv run pytest.",
                    "project",
                    "uv run pytest -q",
                ),
                // Only the answer says so.
                found(
                    "The shop keeps its data in Postgres.",
                    "project",
                    "keeps its data in Postgres",
                ),
                // Never said by anyone.
                found("The person lives by the sea.", "user", "I live by the sea"),
            ],
            &[],
        );
        let bodies: Vec<_> = got.iter().map(|f| f.body.as_str()).collect();
        assert_eq!(
            bodies,
            [
                "The person wants Python run with uv, not pip.",
                "The tests run with uv run pytest."
            ]
        );
        assert!(got.iter().all(|f| f.pending && f.tags == [TAG]));
        // A project's fact stays with it; one about you does not.
        assert_eq!(got[0].project, "");
        assert_eq!(got[1].project, "shop");
    }

    #[test]
    fn a_fact_about_you_needs_your_own_words() {
        let got = keep(
            &task("shop"),
            &ex(),
            vec![found(
                "The person likes 12 tests.",
                "user",
                "12 passed in 3.1s",
            )],
            &[],
        );
        assert!(got.is_empty());
    }

    #[test]
    fn a_fact_held_or_turned_down_is_not_suggested_again() {
        let f = || {
            vec![found(
                "The person likes short answers from Forge.",
                "preference",
                "I like short answers",
            )]
        };
        let t = task("shop");
        assert_eq!(keep(&t, &ex(), f(), &[]).len(), 1);
        for status in [Status::Active, Status::Pending, Status::Archived] {
            let old = held("a", "Likes short answers from Forge", status);
            assert!(keep(&t, &ex(), f(), &[old]).is_empty(), "{status:?}");
        }
    }

    #[test]
    fn a_change_names_the_fact_it_replaces() {
        let old = held("runs-with-pip", "Python is run with pip.", Status::Active);
        let mut f = found(
            "Python is run with uv, never pip.",
            "preference",
            "run them with uv, never plain pip",
        );
        f.replaces = Some("runs-with-pip".into());
        let got = keep(&task("shop"), &ex(), vec![f.clone()], &[old]);
        assert_eq!(got[0].replaces, ["runs-with-pip"]);
        // An id nobody holds is left out, not trusted.
        f.replaces = Some("made-up".into());
        let got = keep(&task("shop"), &ex(), vec![f], &[]);
        assert!(got[0].replaces.is_empty());
    }

    #[test]
    fn replies_are_read_forgivingly() {
        let r = "<think>hm</think>Here: {\"facts\":[{\"fact\":\"A b c\",\"kind\":\"user\",\"said\":\"x y z\"}, 4]}";
        assert_eq!(parse(r).len(), 1);
        assert!(parse("nothing to keep").is_empty());
        assert!(parse("} {").is_empty());
        assert!(parse("{\"facts\": []}").is_empty());
    }

    #[test]
    fn a_run_that_remembered_itself_is_left_alone() {
        let mut e = ex();
        assert!(e.worth_a_look());
        e.remembered = true;
        assert!(!e.worth_a_look());
        let short = Exchange {
            yours: vec!["What is 2+2?".into()],
            ..Default::default()
        };
        assert!(!short.worth_a_look());
    }

    #[test]
    fn the_first_look_starts_from_now() {
        let store = Store::open_in_memory().unwrap();
        assert!(due(&store, Utc::now()).unwrap().is_empty());
        assert!(store.get_setting(LOOKED).unwrap().is_some());
    }
}
