//! Time left: a guess at how long a running task still takes, and how
//! long an epic's remaining steps take.
//!
//! A task's guess rests on three things, the best one it has first: how
//! far the model says it is (`update_checklist`'s `percent`, trusted from
//! 20% on), the pace of the checklist lines it finished in this run, and
//! how long the last runs of the same kind of task on the same model took
//! (the middle of the last 15 that finished the task). Early on the past
//! runs count for more; the further it gets, the more its own pace counts.
//! With none of them there is no guess, and the window says nothing rather
//! than make one up.

use serde::Serialize;

use crate::store::Store;

/// Past runs looked at for the usual time.
pub const PAST_RUNS: i64 = 15;
/// Fewer past runs than this and the usual time isn't trusted.
const FEWEST: usize = 3;
/// A model's own percent counts from this share on: before it, a guess
/// from one early line is mostly noise.
const TRUST_FROM: f64 = 0.2;

/// What a running task has to go on.
#[derive(Debug, Clone, Default)]
pub struct Progress {
    /// Working time so far in this run, in seconds (time waiting for you
    /// left out).
    pub elapsed: f64,
    /// How long runs like it usually take, in seconds.
    pub typical: Option<f64>,
    /// Its checklist.
    pub plan: Option<Plan>,
    /// How far it says it is: a share from 0 to 1, and the working time
    /// when it said so.
    pub percent: Option<(f64, f64)>,
}

/// A task's checklist, as the time-left guess needs it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Plan {
    pub done: u32,
    pub total: u32,
    /// Lines already done when this run first sent its list (a run that
    /// carries on from an earlier one).
    pub done_at_start: u32,
    /// Working time when the last line was finished, in seconds.
    pub last_done_at: Option<f64>,
}

/// The guess.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Eta {
    /// Seconds left; at or below 0 it is taking longer than the guess.
    pub left_secs: i64,
    /// How far along, 0 to 1, for a bar.
    pub share: f64,
    /// It has gone past the guess.
    pub over: bool,
    /// In plain words, e.g. "about 12 min left".
    pub text: String,
    /// What it rests on, in plain words, for a tooltip.
    pub from: String,
}

/// How far a model says it is and what it is doing, from the optional
/// `percent` and `doing` of an `update_checklist` call, as the
/// `progress` event: `{"percent": 40, "doing": "reading the logs"}`.
pub fn said_progress(args: &serde_json::Value) -> Option<serde_json::Value> {
    let percent = args["percent"]
        .as_f64()
        .or_else(|| {
            args["percent"]
                .as_str()?
                .trim()
                .trim_end_matches('%')
                .trim()
                .parse()
                .ok()
        })
        .filter(|p| p.is_finite())
        .map(|p| p.clamp(0.0, 99.0).round());
    let doing: String = args["doing"]
        .as_str()
        .unwrap_or("")
        .split_whitespace()
        .take(12)
        .collect::<Vec<_>>()
        .join(" ");
    if percent.is_none() && doing.is_empty() {
        return None;
    }
    let mut out = serde_json::json!({});
    if let Some(p) = percent {
        out["percent"] = serde_json::json!(p);
    }
    if !doing.is_empty() {
        out["doing"] = serde_json::json!(crate::tools::truncate_middle(&doing, 90));
    }
    Some(out)
}

/// The middle value.
pub fn median(list: &[f64]) -> Option<f64> {
    let mut sorted: Vec<f64> = list.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return None;
    }
    sorted.sort_by(f64::total_cmp);
    Some(sorted[sorted.len() / 2])
}

/// How long a task of this kind usually takes on this model, in seconds:
/// the middle of its last runs that finished the task, or of any model's
/// when this one has too few.
pub fn typical(store: &Store, kind: &str, model: &str) -> Option<f64> {
    let own = store
        .done_run_secs(kind, Some(model), PAST_RUNS)
        .unwrap_or_default();
    if own.len() >= FEWEST {
        return median(&own);
    }
    let any = store
        .done_run_secs(kind, None, PAST_RUNS)
        .unwrap_or_default();
    (any.len() >= FEWEST).then(|| median(&any)).flatten()
}

/// Seconds left, in plain words.
pub fn left_text(left: f64) -> String {
    if left < 10.0 {
        "almost done".into()
    } else if left < 90.0 {
        format!(
            "about {} s left",
            ((left / 10.0).round() as i64).max(1) * 10
        )
    } else if left < 90.0 * 60.0 {
        format!("about {} min left", (left / 60.0).round() as i64)
    } else {
        let hours = left / 3600.0;
        if hours < 10.0 {
            format!("about {:.1} h left", (hours * 2.0).round() / 2.0).replace(".0 h", " h")
        } else {
            format!("about {} h left", hours.round() as i64)
        }
    }
}

/// A total from its own pace, blended with the usual time by how far it
/// is: at 20% the usual time counts four times as much as its own.
fn blend(own: Option<f64>, typical: Option<f64>, share: f64) -> Option<f64> {
    match (own, typical) {
        (Some(o), Some(t)) => Some(o * share + t * (1.0 - share)),
        (o, t) => o.or(t),
    }
}

/// The guess for a running task, if there is anything to go on.
pub fn estimate(p: &Progress) -> Option<Eta> {
    let elapsed = p.elapsed.max(0.0);
    let typical = p.typical.filter(|t| *t > 0.0);
    // Its own percent, from 20% on.
    let said = p
        .percent
        .filter(|(share, at)| *share >= TRUST_FROM && *share < 1.0 && *at > 0.0);
    // The pace of the lines it finished in this run.
    let paced = p.plan.and_then(|plan| {
        let finished = plan.done.saturating_sub(plan.done_at_start);
        let last = plan.last_done_at?;
        (plan.total > 0 && finished >= 1 && plan.done < plan.total && last > 0.0).then(|| {
            let pace = last / f64::from(finished);
            let left = pace * f64::from(plan.total - plan.done) - (elapsed - last).max(0.0);
            (
                f64::from(plan.done) / f64::from(plan.total),
                elapsed + left.max(0.0),
            )
        })
    });
    let (share, total, from) = if let Some((share, at)) = said {
        let total = blend(Some(at / share), typical, share)?;
        (share, total, "how far the model says it is")
    } else if let Some((share, own)) = paced {
        let total = blend(Some(own), typical, share)?;
        (share, total, "the pace of its checklist")
    } else {
        let t = typical?;
        (
            (elapsed / t).min(0.95),
            t,
            "how long tasks like it took before",
        )
    };
    let from = if typical.is_some() && from != "how long tasks like it took before" {
        format!("{from}, and how long tasks like it took before")
    } else {
        from.to_string()
    };
    let left = total - elapsed;
    let over = left <= 0.0;
    let share = share
        .max((elapsed / total.max(1.0)).min(0.95))
        .clamp(0.0, 0.99);
    Some(Eta {
        left_secs: left.round() as i64,
        share,
        over,
        text: if over {
            "taking longer than usual".into()
        } else {
            left_text(left)
        },
        from,
    })
}

/// How long an epic's steps that are not done yet may take, in seconds:
/// the steps still to start at the middle time of its finished steps (or
/// the usual time for their kind), plus what its running steps have left.
pub fn epic_left(finished_steps: &[f64], waiting: usize, running_left: &[f64]) -> Option<f64> {
    if waiting == 0 && running_left.is_empty() {
        return None;
    }
    let per_step = median(finished_steps);
    let ahead = match per_step {
        Some(s) => s * waiting as f64,
        None if waiting > 0 => return None,
        None => 0.0,
    };
    // Steps running side by side: the longest one is what's left of them.
    let running = running_left.iter().copied().fold(0.0_f64, f64::max);
    Some(ahead + running)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_to_go_on_means_no_guess() {
        assert_eq!(
            estimate(&Progress {
                elapsed: 30.0,
                ..Default::default()
            }),
            None
        );
    }

    #[test]
    fn past_runs_alone() {
        let e = estimate(&Progress {
            elapsed: 120.0,
            typical: Some(720.0),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(e.left_secs, 600);
        assert_eq!(e.text, "about 10 min left");
        assert!(!e.over);
        let late = estimate(&Progress {
            elapsed: 900.0,
            typical: Some(720.0),
            ..Default::default()
        })
        .unwrap();
        assert!(late.over);
        assert_eq!(late.text, "taking longer than usual");
    }

    #[test]
    fn checklist_pace() {
        // Two of four lines in 10 minutes: about 10 more.
        let p = Progress {
            elapsed: 600.0,
            plan: Some(Plan {
                done: 2,
                total: 4,
                done_at_start: 0,
                last_done_at: Some(600.0),
            }),
            ..Default::default()
        };
        let e = estimate(&p).unwrap();
        assert_eq!(e.left_secs, 600);
        assert_eq!(e.from, "the pace of its checklist");
        // Lines done before this run don't set its pace.
        let carried = Progress {
            plan: Some(Plan {
                done: 2,
                total: 4,
                done_at_start: 2,
                last_done_at: Some(600.0),
            }),
            ..p.clone()
        };
        assert_eq!(estimate(&carried), None);
    }

    #[test]
    fn own_percent_blends_with_past_runs() {
        // Says 50% after 5 minutes (10 in all); tasks like it took 20.
        let p = Progress {
            elapsed: 300.0,
            typical: Some(1200.0),
            percent: Some((0.5, 300.0)),
            ..Default::default()
        };
        let e = estimate(&p).unwrap();
        // 600 × 0.5 + 1200 × 0.5 = 900 in all, 600 left.
        assert_eq!(e.left_secs, 600);
        assert!(e.from.starts_with("how far the model says it is"));
        // Under 20% it isn't trusted.
        let early = Progress {
            percent: Some((0.1, 30.0)),
            ..p
        };
        assert_eq!(
            estimate(&early).unwrap().from,
            "how long tasks like it took before"
        );
    }

    #[test]
    fn plain_words() {
        assert_eq!(left_text(4.0), "almost done");
        assert_eq!(left_text(44.0), "about 40 s left");
        assert_eq!(left_text(150.0), "about 3 min left");
        assert_eq!(left_text(2.0 * 3600.0), "about 2 h left");
        assert_eq!(left_text(2.6 * 3600.0), "about 2.5 h left");
    }

    #[test]
    fn epic_steps_left() {
        assert_eq!(epic_left(&[600.0, 300.0, 900.0], 2, &[120.0]), Some(1320.0));
        assert_eq!(epic_left(&[], 2, &[120.0]), None);
        assert_eq!(epic_left(&[], 0, &[120.0, 60.0]), Some(120.0));
        assert_eq!(epic_left(&[600.0], 0, &[]), None);
    }

    #[test]
    fn what_a_model_says_of_itself() {
        use serde_json::json;
        assert_eq!(
            said_progress(&json!({"items": [], "percent": 140, "doing": "  reading   the logs "})),
            Some(json!({"percent": 99.0, "doing": "reading the logs"}))
        );
        assert_eq!(
            said_progress(&json!({"percent": "40 %"})),
            Some(json!({"percent": 40.0}))
        );
        assert_eq!(said_progress(&json!({"items": []})), None);
    }

    #[test]
    fn middle_value() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[]), None);
    }
}
