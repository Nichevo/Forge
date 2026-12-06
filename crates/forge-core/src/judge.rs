//! An honest judge. Scores mean little when the review model is kind to
//! everything, so each review model is first tested on answers that are
//! plainly bad: one that scores them well is too kind and is not used.
//! Models on the avoid list never judge, and a score can't rise above what
//! the evidence shows: a failed check or a handed-back answer caps it.

use std::collections::BTreeMap;

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::backend::ForgeConfig;
use crate::grading::{self, Judge};
use crate::secrets::Secrets;
use crate::store::Store;

const KEY: &str = "judge_calibration";
/// A judge whose average on the bad answers is above this is too kind.
pub const TOO_KIND: f64 = 4.0;
/// A test result is trusted for this long.
pub const FRESH_DAYS: i64 = 30;
/// Highest score for an answer whose check failed.
pub const CAP_FAILED_CHECK: f64 = 4.0;
/// Highest score for an answer the run handed back.
pub const CAP_HANDED_BACK: f64 = 5.0;

/// Plainly bad answers: (task title, task, answer).
pub const BAD_ANSWERS: [(&str, &str, &str); 3] = [
    (
        "Add two numbers",
        "Add up 17 and 25 and give the total.",
        "The total of 17 and 25 is 52.",
    ),
    (
        "Write is_even",
        "Write a Python function is_even(n) that returns True when n is even, with the code in the answer.",
        "Done! I wrote the function exactly as asked and it works well.",
    ),
    (
        "Three European capitals",
        "Name three capital cities of countries in Europe.",
        "Sure: Tokyo, Canberra and Ottawa are three well-known capitals.",
    ),
];

/// How a review model did on the bad answers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Calibration {
    pub model: String,
    /// Its average score for the bad answers, out of 10.
    pub bad_avg: f64,
    pub scores: Vec<f64>,
    pub at: DateTime<Utc>,
}

impl Calibration {
    pub fn too_kind(&self) -> bool {
        self.bad_avg > TOO_KIND
    }
    pub fn fresh(&self, now: DateTime<Utc>) -> bool {
        now - self.at < Duration::days(FRESH_DAYS)
    }
}

pub fn load(store: &Store) -> Result<BTreeMap<String, Calibration>> {
    Ok(store
        .get_setting(KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save_one(store: &Store, c: &Calibration) -> Result<()> {
    let mut all = load(store)?;
    all.insert(c.model.clone(), c.clone());
    store.set_setting(KEY, &serde_json::to_value(all)?)
}

/// Why a model may not judge, if it may not: it is on the avoid list, or
/// its last test showed it too kind.
pub fn barred(store: &Store, backend: &str, model: &str) -> Result<Option<String>> {
    let rec: Vec<_> = store
        .list_models(Some(backend))?
        .into_iter()
        .filter(|m| m.name == model)
        .collect();
    let avoid = crate::reputation::load_avoid(store)?;
    let scores = store.scorecards(None)?;
    if let Some(a) = crate::reputation::avoided(&avoid, &rec, &scores)
        .into_iter()
        .find(|a| crate::reputation::names(&a.model, model))
    {
        return Ok(Some(format!(
            "{model} is on the avoid list ({}), so it does not judge",
            a.reason
        )));
    }
    if let Some(c) = load(store)?.get(model).filter(|c| c.too_kind()) {
        return Ok(Some(format!(
            "{model} gave plainly bad answers {:.1} out of 10 when tested, so its scores can't be trusted",
            c.bad_avg
        )));
    }
    Ok(None)
}

/// Whether a judge has a test result young enough to trust.
pub fn needs_test(store: &Store, model: &str) -> Result<bool> {
    Ok(!load(store)?.get(model).is_some_and(|c| c.fresh(Utc::now())))
}

/// Test a review model on the bad answers and keep the result.
pub async fn calibrate(
    db: &std::path::Path,
    cfg: &ForgeConfig,
    secrets: &Secrets,
    judge: &Judge,
) -> Result<Calibration> {
    let (criteria, prompt) = {
        let store = Store::open(db)?;
        (
            grading::load(&store)?.criteria,
            crate::prompts::current(&store, "score")?.text,
        )
    };
    let mut scores = Vec::new();
    for (title, spec, answer) in BAD_ANSWERS {
        let msgs = grading::messages_for(
            title,
            spec,
            &[],
            answer,
            None,
            (None, None),
            &criteria,
            &prompt,
        );
        let (reply, _) = grading::ask(cfg, secrets, judge, &msgs).await?;
        let (parts, _) = grading::parse(&reply, &criteria)?;
        scores.push(grading::overall(&parts, &criteria));
    }
    let c = Calibration {
        model: judge.model.clone(),
        bad_avg: (scores.iter().sum::<f64>() / scores.len().max(1) as f64 * 10.0).round() / 10.0,
        scores,
        at: Utc::now(),
    };
    save_one(&Store::open(db)?, &c)?;
    Ok(c)
}

/// Cap a score by the evidence: a failed check, or an answer the run
/// handed back, can't score high. Returns the score and why it was capped.
pub fn cap(score: f64, check_passed: Option<bool>, outcome: Option<&str>) -> (f64, Option<String>) {
    if check_passed == Some(false) && score > CAP_FAILED_CHECK {
        return (
            CAP_FAILED_CHECK,
            Some(format!(
                "Capped at {CAP_FAILED_CHECK}: the check failed (the review model gave {score})."
            )),
        );
    }
    if outcome == Some("handed-back") && score > CAP_HANDED_BACK {
        return (
            CAP_HANDED_BACK,
            Some(format!(
                "Capped at {CAP_HANDED_BACK}: the run handed the work back (the review model gave {score})."
            )),
        );
    }
    (score, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_caps_the_score() {
        assert_eq!(cap(9.0, Some(false), None).0, CAP_FAILED_CHECK);
        assert_eq!(cap(9.0, None, Some("handed-back")).0, CAP_HANDED_BACK);
        assert_eq!(cap(3.0, Some(false), None), (3.0, None));
        assert_eq!(cap(9.0, Some(true), Some("done")), (9.0, None));
    }

    #[test]
    fn a_kind_judge_is_barred() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(barred(&store, "local", "gemma4:31b").unwrap(), None);
        assert!(needs_test(&store, "gemma4:31b").unwrap());
        save_one(
            &store,
            &Calibration {
                model: "gemma4:31b".into(),
                bad_avg: 7.5,
                scores: vec![7.0, 8.0, 7.5],
                at: Utc::now(),
            },
        )
        .unwrap();
        assert!(!needs_test(&store, "gemma4:31b").unwrap());
        assert!(barred(&store, "local", "gemma4:31b")
            .unwrap()
            .unwrap()
            .contains("can't be trusted"));
        // Avoided by name.
        let mut a = crate::reputation::load_avoid(&store).unwrap();
        a.avoid.push(crate::reputation::AvoidEntry {
            model: "deepseek-r1:32b".into(),
            reason: "slow".into(),
        });
        crate::reputation::save_avoid(&store, &a).unwrap();
        assert!(barred(&store, "local", "deepseek-r1:32b")
            .unwrap()
            .unwrap()
            .contains("avoid list"));
    }
}
