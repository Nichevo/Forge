//! The bench's answer for each model it tried: should you use it?
//!
//! Every model with bench rounds of its own gets one plain answer, worked
//! out the same way everywhere (the Bench card, the Inbox, the scout):
//!
//! - **Yes**: ahead of your usual line-up by at least one task in each of
//!   its last two rounds, or by at least two tasks in one round that ran
//!   each task 3 times or more. It comes with the kind of work it did best.
//! - **No**: behind by as much, or its test didn't finish.
//! - **Not sure**: one close round, two rounds that disagree, a bench
//!   version that changed since, or no round of your usual line-up to
//!   compare with. While the bench is On, Forge runs a second round by
//!   itself.
//! - **Keep promoted** / **Undo?**: a promoted model gets a check-up round
//!   each week; behind twice and the answer turns to Undo?.
//!
//! Only rounds on the bench version in use today are compared.

use std::collections::BTreeMap;

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;

use crate::bench::{self, Round};
use crate::lineup::{self, Group};
use crate::store::{ModelRecord, Store};

/// A promoted model's check-up comes round this often.
pub const CHECKUP_DAYS: i64 = 7;
/// A model gets at most one round of its own this often by itself.
const REST_HOURS: i64 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Yes,
    No,
    NotSure,
    KeepPromoted,
    Undo,
}

impl Answer {
    pub fn label(self) -> &'static str {
        match self {
            Answer::Yes => "Yes",
            Answer::No => "No",
            Answer::NotSure => "Not sure",
            Answer::KeepPromoted => "Keep promoted",
            Answer::Undo => "Undo?",
        }
    }
}

/// One model's answer, with what it rests on.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Verdict {
    pub model: String,
    pub answer: Answer,
    /// Why, in a sentence or two.
    pub why: String,
    /// The kind of work it did best at against your line-up: what to
    /// promote it for.
    pub skill: Option<String>,
    /// The model promoted for that kind of work now, which a promotion
    /// would replace.
    pub replaces: Option<String>,
    /// Its rounds on today's bench, newest first: [passed, judged].
    pub rounds: Vec<[usize; 2]>,
    /// Runs of each task in its newest round.
    pub repeats: u32,
    /// The usual line-up's newest round on today's bench: [passed, judged].
    pub usual: Option<[usize; 2]>,
    /// It has rounds, but only on an older bench version.
    pub older_bench: bool,
    pub last_round: Option<DateTime<Utc>>,
    pub group: Group,
    pub promoted_for: Vec<String>,
    /// A scout trial waiting for your Keep or Remove.
    pub trial_undecided: bool,
    /// Forge runs another round of it by itself (a second look or a
    /// check-up) while the bench is On.
    pub another_round: bool,
}

/// How many tasks `r` is ahead of `u` (behind when negative), counted on
/// `u`'s number of judged tasks.
fn lead(r: [usize; 2], u: [usize; 2]) -> f64 {
    if r[1] == 0 || u[1] == 0 {
        return 0.0;
    }
    (r[0] as f64 / r[1] as f64 - u[0] as f64 / u[1] as f64) * u[1] as f64
}

const NEAR: f64 = 0.99;

/// The answer from a model's rounds (newest first) and the usual
/// line-up's newest round, all on the same bench version.
pub fn decide(own: &[[usize; 2]], repeats: u32, usual: Option<[usize; 2]>) -> (Answer, String) {
    let Some(u) = usual else {
        return (
            Answer::NotSure,
            "There is no round of your usual line-up on this bench yet to compare with; the next nightly round gives one.".into(),
        );
    };
    let Some(&first) = own.first() else {
        return (
            Answer::NotSure,
            "No round of its own on this bench yet.".into(),
        );
    };
    let line = |r: [usize; 2]| format!("{} of {}", r[0], r[1]);
    let theirs = format!("against {} for your line-up", line(u));
    let leads: Vec<f64> = own.iter().take(2).map(|r| lead(*r, u)).collect();
    let strong = repeats >= 3;
    if leads.len() == 2 {
        let both = format!("{} and {} passed {theirs}", line(own[0]), line(own[1]));
        if leads.iter().all(|l| *l >= NEAR) {
            return (
                Answer::Yes,
                format!("Ahead in both of its last rounds: {both}."),
            );
        }
        if leads.iter().all(|l| *l <= -NEAR) {
            return (
                Answer::No,
                format!("Behind in both of its last rounds: {both}."),
            );
        }
    }
    if strong && leads[0] >= 2.0 * NEAR {
        return (
            Answer::Yes,
            format!(
                "Clearly ahead: {} passed {theirs}, with each task run {repeats} times.",
                line(first)
            ),
        );
    }
    if strong && leads[0] <= -2.0 * NEAR {
        return (
            Answer::No,
            format!(
                "Clearly behind: {} passed {theirs}, with each task run {repeats} times.",
                line(first)
            ),
        );
    }
    if leads.len() == 2 {
        return (
            Answer::NotSure,
            format!(
                "Its last two rounds don't agree ({} and {} {theirs}).",
                line(own[0]),
                line(own[1])
            ),
        );
    }
    (
        Answer::NotSure,
        format!(
            "{} passed {theirs}: too close to call on one round.",
            line(first)
        ),
    )
}

/// The kind of work a bench task counts for, as the router knows it.
fn skill_of(task_skill: &str) -> String {
    if crate::reputation::SKILLS.contains(&task_skill) {
        task_skill.to_string()
    } else {
        "general".into()
    }
}

/// Where the model did best against the usual line-up: the kind of work
/// and a line on it, when it is ahead somewhere.
fn best_skill(
    own: &[&Round],
    usual: &Round,
    skills: &BTreeMap<String, String>,
) -> Option<(String, String)> {
    let mut mine: BTreeMap<String, bool> = BTreeMap::new();
    for r in own.iter().take(2) {
        for (k, p) in r.task_passes() {
            // Passed in either round counts once; the rounds are close.
            *mine.entry(k).or_default() |= p;
        }
    }
    let theirs = usual.task_passes();
    // kind -> (its passes, line-up's passes, tasks)
    let mut by: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    for (k, p) in &mine {
        let Some(u) = theirs.get(k) else { continue };
        let skill = skill_of(skills.get(k).map_or("general", String::as_str));
        let e = by.entry(skill).or_default();
        e.0 += usize::from(*p);
        e.1 += usize::from(*u);
        e.2 += 1;
    }
    by.into_iter()
        .filter(|(_, (a, b, _))| a > b)
        .max_by_key(|(_, (a, b, n))| ((a - b) * 100 / n.max(&1), *a))
        .map(|(s, (a, b, n))| {
            let line = format!(
                "Best at {}: passed {a} of {n} of those tasks where your line-up passed {b}.",
                crate::reputation::skill_label(&s)
            );
            (s, line)
        })
}

/// Every installed model's answer, for models with bench rounds of their
/// own and for promoted ones.
pub fn all(store: &Store, installed: &[ModelRecord]) -> Result<Vec<Verdict>> {
    let tasks = bench::tasks(store)?;
    let version = bench::version_of(&tasks);
    let skills: BTreeMap<String, String> = tasks
        .iter()
        .map(|t| (t.key.clone(), t.skill.clone()))
        .collect();
    let rounds = bench::rounds(store)?;
    let usual = rounds
        .iter()
        .find(|r| r.is_usual() && r.bench_version == version);
    let l = lineup::load(store)?;
    let scores = store.scorecards(None)?;
    let avoided =
        crate::reputation::avoided(&crate::reputation::load_avoid(store)?, installed, &scores);
    let trial = lineup::on_trial(store)?;
    let scout = crate::scout::load(store)?;
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for m in installed {
        if m.capabilities.iter().any(|c| c == "embedding") || !seen.insert(m.name.clone()) {
            continue;
        }
        let mine: Vec<&Round> = rounds
            .iter()
            .filter(|r| r.counts_for_model() && r.model.as_deref() == Some(&m.name))
            .collect();
        let st = lineup::standing(&l, &m.name, &avoided, &trial);
        let promoted = !st.promoted_for.is_empty();
        if mine.is_empty() && !promoted {
            continue;
        }
        let now: Vec<&Round> = mine
            .iter()
            .copied()
            .filter(|r| r.bench_version == version)
            .collect();
        let trial = scout.trials.iter().find(|t| t.model == m.name);
        let failed = trial.is_some_and(|t| t.state == "failed");
        let own: Vec<[usize; 2]> = now.iter().map(|r| [r.passed(), r.judged()]).collect();
        let repeats = now.first().map_or(1, |r| r.repeats);
        let usual_pair = usual.map(|u| [u.passed(), u.judged()]);
        let older = now.is_empty() && !mine.is_empty();
        let (mut answer, mut why) = if failed {
            (
                Answer::No,
                format!(
                    "Its test didn't finish ({}).",
                    trial.map(|t| t.note.as_str()).unwrap_or("")
                ),
            )
        } else if older {
            (
                Answer::NotSure,
                "Its rounds ran on an older version of the bench, so they don't compare with today's.".into(),
            )
        } else if now.is_empty() {
            (
                Answer::NotSure,
                "No round of its own on this bench yet.".into(),
            )
        } else {
            decide(&own, repeats, usual_pair)
        };
        let best = usual.and_then(|u| best_skill(&now, u, &skills));
        if answer == Answer::Yes {
            if let Some((_, line)) = &best {
                why = format!("{why} {line}");
            }
        }
        if promoted {
            let checkup_due = now
                .first()
                .is_none_or(|r| Utc::now() - r.started_at > Duration::days(CHECKUP_DAYS));
            (answer, why) = match answer {
                Answer::No => (
                    Answer::Undo,
                    format!("It is promoted for {}, but: {why}", skill_list(&st.promoted_for)),
                ),
                Answer::Yes => (Answer::KeepPromoted, format!("Still ahead. {why}")),
                _ if now.is_empty() => (
                    Answer::KeepPromoted,
                    "Not checked on today's bench yet: a check-up round runs while the bench is On.".into(),
                ),
                _ => (
                    Answer::KeepPromoted,
                    format!(
                        "Level with your line-up at its last check-up. {why}{}",
                        if checkup_due { " A new check-up is due." } else { "" }
                    ),
                ),
            };
        }
        let skill = match answer {
            Answer::Yes => Some(best.map_or_else(|| "general".to_string(), |b| b.0)),
            _ => None,
        };
        let replaces = skill
            .as_deref()
            .and_then(|s| lineup::promoted(&l, s))
            .filter(|p| *p != m.name);
        let mut v = Verdict {
            model: m.name.clone(),
            answer,
            why,
            skill,
            replaces,
            rounds: own,
            repeats,
            usual: usual_pair,
            older_bench: older,
            last_round: mine.first().map(|r| r.started_at),
            group: st.group,
            promoted_for: st.promoted_for,
            trial_undecided: trial.is_some_and(crate::scout::Trial::undecided),
            another_round: false,
        };
        v.another_round = wants_round(&v, mine.first().map(|r| r.started_at));
        out.push(v);
    }
    // Answers that need you first, then close calls, then the rest.
    let rank = |a: Answer| match a {
        Answer::Yes | Answer::Undo => 0,
        Answer::No => 1,
        Answer::NotSure => 2,
        Answer::KeepPromoted => 3,
    };
    out.sort_by(|a, b| {
        rank(a.answer)
            .cmp(&rank(b.answer))
            .then(a.model.cmp(&b.model))
    });
    Ok(out)
}

fn skill_list(skills: &[String]) -> String {
    skills
        .iter()
        .map(|s| crate::reputation::skill_label(s))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether Forge runs another round of this model by itself: a second look
/// at a close call on today's bench, or a promoted model's check-up.
fn wants_round(v: &Verdict, last: Option<DateTime<Utc>>) -> bool {
    if v.usual.is_none() || v.older_bench && v.promoted_for.is_empty() {
        return false;
    }
    if last.is_some_and(|t| Utc::now() - t < Duration::hours(REST_HOURS)) {
        return false;
    }
    if !matches!(v.group, Group::InUse | Group::OnTrial) {
        return false;
    }
    match v.answer {
        Answer::NotSure => v.rounds.len() == 1,
        Answer::KeepPromoted | Answer::Undo => {
            last.is_none_or(|t| Utc::now() - t > Duration::days(CHECKUP_DAYS))
        }
        _ => false,
    }
}

/// The model Forge should run a round of next by itself, and why (the
/// round's label: `second-look` or `check-up`). Promoted models first.
pub fn next_round(store: &Store, installed: &[ModelRecord]) -> Result<Option<(String, String)>> {
    let mut v: Vec<Verdict> = all(store, installed)?
        .into_iter()
        .filter(|v| v.another_round)
        .collect();
    v.sort_by_key(|v| (v.promoted_for.is_empty(), v.last_round));
    Ok(v.into_iter().next().map(|v| {
        let label = if v.promoted_for.is_empty() {
            "second-look"
        } else {
            "check-up"
        };
        (v.model, label.to_string())
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_rounds_ahead_is_yes_and_behind_is_no() {
        let u = Some([7, 10]);
        assert_eq!(decide(&[[9, 10], [8, 10]], 1, u).0, Answer::Yes);
        assert_eq!(decide(&[[5, 10], [6, 10]], 1, u).0, Answer::No);
        // One round ahead, one level: not sure.
        assert_eq!(decide(&[[9, 10], [7, 10]], 1, u).0, Answer::NotSure);
    }

    #[test]
    fn one_round_needs_a_clear_lead_and_three_runs() {
        let u = Some([7, 10]);
        assert_eq!(decide(&[[9, 10]], 3, u).0, Answer::Yes);
        assert_eq!(decide(&[[9, 10]], 1, u).0, Answer::NotSure);
        assert_eq!(decide(&[[8, 10]], 3, u).0, Answer::NotSure);
        assert_eq!(decide(&[[5, 10]], 3, u).0, Answer::No);
        let (a, why) = decide(&[[7, 10]], 3, u);
        assert_eq!(a, Answer::NotSure);
        assert!(why.contains("too close"), "{why}");
    }

    #[test]
    fn nothing_to_compare_with_is_not_sure() {
        assert_eq!(decide(&[[10, 10]], 3, None).0, Answer::NotSure);
        assert_eq!(decide(&[], 3, Some([5, 10])).0, Answer::NotSure);
    }

    /// A finished round: `passes` per task key, on today's bench.
    fn round(
        store: &Store,
        model: Option<&str>,
        passes: &[(&str, bool)],
        repeats: u32,
        days_ago: i64,
    ) -> Round {
        let version = bench::version_of(&bench::tasks(store).unwrap());
        let at = Utc::now() - Duration::days(days_ago);
        Round {
            batch: format!("bench-x-{}-{days_ago}", model.unwrap_or("usual")),
            label: if model.is_some() { "model" } else { "nightly" }.into(),
            model: model.map(str::to_string),
            version: String::new(),
            started_at: at,
            finished_at: Some(at),
            outcomes: passes
                .iter()
                .map(|(k, p)| bench::Outcome {
                    key: k.to_string(),
                    task_id: 1,
                    attempt: 0,
                    passed: Some(*p),
                    detail: String::new(),
                    model: None,
                    seconds: None,
                    settled: true,
                })
                .collect(),
            repeats,
            bench_version: version,
            tuning: None,
        }
    }

    #[test]
    fn every_model_gets_an_answer_and_the_kind_of_work_it_is_best_at() {
        let store = Store::open_in_memory().unwrap();
        let tasks = bench::tasks(&store).unwrap();
        let coding: Vec<&str> = tasks
            .iter()
            .filter(|t| t.active && t.skill == "coding")
            .map(|t| t.key.as_str())
            .collect();
        let other: Vec<&str> = tasks
            .iter()
            .filter(|t| t.active && t.skill != "coding")
            .map(|t| t.key.as_str())
            .take(4)
            .collect();
        // The usual line-up passes the other work, not the coding.
        let usual: Vec<(&str, bool)> = coding
            .iter()
            .map(|k| (*k, false))
            .chain(other.iter().map(|k| (*k, true)))
            .collect();
        let all_pass: Vec<(&str, bool)> = usual.iter().map(|(k, _)| (*k, true)).collect();
        let worse: Vec<(&str, bool)> = usual.iter().map(|(k, _)| (*k, false)).collect();
        let rounds = vec![
            round(&store, None, &usual, 1, 0),
            round(&store, Some("good:9b"), &all_pass, 3, 1),
            round(&store, Some("bad:4b"), &worse, 3, 1),
            round(&store, Some("promo:8b"), &usual, 3, 10),
        ];
        store
            .set_setting("bench_rounds", &serde_json::to_value(&rounds).unwrap())
            .unwrap();
        for m in ["good:9b", "bad:4b", "promo:8b", "fresh:1b"] {
            store.upsert_model("local", m, Some(5000), None).unwrap();
        }
        lineup::place(&store, "promo:8b", Group::InUse, vec!["coding".into()], "").unwrap();
        let installed = store.list_models(None).unwrap();
        let v = all(&store, &installed).unwrap();
        let get = |m: &str| v.iter().find(|x| x.model == m).unwrap().clone();

        let good = get("good:9b");
        assert_eq!(good.answer, Answer::Yes, "{}", good.why);
        assert_eq!(good.skill.as_deref(), Some("coding"));
        assert_eq!(good.replaces.as_deref(), Some("promo:8b"));
        assert!(good.why.contains("Best at coding"), "{}", good.why);
        assert!(!good.another_round);

        assert_eq!(get("bad:4b").answer, Answer::No);

        // Level with the line-up and last checked 10 days ago: a check-up.
        let promo = get("promo:8b");
        assert_eq!(promo.answer, Answer::KeepPromoted, "{}", promo.why);
        assert!(promo.another_round);
        assert_eq!(
            next_round(&store, &installed).unwrap(),
            Some(("promo:8b".to_string(), "check-up".to_string()))
        );

        // A model with no round of its own and no promotion has no answer.
        assert!(v.iter().all(|x| x.model != "fresh:1b"));
        // Answers that need you come first.
        assert_eq!(v[0].answer, Answer::Yes);
    }

    #[test]
    fn different_judged_counts_compare_by_share() {
        // 8 of 8 judged against 7 of 10: 1.0 vs 0.7 is 3 tasks ahead.
        assert_eq!(decide(&[[8, 8]], 3, Some([7, 10])).0, Answer::Yes);
    }
}
