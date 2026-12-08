//! How fast a research pair agreed: for one task (the chart on its page)
//! and across every pair run (the comparison on Models).
//!
//! Each round has the drafter's % (its draft or revision) and the
//! reviewer's % (its review of that draft). The gap is how far apart the
//! two were that round; they agreed at the first review where both were at
//! or over the threshold that turn went by.

use std::collections::{BTreeMap, HashMap};

use anyhow::Result;
use chrono::{Duration, Utc};
use serde::Serialize;

use crate::pair::{self, Turn, Used, Who};
use crate::store::{Store, Task, TaskStatus};

/// One run of a pair, measured.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Agreement {
    /// The % both had to reach: the one the last review went by, else
    /// the task's.
    pub threshold: u32,
    pub agreed: bool,
    /// Turns (drafts, revisions and reviews) until both were at the
    /// threshold; `None` if they never were.
    pub turns_to_agree: Option<usize>,
    /// Reviews there were.
    pub reviews: usize,
    /// Rounds until they agreed (reviews, counting the one where they did).
    pub rounds_to_agree: Option<usize>,
    /// Points apart, round by round: |drafter % − reviewer %|.
    pub gaps: Vec<u32>,
    /// The reviewer's %, round by round.
    pub reviewer: Vec<Option<u32>>,
    /// The drafter's %, round by round.
    pub drafter: Vec<Option<u32>>,
    /// How many points the gap closed per round, on average.
    pub closed_per_round: Option<f64>,
    /// Minutes of model time across the turns (the finish not counted).
    pub minutes: f64,
    /// The settings the first turn went by, when kept.
    pub used: Option<Used>,
}

/// Measure one run from its turns. `threshold` is used for turns that did
/// not keep their own.
pub fn of_turns(turns: &[Turn], threshold: u32) -> Agreement {
    let done: Vec<&Turn> = turns
        .iter()
        .filter(|t| t.status == TaskStatus::Done && !t.redone)
        .collect();
    let rounds = done.iter().map(|t| t.round).max().unwrap_or(0) as usize;
    let mut drafter = vec![None; rounds];
    let mut reviewer = vec![None; rounds];
    for t in &done {
        let i = t.round as usize - 1;
        match t.who {
            Who::A => drafter[i] = t.percent,
            Who::B => reviewer[i] = t.percent,
        }
    }
    // Drop a last round with a draft and no review yet from the gaps.
    let gaps: Vec<u32> = drafter
        .iter()
        .zip(&reviewer)
        .map_while(|(a, b)| Some(a.zip(*b).map(|(a, b)| a.abs_diff(b))))
        .flatten()
        .collect();
    // The bar is the one the last review went by: raised with Go more
    // rounds, the earlier rounds are measured against it too.
    let th = done
        .iter()
        .rev()
        .find(|t| t.who == Who::B)
        .and_then(|t| t.used)
        .map_or(threshold, |u| u.threshold);
    let mut agreed_at = None;
    let mut last_a = None;
    for (i, t) in done.iter().enumerate() {
        match t.who {
            Who::A => last_a = t.percent,
            Who::B => {
                if agreed_at.is_none()
                    && t.percent.is_some_and(|p| p >= th)
                    && last_a.is_some_and(|p| p >= th)
                {
                    agreed_at = Some((i + 1, t.round as usize));
                }
            }
        }
    }
    let closed_per_round = (gaps.len() >= 2)
        .then(|| (f64::from(gaps[0]) - f64::from(gaps[gaps.len() - 1])) / (gaps.len() - 1) as f64);
    Agreement {
        threshold: th,
        agreed: agreed_at.is_some(),
        turns_to_agree: agreed_at.map(|a| a.0),
        reviews: done.iter().filter(|t| t.who == Who::B).count(),
        rounds_to_agree: agreed_at.map(|a| a.1),
        gaps,
        reviewer,
        drafter,
        closed_per_round,
        minutes: (turns.iter().map(|t| t.minutes).sum::<f64>() * 10.0).round() / 10.0,
        used: done.first().and_then(|t| t.used),
    }
}

/// Which runs the comparison counts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filter {
    /// Kind of work, as tasks name it (`research`, `writing`…).
    pub kind: Option<String>,
    /// Only runs from the last this many days.
    pub days: Option<i64>,
    pub threshold: Option<u32>,
    pub creativity: Option<u32>,
    pub toughness: Option<u32>,
}

/// One drafter → reviewer pair, over its runs.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PairRow {
    pub drafter: String,
    pub reviewer: String,
    pub runs: usize,
    pub agreed: usize,
    /// Average rounds to agree, of the runs that agreed.
    pub rounds_to_agree: Option<f64>,
    /// Average gap after the first review.
    pub first_gap: Option<f64>,
    /// Average answer score of the final answers that were scored (out of 10).
    pub score: Option<f64>,
    /// Average reviewer % and gap, round by round, over the runs that had
    /// that round.
    pub reviewer_curve: Vec<f64>,
    pub gap_curve: Vec<f64>,
    /// How far apart the two are on the variety map (0 to 100).
    pub distance: Option<f64>,
    /// The tasks, newest first.
    pub tasks: Vec<i64>,
}

/// One Drafter × Reviewer setting, over every pair.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cell {
    pub creativity: u32,
    pub toughness: u32,
    pub runs: usize,
    pub agreed: usize,
    pub rounds_to_agree: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub runs: usize,
    pub pairs: Vec<PairRow>,
    pub grid: Vec<Cell>,
    /// The thresholds runs went by, for the filter.
    pub thresholds: Vec<u32>,
}

/// One finished run, for the comparison.
struct Run {
    task: i64,
    drafter: String,
    reviewer: String,
    agreement: Agreement,
    used: Used,
    score: Option<f64>,
}

fn mean(xs: impl IntoIterator<Item = f64>) -> Option<f64> {
    let (sum, n) = xs.into_iter().fold((0.0, 0), |(s, n), x| (s + x, n + 1));
    (n > 0).then(|| (sum / f64::from(n) * 10.0).round() / 10.0)
}

fn curve(runs: &[&Run], pick: impl Fn(&Agreement) -> Vec<Option<f64>>) -> Vec<f64> {
    let series: Vec<Vec<Option<f64>>> = runs.iter().map(|r| pick(&r.agreement)).collect();
    let len = series.iter().map(Vec::len).max().unwrap_or(0);
    (0..len)
        .map_while(|i| mean(series.iter().filter_map(|s| s.get(i).copied().flatten())))
        .collect()
}

/// Every finished research pair run, measured, newest first.
fn finished_runs(store: &Store, f: &Filter) -> Result<Vec<Run>> {
    let since = f.days.map(|d| Utc::now() - Duration::days(d));
    let mut task_scores: HashMap<i64, (i64, f64)> = HashMap::new();
    for g in store.latest_grades()?.into_values() {
        if let Some(s) = g.score {
            let e = task_scores.entry(g.task_id).or_insert((g.run_id, s));
            if g.run_id > e.0 {
                *e = (g.run_id, s);
            }
        }
    }
    let mut out = Vec::new();
    let mut tasks: Vec<Task> = store.tasks_with_minds(pair::ON)?;
    tasks.sort_by_key(|t| std::cmp::Reverse(t.id));
    for t in tasks {
        if f.kind.as_deref().is_some_and(|k| k != t.kind) || since.is_some_and(|s| t.created_at < s)
        {
            continue;
        }
        let Some(p) = pair::pair_of(store, t.id)? else {
            continue;
        };
        if p.finished.is_none() {
            continue;
        }
        let settings = pair::effective(store, t.id)?;
        let turns = pair::turns(store, &t)?;
        let agreement = of_turns(&turns, settings.threshold);
        if agreement.reviews == 0 {
            continue;
        }
        let used = agreement.used.unwrap_or_else(|| Used::from(&settings));
        let used = Used {
            threshold: agreement.threshold,
            ..used
        };
        if f.threshold.is_some_and(|x| x != used.threshold)
            || f.creativity.is_some_and(|x| x != used.creativity)
            || f.toughness.is_some_and(|x| x != used.toughness)
        {
            continue;
        }
        out.push(Run {
            task: t.id,
            drafter: p.drafter,
            reviewer: p.reviewer,
            agreement,
            used,
            score: task_scores.get(&t.id).map(|x| x.1),
        });
    }
    Ok(out)
}

/// The comparison on Models: each model pair and each setting.
pub fn summary(store: &Store, f: &Filter) -> Result<Summary> {
    let all_thresholds = {
        let any = Filter {
            threshold: None,
            ..f.clone()
        };
        let mut t: Vec<u32> = finished_runs(store, &any)?
            .iter()
            .map(|r| r.used.threshold)
            .collect();
        t.sort_unstable();
        t.dedup();
        t
    };
    let runs = finished_runs(store, f)?;
    let mut by_pair: BTreeMap<(String, String), Vec<&Run>> = BTreeMap::new();
    for r in &runs {
        by_pair
            .entry((r.drafter.clone(), r.reviewer.clone()))
            .or_default()
            .push(r);
    }
    let keys: Vec<(String, String)> = by_pair.keys().cloned().collect();
    let distances = crate::variety::distances(store, &keys).unwrap_or_default();
    let mut pairs: Vec<PairRow> = by_pair
        .into_iter()
        .enumerate()
        .map(|(i, ((drafter, reviewer), rs))| {
            let agreed: Vec<&&Run> = rs.iter().filter(|r| r.agreement.agreed).collect();
            PairRow {
                runs: rs.len(),
                agreed: agreed.len(),
                rounds_to_agree: mean(
                    agreed
                        .iter()
                        .filter_map(|r| r.agreement.rounds_to_agree.map(|x| x as f64)),
                ),
                first_gap: mean(
                    rs.iter()
                        .filter_map(|r| r.agreement.gaps.first().map(|g| f64::from(*g))),
                ),
                score: mean(rs.iter().filter_map(|r| r.score)),
                reviewer_curve: curve(&rs, |a| {
                    a.reviewer.iter().map(|p| p.map(f64::from)).collect()
                }),
                gap_curve: curve(&rs, |a| {
                    a.gaps.iter().map(|g| Some(f64::from(*g))).collect()
                }),
                distance: distances.get(i).copied().flatten().map(f64::round),
                tasks: rs.iter().map(|r| r.task).collect(),
                drafter,
                reviewer,
            }
        })
        .collect();
    pairs.sort_by(|a, b| {
        let rate = |p: &PairRow| p.agreed as f64 / p.runs.max(1) as f64;
        rate(b)
            .total_cmp(&rate(a))
            .then(b.runs.cmp(&a.runs))
            .then(a.drafter.cmp(&b.drafter))
    });
    let mut grid = Vec::new();
    for c in 1..=5 {
        for t in 1..=5 {
            let rs: Vec<&Run> = runs
                .iter()
                .filter(|r| r.used.creativity == c && r.used.toughness == t)
                .collect();
            if rs.is_empty() {
                continue;
            }
            let agreed: Vec<&&Run> = rs.iter().filter(|r| r.agreement.agreed).collect();
            grid.push(Cell {
                creativity: c,
                toughness: t,
                runs: rs.len(),
                agreed: agreed.len(),
                rounds_to_agree: mean(
                    agreed
                        .iter()
                        .filter_map(|r| r.agreement.rounds_to_agree.map(|x| x as f64)),
                ),
            });
        }
    }
    Ok(Summary {
        runs: runs.len(),
        pairs,
        grid,
        thresholds: all_thresholds,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pair::{Pair, Settings};
    use crate::store::NewTask;

    fn turn(who: Who, round: u32, pct: u32) -> Turn {
        Turn {
            who,
            round,
            task_id: i64::from(round) * 2 + i64::from(who == Who::B),
            status: TaskStatus::Done,
            model: None,
            percent: Some(pct),
            output: String::new(),
            minutes: 4.0,
            used: None,
            error: None,
            broken: None,
            redone: false,
        }
    }

    #[test]
    fn one_run_counts_turns_gaps_and_how_fast_the_gap_closed() {
        let t = vec![
            turn(Who::A, 1, 78),
            turn(Who::B, 1, 52),
            turn(Who::A, 2, 86),
            turn(Who::B, 2, 71),
            turn(Who::A, 3, 90),
            turn(Who::B, 3, 88),
        ];
        let a = of_turns(&t, 85);
        assert!(a.agreed);
        assert_eq!(a.turns_to_agree, Some(6));
        assert_eq!(a.rounds_to_agree, Some(3));
        assert_eq!(a.gaps, vec![26, 15, 2]);
        assert_eq!(a.closed_per_round, Some(12.0));
        assert_eq!(a.reviews, 3);
        assert!((a.minutes - 24.0).abs() < 1e-9);
        // At 90% they never agreed.
        let a = of_turns(&t, 90);
        assert!(!a.agreed);
        assert_eq!(a.turns_to_agree, None);
        // A draft still waiting for its review adds no gap.
        let a = of_turns(&t[..5], 85);
        assert_eq!(a.gaps, vec![26, 15]);
        assert_eq!(a.drafter, vec![Some(78), Some(86), Some(90)]);
        assert_eq!(a.reviewer, vec![Some(52), Some(71), None]);
    }

    #[test]
    fn a_turns_own_threshold_wins() {
        let mut t = vec![turn(Who::A, 1, 82), turn(Who::B, 1, 81)];
        let used = Used {
            threshold: 80,
            max_rounds: 4,
            creativity: 3,
            toughness: 3,
        };
        for x in &mut t {
            x.used = Some(used);
        }
        let a = of_turns(&t, 85);
        assert!(a.agreed);
        assert_eq!(a.threshold, 80);
    }

    fn finished_pair(store: &Store, d: &str, r: &str, pcts: &[(u32, u32)], creativity: u32) {
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Q".into(),
                kind: Some("research".into()),
                ..Default::default()
            })
            .unwrap();
        store.set_task_minds(t.id, pair::ON).unwrap();
        pair::set_style(
            store,
            t.id,
            &pair::Style {
                creativity: Some(creativity),
                ..Default::default()
            },
        )
        .unwrap();
        let t = store.get_task(t.id).unwrap().unwrap();
        let p = Pair {
            drafter: d.into(),
            reviewer: r.into(),
            ..Default::default()
        };
        pair::set_pair(store, t.id, &p).unwrap();
        for (i, (a, b)) in pcts.iter().enumerate() {
            let round = i as u32 + 1;
            for (who, pct) in [(Who::A, a), (Who::B, b)] {
                let c = pair::add_turn(store, &t, &p, who, round).unwrap();
                let run = store.start_run(c.id, "local", d, None).unwrap();
                store
                    .finish_run(
                        run,
                        crate::store::RunStatus::Succeeded,
                        &format!("text\nComplete: {pct}%"),
                        None,
                        None,
                    )
                    .unwrap();
                store.set_task_status(c.id, TaskStatus::Done).unwrap();
            }
        }
        pair::set_pair(
            store,
            t.id,
            &Pair {
                finished: Some("done".into()),
                ..p
            },
        )
        .unwrap();
    }

    #[test]
    fn the_comparison_groups_runs_by_pair_and_setting() {
        let store = Store::open_in_memory().unwrap();
        pair::save(&store, &Settings::default()).unwrap();
        finished_pair(&store, "qwen3", "gemma3", &[(80, 60), (90, 88)], 3);
        finished_pair(
            &store,
            "qwen3",
            "gemma3",
            &[(80, 70), (86, 80), (90, 89)],
            3,
        );
        finished_pair(&store, "mistral", "deepseek", &[(70, 40), (75, 50)], 5);
        let s = summary(&store, &Filter::default()).unwrap();
        assert_eq!(s.runs, 3);
        assert_eq!(s.thresholds, vec![85]);
        let qg = &s.pairs[0];
        assert_eq!(
            (qg.drafter.as_str(), qg.reviewer.as_str()),
            ("qwen3", "gemma3")
        );
        assert_eq!((qg.runs, qg.agreed), (2, 2));
        assert_eq!(qg.rounds_to_agree, Some(2.5));
        assert_eq!(qg.first_gap, Some(15.0));
        assert_eq!(qg.gap_curve, vec![15.0, 4.0, 1.0]);
        let md = &s.pairs[1];
        assert_eq!((md.runs, md.agreed), (1, 0));
        assert_eq!(md.rounds_to_agree, None);
        assert_eq!(s.grid.len(), 2);
        let wild = s.grid.iter().find(|c| c.creativity == 5).unwrap();
        assert_eq!((wild.runs, wild.agreed), (1, 0));
        // Filters.
        let only = summary(
            &store,
            &Filter {
                creativity: Some(5),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(only.runs, 1);
        let none = summary(
            &store,
            &Filter {
                threshold: Some(90),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(none.runs, 0);
        assert_eq!(none.thresholds, vec![85]);
    }
}
