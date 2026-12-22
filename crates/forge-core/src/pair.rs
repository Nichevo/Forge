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
    /// May the two split off a sub-question they must agree on first (how
    /// to judge "best", what a term means, the scope) into a short side
    /// debate? See `pair_sub.rs`.
    pub subquestions: bool,
    /// The most reviews one side debate gets.
    pub sub_rounds: u32,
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
            subquestions: true,
            sub_rounds: 2,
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
        subquestions: s.subquestions,
        sub_rounds: s.sub_rounds.clamp(1, crate::pair_sub::MOST_SUB_ROUNDS),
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
    /// May this pair split off sub-questions; unset: as Settings.
    pub subquestions: Option<bool>,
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
        subquestions: s.subquestions,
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
        subquestions: own.subquestions.unwrap_or(s.subquestions),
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
    /// Why this turn is no use as it stands, when it finished but is not:
    /// a revision that sent only its list of changes and not the whole
    /// draft, or a review that could not review. Such a turn is tried
    /// once more and does not count as a round.
    pub broken: Option<String>,
    /// A later try of this same turn replaced it.
    pub redone: bool,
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
    if parse_title(t).is_some() || crate::pair_sub::parse_title(t).is_some() {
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
        // The number before the %, which may have a part after the dot.
        let before = lower[..at].trim_end();
        let number = before
            .rfind(|c: char| !c.is_ascii_digit() && c != '.')
            .map_or(before, |i| {
                &before[i + before[i..].chars().next().map_or(1, char::len_utf8)..]
            });
        let p: f64 = number.trim_start_matches('.').parse().ok()?;
        (p <= 100.0).then_some(p.round() as u32)
    })
}

/// The turns so far, in order: the main debate's (sub-questions' side
/// debates are in `pair_sub`).
pub fn turns(store: &Store, parent: &Task) -> Result<Vec<Turn>> {
    turns_where(store, parent, parse_title)
}

/// The turns whose title `pick` reads as a turn, in order, marked.
pub(crate) fn turns_where(
    store: &Store,
    parent: &Task,
    pick: impl Fn(&str) -> Option<(Who, u32)>,
) -> Result<Vec<Turn>> {
    let mut out = Vec::new();
    for c in store.children_of(parent.id)? {
        if c.minds != ROUND {
            continue;
        }
        let Some((who, round)) = pick(&c.title) else {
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
            broken: None,
            redone: false,
        });
    }
    out.sort_by_key(|t| t.task_id);
    mark(&mut out);
    Ok(out)
}

/// The words of a draft without its answers to the review points
/// ("3. fixed: ...") and its "Complete: NN%" line: how much draft there is.
fn draft_body(text: &str) -> usize {
    crate::variety::strip_thinking(text)
        .lines()
        .filter(|l| {
            let t = l.trim().trim_start_matches(['*', '-', '#', ' ']);
            let lower = t.to_ascii_lowercase();
            let digits = lower.chars().take_while(char::is_ascii_digit).count();
            let rest = lower[digits..].trim_start_matches(['.', ')', ':', ' ', '*']);
            let point = digits > 0 && (rest.starts_with("fixed") || rest.starts_with("disagree"));
            !point && percent(t).is_none()
        })
        .map(|l| l.trim().chars().count())
        .sum()
}

/// A draft at least this long (in characters) that a revision cut to
/// under two fifths was most likely replaced by a list of changes.
const WHOLE_DRAFT: usize = 1500;

/// Why a finished turn is no use as it stands, if it is not. `prev_draft`
/// is the size of the last whole draft before it.
fn broken_why(t: &Turn, prev_draft: Option<usize>) -> Option<String> {
    if t.status != TaskStatus::Done {
        return None;
    }
    match t.who {
        Who::A => {
            let prev = prev_draft.filter(|n| *n >= WHOLE_DRAFT)?;
            (t.round > 1 && t.has_text() && draft_body(&t.output) * 5 < prev * 2)
                .then(|| "it sent only a list of changes, not the whole revised draft".to_string())
        }
        Who::B => {
            if !t.has_text() {
                return Some("the review came back empty".into());
            }
            let lower = crate::variety::strip_thinking(&t.output).to_ascii_lowercase();
            const MISSING: [&str; 8] = [
                "draft is missing",
                "draft was missing",
                "no draft",
                "draft was not provided",
                "draft is not provided",
                "draft itself is missing",
                "nothing to review",
                "not the research draft",
            ];
            if t.percent.is_none_or(|p| p <= 10) && MISSING.iter().any(|m| lower.contains(m)) {
                return Some("the reviewer said it was not given a draft to review".into());
            }
            t.percent
                .is_none()
                .then(|| "the review gave no \"Complete: NN%\" line".to_string())
        }
    }
}

/// Mark turns that are no use as they stand, and turns a later try
/// replaced.
fn mark(turns: &mut [Turn]) {
    let mut prev_draft = None;
    for t in turns.iter_mut() {
        let why = broken_why(t, prev_draft);
        if t.who == Who::A && t.has_text() && why.is_none() {
            prev_draft = Some(draft_body(&t.output));
        }
        t.broken = why;
    }
    for i in 0..turns.len() {
        let (who, round) = (turns[i].who, turns[i].round);
        turns[i].redone = turns[i + 1..]
            .iter()
            .any(|t| t.who == who && t.round == round);
    }
}

/// The turns that count: each turn's last try.
pub fn counted(turns: &[Turn]) -> impl Iterator<Item = &Turn> {
    turns.iter().filter(|t| !t.redone)
}

/// How many reviews there have been, each review counted once however
/// many tries it took.
pub fn reviews(turns: &[Turn]) -> usize {
    counted(turns).filter(|t| t.who == Who::B).count()
}

/// Each review's (drafter %, reviewer %) at that review: the drafter's
/// from the draft it reviewed.
pub fn scores(turns: &[Turn]) -> Vec<(u32, u32)> {
    let mut a = None;
    let mut out = Vec::new();
    for t in counted(turns) {
        match t.who {
            Who::A => a = t.percent.or(a),
            Who::B => {
                if let (Some(ap), Some(bp)) = (a, t.percent) {
                    out.push((ap, bp));
                }
            }
        }
    }
    out
}

/// Are the two drifting apart: the gap between them wider at the last
/// review than at the one before, by at least 5 points, and at least 15
/// points wide? Gives the gaps so far.
pub fn drifting(turns: &[Turn]) -> Option<Vec<u32>> {
    let gaps: Vec<u32> = scores(turns).iter().map(|(a, b)| a.abs_diff(*b)).collect();
    let n = gaps.len();
    (n >= 2 && gaps[n - 1] >= 15 && (gaps[n - 1] >= gaps[n - 2] + 5 || gaps[n - 1] > gaps[0] + 10))
        .then_some(gaps)
}

fn gap_words(gaps: &[u32]) -> String {
    gaps.iter()
        .map(|g| g.to_string())
        .collect::<Vec<_>>()
        .join(" → ")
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

pub(crate) fn ended(s: TaskStatus) -> bool {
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
/// the time budget, the no-gain stop and the tries of a turn that didn't
/// finish count only the turns after that.
pub fn decide_from(turns: &[Turn], s: &Settings, from: usize) -> Next {
    let Some(last) = turns.last() else {
        return Next::Turn(Who::A, 1);
    };
    if !ended(last.status) {
        return Next::Wait;
    }
    let since = turns.get(from.min(turns.len())..).unwrap_or_default();
    let tries = since
        .iter()
        .filter(|t| t.who == last.who && t.round == last.round)
        .count();
    // A turn that did not finish: what it wrote up, if anything, still
    // counts; with nothing at all it gets one more try, then the rounds
    // stop.
    if last.status != TaskStatus::Done && !last.has_text() {
        // None since you asked for more rounds: that turn is the one to
        // try again, also when it was cancelled.
        if tries == 0 || (tries < 2 && last.status == TaskStatus::Failed) {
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
    // A turn that finished but is no use (a revision with only its list
    // of changes, a review that could not review): one more try, which
    // does not count as a round.
    if last.broken.is_some() && tries < 2 {
        return Next::Turn(last.who, last.round);
    }
    let minutes: f64 = since.iter().map(|t| t.minutes).sum();
    let all_reviews = reviews(turns);
    let reviews: Vec<&Turn> = counted(since).filter(|t| t.who == Who::B).collect();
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
                .find(|t| t.who == Who::A && !t.redone)
                .and_then(|t| t.percent)
                .unwrap_or(0);
            let bp = last.percent.unwrap_or(0);
            if bp >= s.threshold && ap >= s.threshold {
                return Next::Finish(format!(
                    "both rate it complete enough (reviewer {bp}%, drafter {ap}%, threshold {}%)",
                    s.threshold
                ));
            }
            // When they stop apart and the gap has been growing, say so.
            let apart = drifting(turns).map_or(String::new(), |g| {
                format!(
                    "; they drifted apart (gap {} points), so the final answer lists what they still disagree on",
                    gap_words(&g)
                )
            });
            if all_reviews as u32 >= s.max_rounds {
                return Next::Finish(format!(
                    "it reached the cap of {} reviews (reviewer {bp}%, drafter {ap}%){apart}",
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
                    "two rounds went by without the reviewer's % rising ({}% → {}% → {}%){apart}",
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
you changed\" or \"N. disagree: why\". Then give the whole revised draft (not just the changes): the reviewer sees only what you write \
in this turn, so a list of changes alone leaves it nothing to review. Change no files or settings outside your own notes. End with one line: \"Complete: NN%\" and a short \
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
still disagree on (skip it when there was no review). If the pair settled a sub-question first (how \
to judge or measure, what a term means, the scope), follow their agreed answer and say briefly in the \
answer how it was settled.";

/// What the finishing run is handed: each turn that left words, by name
/// and model, marking any cut short; or, with none, a plain note that
/// there is no draft so the run does not go looking for one.
pub fn finish_material(store: &Store, task: &Task) -> Result<Vec<(String, String)>> {
    let mut out = crate::pair_sub::finish_material(store, task.id)?;
    for t in turns(store, task)? {
        if !t.has_text() || (t.redone && t.broken.is_some()) {
            continue;
        }
        let model = t.model.as_deref().unwrap_or("?");
        let role = if t.who == Who::A {
            "drafter"
        } else {
            "reviewer"
        };
        let cut = if let Some(why) = &t.broken {
            format!(", not used as it stands: {why}")
        } else if t.status == TaskStatus::Done {
            String::new()
        } else {
            ", cut short: it ran out of turns and wrote up what it had".into()
        };
        out.push((
            format!("{} ({role}, {model}{cut})", label(t.who, t.round)),
            crate::tools::truncate_middle(crate::variety::strip_thinking(&t.output).trim(), 12_000),
        ));
    }
    if !out.iter().any(|(k, _)| !k.starts_with("Sub-question")) {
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
    settled: &str,
    split: &str,
) -> String {
    let draft = format!("{DRAFT}{}{split}", creativity_words(creativity));
    let revise = format!("{REVISE}{}{split}", creativity_words(creativity));
    let review = format!("{REVIEW}{}{split}", toughness_words(toughness));
    let task = format!(
        "The task:\n{}\n{}{settled}",
        parent.title.trim(),
        parent.spec.trim()
    );
    let cut = |s: &str| crate::tools::truncate_middle(s.trim(), 12_000);
    // The latest whole draft, and a later revision that sent only its
    // list of changes (kept so its notes are not lost).
    let whole = turns
        .iter()
        .rev()
        .find(|t| t.who == Who::A && t.has_text() && t.broken.is_none());
    let changes_only = turns
        .iter()
        .rev()
        .find(|t| t.who == Who::A && t.has_text())
        .filter(|t| t.broken.is_some() && !t.redone);
    let last_review = turns
        .iter()
        .rev()
        .find(|t| t.who == Who::B && t.has_text() && t.broken.is_none())
        .or_else(|| turns.iter().rev().find(|t| t.who == Who::B && t.has_text()));
    let draft_text = |label: &str| {
        let mut d = whole.map_or(String::new(), |t| cut(&t.output));
        if let Some(c) = changes_only {
            d = format!(
                "{d}\n\n--- {label} (round {}): much shorter than the draft above, so most likely only a list \
                 of changes; take them as made to the draft above ---\n{}",
                c.round,
                cut(&c.output)
            );
        }
        d
    };
    // A try of this same turn that came to nothing: say why, and keep this
    // one on track.
    let tries: Vec<&Turn> = turns
        .iter()
        .filter(|t| t.who == who && t.round == round)
        .collect();
    let again = if tries
        .iter()
        .any(|t| !t.has_text() && t.status != TaskStatus::Done)
    {
        RETRY
    } else if tries.iter().any(|t| t.broken.is_some()) {
        if who == Who::A {
            RETRY_WHOLE
        } else {
            RETRY_REVIEW
        }
    } else {
        ""
    };
    // Drifting apart: tell both plainly, with the numbers.
    let apart = drifting(turns).map(|g| {
        let (ap, bp) = scores(turns).last().copied().unwrap_or_default();
        (gap_words(&g), ap, bp)
    });
    let stalemate = match (&apart, who) {
        (Some((g, ap, bp)), Who::A) => format!(
            "\n\nYou two are drifting apart: you rate the draft {ap}% and the reviewer {bp}% (gap {g} points \
             over the reviews). Marking a point \"fixed\" has not satisfied the reviewer. For each point it \
             raises again, either change the draft properly (show the evidence or source in the draft itself) \
             or answer \"disagree\" with your reason; do not call it fixed again. Rate the draft as a strict \
             reviewer would."
        ),
        (Some((g, ap, bp)), Who::B) => format!(
            "\n\nYou two are drifting apart: the drafter rates it {ap}% and you {bp}% (gap {g} points). Be \
             specific so the gap can close: for each of your earlier points, say whether it is now dealt with \
             (drop it if so) or what exactly is still wrong, and name the few changes that would get the draft \
             to the bar. Do not raise new minor points now."
        ),
        _ => String::new(),
    };
    // The reviewer's own last review, so it checks its points off rather
    // than starting afresh.
    let own_last = (who == Who::B && round > 1)
        .then(|| last_review.filter(|t| t.round < round))
        .flatten()
        .map_or(String::new(), |t| {
            format!(
                "\n\n--- Your last review (round {}): first say for each point whether the draft now deals \
                 with it ---\n{}",
                t.round,
                cut(&t.output)
            )
        });
    let ask = match (who, round) {
        (Who::A, 1) => format!("{task}\n\n{draft}"),
        (Who::B, _) => format!(
            "{task}\n\n{review}{stalemate}\n\n--- The drafter's latest draft (round {}) ---\n{}{own_last}",
            whole.map_or(round, |t| t.round),
            draft_text("The drafter's latest notes")
        ),
        (Who::A, _) => format!(
            "{task}\n\n{revise}{stalemate}\n\n--- Your latest draft ---\n{}\n\n--- The reviewer's points (round {}) ---\n{}",
            draft_text("Your last notes"),
            round - 1,
            last_review.map_or(String::new(), |t| cut(&t.output))
        ),
    };
    format!("{ask}{again}{ALONE}")
}

/// Every turn: its reply is the hand-over.
pub(crate) const ALONE: &str = "\n\nOnly the other model reads this turn, and nobody can answer questions during it: \
do not ask the person anything and do not save the answer to a file. Write your whole answer as your reply.";

/// Added to a turn whose last try ran out of turns with nothing written.
pub(crate) const RETRY: &str = "\n\nThe last try at this turn used up all its model turns looking things up and \
wrote nothing. This time keep it short: no more than six searches or page reads, then write. A shorter \
answer that is written beats a thorough one that is not; say what you could not check.";

/// Added to a revision whose last try sent only its list of changes.
const RETRY_WHOLE: &str = "\n\nYour last try at this revision sent only the list of changes, not the \
draft. The reviewer sees only what you write in this turn, so this time give the whole revised draft, \
start to finish, after your answers to the points.";

/// Added to a review whose last try could not review.
const RETRY_REVIEW: &str = "\n\nThe last try at this review could not review (it found no draft, or gave \
no \"Complete: NN%\" line). The drafter's draft is above, with any notes it added after: review that, \
and end with the Complete line.";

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
    let spec = turn_spec(
        parent,
        who,
        round,
        &turns,
        (settings.creativity, settings.toughness),
        &crate::pair_sub::settled_text(store, parent.id)?,
        crate::pair_sub::split_words(store, parent.id, &settings, round)?,
    );
    add_child(
        store,
        parent,
        model,
        title(who, round, &parent.title),
        spec,
        &settings,
    )
}

/// Add one turn (of the main debate or a side debate) as a child step
/// the task waits for.
pub(crate) fn add_child(
    store: &Store,
    parent: &Task,
    model: &str,
    title: String,
    spec: String,
    settings: &Settings,
) -> Result<Task> {
    let child = store.add_task(&NewTask {
        project: parent.project.clone(),
        title,
        spec,
        kind: Some(parent.kind.clone()),
        model: Some(model.to_string()),
        backend: parent.backend.clone(),
        profile: Some("research".into()),
        queued: true,
        epic_id: parent.epic_id,
        sandbox: parent.sandbox.clone(),
        ..Default::default()
    })?;
    store.set_parent(child.id, parent.id)?;
    store.set_task_minds(child.id, ROUND)?;
    store.set_setting(&used_key(child.id), &json!(Used::from(settings)))?;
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
    let reviews = reviews(&turns) as u32;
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
            broken: None,
            redone: false,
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
        assert_eq!(percent("Complete: 87.5% - one gap"), Some(88));
        assert_eq!(percent("Complete: **70**%"), None);
        assert_eq!(percent("Complete – 65%"), Some(65));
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
    fn more_rounds_try_an_unfinished_turn_again() {
        let s = Settings::default();
        let mut t = vec![
            turn(Who::A, 1, 70, Done),
            turn(Who::B, 1, 0, TaskStatus::Failed),
            turn(Who::B, 1, 0, TaskStatus::Failed),
        ];
        assert!(matches!(decide(&t, &s), Next::Finish(_)));
        // Go more rounds: the review gets its two tries afresh.
        assert_eq!(decide_from(&t, &s, 3), Next::Turn(Who::B, 1));
        t.push(turn(Who::B, 1, 0, TaskStatus::Failed));
        assert_eq!(decide_from(&t, &s, 3), Next::Turn(Who::B, 1));
        t.push(turn(Who::B, 1, 0, TaskStatus::Failed));
        assert!(matches!(decide_from(&t, &s, 3), Next::Finish(w) if w.contains("two tries")));
        // One you cancelled, too.
        let t = vec![turn(Who::A, 1, 0, TaskStatus::Cancelled)];
        assert!(matches!(decide(&t, &s), Next::Finish(_)));
        assert_eq!(decide_from(&t, &s, 1), Next::Turn(Who::A, 1));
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
    fn a_turn_that_came_to_nothing_is_tried_again_and_not_counted() {
        let s = Settings {
            max_rounds: 2,
            ..Default::default()
        };
        let mut t = vec![
            turn(Who::A, 1, 60, Done),
            turn(Who::B, 1, 50, Done),
            turn(Who::A, 2, 85, Done),
        ];
        // Revision 1 sent only its changes: asked again.
        t[2].broken = Some("only changes".into());
        assert_eq!(decide(&t, &s), Next::Turn(Who::A, 2));
        // Its second try is the same: the review goes ahead anyway.
        t[2].redone = true;
        let mut again = turn(Who::A, 2, 85, Done);
        again.task_id = 10;
        again.broken = Some("only changes".into());
        t.push(again);
        assert_eq!(decide(&t, &s), Next::Turn(Who::B, 2));
        // The review says the draft is missing: asked again, and the cap
        // of 2 reviews does not stop it.
        let mut b = turn(Who::B, 2, 0, Done);
        b.task_id = 11;
        b.broken = Some("no draft".into());
        t.push(b);
        assert_eq!(decide(&t, &s), Next::Turn(Who::B, 2));
        t.last_mut().unwrap().redone = true;
        let mut b = turn(Who::B, 2, 70, Done);
        b.task_id = 12;
        t.push(b);
        assert_eq!(reviews(&t), 2);
        assert!(matches!(decide(&t, &s), Next::Finish(w) if w.contains("cap of 2 reviews")));
    }

    #[test]
    fn drifting_apart_is_named_and_both_are_told() {
        let s = Settings::default();
        // As seen: drafter 80, 85, 82; reviewer 60, 40, 40.
        let t = vec![
            turn(Who::A, 1, 80, Done),
            turn(Who::B, 1, 60, Done),
            turn(Who::A, 2, 85, Done),
            turn(Who::B, 2, 40, Done),
        ];
        assert_eq!(drifting(&t), Some(vec![20, 45]));
        assert_eq!(decide(&t, &s), Next::Turn(Who::A, 3));
        let parent = Task {
            title: "Q".into(),
            ..turn_task()
        };
        let a3 = turn_spec(&parent, Who::A, 3, &t, (3, 3), "", "");
        assert!(a3.contains("drifting apart") && a3.contains("gap 20 → 45"));
        let mut t = t;
        t[3].output = "1. Polls are unsourced.\nComplete: 40%".into();
        t.push(turn(Who::A, 3, 82, Done));
        let b3 = turn_spec(&parent, Who::B, 3, &t, (3, 3), "", "");
        assert!(b3.contains("Do not raise new minor points"));
        assert!(b3.contains("Your last review (round 2)") && b3.contains("Polls are unsourced"));
        t.push(turn(Who::B, 3, 40, Done));
        let Next::Finish(why) = decide(&t, &s) else {
            panic!()
        };
        assert!(
            why.contains("drifted apart (gap 20 → 45 → 42 points)"),
            "{why}"
        );
        // Coming together is not drifting.
        let t = vec![
            turn(Who::A, 1, 80, Done),
            turn(Who::B, 1, 50, Done),
            turn(Who::A, 2, 85, Done),
            turn(Who::B, 2, 70, Done),
        ];
        assert_eq!(drifting(&t), None);
        assert!(!turn_spec(&parent, Who::A, 3, &t, (3, 3), "", "").contains("drifting"));
    }

    fn turn_task() -> Task {
        let store = Store::open_in_memory().unwrap();
        store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Q".into(),
                ..Default::default()
            })
            .unwrap()
    }

    fn answer(store: &Store, task: &Task, text: &str) {
        let run = store.start_run(task.id, "local", "m", None).unwrap();
        store
            .finish_run(run, crate::store::RunStatus::Succeeded, text, None, None)
            .unwrap();
        store.set_task_status(task.id, Done).unwrap();
    }

    #[test]
    fn a_revision_with_only_its_changes_is_asked_again_and_the_reviewer_gets_the_whole_draft() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "The 2026 election".into(),
                ..Default::default()
            })
            .unwrap();
        store.set_task_minds(t.id, ON).unwrap();
        let t = store.get_task(t.id).unwrap().unwrap();
        let draft = format!(
            "# The 2026 election\n{}\nComplete: 60% thin on polls",
            "The fiscal gap and the polling both matter here. ".repeat(60)
        );
        let a1 = start(&store, &t, "flint:40b", "gemma4:31b", "far apart").unwrap();
        answer(&store, &a1, &draft);
        let p = pair_of(&store, t.id).unwrap().unwrap();
        let b1 = add_turn(&store, &t, &p, Who::B, 1).unwrap();
        answer(
            &store,
            &b1,
            "1. Add the 2026 results.\n2. Cite Ipsos.\nComplete: 55% gaps",
        );
        let a2 = add_turn(&store, &t, &p, Who::A, 2).unwrap();
        assert!(a2.spec.contains("the reviewer sees only what you write"));
        let changes = "1. fixed: removed the 13.3% gap\n2. fixed: streamlined Ipsos polling\n\
                       All five points addressed.\nComplete: 85% - all five reviewer points addressed";
        answer(&store, &a2, changes);
        let ts = turns(&store, &t).unwrap();
        assert!(ts[2].broken.as_deref().unwrap().contains("list of changes"));
        assert!(ts[0].broken.is_none() && ts[1].broken.is_none());
        assert_eq!(decide(&ts, &load(&store).unwrap()), Next::Turn(Who::A, 2));
        let a2b = add_turn(&store, &t, &p, Who::A, 2).unwrap();
        assert!(a2b.spec.contains("sent only the list of changes"));
        // Its latest draft is still the whole first draft, with the notes.
        assert!(a2b.spec.contains("The fiscal gap and the polling"));
        assert!(a2b.spec.contains("streamlined Ipsos"));
        answer(&store, &a2b, changes);
        let ts = turns(&store, &t).unwrap();
        assert!(ts[2].redone && !ts[3].redone && ts[3].broken.is_some());
        assert_eq!(decide(&ts, &load(&store).unwrap()), Next::Turn(Who::B, 2));
        // The reviewer gets the whole draft and the changes made to it.
        let b2 = add_turn(&store, &t, &p, Who::B, 2).unwrap();
        assert!(b2.spec.contains("The fiscal gap and the polling"));
        assert!(b2.spec.contains("streamlined Ipsos"));
        assert!(!b2.spec.contains("could not review"));
        // A review that says there is no draft is tried again.
        answer(
            &store,
            &b2,
            "1. **Critical Failure: The draft is missing.** Only a log of changes.\nComplete: 0% - no draft",
        );
        let ts = turns(&store, &t).unwrap();
        assert!(ts[4]
            .broken
            .as_deref()
            .unwrap()
            .contains("not given a draft"));
        assert_eq!(reviews(&ts), 2);
        assert_eq!(decide(&ts, &load(&store).unwrap()), Next::Turn(Who::B, 2));
        let b2b = add_turn(&store, &t, &p, Who::B, 2).unwrap();
        assert!(b2b.spec.contains("could not review"));
        answer(&store, &b2b, "1. Fine.\nComplete: 90% good");
        let ts = turns(&store, &t).unwrap();
        assert_eq!(reviews(&ts), 2);
        // The finish is not handed the tries that were replaced.
        let m = finish_material(&store, &t).unwrap();
        assert_eq!(m.len(), 4, "{m:?}");
        assert!(m[2].0.contains("not used as it stands"));
    }

    #[test]
    fn a_real_revision_or_review_is_not_marked() {
        let long = format!("{}\nComplete: 70%", "Words of a real draft. ".repeat(100));
        let mut a = turn(Who::A, 2, 80, Done);
        a.output = format!("1. fixed: tightened\n{}", "Shorter but whole. ".repeat(50));
        assert!(broken_why(&a, Some(draft_body(&long))).is_none());
        let mut b = turn(Who::B, 1, 40, Done);
        b.output = "1. There is no draft section on costs.\nComplete: 40% thin".into();
        b.percent = percent(&b.output);
        assert!(broken_why(&b, None).is_none());
        b.output = "1. Weak.".into();
        b.percent = None;
        assert!(broken_why(&b, None).unwrap().contains("Complete"));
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
