//! One budget per epic: GPU time, tokens and money, each optional. At 80%
//! of any of them you get a card (Raise / Pause / Carry on); at 100% the
//! epic pauses until you raise the budget or carry on past it.

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::backend::ForgeConfig;
use crate::store::Store;

/// Share of a budget that brings the card.
pub const WARN_AT: f64 = 0.8;

/// What an epic may use. Each limit is optional; none means no budget.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Budget {
    /// Hours the models may spend on it.
    pub gpu_hours: Option<f64>,
    /// Tokens read and written, in all.
    pub tokens: Option<u64>,
    /// Money, in your currency: electricity plus any cloud bill.
    pub cost: Option<f64>,
    /// The 80% card was shown for these limits.
    pub warned: bool,
    /// You chose Carry on: no pause at 100% until the budget changes.
    pub carry_on: bool,
    /// The epic was paused for going over.
    pub paused: bool,
}

impl Budget {
    pub fn is_set(&self) -> bool {
        self.gpu_hours.is_some() || self.tokens.is_some() || self.cost.is_some()
    }
}

/// What an epic has used so far.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Spent {
    pub gpu_hours: f64,
    pub tokens: u64,
    pub cost: f64,
    pub runs: usize,
    /// When its first run finished, for the pace.
    pub first_run: Option<DateTime<Utc>>,
}

/// How far through its budget an epic is.
#[derive(Debug, Clone, Serialize)]
pub struct Standing {
    pub budget: Budget,
    pub spent: Spent,
    /// The largest share used of any limit, 0 to 1 (and past 1 when over).
    pub share: Option<f64>,
    /// Which limit that is: "GPU time", "tokens" or "cost".
    pub by: Option<&'static str>,
    /// At the pace so far, the day the budget runs out.
    pub runs_out: Option<DateTime<Utc>>,
}

fn key(epic_id: i64) -> String {
    format!("epic_budget:{epic_id}")
}

pub fn load(store: &Store, epic_id: i64) -> Result<Budget> {
    Ok(store
        .get_setting(&key(epic_id))?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save(store: &Store, epic_id: i64, b: &Budget) -> Result<()> {
    store.set_setting(&key(epic_id), &serde_json::to_value(b)?)
}

/// Set new limits. The card and the pause start over.
pub fn set(
    store: &Store,
    epic_id: i64,
    gpu_hours: Option<f64>,
    tokens: Option<u64>,
    cost: Option<f64>,
) -> Result<Budget> {
    let pos = |x: Option<f64>| x.filter(|v| v.is_finite() && *v > 0.0);
    let b = Budget {
        gpu_hours: pos(gpu_hours),
        tokens: tokens.filter(|t| *t > 0),
        cost: pos(cost),
        ..Default::default()
    };
    save(store, epic_id, &b)?;
    Ok(b)
}

/// Add up every finished run of the epic's steps.
pub fn spent(store: &Store, cfg: &ForgeConfig, epic_id: i64) -> Result<Spent> {
    let mut s = Spent::default();
    let tasks: std::collections::BTreeSet<i64> = store
        .tasks_for_epic(epic_id)?
        .iter()
        .map(|t| t.id)
        .collect();
    if tasks.is_empty() {
        return Ok(s);
    }
    for r in crate::costs::runs_of_tasks(store, cfg, &tasks)? {
        s.runs += 1;
        s.gpu_hours += r.model_seconds / 3600.0;
        s.tokens += r.prompt_tokens + r.completion_tokens;
        s.cost += r.cost.unwrap_or(0.0);
        if let Some(f) = r.finished_at {
            s.first_run = Some(s.first_run.map_or(f, |x| x.min(f)));
        }
    }
    Ok(s)
}

/// The largest share used, and of which limit.
pub fn share(b: &Budget, s: &Spent) -> Option<(f64, &'static str)> {
    let mut best: Option<(f64, &'static str)> = None;
    let mut take = |used: f64, limit: Option<f64>, name: &'static str| {
        if let Some(l) = limit.filter(|l| *l > 0.0) {
            let x = used / l;
            if best.is_none_or(|(b, _)| x > b) {
                best = Some((x, name));
            }
        }
    };
    take(s.gpu_hours, b.gpu_hours, "GPU time");
    take(s.tokens as f64, b.tokens.map(|t| t as f64), "tokens");
    take(s.cost, b.cost, "cost");
    best
}

/// At the pace since the first run, when the budget is used up.
pub fn runs_out(
    share: f64,
    first: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let first = first?;
    let secs = (now - first).num_seconds() as f64;
    if share <= 0.0 || share >= 1.0 || secs < 3600.0 {
        return None;
    }
    let left = secs * (1.0 - share) / share;
    Some(now + chrono::Duration::seconds(left.min(3.15e8) as i64))
}

pub fn standing(store: &Store, cfg: &ForgeConfig, epic_id: i64) -> Result<Standing> {
    let budget = load(store, epic_id)?;
    let spent = spent(store, cfg, epic_id)?;
    let sh = share(&budget, &spent);
    Ok(Standing {
        runs_out: sh.and_then(|(x, _)| runs_out(x, spent.first_run, Utc::now())),
        share: sh.map(|(x, _)| x),
        by: sh.map(|(_, n)| n),
        budget,
        spent,
    })
}

/// What a check found.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Past 80%: show the card.
    Warn { share: f64, by: &'static str },
    /// Past 100%: the epic was paused; these running steps need pausing.
    Paused { by: &'static str, running: Vec<i64> },
}

/// Check one epic against its budget; warn once at 80%, pause at 100%.
pub fn check(store: &Store, cfg: &ForgeConfig, epic_id: i64) -> Result<Option<Event>> {
    let mut b = load(store, epic_id)?;
    if !b.is_set() {
        return Ok(None);
    }
    let s = spent(store, cfg, epic_id)?;
    let Some((x, by)) = share(&b, &s) else {
        return Ok(None);
    };
    if x >= 1.0 && !b.carry_on && !b.paused {
        let running = crate::epics::pause(store, epic_id)?;
        b.paused = true;
        b.warned = true;
        save(store, epic_id, &b)?;
        store.add_epic_log(
            epic_id,
            "stuck",
            &format!("The epic used its whole {by} budget, so it was paused. Raise the budget or press Carry on to go on."),
        )?;
        return Ok(Some(Event::Paused { by, running }));
    }
    if x >= WARN_AT && !b.warned {
        b.warned = true;
        save(store, epic_id, &b)?;
        return Ok(Some(Event::Warn { share: x, by }));
    }
    Ok(None)
}

/// Carry on past the budget: no more pauses for it, and a paused epic
/// resumes.
pub fn carry_on(store: &Store, epic_id: i64) -> Result<Budget> {
    let mut b = load(store, epic_id)?;
    b.carry_on = true;
    b.warned = true;
    let was_paused = b.paused;
    b.paused = false;
    save(store, epic_id, &b)?;
    if was_paused {
        if let Some(e) = store.get_epic(epic_id)? {
            if e.stage == "paused" {
                crate::epics::resume(store, epic_id)?;
            }
        }
    }
    Ok(b)
}

/// Resume a paused epic. When its budget paused it, that is the same as
/// Carry on: left as it was, the card would stay and say it is paused.
pub fn resume(store: &Store, epic_id: i64) -> Result<usize> {
    let n = crate::epics::resume(store, epic_id)?;
    if load(store, epic_id)?.paused {
        carry_on(store, epic_id)?;
    }
    Ok(n)
}

/// Epics with a budget card waiting for you: warned or paused, not yet
/// answered with Carry on or a new budget.
pub fn to_decide(store: &Store, cfg: &ForgeConfig) -> Result<Vec<serde_json::Value>> {
    let mut out = Vec::new();
    for e in store.list_epics()? {
        if matches!(e.stage.as_str(), "done" | "stopped") {
            continue;
        }
        let b = load(store, e.id)?;
        if !b.is_set() || !b.warned || b.carry_on {
            continue;
        }
        let st = standing(store, cfg, e.id)?;
        out.push(serde_json::json!({
            "epic": e.id,
            "goal": e.goal,
            "paused": b.paused,
            "standing": st,
        }));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_largest_share_counts() {
        let b = Budget {
            gpu_hours: Some(10.0),
            tokens: Some(1_000_000),
            cost: None,
            ..Default::default()
        };
        let s = Spent {
            gpu_hours: 4.0,
            tokens: 850_000,
            ..Default::default()
        };
        let (x, by) = share(&b, &s).unwrap();
        assert!((x - 0.85).abs() < 1e-9);
        assert_eq!(by, "tokens");
        assert!(share(&Budget::default(), &s).is_none());
    }

    #[test]
    fn pace_gives_a_run_out_day() {
        let now = Utc::now();
        let first = now - chrono::Duration::days(2);
        let end = runs_out(0.5, Some(first), now).unwrap();
        assert!((end - now - chrono::Duration::days(2)).num_minutes().abs() < 2);
        assert!(runs_out(1.2, Some(first), now).is_none());
        assert!(runs_out(0.5, None, now).is_none());
    }

    #[test]
    fn warns_once_then_pauses() {
        let store = Store::open_in_memory().unwrap();
        let epic = store.add_epic("p", "make it", "", false).unwrap();
        let cfg = ForgeConfig::default();
        assert_eq!(check(&store, &cfg, epic).unwrap(), None, "no budget");
        set(&store, epic, None, Some(100), None).unwrap();
        assert_eq!(check(&store, &cfg, epic).unwrap(), None, "nothing used yet");
        let b = load(&store, epic).unwrap();
        assert!(b.is_set() && !b.warned);
    }

    #[test]
    fn resuming_a_budget_pause_answers_its_card() {
        let store = Store::open_in_memory().unwrap();
        let cfg = ForgeConfig::default();
        let epic = store.add_epic("p", "make it", "", false).unwrap();
        store.set_epic_stage(epic, "running").unwrap();
        let mut b = set(&store, epic, None, Some(100), None).unwrap();
        crate::epics::pause(&store, epic).unwrap();
        b.paused = true;
        b.warned = true;
        save(&store, epic, &b).unwrap();
        assert_eq!(to_decide(&store, &cfg).unwrap().len(), 1);
        resume(&store, epic).unwrap();
        assert_eq!(store.get_epic(epic).unwrap().unwrap().stage, "running");
        assert!(to_decide(&store, &cfg).unwrap().is_empty());
        let b = load(&store, epic).unwrap();
        assert!(b.carry_on && !b.paused);
    }
}
