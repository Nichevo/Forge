//! Research pair: one model researches and drafts, a second reviews the
//! draft with suggestions, criticism and a "% complete", the first revises
//! and answers each point, and the rounds go on until both rate it at or
//! above your threshold. Then a finishing run writes the tidy final answer
//! with its sources and a short note on what changed through review.
//!
//! Unlike Two minds (two separate answers merged once), the pair talks back
//! and forth. Each turn is a child step (`minds = ROUND`) that may read the
//! web and its own notes but changes nothing else; the task itself
//! (`minds = ON`) waits for each in turn, and runs as the finish at the end.
//! The loop stops at the threshold, at the round cap, when two rounds go by
//! without the reviewer's % rising, or when the time budget is spent.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::store::{NewTask, Store, Task, TaskStatus};

/// `minds` on the task that has a research pair.
pub const ON: i64 = 3;
/// `minds` on one turn of the pair.
pub const ROUND: i64 = 4;

const SETTING: &str = "research_pair";
fn models_key(id: i64) -> String {
    format!("research_pair:{id}")
}

/// Kinds that plan or check an epic are applied as they come.
const NOT_FOR: &[&str] = &["plan", "replan", "verify"];

/// Settings › Research pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Both must rate the draft at least this % complete.
    pub threshold: u32,
    /// The most reviews before it finishes anyway.
    pub max_rounds: u32,
    /// The most minutes of model time across the rounds.
    pub max_minutes: u32,
    /// The model that writes the final answer; unset: the drafter.
    pub finish_model: Option<String>,
    /// How creative the drafter is, 1 (careful) to 5 (wild); 3 is as the
    /// model is tuned.
    pub creativity: u32,
    /// How hard the reviewer pushes, 1 (gentle) to 5 (harsh); 3 is a fair
    /// expert.
    pub toughness: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            threshold: 85,
            max_rounds: 4,
            max_minutes: 90,
            finish_model: None,
            creativity: 3,
            toughness: 3,
        }
    }
}

pub fn load(store: &Store) -> Result<Settings> {
    Ok(store
        .get_setting(SETTING)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save(store: &Store, s: &Settings) -> Result<Settings> {
    let s = Settings {
        threshold: s.threshold.clamp(50, 100),
        max_rounds: s.max_rounds.clamp(1, 10),
        max_minutes: s.max_minutes.clamp(5, 600),
        finish_model: s
            .finish_model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_string),
        creativity: s.creativity.clamp(1, 5),
        toughness: s.toughness.clamp(1, 5),
    };
    store.set_setting(SETTING, &json!(s))?;
    Ok(s)
}

fn style_key(id: i64) -> String {
    format!("research_pair_style:{id}")
}

/// One task's own settings, over Settings': creativity and toughness,
/// and when the two count as agreed (the % both must reach, and the most
/// reviews). Turns added after a change follow it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    pub creativity: Option<u32>,
    pub toughness: Option<u32>,
    pub threshold: Option<u32>,
    pub max_rounds: Option<u32>,
}

/// The most reviews one task may have, counting Go more rounds.
pub const MOST_ROUNDS: u32 = 20;

pub fn style_of(store: &Store, task_id: i64) -> Result<Style> {
    Ok(store
        .get_setting(&style_key(task_id))?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn set_style(store: &Store, task_id: i64, s: &Style) -> Result<Style> {
    let s = Style {
        creativity: s.creativity.map(|c| c.clamp(1, 5)),
        toughness: s.toughness.map(|t| t.clamp(1, 5)),
        threshold: s.threshold.map(|t| t.clamp(50, 100)),
        max_rounds: s.max_rounds.map(|r| r.clamp(1, MOST_ROUNDS)),
    };
    store.set_setting(&style_key(task_id), &json!(s))?;
    Ok(s)
}

/// The settings a task's pair goes by: its own, else Settings'.
pub fn effective(store: &Store, task_id: i64) -> Result<Settings> {
    Ok(merge(load(store)?, style_of(store, task_id)?))
}

fn merge(s: Settings, own: Style) -> Settings {
    Settings {
        creativity: own.creativity.unwrap_or(s.creativity).clamp(1, 5),
        toughness: own.toughness.unwrap_or(s.toughness).clamp(1, 5),
        threshold: own.threshold.unwrap_or(s.threshold).clamp(50, 100),
        max_rounds: own.max_rounds.unwrap_or(s.max_rounds).clamp(1, MOST_ROUNDS),
        ..s
    }
}

/// The creativity and toughness a task's turns use: its own, else
/// Settings'.
pub fn effective_style(store: &Store, task_id: i64) -> Result<(u32, u32)> {
    let s = effective(store, task_id)?;
    Ok((s.creativity, s.toughness))
}

/// What one turn went by, kept when it is added so the agreement chart
/// and the comparison on Models know, even after the task's settings
/// change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Used {
    pub threshold: u32,
    pub max_rounds: u32,
    pub creativity: u32,
    pub toughness: u32,
}

impl From<&Settings> for Used {
    fn from(s: &Settings) -> Self {
        Used {
            threshold: s.threshold,
            max_rounds: s.max_rounds,
            creativity: s.creativity,
            toughness: s.toughness,
        }
    }
}

fn used_key(turn_id: i64) -> String {
    format!("research_pair_turn:{turn_id}")
}

pub fn used_of(store: &Store, turn_id: i64) -> Result<Option<Used>> {
    Ok(store
        .get_setting(&used_key(turn_id))?
        .and_then(|v| serde_json::from_value(v).ok()))
}

/// The words for each level, as Settings and the task page show them.
pub const CREATIVITY: [&str; 5] = ["Careful", "Steady", "Balanced", "Bold", "Wild"];
pub const TOUGHNESS: [&str; 5] = ["Gentle", "Fair", "Expert", "Demanding", "Harsh"];

/// What the drafter is told, by creativity.
fn creativity_words(level: u32) -> &'static str {
    match level {
        1 => "\n\nStyle: be careful. Stick to well-established facts from reliable sources, and do not speculate.",
        2 => "\n\nStyle: lean careful. Prefer well-supported points, and flag anything uncertain.",
        4 => "\n\nStyle: be bold. Look past the obvious answer: consider unusual angles, alternative explanations and less-known sources. Say plainly where you are speculating.",
        5 => "\n\nStyle: be adventurous. Explore widely, put forward original ideas and contrarian takes worth testing, and follow surprising leads. Label every speculation clearly so the reviewer can check it.",
        _ => "",
    }
}

/// What the reviewer is told, by toughness.
fn toughness_words(level: u32) -> &'static str {
    match level {
        1 => "\n\nStyle: be gentle. Raise only the points that clearly matter, and be generous with the % when the draft answers the task.",
        2 => "\n\nStyle: be fair. Focus on real problems rather than polish.",
        4 => "\n\nStyle: be demanding. Challenge every claim and source, look for counter-evidence and missing alternatives, and do not rate it above 85% unless you would sign it off yourself.",
        5 => "\n\nStyle: be harsh, like a hostile peer reviewer. Assume each claim is wrong until you have checked it, hunt for counter-evidence, weak sources and gaps, and keep the % below 80 unless the draft is genuinely excellent.",
        _ => "",
    }
}

/// The temperature a drafter turn runs at, by creativity: none at 3 (as
/// the model is tuned). Reviews keep the model's own.
fn creativity_temperature(level: u32) -> Option<f32> {
    match level {
        1 => Some(0.2),
        2 => Some(0.45),
        4 => Some(0.9),
        5 => Some(1.15),
        _ => None,
    }
}

/// For the runner: the temperature this task runs at if it is a drafter's
/// turn and the creativity asks for one.
pub fn turn_temperature(store: &Store, task: &Task) -> Option<f32> {
    let (Who::A, _) = turn_of(task)? else {
        return None;
    };
    let (creativity, _) = effective_style(store, task.parent_id?).ok()?;
    creativity_temperature(creativity)
}

/// The two models of one pair, and whether the rounds are over.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pair {
    pub drafter: String,
    pub reviewer: String,
    /// Why these two, in words.
    pub why: String,
    /// Set when the rounds stopped: why, in words.
    pub finished: Option<String>,
    /// Turns there were when you asked for more rounds: the time budget
    /// and the no-gain stop count from here.
    pub more_from: usize,
}

pub fn pair_of(store: &Store, task_id: i64) -> Result<Option<Pair>> {
    Ok(store
        .get_setting(&models_key(task_id))?
        .and_then(|v| serde_json::from_value(v).ok()))
}

pub fn set_pair(store: &Store, task_id: i64, p: &Pair) -> Result<()> {
    store.set_setting(&models_key(task_id), &json!(p))
}

/// May this task have a research pair?
pub fn allowed(task: &Task) -> bool {
    !NOT_FOR.contains(&task.kind.as_str()) && task.minds != 2 && task.minds != ROUND
}

pub fn is_on(task: &Task) -> bool {
    task.minds == ON
}

/// Who a turn is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Who {
    /// The drafter: the first draft, then each revision.
    A,
    /// The reviewer.
    B,
}

/// One turn of the pair, from its child step.
#[derive(Debug, Clone, Serialize)]
pub struct Turn {
    pub who: Who,
    pub round: u32,
    pub task_id: i64,
    pub status: TaskStatus,
    pub model: Option<String>,
    /// The % complete it gave, if it gave one.
    pub percent: Option<u32>,
    pub output: String,
    pub minutes: f64,
    /// The settings it went by, when kept (turns from 0.57 on).
    pub used: Option<Used>,
    /// Why it did not finish, when it did not.
    pub error: Option<String>,
}

impl Turn {
    /// Did it leave any words (a whole answer, or one written up when it
    /// ran out of turns)?
    pub fn has_text(&self) -> bool {
        !crate::variety::strip_thinking(&self.output)
            .trim()
            .is_empty()
    }
}

fn title(who: Who, round: u32, title: &str) -> String {
    let w = if who == Who::A { "A" } else { "B" };
    format!("[pair {w}{round}] {}", title.trim())
}

/// The turn a child's title names, if it is one.
fn parse_title(t: &str) -> Option<(Who, u32)> {
    let rest = t.strip_prefix("[pair ")?;
    let (tag, _) = rest.split_once("] ")?;
    let who = match tag.chars().next()? {
        'A' => Who::A,
        'B' => Who::B,
        _ => return None,
    };
    Some((who, tag[1..].parse().ok()?))
}

/// A turn in words, as the conversation shows it: "Draft", "Revision 1",
/// "Review 2".
pub fn label(who: Who, round: u32) -> String {
    match who {
        Who::A if round <= 1 => "Draft".into(),
        Who::A => format!("Revision {}", round - 1),
        Who::B => format!("Review {round}"),
    }
}

/// Is this task one turn of a research pair? Its parent's page shows it,
/// and it neither shows in the task list nor notifies you on its own.
pub fn is_turn(task: &Task) -> bool {
    task.minds == ROUND
}

/// The turn a child step is, from its title.
pub fn turn_of(task: &Task) -> Option<(Who, u32)> {
    if is_turn(task) {
        parse_title(&task.title)
    } else {
        None
    }
}

/// Strip a pair marker from a title, for scores and matching.
pub fn strip_mark(t: &str) -> &str {
    if parse_title(t).is_some() {
        t.split_once("] ").map_or(t, |x| x.1)
    } else {
        t
    }
}

/// The % complete a turn gave: the last "Complete: NN%" line (or any line
/// naming complete with a %).
pub fn percent(text: &str) -> Option<u32> {
    text.lines().rev().find_map(|l| {
        let lower = l.to_ascii_lowercase();
        if !lower.contains("complete") {
            return None;
        }
        let at = lower.find('%')?;
        let digits: String = lower[..at]
            .chars()
            .rev()
            .skip_while(|c| c.is_whitespace())
            .take_while(char::is_ascii_digit)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        digits.parse::<u32>().ok().filter(|p| *p <= 100)
    })
}

/// The turns so far, in order.
pub fn turns(store: &Store, parent: &Task) -> Result<Vec<Turn>> {
    let mut out = Vec::new();
    for c in store.children_of(parent.id)? {
        if c.minds != ROUND {
            continue;
        }
        let Some((who, round)) = parse_title(&c.title) else {
            continue;
        };
        let runs = store.list_runs(Some(c.id))?;
        let output = runs
            .iter()
            .find(|r| !r.output.trim().is_empty())
            .map(|r| r.output.clone())
            .unwrap_or_default();
        let minutes = runs
            .iter()
            .filter_map(|r| r.finished_at.map(|f| (f - r.started_at).num_seconds()))
            .sum::<i64>() as f64
            / 60.0;
        let error = runs
            .iter()
            .max_by_key(|r| r.id)
            .and_then(|r| r.error.clone())
            .filter(|_| c.status != TaskStatus::Done);
        out.push(Turn {
            who,
            round,
            task_id: c.id,
            status: c.status,
            model: c.model.clone(),
            percent: percent(&output),
            output,
            minutes,
            used: used_of(store, c.id)?,
            error,
        });
    }
    out.sort_by_key(|t| t.task_id);
    Ok(out)
}

/// What comes next.
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    /// A turn is still going.
    Wait,
    Turn(Who, u32),
    /// The rounds are over, for this reason; the task writes the final answer.
    Finish(String),
}

fn ended(s: TaskStatus) -> bool {
    matches!(
        s,
        TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled
    )
}

/// Decide the next turn from the turns so far.
pub fn decide(turns: &[Turn], s: &Settings) -> Next {
    decide_from(turns, s, 0)
}

/// As `decide`, for a pair given more rounds when it had `from` turns:
/// the time budget and the no-gain stop count only the turns after that.
pub fn decide_from(turns: &[Turn], s: &Settings, from: usize) -> Next {
    let Some(last) = turns.last() else {
        return Next::Turn(Who::A, 1);
    };
    if !ended(last.status) {
        return Next::Wait;
    }
    // A turn that did not finish: what it wrote up, if anything, still
    // counts; with nothing at all it gets one more try, then the rounds
    // stop.
    if last.status != TaskStatus::Done && !last.has_text() {
        let tries = turns
            .iter()
            .filter(|t| t.who == last.who && t.round == last.round)
            .count();
        if tries < 2 && last.status == TaskStatus::Failed {
            return Next::Turn(last.who, last.round);
        }
        let what = if last.who == Who::A {
            "draft"
        } else {
            "review"
        };
        return Next::Finish(format!(
            "the {what} in round {} did not finish{}, so the answer is written from what there is",
            last.round,
            if tries >= 2 { " in two tries" } else { "" }
        ));
    }
    let since = turns.get(from.min(turns.len())..).unwrap_or_default();
    let minutes: f64 = since.iter().map(|t| t.minutes).sum();
    let all_reviews = turns.iter().filter(|t| t.who == Who::B).count();
    let reviews: Vec<&Turn> = since.iter().filter(|t| t.who == Who::B).collect();
    match last.who {
        // A draft or revision came back: the reviewer looks at it.
        Who::A => {
            if minutes >= f64::from(s.max_minutes) {
                return Next::Finish(budget(minutes, s));
            }
            Next::Turn(Who::B, last.round)
        }
        // A review came back.
        Who::B => {
            let ap = turns
                .iter()
                .rev()
                .find(|t| t.who == Who::A)
                .and_then(|t| t.percent)
                .unwrap_or(0);
            let bp = last.percent.unwrap_or(0);
            if bp >= s.threshold && ap >= s.threshold {
                return Next::Finish(format!(
                    "both rate it complete enough (reviewer {bp}%, drafter {ap}%, threshold {}%)",
                    s.threshold
                ));
            }
            if all_reviews as u32 >= s.max_rounds {
                return Next::Finish(format!(
                    "it reached the cap of {} reviews (reviewer {bp}%, drafter {ap}%)",
                    s.max_rounds
                ));
            }
            if minutes >= f64::from(s.max_minutes) {
                return Next::Finish(budget(minutes, s));
            }
            // Two rounds without the reviewer's % rising.
            let ps: Vec<u32> = reviews.iter().map(|b| b.percent.unwrap_or(0)).collect();
            let n = ps.len();
            if n >= 3 && ps[n - 1].max(ps[n - 2]) <= ps[n - 3] {
                return Next::Finish(format!(
                    "two rounds went by without the reviewer's % rising ({}% → {}% → {}%)",
                    ps[n - 3],
                    ps[n - 2],
                    ps[n - 1]
                ));
            }
            Next::Turn(Who::A, last.round + 1)
        }
    }
}

fn budget(minutes: f64, s: &Settings) -> String {
    format!(
        "it used its time budget ({:.0} of {} minutes)",
        minutes, s.max_minutes
    )
}

const DRAFT: &str = "You are the drafter in a research pair. Research this task properly (read the \
sources you need, and keep their links) and write a complete draft answer. A second model will review \
it, and you will get the chance to revise. Change no files or settings outside your own notes. \
End with one line: \"Complete: NN%\" and a short reason, where NN is how complete and well-supported \
you think the draft is.";

const REVIEW: &str = "You are the reviewer in a research pair. Below is the task and the drafter's \
latest draft. Check it as an expert would: verify claims and sums yourself, check that the sources \
say what the draft says (look them up), and find what is missing, wrong, unclear or badly supported. \
Give a numbered list of suggestions and criticism, most important first, each specific enough to act \
on. Do not rewrite the draft. Change no files. End with one line: \"Complete: NN%\" and a short reason, \
where NN is how complete and well-supported the draft is now.";

const REVISE: &str = "You are the drafter in a research pair. Below is your latest draft and the \
reviewer's points. Revise the draft. First answer each numbered point on its own line: \"N. fixed: what \
you changed\" or \"N. disagree: why\". Then give the whole revised draft (not just the changes). \
Change no files or settings outside your own notes. End with one line: \"Complete: NN%\" and a short \
reason.";

/// Added to the finishing run's instructions.
pub const FINISH: &str = "A research pair worked on this task: a drafter and a reviewer went back \
and forth, and everything they wrote is below as \"What the earlier steps handed back\" (the latest \
are last). It is all here: there are no notes or drafts in files, so do not look for them. Write the \
final answer from the latest draft, taking in the review points that hold up. Make it tidy and \
complete, with its sources linked. If a draft was cut short, fill its gaps briefly and say what is \
still unchecked. If the pair left no draft at all, answer the task yourself: research it briefly and \
write the answer. If the task needs files changed, make the changes now. Then end with a short \
\"What changed through review\" list: the main things the review changed, and any point the two \
still disagree on (skip it when there was no review).";

/// What the finishing run is handed: each turn that left words, by name
/// and model, marking any cut short; or, with none, a plain note that
/// there is no draft so the run does not go looking for one.
pub fn finish_material(store: &Store, task: &Task) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for t in turns(store, task)? {
        if !t.has_text() {
            continue;
        }
        let model = t.model.as_deref().unwrap_or("?");
        let role = if t.who == Who::A {
            "drafter"
        } else {
            "reviewer"
        };
        let cut = if t.status == TaskStatus::Done {
            ""
        } else {
            ", cut short: it ran out of turns and wrote up what it had"
        };
        out.push((
            format!("{} ({role}, {model}{cut})", label(t.who, t.round)),
            crate::tools::truncate_middle(crate::variety::strip_thinking(&t.output).trim(), 12_000),
        ));
    }
    if out.is_empty() {
        out.push((
            "No draft".into(),
            "Every turn of the pair stopped before writing anything, so there is no draft or review. \
             Answer the task yourself."
                .into(),
        ));
    }
    Ok(out)
}

/// The ask of one turn.
fn turn_spec(
    parent: &Task,
    who: Who,
    round: u32,
    turns: &[Turn],
    (creativity, toughness): (u32, u32),
) -> String {
    let draft = format!("{DRAFT}{}", creativity_words(creativity));
    let revise = format!("{REVISE}{}", creativity_words(creativity));
    let review = format!("{REVIEW}{}", toughness_words(toughness));
    let task = format!("The task:\n{}\n{}", parent.title.trim(), parent.spec.trim());
    let cut = |s: &str| crate::tools::truncate_middle(s.trim(), 12_000);
    let last_draft = turns.iter().rev().find(|t| t.who == Who::A && t.has_text());
    let last_review = turns.iter().rev().find(|t| t.who == Who::B && t.has_text());
    // A try of this same turn that ended with nothing: keep this one short.
    let again = if turns
        .iter()
        .any(|t| t.who == who && t.round == round && !t.has_text())
    {
        RETRY
    } else {
        ""
    };
    let ask = match (who, round) {
        (Who::A, 1) => format!("{task}\n\n{draft}"),
        (Who::B, _) => format!(
            "{task}\n\n{review}\n\n--- The drafter's latest draft (round {round}) ---\n{}",
            last_draft.map_or(String::new(), |t| cut(&t.output))
        ),
        (Who::A, _) => format!(
            "{task}\n\n{revise}\n\n--- Your latest draft ---\n{}\n\n--- The reviewer's points (round {}) ---\n{}",
            last_draft.map_or(String::new(), |t| cut(&t.output)),
            round - 1,
            last_review.map_or(String::new(), |t| cut(&t.output))
        ),
    };
    format!("{ask}{again}")
}

/// Added to a turn whose last try ran out of turns with nothing written.
const RETRY: &str = "\n\nThe last try at this turn used up all its model turns looking things up and \
wrote nothing. This time keep it short: no more than six searches or page reads, then write. A shorter \
answer that is written beats a thorough one that is not; say what you could not check.";

/// Add the next turn as a child step; the task waits for it.
pub fn add_turn(store: &Store, parent: &Task, pair: &Pair, who: Who, round: u32) -> Result<Task> {
    if !allowed(parent) {
        bail!("a planning or checking step does not get a research pair");
    }
    let turns = turns(store, parent)?;
    let settings = effective(store, parent.id)?;
    let model = if who == Who::A {
        &pair.drafter
    } else {
        &pair.reviewer
    };
    let child = store.add_task(&NewTask {
        project: parent.project.clone(),
        title: title(who, round, &parent.title),
        spec: turn_spec(
            parent,
            who,
            round,
            &turns,
            (settings.creativity, settings.toughness),
        ),
        kind: Some(parent.kind.clone()),
        model: Some(model.clone()),
        backend: parent.backend.clone(),
        profile: Some("research".into()),
        queued: true,
        epic_id: parent.epic_id,
        sandbox: parent.sandbox.clone(),
        ..Default::default()
    })?;
    store.set_parent(child.id, parent.id)?;
    store.set_task_minds(child.id, ROUND)?;
    store.set_setting(&used_key(child.id), &json!(Used::from(&settings)))?;
    let mut wait = parent.wait_for.clone();
    wait.push(child.id);
    store.set_wait_for(parent.id, &wait)?;
    Ok(store.get_task(child.id)?.unwrap_or(child))
}

fn picks_key(id: i64) -> String {
    format!("research_pair_models:{id}")
}

/// The drafter and reviewer you picked for one task; unset: Forge picks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Picks {
    pub drafter: Option<String>,
    pub reviewer: Option<String>,
}

fn clean(m: &Option<String>) -> Option<String> {
    m.as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_string)
}

pub fn picks_of(store: &Store, task_id: i64) -> Result<Picks> {
    Ok(store
        .get_setting(&picks_key(task_id))?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Pick the drafter and reviewer for one task. Before the pair starts,
/// it starts with them (an unset one: Forge picks). Once started, its next
/// turns use them (an unset one: the model it has now).
pub fn set_picks(store: &Store, task: &Task, p: &Picks) -> Result<Picks> {
    let p = Picks {
        drafter: clean(&p.drafter),
        reviewer: clean(&p.reviewer),
    };
    store.set_setting(&picks_key(task.id), &json!(p))?;
    if let Some(mut pair) = pair_of(store, task.id)? {
        let (d, r) = (
            p.drafter.clone().unwrap_or_else(|| pair.drafter.clone()),
            p.reviewer.clone().unwrap_or_else(|| pair.reviewer.clone()),
        );
        if (d.as_str(), r.as_str()) != (pair.drafter.as_str(), pair.reviewer.as_str()) {
            pair.drafter = d;
            pair.reviewer = r;
            set_pair(store, task.id, &pair)?;
            store.add_note(
                task.id,
                "forge",
                "message",
                &format!(
                    "Research pair: from the next turn, {} drafts and {} reviews.",
                    pair.drafter, pair.reviewer
                ),
            )?;
        }
    }
    Ok(p)
}

/// The two models a pair starts with: the ones you picked, else Forge's.
pub fn starting_models(
    store: &Store,
    task_id: i64,
    best: &str,
    partner: &str,
) -> Result<(String, String, bool)> {
    let p = picks_of(store, task_id)?;
    let picked = p.drafter.is_some() || p.reviewer.is_some();
    Ok((
        p.drafter.unwrap_or_else(|| best.to_string()),
        p.reviewer.unwrap_or_else(|| partner.to_string()),
        picked,
    ))
}

/// Start the pair on a task: remember its two models and add the first
/// draft.
pub fn start(
    store: &Store,
    parent: &Task,
    drafter: &str,
    reviewer: &str,
    why: &str,
) -> Result<Task> {
    let pair = Pair {
        drafter: drafter.into(),
        reviewer: reviewer.into(),
        why: why.into(),
        finished: None,
        more_from: 0,
    };
    set_pair(store, parent.id, &pair)?;
    let s = effective(store, parent.id)?;
    store.add_note(
        parent.id,
        "forge",
        "message",
        &format!(
            "Research pair: {drafter} drafts and {reviewer} reviews ({why}). They go back and forth until both rate it at least {}% complete, for at most {} reviews or {} minutes, or until two rounds bring no gain. Then the final answer is written here.",
            s.threshold, s.max_rounds, s.max_minutes
        ),
    )?;
    add_turn(store, parent, &pair, Who::A, 1)
}

/// Go more rounds: carry a finished pair on for `extra` more reviews,
/// with the task's settings as they are now. The task must then be queued
/// again; it writes a new final answer when these rounds stop. Returns the
/// new most reviews.
pub fn more_rounds(store: &Store, task: &Task, extra: u32) -> Result<u32> {
    if !is_on(task) {
        bail!("this task is not a research pair");
    }
    if task.status == TaskStatus::Running {
        bail!("the task is running; wait for it to finish, or stop it first");
    }
    let Some(mut pair) = pair_of(store, task.id)? else {
        bail!("this pair has not started yet; it goes by the task's settings when it does");
    };
    if pair.finished.is_none() {
        bail!("the rounds are still going; change Most rounds instead");
    }
    let turns = turns(store, task)?;
    let reviews = turns.iter().filter(|t| t.who == Who::B).count() as u32;
    if reviews >= MOST_ROUNDS {
        bail!("this pair already had {reviews} reviews, the most one task may have");
    }
    let most = (reviews + extra.clamp(1, 10)).min(MOST_ROUNDS);
    let mut own = style_of(store, task.id)?;
    own.max_rounds = Some(most);
    set_style(store, task.id, &own)?;
    pair.finished = None;
    pair.more_from = turns.len();
    set_pair(store, task.id, &pair)?;
    let s = effective(store, task.id)?;
    let more = most - reviews;
    store.add_note(
        task.id,
        "forge",
        "message",
        &format!(
            "Research pair: {more} more round{} asked for. They go on until both rate it at least {}% complete, for at most {most} reviews in all, then the final answer is written again.",
            if more == 1 { "" } else { "s" },
            s.threshold,
        ),
    )?;
    Ok(most)
}

/// The model for the finishing run: the one Settings name, else the drafter.
pub fn finish_model(store: &Store, task: &Task) -> Option<String> {
    if !is_on(task) {
        return None;
    }
    let pair = pair_of(store, task.id).ok()??;
    pair.finished.as_ref()?;
    load(store).ok()?.finish_model.or(Some(pair.drafter))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(who: Who, round: u32, pct: u32, status: TaskStatus) -> Turn {
        Turn {
            who,
            round,
            task_id: i64::from(round) * 2 + i64::from(who == Who::B),
            status,
            model: None,
            percent: Some(pct),
            output: String::new(),
            minutes: 5.0,
            used: None,
            error: None,
        }
    }
    use TaskStatus::Done;

    #[test]
    fn percent_is_read_from_the_complete_line() {
        assert_eq!(
            percent("Good draft.\nComplete: 72% - sources thin"),
            Some(72)
        );
        assert_eq!(
            percent("Complete: 60%\nmore\n**Complete:** 90 % (ready)"),
            Some(90)
        );
        assert_eq!(percent("Up 40% this year"), None);
        assert_eq!(percent("Complete: 140%"), None);
    }

    #[test]
    fn the_rounds_go_draft_review_revise_until_both_agree() {
        let s = Settings::default();
        assert_eq!(decide(&[], &s), Next::Turn(Who::A, 1));
        let mut t = vec![turn(Who::A, 1, 70, Done)];
        assert_eq!(decide(&t, &s), Next::Turn(Who::B, 1));
        t.push(turn(Who::B, 1, 60, Done));
        assert_eq!(decide(&t, &s), Next::Turn(Who::A, 2));
        t.push(turn(Who::A, 2, 90, TaskStatus::Running));
        assert_eq!(decide(&t, &s), Next::Wait);
        t.last_mut().unwrap().status = Done;
        assert_eq!(decide(&t, &s), Next::Turn(Who::B, 2));
        // The reviewer still says 80: another revision.
        t.push(turn(Who::B, 2, 80, Done));
        assert_eq!(decide(&t, &s), Next::Turn(Who::A, 3));
        t.push(turn(Who::A, 3, 92, Done));
        t.push(turn(Who::B, 3, 88, Done));
        assert!(matches!(decide(&t, &s), Next::Finish(w) if w.contains("both")));
    }

    #[test]
    fn it_stops_at_the_cap_without_gain_or_on_a_failed_turn() {
        let s = Settings {
            max_rounds: 2,
            ..Default::default()
        };
        let t = vec![
            turn(Who::A, 1, 50, Done),
            turn(Who::B, 1, 50, Done),
            turn(Who::A, 2, 60, Done),
            turn(Who::B, 2, 55, Done),
        ];
        assert!(matches!(decide(&t, &s), Next::Finish(w) if w.contains("cap")));
        let s = Settings::default();
        let t = vec![
            turn(Who::A, 1, 50, Done),
            turn(Who::B, 1, 70, Done),
            turn(Who::A, 2, 60, Done),
            turn(Who::B, 2, 65, Done),
            turn(Who::A, 3, 60, Done),
            turn(Who::B, 3, 70, Done),
        ];
        assert!(matches!(decide(&t, &s), Next::Finish(w) if w.contains("without")));
        // A turn that failed with nothing written gets one more try, then
        // the rounds stop.
        let mut t = vec![turn(Who::A, 1, 0, TaskStatus::Failed)];
        assert_eq!(decide(&t, &s), Next::Turn(Who::A, 1));
        t.push(turn(Who::A, 1, 0, TaskStatus::Failed));
        assert!(
            matches!(decide(&t, &s), Next::Finish(w) if w.contains("did not finish in two tries"))
        );
        // A turn that ran out of turns but wrote up what it had goes on
        // to review.
        let mut cut = turn(Who::A, 1, 40, TaskStatus::Failed);
        cut.output = "A partial draft.\nComplete: 40%".into();
        assert_eq!(decide(&[cut], &s), Next::Turn(Who::B, 1));
        let s = Settings {
            max_minutes: 9,
            ..Default::default()
        };
        let t = vec![
            turn(Who::A, 1, 50, Done),
            turn(Who::B, 1, 50, Done),
            turn(Who::A, 2, 50, Done),
        ];
        assert!(matches!(decide(&t, &s), Next::Finish(w) if w.contains("budget")));
    }

    #[test]
    fn more_rounds_count_the_budget_and_no_gain_from_where_they_start() {
        // Four reviews with no gain stopped it; asked for two more at a
        // cap of 6, it goes on, and stops at 6 reviews.
        let s = Settings {
            max_rounds: 6,
            max_minutes: 40,
            ..Default::default()
        };
        let mut t = vec![
            turn(Who::A, 1, 70, Done),
            turn(Who::B, 1, 70, Done),
            turn(Who::A, 2, 72, Done),
            turn(Who::B, 2, 68, Done),
            turn(Who::A, 3, 74, Done),
            turn(Who::B, 3, 69, Done),
        ];
        assert!(matches!(decide(&t, &s), Next::Finish(w) if w.contains("two rounds")));
        assert_eq!(decide_from(&t, &s, 6), Next::Turn(Who::A, 4));
        t.push(turn(Who::A, 4, 80, Done));
        t.push(turn(Who::B, 4, 75, Done));
        t.push(turn(Who::A, 5, 82, Done));
        t.push(turn(Who::B, 5, 70, Done));
        // 60 minutes in all, 20 since: within the budget; 5 reviews of 6.
        assert_eq!(decide_from(&t, &s, 6), Next::Turn(Who::A, 6));
        t.push(turn(Who::A, 6, 84, Done));
        t.push(turn(Who::B, 6, 80, Done));
        assert!(matches!(decide_from(&t, &s, 6), Next::Finish(w) if w.contains("cap of 6")));
    }

    #[test]
    fn a_tasks_own_agree_at_and_most_rounds_win_and_go_more_rounds_reopens_it() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Q".into(),
                ..Default::default()
            })
            .unwrap();
        store.set_task_minds(t.id, ON).unwrap();
        set_style(
            &store,
            t.id,
            &Style {
                threshold: Some(92),
                max_rounds: Some(99),
                ..Default::default()
            },
        )
        .unwrap();
        let e = effective(&store, t.id).unwrap();
        assert_eq!(
            (e.threshold, e.max_rounds, e.max_minutes),
            (92, MOST_ROUNDS, 90)
        );
        let t = store.get_task(t.id).unwrap().unwrap();
        let a1 = start(&store, &t, "m1", "m2", "why").unwrap();
        assert_eq!(
            used_of(&store, a1.id).unwrap().map(|u| u.threshold),
            Some(92)
        );
        assert!(more_rounds(&store, &t, 2).is_err(), "still going");
        let mut p = pair_of(&store, t.id).unwrap().unwrap();
        p.finished = Some("cap".into());
        set_pair(&store, t.id, &p).unwrap();
        // One turn and no reviews: two more makes the cap 2.
        assert_eq!(more_rounds(&store, &t, 2).unwrap(), 2);
        let p = pair_of(&store, t.id).unwrap().unwrap();
        assert_eq!((p.finished, p.more_from), (None, 1));
        assert_eq!(effective(&store, t.id).unwrap().max_rounds, 2);
    }

    #[test]
    fn picked_models_start_the_pair_and_can_change_its_next_turns() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Q".into(),
                ..Default::default()
            })
            .unwrap();
        store.set_task_minds(t.id, ON).unwrap();
        let t = store.get_task(t.id).unwrap().unwrap();
        // Nothing picked: Forge's two.
        assert_eq!(
            starting_models(&store, t.id, "best", "partner").unwrap(),
            ("best".into(), "partner".into(), false)
        );
        let only_reviewer = Picks {
            drafter: Some("  ".into()),
            reviewer: Some("rev".into()),
        };
        set_picks(&store, &t, &only_reviewer).unwrap();
        assert_eq!(
            starting_models(&store, t.id, "best", "partner").unwrap(),
            ("best".into(), "rev".into(), true)
        );
        start(&store, &t, "best", "rev", "why").unwrap();
        // Once started: a new drafter, the reviewer kept.
        set_picks(
            &store,
            &t,
            &Picks {
                drafter: Some("d2".into()),
                reviewer: None,
            },
        )
        .unwrap();
        let p = pair_of(&store, t.id).unwrap().unwrap();
        assert_eq!((p.drafter.as_str(), p.reviewer.as_str()), ("d2", "rev"));
        let t = store.get_task(t.id).unwrap().unwrap();
        let next = add_turn(&store, &t, &p, Who::A, 2).unwrap();
        assert_eq!(next.model.as_deref(), Some("d2"));
    }

    #[test]
    fn turns_are_child_steps_that_carry_the_draft_and_review() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Compare SQLite and DuckDB".into(),
                spec: "For a small app.".into(),
                ..Default::default()
            })
            .unwrap();
        store.set_task_minds(t.id, ON).unwrap();
        let t = store.get_task(t.id).unwrap().unwrap();
        let a1 = start(&store, &t, "qwen3:32b", "gemma3:27b", "far apart").unwrap();
        assert_eq!(a1.minds, ROUND);
        assert_eq!(a1.title, "[pair A1] Compare SQLite and DuckDB");
        assert_eq!(a1.model.as_deref(), Some("qwen3:32b"));
        assert!(a1.spec.contains("Complete: NN%"));
        assert_eq!(strip_mark(&a1.title), "Compare SQLite and DuckDB");
        let t = store.get_task(t.id).unwrap().unwrap();
        assert_eq!(t.wait_for, vec![a1.id]);
        // A1 answers; B1 gets the draft.
        let run = store.start_run(a1.id, "local", "qwen3:32b", None).unwrap();
        store
            .finish_run(
                run,
                crate::store::RunStatus::Succeeded,
                "SQLite is simpler.\nComplete: 70% ok",
                None,
                None,
            )
            .unwrap();
        store.set_task_status(a1.id, Done).unwrap();
        let ts = turns(&store, &t).unwrap();
        assert_eq!(ts[0].percent, Some(70));
        assert_eq!(decide(&ts, &load(&store).unwrap()), Next::Turn(Who::B, 1));
        let pair = pair_of(&store, t.id).unwrap().unwrap();
        let b1 = add_turn(&store, &t, &pair, Who::B, 1).unwrap();
        assert_eq!(b1.model.as_deref(), Some("gemma3:27b"));
        assert!(b1.spec.contains("SQLite is simpler."));
        assert!(b1.spec.contains("reviewer"));
        let t = store.get_task(t.id).unwrap().unwrap();
        assert_eq!(t.wait_for, vec![a1.id, b1.id]);
        assert!(!allowed(&b1));
        assert!(is_turn(&b1) && !is_turn(&t));
        assert_eq!(turn_of(&b1), Some((Who::B, 1)));
        assert_eq!(label(Who::A, 1), "Draft");
        assert_eq!(label(Who::A, 3), "Revision 2");
        assert_eq!(label(Who::B, 2), "Review 2");
    }

    #[test]
    fn the_finish_is_handed_every_turn_or_told_there_is_no_draft() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Is X a good investment?".into(),
                ..Default::default()
            })
            .unwrap();
        store.set_task_minds(t.id, ON).unwrap();
        let t = store.get_task(t.id).unwrap().unwrap();
        let a1 = start(&store, &t, "big:40b", "other:31b", "why").unwrap();
        let fail = |id: i64, output: &str| {
            let run = store.start_run(id, "local", "big:40b", None).unwrap();
            store
                .finish_run(
                    run,
                    crate::store::RunStatus::Failed,
                    output,
                    Some("stopped after 40 model turns"),
                    None,
                )
                .unwrap();
            store.set_task_status(id, TaskStatus::Failed).unwrap();
        };
        fail(a1.id, "");
        // Nothing written: the finish is told so, not left to search.
        let m = crate::roles::earlier_results(&store, &t).unwrap();
        assert_eq!(m.len(), 1);
        assert!(m[0].1.contains("Answer the task yourself"), "{m:?}");
        assert!(FINISH.contains("do not look for them"));
        // The second try is told to keep it short.
        let ts = turns(&store, &t).unwrap();
        assert_eq!(ts[0].error.as_deref(), Some("stopped after 40 model turns"));
        assert_eq!(decide(&ts, &load(&store).unwrap()), Next::Turn(Who::A, 1));
        let pair = pair_of(&store, t.id).unwrap().unwrap();
        let again = add_turn(&store, &t, &pair, Who::A, 1).unwrap();
        assert!(again.spec.contains("keep it short"), "{}", again.spec);
        fail(again.id, "X looks fair value.\nComplete: 45%");
        let m = crate::roles::earlier_results(&store, &t).unwrap();
        assert_eq!(m.len(), 1);
        assert!(
            m[0].0.starts_with("Draft (drafter, big:40b, cut short"),
            "{m:?}"
        );
        assert!(m[0].1.contains("fair value"));
        // The reviewer gets the cut-short draft.
        let ts = turns(&store, &t).unwrap();
        assert_eq!(decide(&ts, &load(&store).unwrap()), Next::Turn(Who::B, 1));
        let b1 = add_turn(&store, &t, &pair, Who::B, 1).unwrap();
        assert!(b1.spec.contains("fair value"));
    }

    #[test]
    fn creativity_and_toughness_change_the_asks_and_the_drafter_temperature() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Next OCR change".into(),
                ..Default::default()
            })
            .unwrap();
        store.set_task_minds(t.id, ON).unwrap();
        let t = store.get_task(t.id).unwrap().unwrap();
        // Settings say bold and harsh; this task turns the reviewer down.
        save(
            &store,
            &Settings {
                creativity: 4,
                toughness: 5,
                ..Default::default()
            },
        )
        .unwrap();
        set_style(
            &store,
            t.id,
            &Style {
                toughness: Some(2),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(effective_style(&store, t.id).unwrap(), (4, 2));
        let a1 = start(&store, &t, "a", "b", "why").unwrap();
        assert!(a1.spec.contains("be bold"), "{}", a1.spec);
        assert_eq!(turn_temperature(&store, &a1), Some(0.9));
        let pair = pair_of(&store, t.id).unwrap().unwrap();
        let b1 = add_turn(&store, &t, &pair, Who::B, 1).unwrap();
        assert!(b1.spec.contains("be fair"), "{}", b1.spec);
        assert_eq!(turn_temperature(&store, &b1), None);
        // At 3 the model's own tuning stands and nothing is added.
        set_style(
            &store,
            t.id,
            &Style {
                creativity: Some(3),
                toughness: Some(3),
                ..Default::default()
            },
        )
        .unwrap();
        let a2 = add_turn(&store, &t, &pair, Who::A, 2).unwrap();
        assert!(!a2.spec.contains("Style:"));
        assert_eq!(turn_temperature(&store, &a2), None);
        assert_eq!(turn_temperature(&store, &t), None);
    }
}
