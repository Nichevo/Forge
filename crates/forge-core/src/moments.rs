//! Notes that wait for a moment: "when the design is done, remind me about
//! the tests".
//!
//! You write one on Home, or on a task's or an epic's page; a model keeps
//! one for you with its `remind_me` tool when you ask for it in a task.
//! Forge works out what the moment is: a task or an epic finishing, the
//! next time you ask for something in a project, or a time. A moment it
//! can't tie to one of those is kept in your words, and work that finishes
//! in the project is compared with it: by its title first, then by a model
//! on this PC while it is quiet.
//!
//! When the moment comes the note is shown to you, and that is all. Forge
//! never acts on one: you start the work, put the note off, or tick it off.

use std::collections::BTreeSet;

use anyhow::{bail, Result};
use chrono::{DateTime, Datelike, Local, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::chat::{ChatMessage, ToolSpec};
use crate::project_notes::UNSORTED;
use crate::store::{Store, Task, TaskStatus};

/// The tool a model keeps a note with.
pub const TOOL: &str = "remind_me";
/// Longest note, in characters.
pub const MAX_TEXT: usize = 300;
/// Most notes one task's model may keep.
pub const MAX_PER_TASK: usize = 5;
/// Most notes waiting at once.
pub const MAX_WAITING: usize = 100;
/// Most finished tasks put to the model in one go.
const MAX_WORK: usize = 8;

/// When a note is brought up.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "snake_case")]
pub enum When {
    /// This task finishes.
    Task {
        id: i64,
    },
    /// This epic is done.
    Epic {
        id: i64,
    },
    /// The next time you ask for something in the note's project.
    NextAsk,
    Time {
        at: DateTime<Utc>,
    },
    /// Something in your words, watched for as work finishes.
    Words {
        text: String,
    },
}

/// A note and where it stands.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WaitingNote {
    pub id: i64,
    pub text: String,
    pub project: String,
    pub when: When,
    /// The task whose model kept it; none when you wrote it yourself.
    pub made_by_task: Option<i64>,
    /// `waiting`, `up` (its moment came) or `done`.
    pub state: String,
    pub up_at: Option<DateTime<Utc>>,
    pub up_why: Option<String>,
    pub up_task: Option<i64>,
    /// Work that finished before this was compared with it already.
    pub looked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

// ---- From words -------------------------------------------------------

fn regex(pattern: &str) -> regex::Regex {
    regex::RegexBuilder::new(pattern)
        .case_insensitive(true)
        .dot_matches_new_line(true)
        .build()
        .expect("a fixed pattern")
}

/// Take "when the design is done, remind me about the tests" (or the other
/// way round) apart into the note and the moment.
pub fn from_sentence(text: &str) -> Option<(String, String)> {
    let text = text.trim().trim_end_matches(['.', '!']);
    let asks = r"(?:please\s+)?(?:remind\s+me|don['’]t\s+let\s+me\s+forget)";
    let first = regex(&format!(
        r"^\s*((?:when|once|after|as\s+soon\s+as|next\s+time|tomorrow|tonight|in\s+(?:an?|\d+)|at\s+\d|on\s+\w+day)\b.+?),?\s+{asks}\s+(?:about\s+|to\s+|that\s+|of\s+)?(.+)$"
    ));
    if let Some(c) = first.captures(text) {
        return tidy(&c[2], &c[1]);
    }
    let middle = regex(&format!(
        r"^\s*{asks}\s+(tomorrow(?:\s+at\s+\S+)?|tonight|next\s+week|in\s+(?:an?|\d+)\s+\w+|on\s+\w+day(?:\s+at\s+\S+)?|at\s+\S+)\s+(?:about|to|that|of)\s+(.+)$"
    ));
    if let Some(c) = middle.captures(text) {
        return tidy(&c[2], &c[1]);
    }
    let last = regex(&format!(
        r"^\s*{asks}\s+(?:about\s+|to\s+|that\s+|of\s+)?(.+?),?\s+((?:when|once|after|as\s+soon\s+as|(?:the\s+)?next\s+time|tomorrow|tonight|this\s+(?:evening|afternoon)|next\s+week|in\s+(?:an?|\d+)\s+(?:min|hour|hr|day|week)|at\s+\d|on\s+(?:mon|tues|wednes|thurs|fri|satur|sun)day)\b.*)$"
    ));
    let c = last.captures(text)?;
    tidy(&c[1], &c[2])
}

fn tidy(note: &str, moment: &str) -> Option<(String, String)> {
    let clean = |t: &str| {
        t.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .trim_matches([',', '.', ' '])
            .to_string()
    };
    let (note, moment) = (clean(note), clean(moment));
    (!note.is_empty() && !moment.is_empty()).then_some((note, moment))
}

/// What a moment in words is. `from` is the task it was said in, and
/// `project` the one the note belongs to.
pub fn understand(
    store: &Store,
    moment: &str,
    project: &str,
    from: Option<&Task>,
    now: DateTime<Local>,
) -> Result<When> {
    let said = moment.trim().trim_end_matches(['.', '!']).trim();
    if said.is_empty() {
        bail!("say when, e.g. \"when the design is done\", \"next time I work on this\" or \"tomorrow at 9am\"");
    }
    let low = said.to_lowercase();
    if let Some(at) = a_time(&low, now) {
        return Ok(When::Time { at });
    }
    if low.contains("next time") || low == "next ask" {
        return Ok(When::NextAsk);
    }
    let bare = regex(r"^(?:when|once|after|as\s+soon\s+as)\s+").replace(&low, "");
    if let Some(t) = from {
        let this = regex(
            r"^(?:this|it|you|this\s+(?:task|step|run|work)|the\s+task)(?:['’]re|['’]s)?\s*(?:is|are|has|have)?\s*(?:all\s+)?(?:done|finish(?:ed|es)?|complete[ds]?|ready|over)?$",
        );
        if this.is_match(&bare) {
            return Ok(When::Task { id: t.id });
        }
        if let Some(e) = t.epic_id {
            let whole = regex(r"^(?:the|this)\s+(?:whole\s+)?(?:epic|lot|thing|project)\b");
            if whole.is_match(&bare) {
                return Ok(When::Epic { id: e });
            }
        }
    }
    // "#12", "task 12", "epic 3".
    if let Some(c) = regex(r"\bepic\s*#?(\d+)\b").captures(&low) {
        if let Ok(id) = c[1].parse() {
            if store.get_epic(id)?.is_some() {
                return Ok(When::Epic { id });
            }
        }
    }
    if let Some(c) = regex(r"(?:#|\b(?:task|step)\s+#?)(\d+)\b").captures(&low) {
        if let Ok(id) = c[1].parse() {
            if store.get_task(id)?.is_some() {
                return Ok(When::Task { id });
            }
        }
    }
    // One piece of unfinished work with that name: wait for it.
    let words = key_words(&bare);
    if !words.is_empty() {
        let epic = from.and_then(|t| t.epic_id);
        let named: Vec<Task> = store
            .list_tasks(Some(project))?
            .into_iter()
            .filter(|t| !ended(t.status) && t.parent_id.is_none() && t.minds != 2 && t.minds != 4)
            .filter(|t| epic.is_none() || t.epic_id == epic)
            .filter(|t| from.is_none_or(|f| f.id != t.id))
            .filter(|t| words.is_subset(&key_words(&t.title)))
            .collect();
        if let [one] = named.as_slice() {
            return Ok(When::Task { id: one.id });
        }
    }
    Ok(When::Words {
        text: said.chars().take(MAX_TEXT).collect(),
    })
}

/// A time in words, when the words are a time and nothing else.
fn a_time(low: &str, now: DateTime<Local>) -> Option<DateTime<Utc>> {
    let low = low.trim_start_matches("on ").trim();
    let days = [
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
    ];
    let first = low.split_whitespace().next()?;
    let first = first.trim_end_matches(',');
    let in_days = |n: i64, rest: &str| {
        let day = (now + chrono::Duration::days(n)).date_naive();
        let rest = rest.trim();
        // Only the clock part of the words is read against that day.
        let clock = if rest.is_empty() { "at 9am" } else { rest };
        let at = crate::schedule::start_time(&format!("tomorrow {clock}"), now).ok()?;
        let time = at.with_timezone(&Local).time();
        use chrono::TimeZone;
        Local
            .from_local_datetime(&day.and_time(time))
            .earliest()
            .map(|d| d.with_timezone(&Utc))
    };
    if let Some(i) = days.iter().position(|d| *d == first) {
        let today = now.weekday().num_days_from_monday() as i64;
        let ahead = (i as i64 - today).rem_euclid(7);
        let ahead = if ahead == 0 { 7 } else { ahead };
        return in_days(ahead, low[first.len()..].trim_start_matches(','));
    }
    if low == "next week" {
        return in_days(7, "");
    }
    if let Some(rest) = low.strip_prefix("tomorrow") {
        return in_days(1, rest);
    }
    let starts = regex(
        r"^(?:in\s+(?:an?|one|\d+)\s+(?:min|hour|hr|day)|at\s+(?:\d|noon|midday|midnight)|tonight|this\s+(?:evening|afternoon)|\d{4}-\d\d-\d\d)",
    );
    if let Some(c) = regex(r"^in\s+(an?|one|\d+)\s+weeks?$").captures(low) {
        let n: i64 = c[1].parse().unwrap_or(1);
        return (n <= 52).then(|| in_days(7 * n, "")).flatten();
    }
    starts
        .is_match(low)
        .then(|| crate::schedule::start_time(low, now).ok())
        .flatten()
}

/// The words that say which work a moment is about.
fn key_words(text: &str) -> BTreeSet<String> {
    const STOP: &[&str] = &[
        "the",
        "a",
        "an",
        "and",
        "or",
        "of",
        "is",
        "are",
        "was",
        "has",
        "have",
        "been",
        "be",
        "to",
        "for",
        "in",
        "on",
        "at",
        "it",
        "its",
        "this",
        "that",
        "my",
        "our",
        "your",
        "i",
        "we",
        "you",
        "when",
        "once",
        "after",
        "as",
        "soon",
        "all",
        "done",
        "finish",
        "finished",
        "finishes",
        "complete",
        "completed",
        "completes",
        "ready",
        "over",
        "ends",
        "ended",
        "works",
        "working",
        "task",
        "step",
        "epic",
        "with",
    ];
    crate::citations::plain_words(text)
        .split_whitespace()
        .filter(|w| !STOP.contains(w))
        .map(|w| {
            let w = w.trim_end_matches('s');
            w.strip_suffix("ing").filter(|r| r.len() > 3).unwrap_or(w)
        })
        .map(str::to_string)
        .collect()
}

fn ended(s: TaskStatus) -> bool {
    matches!(
        s,
        TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled
    )
}

/// Keep a note, checked and trimmed.
pub fn add(
    store: &Store,
    text: &str,
    project: &str,
    when: &When,
    made_by_task: Option<i64>,
) -> Result<WaitingNote> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        bail!("say what to remind you about");
    }
    if text.chars().count() > MAX_TEXT {
        bail!("keep the note under {MAX_TEXT} characters");
    }
    let waiting = store.waiting_notes("waiting")?;
    if waiting.len() >= MAX_WAITING {
        bail!("{MAX_WAITING} notes are waiting already; remove some first");
    }
    if waiting
        .iter()
        .any(|n| n.text.eq_ignore_ascii_case(&text) && n.when == *when && n.project == project)
    {
        bail!("that note is waiting already");
    }
    if let Some(t) = made_by_task {
        if waiting.iter().filter(|n| n.made_by_task == Some(t)).count() >= MAX_PER_TASK {
            bail!("this task has kept {MAX_PER_TASK} notes already");
        }
    }
    store.add_waiting_note(&text, project, when, made_by_task)
}

/// The moment in plain words: "when #12 Design the page finishes".
pub fn describe(store: &Store, n: &WaitingNote) -> String {
    match &n.when {
        When::Task { id } => match store.get_task(*id).ok().flatten() {
            Some(t) => format!("when #{id} {} finishes", t.title),
            None => format!("when #{id} finishes"),
        },
        When::Epic { id } => match store.get_epic(*id).ok().flatten() {
            Some(e) => format!("when epic #{id} {} is done", e.goal),
            None => format!("when epic #{id} is done"),
        },
        When::NextAsk if n.project == UNSORTED => "the next time you ask for something".into(),
        When::NextAsk => format!("the next time you ask for something in {}", n.project),
        When::Time { at } => at
            .with_timezone(&Local)
            .format("on %a %-d %b at %-I:%M %P")
            .to_string(),
        // "When the receipt is out" is said mid-sentence.
        When::Words { text } => {
            let mut c = text.chars();
            match (c.next(), text.chars().nth(1)) {
                (Some(a), Some(b)) if b.is_lowercase() => {
                    a.to_lowercase().chain(c).collect::<String>()
                }
                _ => text.clone(),
            }
        }
    }
}

// ---- The moment comes -------------------------------------------------

/// A note whose moment has come, and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Up {
    pub note: WaitingNote,
    pub why: String,
    pub task: Option<i64>,
}

fn how(t: &Task) -> &'static str {
    match t.status {
        TaskStatus::Done => "finished",
        TaskStatus::Failed => "failed",
        _ => "was cancelled",
    }
}

/// Bring up every note whose moment has come, all but those in words.
/// Reads only the store, so it is cheap enough to run often.
pub fn bring_up_due(store: &Store, now: DateTime<Utc>) -> Result<Vec<Up>> {
    let mut out = Vec::new();
    for n in store.waiting_notes("waiting")? {
        // Put off, or new: only what happened since then counts.
        let since = n.looked_at.unwrap_or(n.created_at);
        let come: Option<(String, Option<i64>)> = match &n.when {
            When::Time { at } if *at <= now => Some(("the time you picked has come".into(), None)),
            When::Time { .. } | When::Words { .. } => None,
            When::Task { id } => match store.get_task(*id)? {
                Some(t) if ended(t.status) => {
                    Some((format!("#{id} {} {}", t.title, how(&t)), Some(*id)))
                }
                Some(_) => None,
                None => Some((format!("task #{id} is gone"), None)),
            },
            When::Epic { id } => match store.get_epic(*id)? {
                Some(e) if e.stage == "done" => {
                    Some((format!("epic #{id} {} is done", e.goal), None))
                }
                Some(e) if e.stage == "stopped" || e.archived => {
                    Some((format!("epic #{id} {} was stopped", e.goal), None))
                }
                Some(_) => None,
                None => Some((format!("epic #{id} is gone"), None)),
            },
            When::NextAsk => store
                // A note that isn't sorted into a project waits for any ask.
                .list_tasks(Some(n.project.as_str()).filter(|p| *p != UNSORTED))?
                .into_iter()
                .filter(|t| t.created_at > since && Some(t.id) != n.made_by_task)
                .filter(crate::fact_keeper::yours)
                .min_by_key(|t| t.id)
                .map(|t| (format!("you asked for #{} {}", t.id, t.title), Some(t.id))),
        };
        if let Some((why, task)) = come {
            if store.bring_up_note(n.id, &why, task)? {
                out.push(Up { note: n, why, task });
            }
        }
    }
    Ok(out)
}

/// Notes that wait for something in words, with the work that finished
/// since each was last looked at.
#[derive(Debug, Clone, Default)]
pub struct ToCompare {
    pub notes: Vec<(WaitingNote, String)>,
    pub work: Vec<Task>,
    /// Everything finished up to here is in `work`.
    pub upto: Option<DateTime<Utc>>,
}

/// Compare notes in words with finished work by its title, and give back
/// what is left for a model to compare.
pub fn compare_titles(store: &Store) -> Result<(Vec<Up>, ToCompare)> {
    let mut up = Vec::new();
    let mut left = ToCompare::default();
    for n in store.waiting_notes("waiting")? {
        let When::Words { text } = &n.when else {
            continue;
        };
        let since = n.looked_at.unwrap_or(n.created_at);
        // Work not sorted into a project may finish the moment of any note
        // that isn't sorted either; a project's note looks at its own.
        let mut done: Vec<Task> = store
            .list_tasks(Some(&n.project))?
            .into_iter()
            .filter(|t| t.status == TaskStatus::Done && t.updated_at > since)
            .filter(|t| Some(t.id) != n.made_by_task && t.parent_id.is_none())
            .filter(|t| !["plan", "replan", "verify"].contains(&t.kind.as_str()))
            .filter(|t| {
                !crate::bench::is_bench(t)
                    && !t.batch.as_deref().is_some_and(|b| b.starts_with("trial-"))
            })
            .collect();
        done.sort_by_key(|t| t.updated_at);
        let words = key_words(text);
        if let Some(t) = done
            .iter()
            .find(|t| !words.is_empty() && words.is_subset(&key_words(&t.title)))
        {
            let why = format!("#{} {} finished", t.id, t.title);
            if store.bring_up_note(n.id, &why, Some(t.id))? {
                up.push(Up {
                    note: n.clone(),
                    why,
                    task: Some(t.id),
                });
            }
            continue;
        }
        if !done.is_empty() {
            left.notes.push((n.clone(), text.clone()));
            for t in done {
                if !left.work.iter().any(|w| w.id == t.id) {
                    left.work.push(t);
                }
            }
        }
    }
    left.work.sort_by_key(|t| t.updated_at);
    left.work.truncate(MAX_WORK);
    left.upto = left.work.last().map(|t| t.updated_at);
    Ok((up, left))
}

/// What the model is asked: which moments the finished work brought about.
pub fn prompt(store: &Store, c: &ToCompare) -> Result<(String, String)> {
    let system = "The person asked to be reminded of something at a certain moment. You are given the moments they \
wait for and the work that has just finished. Say which moments have come, going only by the work shown. A moment has \
come when the finished work IS what it names, all of it: \"when the design is done\" has not come because a part of the \
design was discussed, and not because some other work finished. When you are not sure, it has not come.\n\
Answer with JSON only: {\"come\":[{\"moment\":1,\"work\":12}]}, with the moment's number and the number of the work \
that brought it about. An empty list when none has come.";
    let moments: Vec<String> = c
        .notes
        .iter()
        .enumerate()
        .map(|(i, (n, text))| format!("{}. {text} (project {})", i + 1, n.project))
        .collect();
    let mut work = Vec::new();
    for t in &c.work {
        let answer = store
            .list_runs(Some(t.id))?
            .into_iter()
            .find(|r| !r.output.trim().is_empty())
            .map(|r| r.output)
            .unwrap_or_default();
        work.push(format!(
            "#{} (project {}) {}\nAsked: {}\nAnswer: {}",
            t.id,
            t.project,
            t.title,
            crate::tools::truncate_middle(t.spec.trim(), 500),
            crate::tools::truncate_middle(crate::variety::strip_thinking(&answer).trim(), 900)
        ));
    }
    Ok((
        system.to_string(),
        format!(
            "Moments waited for:\n{}\n\nWork that has finished:\n{}",
            moments.join("\n"),
            work.join("\n\n")
        ),
    ))
}

/// The reply's shape.
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {"come": {"type": "array", "items": {
            "type": "object",
            "properties": {"moment": {"type": "integer"}, "work": {"type": "integer"}},
            "required": ["moment", "work"],
        }}},
        "required": ["come"],
    })
}

/// Bring up the notes a model's reply names, and remember that this work
/// has been compared with the rest. A pairing that doesn't hold together
/// (no such moment or work, or another project's) is left out.
pub fn take_reply(store: &Store, c: &ToCompare, reply: &str) -> Result<Vec<Up>> {
    let text = crate::variety::strip_thinking(reply);
    let come: Vec<(usize, i64)> = match (text.find('{'), text.rfind('}')) {
        (Some(from), Some(to)) if from < to => serde_json::from_str::<Value>(&text[from..=to])
            .ok()
            .and_then(|v| v["come"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|p| Some((p["moment"].as_u64()? as usize, p["work"].as_i64()?)))
            .collect(),
        _ => bail!("the reply was not the list asked for"),
    };
    let mut out = Vec::new();
    for (i, id) in come {
        let Some((n, _)) = i.checked_sub(1).and_then(|i| c.notes.get(i)) else {
            continue;
        };
        let since = n.looked_at.unwrap_or(n.created_at);
        let Some(t) = c
            .work
            .iter()
            .find(|t| t.id == id && t.project == n.project && t.updated_at > since)
        else {
            continue;
        };
        let why = format!("#{} {} finished", t.id, t.title);
        if store.bring_up_note(n.id, &why, Some(t.id))? {
            out.push(Up {
                note: n.clone(),
                why,
                task: Some(t.id),
            });
        }
    }
    looked(store, c)?;
    Ok(out)
}

/// Remember that this work has been compared with these notes.
pub fn looked(store: &Store, c: &ToCompare) -> Result<()> {
    if let Some(at) = c.upto {
        // Never back in time: a note put off later than this stays so.
        let ids: Vec<i64> = c
            .notes
            .iter()
            .filter(|(n, _)| n.looked_at.unwrap_or(n.created_at) < at)
            .map(|(n, _)| n.id)
            .collect();
        store.notes_looked_at(&ids, at)?;
    }
    Ok(())
}

// ---- The tool ---------------------------------------------------------

pub fn spec() -> ToolSpec {
    ToolSpec {
        name: TOOL.into(),
        description: "Keep a short note that Forge shows the person at a later moment. Use it only when they ask to be \
reminded of something later (\"when the design is done, remind me about the tests\"). It is only shown to them: nobody \
acts on it, so for work that should run by itself later use create_schedule."
            .into(),
        parameters: json!({"type":"object","properties":{
            "note":{"type":"string","description":"What to remind them about, in their words, short."},
            "when":{"type":"string","description":"The moment: \"this task finishes\", \"when the design is done\", \"next time\" (they ask for something in this project), or a time such as \"tomorrow at 9am\"."}},
            "required":["note","when"]}),
    }
}

/// The model's `remind_me` call: keeps the note and says what it waits for.
pub fn from_call(store: &Store, task: &Task, args: &Value) -> Result<String> {
    let s = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("").trim();
    let when = understand(store, s("when"), &task.project, Some(task), Local::now())?;
    let n = add(store, s("note"), &task.project, &when, Some(task.id))?;
    Ok(format!(
        "Kept. Forge will show the person \"{}\" {}. Tell them so in your answer; do nothing else about it.",
        n.text,
        describe(store, &n)
    ))
}

/// Is a short reply that ends "I'll remind you…" true, because a note was
/// kept in this conversation? Such an ending is otherwise taken for a step
/// the model announced and didn't take.
pub fn says_it_kept(messages: &[ChatMessage], reply: &str) -> bool {
    let last = reply
        .rsplit(['\n', '.', '!', '?'])
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    last.to_lowercase().contains("remind")
        && messages
            .iter()
            .any(|m| m.tool_name.as_deref() == Some(TOOL) && m.content.starts_with("Kept."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewTask;
    use chrono::TimeZone;

    fn task(store: &Store, project: &str, title: &str) -> Task {
        store
            .add_task(&NewTask {
                project: project.into(),
                title: title.into(),
                spec: title.into(),
                ..Default::default()
            })
            .unwrap()
    }

    fn finish(store: &Store, id: i64) {
        store.set_task_status(id, TaskStatus::Done).unwrap();
    }

    fn noon() -> DateTime<Local> {
        // A Wednesday.
        Local.with_ymd_and_hms(2026, 12, 23, 12, 0, 0).unwrap()
    }

    #[test]
    fn a_sentence_is_taken_apart_either_way_round() {
        let two = |s: &str| {
            let (n, m) = from_sentence(s).unwrap_or_else(|| panic!("{s}"));
            format!("{n} | {m}")
        };
        assert_eq!(
            two("When the design is done, remind me about the tests."),
            "the tests | When the design is done"
        );
        assert_eq!(
            two("remind me about the tests when the design is done"),
            "the tests | when the design is done"
        );
        assert_eq!(
            two("Please remind me to ring the bank tomorrow at 9am"),
            "ring the bank | tomorrow at 9am"
        );
        assert_eq!(
            two("Don't let me forget the backups next time I work on this"),
            "the backups | next time I work on this"
        );
        assert_eq!(
            two("remind me in 2 hours to stretch"),
            "stretch | in 2 hours",
        );
        assert_eq!(from_sentence("remind me what a monad is"), None);
        assert_eq!(from_sentence("Design the page"), None);
    }

    #[test]
    fn times_are_read_only_when_the_words_are_a_time() {
        let at = |s: &str| {
            a_time(s, noon()).map(|t| t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
        };
        assert_eq!(at("tomorrow").unwrap(), "2026-12-24 09:00");
        assert_eq!(at("tomorrow at 7:30am").unwrap(), "2026-12-24 07:30");
        assert_eq!(at("on friday").unwrap(), "2026-12-25 09:00");
        assert_eq!(at("on friday at 3pm").unwrap(), "2026-12-25 15:00");
        // Said on a Wednesday, Wednesday is next week's.
        assert_eq!(at("wednesday").unwrap(), "2026-12-30 09:00");
        assert_eq!(at("in 2 hours").unwrap(), "2026-12-23 14:00");
        assert_eq!(at("in 2 weeks").unwrap(), "2027-01-06 09:00");
        assert_eq!(at("next week").unwrap(), "2026-12-30 09:00");
        assert_eq!(at("when the morning report is out"), None);
        assert_eq!(at("after the design"), None);
    }

    #[test]
    fn a_moment_is_tied_to_the_work_it_names() {
        let store = Store::open_in_memory().unwrap();
        let me = task(&store, "shop", "Plan the shop");
        let design = task(&store, "shop", "Design the checkout page");
        task(&store, "other", "Design the logo");
        let what =
            |m: &str, from: Option<&Task>| understand(&store, m, "shop", from, noon()).unwrap();
        assert_eq!(
            what("this task finishes", Some(&me)),
            When::Task { id: me.id }
        );
        assert_eq!(
            what("when you're done", Some(&me)),
            When::Task { id: me.id }
        );
        assert_eq!(
            what("when the design is done", Some(&me)),
            When::Task { id: design.id }
        );
        assert_eq!(
            what(&format!("once #{} is finished", design.id), None),
            When::Task { id: design.id }
        );
        assert_eq!(what("next time I work on this", None), When::NextAsk);
        let n = add(
            &store,
            "the refunds",
            "shop",
            &When::Words {
                text: "When the receipt is out".into(),
            },
            None,
        )
        .unwrap();
        assert_eq!(describe(&store, &n), "when the receipt is out");
        // Two pieces of work fit: it stays in words.
        task(&store, "shop", "Design the basket");
        assert_eq!(
            what("when the design is done", None),
            When::Words {
                text: "when the design is done".into()
            }
        );
        assert!(understand(&store, " ", "shop", None, noon()).is_err());
    }

    #[test]
    fn a_note_comes_up_once_when_its_task_ends() {
        let store = Store::open_in_memory().unwrap();
        let t = task(&store, "shop", "Design the page");
        let n = add(&store, "the  tests", "shop", &When::Task { id: t.id }, None).unwrap();
        assert_eq!(n.text, "the tests");
        assert_eq!(
            describe(&store, &n),
            format!("when #{} Design the page finishes", t.id)
        );
        assert!(bring_up_due(&store, Utc::now()).unwrap().is_empty());
        finish(&store, t.id);
        let up = bring_up_due(&store, Utc::now()).unwrap();
        assert_eq!(up.len(), 1);
        assert_eq!(up[0].why, format!("#{} Design the page finished", t.id));
        assert!(bring_up_due(&store, Utc::now()).unwrap().is_empty());
        assert_eq!(store.waiting_notes("up").unwrap().len(), 1);
        store.finish_note(n.id).unwrap();
        assert!(store.waiting_notes("up").unwrap().is_empty());
    }

    #[test]
    fn times_and_the_next_ask_bring_a_note_up() {
        let store = Store::open_in_memory().unwrap();
        let now = Utc::now();
        let at = now + chrono::Duration::hours(1);
        add(&store, "the bank", "shop", &When::Time { at }, None).unwrap();
        let next = add(&store, "the backups", "shop", &When::NextAsk, None).unwrap();
        task(&store, "other", "Something else");
        assert!(bring_up_due(&store, now).unwrap().is_empty());
        let t = task(&store, "shop", "Fix the basket");
        let up = bring_up_due(&store, now).unwrap();
        assert_eq!(up.len(), 1);
        assert_eq!((up[0].note.id, up[0].task), (next.id, Some(t.id)));
        assert_eq!(bring_up_due(&store, at).unwrap().len(), 1);
        // Put off, the same task does not bring it up again.
        store.wait_again(next.id, None).unwrap();
        assert!(bring_up_due(&store, now).unwrap().is_empty());
    }

    #[test]
    fn a_moment_in_words_goes_by_the_title_then_the_model() {
        let store = Store::open_in_memory().unwrap();
        let words = |t: &str| When::Words { text: t.into() };
        let a = add(
            &store,
            "the tests",
            "shop",
            &words("when the designs are done"),
            None,
        )
        .unwrap();
        let b = add(
            &store,
            "the bill",
            "shop",
            &words("when we can take money"),
            None,
        )
        .unwrap();
        let design = task(&store, "shop", "Design the page");
        let pay = task(&store, "shop", "Add card payments");
        let elsewhere = task(&store, "other", "Take money");
        for t in [&design, &pay, &elsewhere] {
            finish(&store, t.id);
        }
        let (up, left) = compare_titles(&store).unwrap();
        assert_eq!(up.len(), 1);
        assert_eq!((up[0].note.id, up[0].task), (a.id, Some(design.id)));
        assert_eq!(left.notes.len(), 1);
        assert_eq!(left.work.len(), 2);
        let (_, ask) = prompt(&store, &left).unwrap();
        assert!(ask.contains("when we can take money") && ask.contains("Add card payments"));
        // A moment or work that isn't there is left out.
        let up = take_reply(
            &store,
            &left,
            &format!(
                "{{\"come\":[{{\"moment\":1,\"work\":{}}},{{\"moment\":7,\"work\":1}},{{\"moment\":1,\"work\":{}}}]}}",
                elsewhere.id, pay.id
            ),
        )
        .unwrap();
        assert_eq!(up.len(), 1);
        assert_eq!((up[0].note.id, up[0].task), (b.id, Some(pay.id)));
    }

    #[test]
    fn work_is_compared_once() {
        let store = Store::open_in_memory().unwrap();
        let w = When::Words {
            text: "when we can take money".into(),
        };
        add(&store, "the bill", "shop", &w, None).unwrap();
        finish(&store, task(&store, "shop", "Tidy the readme").id);
        let (_, left) = compare_titles(&store).unwrap();
        assert!(take_reply(&store, &left, "{\"come\":[]}")
            .unwrap()
            .is_empty());
        let (_, left) = compare_titles(&store).unwrap();
        assert!(left.notes.is_empty());
        assert!(take_reply(&store, &left, "no idea").is_err());
    }

    #[test]
    fn a_model_keeps_a_note_and_not_too_many() {
        let store = Store::open_in_memory().unwrap();
        let t = task(&store, "shop", "Design the page");
        let call = |note: &str| {
            from_call(
                &store,
                &t,
                &json!({"note": note, "when": "this task finishes"}),
            )
        };
        assert!(call("the tests").unwrap().contains("the tests"));
        assert!(call("the tests").is_err(), "the same note twice");
        for i in 1..MAX_PER_TASK {
            call(&format!("note {i}")).unwrap();
        }
        assert!(call("one more").is_err());
        assert!(call("").is_err());
        assert_eq!(
            store.waiting_notes("waiting").unwrap()[0].made_by_task,
            Some(t.id)
        );
    }
}
