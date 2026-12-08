//! Research pair sub-questions: when the answer hinges on something the
//! two must agree on first (how to judge "best", what a key term means,
//! which years or places count), either model may raise it with a
//! "Sub-question:" line and a "Why first:" line. Forge checks it against
//! the rules below, then the drafter and reviewer settle it in a short
//! side debate of its own (its own small round cap, not counted toward
//! Most rounds), and the main debate goes on with their agreed answer.
//!
//! What counts as a sub-question is decided twice: the models are told
//! the rules (`SPLIT`), and Forge turns down one that breaks them
//! (`check`): too late (after round 2), too many (two per pair), no reason
//! given, a fact to look up, the main question again, or one already
//! settled. A turned-down one shows in the debate with the reason.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::pair::{self, Next, Pair, Settings, Turn, Who};
use crate::store::{Store, Task, TaskStatus};

/// Sub-questions are raised in the first rounds or not at all: criteria
/// and scope come early; later doubts are for the main debate.
pub const SPLIT_BY_ROUND: u32 = 2;
/// The most sub-questions one pair settles.
pub const MOST_SUBS: usize = 2;
/// The most reviews Settings allow for one side debate.
pub const MOST_SUB_ROUNDS: u32 = 4;
/// The most minutes of model time one side debate gets.
const SUB_MINUTES: u32 = 30;

fn subs_key(id: i64) -> String {
    format!("research_pair_subs:{id}")
}

/// One sub-question raised in a pair: split off and settled, or turned
/// down with the reason.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sub {
    /// 1, 2…; 0 for one that was turned down.
    pub n: u32,
    pub question: String,
    pub why_first: String,
    /// The turn that raised it, in words ("Review 1").
    pub raised_by: String,
    /// That turn's step.
    pub raised_turn: i64,
    /// Why it was not split off, when it was not.
    pub skipped: Option<String>,
    /// Set when the side debate ended: why, in words.
    pub finished: Option<String>,
    /// Both reached Agree at.
    pub agreed: bool,
    /// The answer the main debate goes on with.
    pub answer: Option<String>,
    /// The last (drafter %, reviewer %) of the side debate.
    pub percents: Option<(u32, u32)>,
}

impl Sub {
    pub fn open(&self) -> bool {
        self.skipped.is_none() && self.finished.is_none()
    }
}

pub fn subs_of(store: &Store, task_id: i64) -> Result<Vec<Sub>> {
    Ok(store
        .get_setting(&subs_key(task_id))?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

fn set_subs(store: &Store, task_id: i64, subs: &[Sub]) -> Result<()> {
    store.set_setting(&subs_key(task_id), &json!(subs))
}

/// The title of one side-debate turn: "[pair S1A1] title".
fn title(n: u32, who: Who, round: u32, title: &str) -> String {
    let w = if who == Who::A { "A" } else { "B" };
    format!("[pair S{n}{w}{round}] {}", title.trim())
}

/// The side-debate turn a title names: (sub-question, who, round).
pub fn parse_title(t: &str) -> Option<(u32, Who, u32)> {
    let rest = t.strip_prefix("[pair S")?;
    let (tag, _) = rest.split_once("] ")?;
    let at = tag.find(['A', 'B'])?;
    let n = tag[..at].parse().ok()?;
    let who = if &tag[at..=at] == "A" { Who::A } else { Who::B };
    Some((n, who, tag[at + 1..].parse().ok()?))
}

/// The side-debate turn a child step is, if it is one.
pub fn sub_of(task: &Task) -> Option<(u32, Who, u32)> {
    if pair::is_turn(task) {
        parse_title(&task.title)
    } else {
        None
    }
}

/// A side-debate turn in words: "Sub-question 1 · Answer", "… · Review 1".
pub fn label(n: u32, who: Who, round: u32) -> String {
    let what = match who {
        Who::A if round <= 1 => "Answer".to_string(),
        Who::A => format!("Revision {}", round - 1),
        Who::B => format!("Review {round}"),
    };
    format!("Sub-question {n} · {what}")
}

/// One side debate's turns, in order.
pub fn sub_turns(store: &Store, parent: &Task, n: u32) -> Result<Vec<Turn>> {
    pair::turns_where(store, parent, |t| {
        parse_title(t)
            .filter(|(m, _, _)| *m == n)
            .map(|(_, w, r)| (w, r))
    })
}

/// The "Sub-question:" and "Why first:" lines of a turn, if it raised one.
pub fn raised(text: &str) -> Option<(String, String)> {
    let text = crate::variety::strip_thinking(text);
    let value = |names: &[&str]| {
        text.lines().find_map(|l| {
            let t = l.trim().trim_start_matches(['*', '-', '#', '>', ' ']);
            let lower = t.to_ascii_lowercase();
            names.iter().find_map(|n| {
                lower.starts_with(n).then(|| {
                    t[n.len()..]
                        .trim_start_matches(['*', ':', ' '])
                        .trim_end_matches(['*', ' '])
                        .trim()
                        .to_string()
                })
            })
        })
    };
    let q = value(&[
        "sub-question:",
        "subquestion:",
        "sub question:",
        "**sub-question:**",
    ])?;
    let lower = q.to_ascii_lowercase();
    if q.is_empty() || lower.starts_with("none") || lower.starts_with("n/a") || lower == "no" {
        return None;
    }
    let why = value(&["why first:", "**why first:**"]).unwrap_or_default();
    Some((q, why))
}

/// The plain words of a question, for telling two apart.
fn words(s: &str) -> std::collections::BTreeSet<String> {
    const SMALL: &[&str] = &[
        "the", "a", "an", "of", "to", "in", "and", "or", "is", "are", "what", "which", "how", "we",
        "do", "for", "it", "be", "by", "on", "should", "this", "that", "with", "as", "most",
        "best",
    ];
    s.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.len() > 1 && !SMALL.contains(&w.as_str()))
        .collect()
}

/// How much two questions share, 0 to 1: the words both use, over the
/// words either uses. A question that adds a word of its own ("judge",
/// "measure") is not the same question.
fn overlap(a: &str, b: &str) -> f64 {
    let (a, b) = (words(a), words(b));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    a.intersection(&b).count() as f64 / a.union(&b).count() as f64
}

/// Questions that are a fact to look up, not something to agree on.
const LOOK_UP: &[&str] = &[
    "when did",
    "when was",
    "how many",
    "how much",
    "who is",
    "who was",
    "what year",
    "what is the population",
    "what is the price",
    "where is",
];

/// Why Forge turns this sub-question down, if it does. `round` is the
/// round of the turn that raised it.
fn check(
    q: &str,
    why: &str,
    round: u32,
    task: &Task,
    settled: &[&Sub],
    s: &Settings,
    main_next: &Next,
) -> Option<String> {
    if !s.subquestions {
        return Some("sub-questions are off for this pair".into());
    }
    if let Next::Finish(_) = main_next {
        return Some("the main debate was already over".into());
    }
    if round > SPLIT_BY_ROUND {
        return Some(format!(
            "it came up in round {round}; sub-questions are settled in the first {SPLIT_BY_ROUND} rounds, later doubts stay in the main debate"
        ));
    }
    if settled.len() >= MOST_SUBS {
        return Some(format!(
            "this pair already split off {MOST_SUBS} sub-questions, the most one pair gets"
        ));
    }
    let len = q.chars().count();
    if !(12..=300).contains(&len) {
        return Some("it was too short or too long to be one clear question".into());
    }
    if why.chars().count() < 10 {
        return Some("it gave no \"Why first\" reason: how the main answer depends on it".into());
    }
    let lower = q.to_ascii_lowercase();
    if LOOK_UP.iter().any(|w| lower.starts_with(w)) {
        return Some(
            "it is a fact to look up, not something the two must agree on; the drafter looks it up"
                .into(),
        );
    }
    if overlap(q, &task.title) >= 0.8 {
        return Some("it is the main question again".into());
    }
    if let Some(earlier) = settled.iter().find(|x| overlap(q, &x.question) >= 0.6) {
        return Some(format!(
            "it is much the same as sub-question {}, already settled",
            earlier.n
        ));
    }
    None
}

/// What the models are told about splitting off a sub-question: for a
/// turn in the first rounds of a pair that may still split one off.
pub const SPLIT: &str = "\n\nSplitting off a sub-question: some tasks hinge on something you two must \
agree on before the answer can be judged: how to measure or rank (for example what makes a country \
\"best\"), what a key term means here, or the scope (which years, places or cases count). If you see \
one, and the answer would change depending on how it is settled, add these two lines just before \
your Complete line:\nSub-question: <one short question>\nWhy first: <how the main answer depends on \
it>\nForge then has you both settle it in a short side debate, and this debate goes on with the \
agreed answer. Do not split off a fact you can look up, a part of the answer, or the task itself \
reworded. Most tasks need none: raise at most one, and only when it matters.";

/// The splitting rules for a main turn in `round`, or nothing when this
/// pair may not split off any more.
pub fn split_words(store: &Store, task_id: i64, s: &Settings, round: u32) -> Result<&'static str> {
    if !s.subquestions || round > SPLIT_BY_ROUND {
        return Ok("");
    }
    let n = subs_of(store, task_id)?
        .iter()
        .filter(|x| x.skipped.is_none())
        .count();
    Ok(if n < MOST_SUBS { SPLIT } else { "" })
}

/// What the main turns are told about the sub-questions settled so far.
pub fn settled_text(store: &Store, task_id: i64) -> Result<String> {
    let mut out = String::new();
    for x in subs_of(store, task_id)? {
        let Some(answer) = x.answer.as_deref().filter(|_| x.finished.is_some()) else {
            continue;
        };
        let how = if x.agreed {
            "both of you agreed on this answer"
        } else {
            "you did not fully agree; treat this answer as provisional and note where it matters"
        };
        out.push_str(&format!(
            "\n\n--- Settled first, sub-question {}: {} ({how}) ---\n{}\n--- Follow this settled answer; \
             where the draft predates it, bring the draft in line ---",
            x.n,
            x.question,
            crate::tools::truncate_middle(answer.trim(), 4000)
        ));
    }
    Ok(out)
}

/// For the finishing run: each settled sub-question and its answer.
pub fn finish_material(store: &Store, task_id: i64) -> Result<Vec<(String, String)>> {
    Ok(subs_of(store, task_id)?
        .into_iter()
        .filter_map(|x| {
            let answer = x.answer.filter(|_| x.finished.is_some())?;
            Some((
                format!(
                    "Sub-question {}, settled first: {} ({})",
                    x.n,
                    x.question,
                    if x.agreed {
                        "agreed"
                    } else {
                        "not fully agreed"
                    }
                ),
                crate::tools::truncate_middle(answer.trim(), 6000),
            ))
        })
        .collect())
}

const SUB_DRAFT: &str = "You are the drafter in a research pair. Before the main question is answered, \
you and the reviewer settle one sub-question the answer depends on. Answer only the sub-question: give a \
clear, usable answer the main debate can follow (for a question of how to judge something: the criteria, \
how to weigh them, and why), with sources where they help. Keep it short, at most about 400 words. Do \
not answer the main task. End with one line: \"Complete: NN%\" and a short reason, where NN is how sound \
and ready to use you think this answer is.";

const SUB_REVIEW: &str = "You are the reviewer in a research pair. Before the main question is answered, \
you two settle one sub-question it depends on. Below is the drafter's proposed answer to it. Check it: \
is it sound, fair and workable for the main task, and is anything important missing or slanted? Give a \
short numbered list of points, most important first. Do not answer the main task. End with one line: \
\"Complete: NN%\" and a short reason, where NN is how ready this answer is to be agreed and used.";

const SUB_REVISE: &str = "You are the drafter in a research pair, settling a sub-question with the \
reviewer before the main debate goes on. Below is your proposed answer and the reviewer's points. First \
answer each point on its own line: \"N. fixed: what you changed\" or \"N. disagree: why\". Then give the \
whole revised answer to the sub-question (not just the changes), at most about 400 words. Do not answer \
the main task. End with one line: \"Complete: NN%\" and a short reason.";

/// The ask of one side-debate turn.
fn sub_spec(parent: &Task, sub: &Sub, who: Who, round: u32, turns: &[Turn]) -> String {
    let cut = |s: &str| crate::tools::truncate_middle(s.trim(), 8000);
    let context = format!(
        "The main task, for context only (do not answer it here):\n{}\n{}\n\nThe sub-question to settle \
         first (raised in {}):\n{}\nWhy it comes first: {}",
        parent.title.trim(),
        crate::tools::truncate_middle(parent.spec.trim(), 3000),
        sub.raised_by.to_lowercase(),
        sub.question,
        if sub.why_first.is_empty() {
            "(not given)"
        } else {
            &sub.why_first
        }
    );
    let answer = turns
        .iter()
        .rev()
        .find(|t| t.who == Who::A && t.has_text() && t.broken.is_none())
        .map_or(String::new(), |t| cut(&t.output));
    let review = turns
        .iter()
        .rev()
        .find(|t| t.who == Who::B && t.has_text())
        .map_or(String::new(), |t| cut(&t.output));
    let again = if turns
        .iter()
        .any(|t| t.who == who && t.round == round && !t.has_text())
    {
        pair::RETRY
    } else {
        ""
    };
    let ask = match (who, round) {
        (Who::A, 1) => format!("{context}\n\n{SUB_DRAFT}"),
        (Who::B, _) => format!(
            "{context}\n\n{SUB_REVIEW}\n\n--- The drafter's proposed answer ---\n{answer}"
        ),
        (Who::A, _) => format!(
            "{context}\n\n{SUB_REVISE}\n\n--- Your proposed answer ---\n{answer}\n\n--- The reviewer's points ---\n{review}"
        ),
    };
    format!("{ask}{again}{}", pair::ALONE)
}

fn add_sub_turn(
    store: &Store,
    parent: &Task,
    pair: &Pair,
    sub: &Sub,
    who: Who,
    round: u32,
    s: &Settings,
) -> Result<Task> {
    let turns = sub_turns(store, parent, sub.n)?;
    let model = if who == Who::A {
        &pair.drafter
    } else {
        &pair.reviewer
    };
    pair::add_child(
        store,
        parent,
        model,
        title(sub.n, who, round, &parent.title),
        sub_spec(parent, sub, who, round, &turns),
        s,
    )
}

/// What the pair does about sub-questions on this pass.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Nothing to do: the main debate carries on.
    Carry,
    /// A side-debate turn is still going.
    Wait,
    /// A side-debate turn was added.
    Added,
}

/// The settings one side debate goes by: the pair's Agree at, its own
/// small round cap and time budget.
fn sub_settings(s: &Settings) -> Settings {
    Settings {
        max_rounds: s.sub_rounds.clamp(1, MOST_SUB_ROUNDS),
        max_minutes: SUB_MINUTES,
        ..s.clone()
    }
}

/// Before the main debate's next turn: go on with an open side debate,
/// settle one that just ended, or split off a sub-question the last main
/// turn raised (or turn it down, with the reason).
pub fn step(
    store: &Store,
    parent: &Task,
    pair: &Pair,
    s: &Settings,
    main: &[Turn],
    main_next: &Next,
) -> Result<Step> {
    let mut subs = subs_of(store, parent.id)?;
    if let Some(i) = subs.iter().position(Sub::open) {
        let turns = sub_turns(store, parent, subs[i].n)?;
        let ss = sub_settings(s);
        return match pair::decide(&turns, &ss) {
            Next::Wait => Ok(Step::Wait),
            Next::Turn(who, round) => {
                add_sub_turn(store, parent, pair, &subs[i], who, round, s)?;
                Ok(Step::Added)
            }
            Next::Finish(why) => {
                settle(store, parent, &mut subs[i], &turns, why)?;
                set_subs(store, parent.id, &subs)?;
                Ok(Step::Carry)
            }
        };
    }
    // The last main turn: did it raise one?
    let Some(last) = main
        .last()
        .filter(|t| t.status == TaskStatus::Done && t.broken.is_none() && !t.redone)
    else {
        return Ok(Step::Carry);
    };
    if subs.iter().any(|x| x.raised_turn == last.task_id) {
        return Ok(Step::Carry);
    }
    let Some((question, why_first)) = raised(&last.output) else {
        return Ok(Step::Carry);
    };
    let raised_by = format!(
        "{} ({})",
        pair::label(last.who, last.round),
        if last.who == Who::A {
            "the drafter"
        } else {
            "the reviewer"
        }
    );
    let settled: Vec<&Sub> = subs.iter().filter(|x| x.skipped.is_none()).collect();
    let n = settled.len() as u32 + 1;
    let mut sub = Sub {
        n,
        question,
        why_first,
        raised_by,
        raised_turn: last.task_id,
        ..Default::default()
    };
    if let Some(no) = check(
        &sub.question,
        &sub.why_first,
        last.round,
        parent,
        &settled,
        s,
        main_next,
    ) {
        if s.subquestions {
            store.add_note(
                parent.id,
                "forge",
                "message",
                &format!(
                    "Research pair: {} suggested settling “{}” first, but it was not split off: {no}.",
                    sub.raised_by, sub.question
                ),
            )?;
        }
        sub.n = 0;
        sub.skipped = Some(no);
        subs.push(sub);
        set_subs(store, parent.id, &subs)?;
        return Ok(Step::Carry);
    }
    store.add_note(
        parent.id,
        "forge",
        "message",
        &format!(
            "Research pair: {} asked to settle a sub-question first: “{}”. The two settle it in a short side \
             debate (at most {} review{}), then the main debate goes on with their answer. It does not count \
             toward Most rounds.",
            sub.raised_by,
            sub.question,
            s.sub_rounds,
            if s.sub_rounds == 1 { "" } else { "s" }
        ),
    )?;
    add_sub_turn(store, parent, pair, &sub, Who::A, 1, s)?;
    subs.push(sub);
    set_subs(store, parent.id, &subs)?;
    Ok(Step::Added)
}

/// A side debate ended: keep its answer and say how it went.
fn settle(store: &Store, parent: &Task, sub: &mut Sub, turns: &[Turn], why: String) -> Result<()> {
    sub.answer = pair::counted(turns)
        .filter(|t| t.who == Who::A && t.has_text() && t.broken.is_none())
        .last()
        .map(|t| crate::variety::strip_thinking(&t.output).trim().to_string());
    sub.agreed = why.starts_with("both rate");
    sub.percents = pair::scores(turns).last().copied();
    let note = match (&sub.answer, sub.agreed) {
        (None, _) => format!(
            "Research pair: sub-question {} (“{}”) could not be settled: {why}. The main debate goes on without it.",
            sub.n, sub.question
        ),
        (Some(_), true) => format!(
            "Research pair: sub-question {} settled, {why}. The main debate goes on with their answer.",
            sub.n
        ),
        (Some(_), false) => format!(
            "Research pair: sub-question {} was not fully agreed ({why}). The main debate goes on with the latest answer, \
             taken as provisional.",
            sub.n
        ),
    };
    sub.finished = Some(why);
    store.add_note(parent.id, "forge", "message", &note)?;
    Ok(())
}

/// The side-debate turn going now or next, for the task list.
pub fn current(store: &Store, parent: &Task) -> Result<Option<(String, Turn)>> {
    let Some(sub) = subs_of(store, parent.id)?.into_iter().find(Sub::open) else {
        return Ok(None);
    };
    Ok(sub_turns(store, parent, sub.n)?
        .pop()
        .map(|t| (label(sub.n, t.who, t.round), t)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewTask;

    #[test]
    fn titles_round_trip_and_stay_apart_from_main_turns() {
        let t = title(2, Who::B, 1, "Best country");
        assert_eq!(t, "[pair S2B1] Best country");
        assert_eq!(parse_title(&t), Some((2, Who::B, 1)));
        assert_eq!(parse_title("[pair A1] Best country"), None);
        assert_eq!(pair::strip_mark(&t), "Best country");
        assert_eq!(label(1, Who::A, 1), "Sub-question 1 · Answer");
        assert_eq!(label(1, Who::A, 2), "Sub-question 1 · Revision 1");
    }

    #[test]
    fn a_raised_sub_question_is_read_from_its_lines() {
        let text = "Draft...\n\n**Sub-question:** How do we decide what makes a country the best to live in?\n\
                    Why first: the ranking flips depending on whether cost or safety weighs most.\nComplete: 60%";
        let (q, why) = raised(text).unwrap();
        assert_eq!(
            q,
            "How do we decide what makes a country the best to live in?"
        );
        assert!(why.starts_with("the ranking flips"));
        assert_eq!(raised("Sub-question: none\nComplete: 90%"), None);
        assert_eq!(raised("No split here.\nComplete: 90%"), None);
    }

    fn task(title: &str) -> Task {
        let store = Store::open_in_memory().unwrap();
        store
            .add_task(&NewTask {
                project: "p".into(),
                title: title.into(),
                ..Default::default()
            })
            .unwrap()
    }

    #[test]
    fn forge_turns_down_what_is_not_a_sub_question() {
        let t = task("Which is the best country to live in?");
        let s = Settings::default();
        let go = Next::Turn(Who::B, 1);
        let why = "the answer changes with the criteria";
        let q = "How should we judge which country is best to live in?";
        assert_eq!(check(q, why, 1, &t, &[], &s, &go), None);
        // Off, late, no reason, a fact, the main question, a repeat.
        let off = Settings {
            subquestions: false,
            ..Default::default()
        };
        assert!(check(q, why, 1, &t, &[], &off, &go)
            .unwrap()
            .contains("off"));
        assert!(check(q, why, 3, &t, &[], &s, &go)
            .unwrap()
            .contains("round 3"));
        assert!(check(q, "", 1, &t, &[], &s, &go)
            .unwrap()
            .contains("Why first"));
        assert!(
            check("How many people live in Norway?", why, 1, &t, &[], &s, &go)
                .unwrap()
                .contains("look up")
        );
        assert!(check(
            "Which country is the best to live in?",
            why,
            1,
            &t,
            &[],
            &s,
            &go
        )
        .unwrap()
        .contains("main question"));
        let earlier = Sub {
            n: 1,
            question: "How should we judge which country is best?".into(),
            ..Default::default()
        };
        assert!(check(q, why, 1, &t, &[&earlier], &s, &go)
            .unwrap()
            .contains("sub-question 1"));
        assert!(check(q, why, 1, &t, &[], &s, &Next::Finish("x".into()))
            .unwrap()
            .contains("over"));
    }

    fn finish(store: &Store, t: &Task, text: &str) {
        let run = store.start_run(t.id, "local", "m", None).unwrap();
        store
            .finish_run(run, crate::store::RunStatus::Succeeded, text, None, None)
            .unwrap();
        store.set_task_status(t.id, TaskStatus::Done).unwrap();
    }

    #[test]
    fn a_sub_question_is_settled_in_a_side_debate_then_fed_back() {
        let store = Store::open_in_memory().unwrap();
        let parent = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Which is the best country to live in?".into(),
                kind: Some("research".into()),
                ..Default::default()
            })
            .unwrap();
        store.set_task_minds(parent.id, pair::ON).unwrap();
        let parent = store.get_task(parent.id).unwrap().unwrap();
        let s = Settings::default();
        let a1 = pair::start(&store, &parent, "d", "r", "why").unwrap();
        assert!(
            a1.spec.contains("Sub-question:"),
            "round 1 is told the rules"
        );
        let p = pair::pair_of(&store, parent.id).unwrap().unwrap();
        finish(
            &store,
            &a1,
            "Norway, probably.\nSub-question: How should we judge which country is the best to live in?\n\
             Why first: the ranking flips with the weight given to cost of living.\nComplete: 50%",
        );
        let pass = |store: &Store| {
            let main = pair::turns(store, &parent).unwrap();
            let next = pair::decide(&main, &s);
            step(store, &parent, &p, &s, &main, &next).unwrap()
        };
        assert_eq!(pass(&store), Step::Added);
        let subs = subs_of(&store, parent.id).unwrap();
        assert_eq!(subs.len(), 1);
        assert!(subs[0].raised_by.starts_with("Draft"));
        let turns = sub_turns(&store, &parent, 1).unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(pass(&store), Step::Wait);
        let s1a1 = store.get_task(turns[0].task_id).unwrap().unwrap();
        assert!(s1a1.spec.contains("Do not answer the main task"));
        finish(
            &store,
            &s1a1,
            "Weigh safety, health, income and cost.\nComplete: 90%",
        );
        assert_eq!(pass(&store), Step::Added);
        let s1b1 = sub_turns(&store, &parent, 1).unwrap().pop().unwrap();
        assert_eq!((s1b1.who, s1b1.round), (Who::B, 1));
        let s1b1 = store.get_task(s1b1.task_id).unwrap().unwrap();
        finish(&store, &s1b1, "1. fine\nComplete: 88%");
        // Settled: the main debate carries on, and is told the answer.
        assert_eq!(pass(&store), Step::Carry);
        let subs = subs_of(&store, parent.id).unwrap();
        assert!(subs[0].agreed && subs[0].answer.as_deref().unwrap().contains("safety"));
        // Sub turns are not main turns: no review counted, B1 is next.
        let main = pair::turns(&store, &parent).unwrap();
        assert_eq!(main.len(), 1);
        assert_eq!(pair::decide(&main, &s), Next::Turn(Who::B, 1));
        let b1 = pair::add_turn(&store, &parent, &p, Who::B, 1).unwrap();
        assert!(b1.spec.contains("Settled first, sub-question 1"));
        assert!(pair::finish_material(&store, &parent)
            .unwrap()
            .iter()
            .any(|(k, _)| k.starts_with("Sub-question 1")));
        // The same turn is not looked at again.
        let main = pair::turns(&store, &parent).unwrap();
        let next = pair::decide(&main, &s);
        assert_eq!(
            step(&store, &parent, &p, &s, &main, &next).unwrap(),
            Step::Carry
        );
    }

    #[test]
    fn a_turned_down_sub_question_is_kept_with_its_reason() {
        let store = Store::open_in_memory().unwrap();
        let parent = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Best country?".into(),
                ..Default::default()
            })
            .unwrap();
        store.set_task_minds(parent.id, pair::ON).unwrap();
        let parent = store.get_task(parent.id).unwrap().unwrap();
        let s = Settings::default();
        let a1 = pair::start(&store, &parent, "d", "r", "why").unwrap();
        let p = pair::pair_of(&store, parent.id).unwrap().unwrap();
        finish(
            &store,
            &a1,
            "Draft.\nSub-question: How many people live in Norway today?\nWhy first: needed for per-head numbers.\nComplete: 50%",
        );
        let main = pair::turns(&store, &parent).unwrap();
        let next = pair::decide(&main, &s);
        assert_eq!(
            step(&store, &parent, &p, &s, &main, &next).unwrap(),
            Step::Carry
        );
        let subs = subs_of(&store, parent.id).unwrap();
        assert_eq!(subs[0].n, 0);
        assert!(subs[0].skipped.as_deref().unwrap().contains("look up"));
    }
}
