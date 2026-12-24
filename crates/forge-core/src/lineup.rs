//! The model line-up: where each model stands, and the way in and out.
//!
//! Every installed model is in one group:
//! - **In use**: the router may pick it. A model *promoted* for some kinds
//!   of work is picked first for them while it fits and is not avoided.
//! - **Specialist**: never the main model; other models call it with
//!   `use_specialist` for what it is good at (driving a browser, reading
//!   pictures…).
//! - **On trial**: the scout is trying it on the bench. Only the bench
//!   uses it.
//! - **Reserve**: kept on the PC but not used by Forge. The avoid list
//!   lands here too.
//! - **Retired**: like Reserve, and offered for removal from the PC.
//!   Forge never deletes a model unless you press Remove.
//!
//! A model you have not moved is In use, unless the avoid list or a scout
//! trial says otherwise. Forge only *suggests* moves (promote and move-out
//! cards); every move is yours.
//!
//! How often a model In use is picked is yours too: **Use less**, **Normal**,
//! **Use more** or **Use a lot**. A model set to use more gets a share of
//! your everyday (low-risk) tasks that it is reasonably good at, even when
//! another model ranks first; one set to use less is passed over for the
//! next best about half the time. "More turns" on a kind of work adds to
//! the share that goes to the models set to use more.
//!
//! Kept as settings, so it needs no database change.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{bail, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::reputation::Avoided;
use crate::store::{ModelRecord, Score, Store, Task};

const KEY: &str = "model_lineup";
/// Most share of one kind of work that goes to other models.
pub const MAX_TURN_SHARE: f64 = 0.5;
/// A model only takes a turn at work it is reasonably good at: its
/// estimate is at least this share of the first pick's.
const TURN_MIN_VALUE: f64 = 0.6;
/// How often a model set to use less is passed over for the next best.
const LESS_SKIP: f64 = 0.5;

/// How often you want a model used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Usage {
    /// Passed over for the next best about half the time.
    Less,
    #[default]
    Normal,
    /// About 1 in 7 of the everyday tasks it is good at.
    More,
    /// About 1 in 3 of the everyday tasks it is good at.
    Lots,
}

impl Usage {
    /// Its share of everyday tasks it is good at, before "More turns".
    pub fn share(self) -> f64 {
        match self {
            Usage::More => 0.15,
            Usage::Lots => 0.3,
            Usage::Less | Usage::Normal => 0.0,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Usage::Less => "use less",
            Usage::Normal => "normal",
            Usage::More => "use more",
            Usage::Lots => "use a lot",
        }
    }
    pub fn parse(s: &str) -> Option<Usage> {
        Some(match s {
            "less" => Usage::Less,
            "normal" => Usage::Normal,
            "more" => Usage::More,
            "lots" => Usage::Lots,
            _ => return None,
        })
    }
}
/// A model not picked this long gets a move-out card.
pub const UNUSED_DAYS: i64 = 30;
/// "Not now" on a card hides it this long.
const SNOOZE_DAYS: i64 = 30;
/// Most cards shown at once.
const MAX_CARDS: usize = 3;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    #[default]
    InUse,
    Specialist,
    OnTrial,
    Reserve,
    Retired,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::InUse => "In use",
            Group::Specialist => "Specialist",
            Group::OnTrial => "On trial",
            Group::Reserve => "Reserve",
            Group::Retired => "Retired",
        }
    }
    /// Whether the router may pick it for ordinary work.
    pub fn routable(self) -> bool {
        self == Group::InUse
    }
}

/// A move you made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Placed {
    pub group: Group,
    /// In use: the kinds of work it is promoted for (picked first).
    #[serde(default)]
    pub promoted_for: Vec<String>,
    /// Your note on why.
    #[serde(default)]
    pub note: String,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lineup {
    /// Models you moved.
    pub placed: BTreeMap<String, Placed>,
    /// Extra share of each kind of work given to the models set to use
    /// more (0 to 0.5).
    pub turns: BTreeMap<String, f64>,
    /// Before 0.62: models ticked "Give it a turn". Read once as Use more.
    pub turn_models: BTreeSet<String>,
    /// How often you want each model used; Normal is not kept.
    pub usage: BTreeMap<String, Usage>,
    /// Cards you said "not now" to, until when.
    pub snoozed: BTreeMap<String, DateTime<Utc>>,
}

pub fn load(store: &Store) -> Result<Lineup> {
    let mut l: Lineup = store
        .get_setting(KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    // A ticked "Give it a turn" box is now Use more.
    for m in std::mem::take(&mut l.turn_models) {
        l.usage.entry(m).or_insert(Usage::More);
    }
    Ok(l)
}

/// How often `model` is to be used.
pub fn usage(l: &Lineup, model: &str) -> Usage {
    l.usage.get(model).copied().unwrap_or_default()
}

pub fn save(store: &Store, l: &Lineup) -> Result<()> {
    store.set_setting(KEY, &serde_json::to_value(l)?)
}

/// Where one model stands and why.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Standing {
    pub model: String,
    pub group: Group,
    pub promoted_for: Vec<String>,
    /// Why it is in that group, in a sentence.
    pub why: String,
    pub note: String,
    /// You moved it (rather than the default).
    pub by_you: bool,
    /// Set to use more or a lot.
    pub takes_turns: bool,
    pub usage: Usage,
}

/// Models the scout is trying now, or has tried and is waiting for your
/// Keep or Remove on: until you answer, only the bench uses them.
pub fn on_trial(store: &Store) -> Result<Vec<String>> {
    Ok(crate::scout::load(store)?
        .trials
        .into_iter()
        .filter(|t| {
            matches!(t.state.as_str(), "waiting" | "downloading" | "on the bench") || t.undecided()
        })
        .map(|t| t.model)
        .collect())
}

/// Where `model` stands.
pub fn standing(l: &Lineup, model: &str, avoided: &[Avoided], trial: &[String]) -> Standing {
    let mut s = Standing {
        model: model.to_string(),
        group: Group::InUse,
        promoted_for: Vec::new(),
        why: "Installed; Forge may pick it when it is the best fit.".into(),
        note: String::new(),
        by_you: false,
        takes_turns: usage(l, model).share() > 0.0,
        usage: usage(l, model),
    };
    if let Some(p) = l.placed.get(model) {
        s.group = p.group;
        s.promoted_for = p.promoted_for.clone();
        s.note = p.note.clone();
        s.by_you = true;
        s.why = match p.group {
            Group::InUse if !p.promoted_for.is_empty() => {
                format!("You promoted it for {}.", p.promoted_for.join(", "))
            }
            Group::InUse => "You put it in use.".into(),
            Group::Specialist => "You made it a specialist: other models call on it.".into(),
            Group::OnTrial => "You put it on trial: only the bench uses it.".into(),
            Group::Reserve => "You put it in reserve: kept on the PC, not used.".into(),
            Group::Retired => "You retired it: not used, and can be removed from the PC.".into(),
        };
        return s;
    }
    if trial.iter().any(|t| t == model) {
        s.group = Group::OnTrial;
        s.why = "The model scout is trying it, or waits for your Keep or Remove: until then only the bench uses it.".into();
    } else if let Some(a) = avoided
        .iter()
        .find(|a| crate::reputation::names(&a.model, model))
    {
        s.group = Group::Reserve;
        s.why = format!("On the avoid list: {}.", a.reason);
    }
    s
}

/// Models the router must not pick for ordinary work, with why: the
/// avoid list plus specialists, models on trial, in reserve or retired.
/// A model you put In use overrides the avoid list.
pub fn never(l: &Lineup, avoided: &[Avoided], trial: &[String]) -> Vec<Avoided> {
    let mut out: Vec<Avoided> = avoided
        .iter()
        .filter(|a| {
            !l.placed
                .iter()
                .any(|(m, p)| p.group == Group::InUse && crate::reputation::names(&a.model, m))
        })
        .cloned()
        .collect();
    for (m, p) in &l.placed {
        if !p.group.routable() {
            out.push(Avoided {
                model: m.clone(),
                reason: format!("in the line-up as {}", p.group.label().to_lowercase()),
                by: "you".into(),
            });
        }
    }
    for m in trial {
        if !l.placed.contains_key(m) {
            out.push(Avoided {
                model: m.clone(),
                reason: "on trial: only the bench uses it".into(),
                by: "scout".into(),
            });
        }
    }
    out
}

/// The model promoted for a kind of work, newest promotion first.
pub fn promoted(l: &Lineup, skill: &str) -> Option<String> {
    l.placed
        .iter()
        .filter(|(_, p)| p.group == Group::InUse && p.promoted_for.iter().any(|s| s == skill))
        .max_by_key(|(_, p)| p.at)
        .map(|(m, _)| m.clone())
}

/// Move a model. Promoting needs at least one kind of work.
pub fn place(
    store: &Store,
    model: &str,
    group: Group,
    promoted_for: Vec<String>,
    note: &str,
) -> Result<Lineup> {
    let model = model.trim();
    if model.is_empty() {
        bail!("say which model to move");
    }
    for s in &promoted_for {
        if !crate::reputation::SKILLS.contains(&s.as_str()) {
            bail!(
                "'{s}' is not a kind of work Forge knows; use one of {}",
                crate::reputation::SKILLS.join(", ")
            );
        }
    }
    let mut l = load(store)?;
    // One model is picked first for each kind of work: promoting this one
    // takes those kinds from any other.
    if group == Group::InUse {
        for (_, p) in l.placed.iter_mut().filter(|(m, _)| *m != model) {
            p.promoted_for.retain(|s| !promoted_for.contains(s));
        }
    }
    l.placed.insert(
        model.to_string(),
        Placed {
            group,
            promoted_for: if group == Group::InUse {
                promoted_for
            } else {
                Vec::new()
            },
            note: note.trim().to_string(),
            at: Utc::now(),
        },
    );
    // Cards about this model are settled by the move.
    l.snoozed.retain(|k, _| !k.ends_with(&format!(":{model}")));
    save(store, &l)?;
    Ok(l)
}

/// The models a promotion of `model` for `skills` would replace, with the
/// kind of work each loses.
pub fn replaces(l: &Lineup, model: &str, skills: &[String]) -> Vec<(String, String)> {
    l.placed
        .iter()
        .filter(|(m, p)| *m != model && p.group == Group::InUse)
        .flat_map(|(m, p)| {
            p.promoted_for
                .iter()
                .filter(|s| skills.contains(s))
                .map(move |s| (s.clone(), m.clone()))
        })
        .collect()
}

/// Which model is promoted for each kind of work, and since when.
pub fn promotions(l: &Lineup) -> BTreeMap<String, (String, DateTime<Utc>)> {
    let mut out = BTreeMap::new();
    for s in crate::reputation::SKILLS {
        if let Some(m) = promoted(l, s) {
            let at = l.placed.get(&m).map_or_else(Utc::now, |p| p.at);
            out.insert(s.to_string(), (m, at));
        }
    }
    out
}

/// Take back a model's promotion for one kind of work (all, when `skill`
/// is empty). It stays In use.
pub fn unpromote(store: &Store, model: &str, skill: &str) -> Result<Lineup> {
    let mut l = load(store)?;
    if let Some(p) = l.placed.get_mut(model) {
        p.promoted_for.retain(|s| !skill.is_empty() && s != skill);
        p.at = Utc::now();
    }
    l.snoozed.retain(|k, _| !k.ends_with(&format!(":{model}")));
    save(store, &l)?;
    Ok(l)
}

/// A model removed from the PC leaves the line-up: its group, promotions
/// and turns.
pub fn forget(store: &Store, model: &str) -> Result<()> {
    let mut l = load(store)?;
    let had = l.placed.remove(model).is_some() | l.usage.remove(model).is_some();
    if had {
        save(store, &l)?;
    }
    Ok(())
}

/// Back to where Forge would put it on its own.
pub fn unplace(store: &Store, model: &str) -> Result<Lineup> {
    let mut l = load(store)?;
    l.placed.remove(model);
    save(store, &l)?;
    Ok(l)
}

/// Set the share of one kind of work other models get (0 turns it off).
pub fn set_turn(store: &Store, skill: &str, share: f64) -> Result<Lineup> {
    if !crate::reputation::SKILLS.contains(&skill) {
        bail!("'{skill}' is not a kind of work Forge knows");
    }
    let mut l = load(store)?;
    let share = share.clamp(0.0, MAX_TURN_SHARE);
    if share <= 0.0 {
        l.turns.remove(skill);
    } else {
        l.turns.insert(skill.to_string(), share);
    }
    save(store, &l)?;
    Ok(l)
}

/// Set how often a model is used.
pub fn set_usage(store: &Store, model: &str, u: Usage) -> Result<Lineup> {
    let model = model.trim();
    if model.is_empty() {
        bail!("say which model");
    }
    let mut l = load(store)?;
    if u == Usage::Normal {
        l.usage.remove(model);
    } else {
        l.usage.insert(model.to_string(), u);
    }
    save(store, &l)?;
    Ok(l)
}

/// Switch a model's turns on (Use more) or off (Normal). Kept for the
/// old "Give it a turn" call.
pub fn set_takes_turns(store: &Store, model: &str, on: bool) -> Result<Lineup> {
    set_usage(store, model, if on { Usage::More } else { Usage::Normal })
}

/// Whether a task is low-risk enough to give another model a turn: your
/// own single task, not an epic step, a split part, a bench task or one
/// whose work merges by itself (the builder profile).
pub fn may_take_turn(task: &Task) -> bool {
    task.epic_id.is_none()
        && task.parent_id.is_none()
        && !crate::bench::is_bench(task)
        && task.profile.as_deref() != Some("builder")
}

/// The model that gets a turn, if this one goes to another model: among
/// the usable ones set to use more that are reasonably good at this work
/// (`usable` is best first, with each one's estimate), each gets its own
/// share, plus "More turns" for this kind of work split between them in
/// the same proportion. All together never more than half. `roll` is a
/// number in [0, 1).
pub fn turn_for(
    l: &Lineup,
    skill: &str,
    usable: &[(String, f64)],
    best: &str,
    roll: f64,
) -> Option<String> {
    let top = usable
        .iter()
        .find(|(m, _)| m == best)
        .or(usable.first())
        .map_or(0.0, |(_, v)| *v);
    let takers: Vec<(&String, f64)> = usable
        .iter()
        .filter(|(m, v)| m != best && *v >= top * TURN_MIN_VALUE)
        .map(|(m, _)| (m, usage(l, m).share()))
        .filter(|(_, w)| *w > 0.0)
        .collect();
    let weight: f64 = takers.iter().map(|(_, w)| w).sum();
    if weight <= 0.0 {
        return None;
    }
    let total = turn_share(l, skill, weight);
    if roll >= total {
        return None;
    }
    // Walk the shares to find whose slice the roll fell in.
    let mut at = roll / total * weight;
    for (m, w) in &takers {
        if at < *w {
            return Some((*m).clone());
        }
        at -= w;
    }
    takers.last().map(|(m, _)| (*m).clone())
}

/// The share of this kind of work that goes to models set to use more,
/// whose own shares add up to `weight`.
pub fn turn_share(l: &Lineup, skill: &str, weight: f64) -> f64 {
    if weight <= 0.0 {
        return 0.0;
    }
    (weight + l.turns.get(skill).copied().unwrap_or(0.0)).min(MAX_TURN_SHARE)
}

/// Apply the line-up to the router's choice: a model promoted for this kind
/// of work is picked when it is usable, a share of low-risk work goes to
/// the models set to use more, and a model set to use less is passed over
/// about half the time (any task but a bench one). A run that is already trying a
/// model to learn (on the bench) is left alone.
pub fn steer(l: &Lineup, c: &mut crate::router::Choice, task: Option<&Task>, roll: f64) {
    if c.trying || c.skill.is_empty() {
        return;
    }
    let usable: Vec<(String, f64)> = c
        .ranking
        .iter()
        .filter(|x| x.excluded.is_none())
        .map(|x| (x.model.clone(), x.value))
        .collect();
    let promo = promoted(l, &c.skill);
    if let Some(p) = promo.clone() {
        if p == c.model {
            c.why = format!("promoted for {} in the line-up; {}", c.skill, c.why);
        } else if usable.iter().any(|(m, _)| *m == p) {
            c.why = format!(
                "promoted for {} in the line-up (the router would have picked {})",
                c.skill, c.model
            );
            c.model = p;
        }
    }
    if task.is_some_and(may_take_turn) {
        if let Some(t) = turn_for(l, &c.skill, &usable, &c.model, roll) {
            c.why = format!(
                "giving {t} a turn at {} (you set it to {}; {} would have been picked)",
                c.skill,
                usage(l, &t).label(),
                c.model
            );
            c.model = t;
            c.trying = true;
            return;
        }
    }
    // Use less: passed over for the next best about half the time, unless
    // you promoted it for this work. The bench is left alone.
    let Some(task) = task else { return };
    if crate::bench::is_bench(task)
        || usage(l, &c.model) != Usage::Less
        || promo.as_deref() == Some(c.model.as_str())
    {
        return;
    }
    let taken = turn_share(
        l,
        &c.skill,
        usable
            .iter()
            .filter(|(m, _)| *m != c.model)
            .map(|(m, _)| usage(l, m).share())
            .sum(),
    );
    let roll = if may_take_turn(task) && taken < 1.0 {
        (roll - taken).max(0.0) / (1.0 - taken)
    } else {
        roll
    };
    if roll >= LESS_SKIP {
        return;
    }
    if let Some((next, _)) = usable
        .iter()
        .find(|(m, _)| *m != c.model && usage(l, m) != Usage::Less)
    {
        c.why = format!(
            "you set {} to use less, so {next} takes this one ({})",
            c.model, c.why
        );
        c.model = next.clone();
    }
}

/// A move Forge suggests. Every move needs your yes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Card {
    /// `promote:<model>` or `out:<model>`, for "not now".
    pub key: String,
    pub model: String,
    /// "promote" or "move-out".
    pub kind: String,
    pub title: String,
    pub why: String,
    /// The kind of work to promote it for, or the group to move it to.
    pub suggest: String,
}

/// Cards for moves worth making:
/// - promote: the bench says Yes for a model (see verdict.rs), unless the
///   scout's own Keep or Remove card already asks about it;
/// - move out: a promoted model the bench now says Undo? for, a model In
///   use that has not been picked for 30 days although it has been on the
///   PC that long, or one with a near twin that does better.
pub fn cards(store: &Store, installed: &[ModelRecord]) -> Result<Vec<Card>> {
    let l = load(store)?;
    let now = Utc::now();
    let snoozed = |k: &str| l.snoozed.get(k).is_some_and(|until| *until > now);
    let scores = store.scorecards(None)?;
    let avoided =
        crate::reputation::avoided(&crate::reputation::load_avoid(store)?, installed, &scores);
    let trial = on_trial(store)?;
    let verdicts: HashMap<String, crate::verdict::Verdict> = crate::verdict::all(store, installed)?
        .into_iter()
        .map(|v| (v.model.clone(), v))
        .collect();
    let last_runs = store.last_run_by_model()?;
    let names: Vec<String> = installed.iter().map(|m| m.name.clone()).collect();
    let mut out = Vec::new();
    for m in installed {
        if m.capabilities.iter().any(|c| c == "embedding") {
            continue;
        }
        let st = standing(&l, &m.name, &avoided, &trial);
        let promote_key = format!("promote:{}", m.name);
        let out_key = format!("out:{}", m.name);
        if let Some(v) = verdicts.get(&m.name) {
            use crate::verdict::Answer;
            let skill = v.skill.clone().unwrap_or_else(|| "general".into());
            if v.answer == Answer::Yes
                && !v.trial_undecided
                && !st.promoted_for.contains(&skill)
                && st.group != Group::Retired
                && !snoozed(&promote_key)
            {
                out.push(Card {
                    key: promote_key,
                    model: m.name.clone(),
                    kind: "promote".into(),
                    title: format!(
                        "Bench says Yes: {} for {}",
                        m.name,
                        crate::reputation::skill_label(&skill)
                    ),
                    why: match &v.replaces {
                        Some(r) => format!("{} Promoting it replaces {r} for that work.", v.why),
                        None => v.why.clone(),
                    },
                    suggest: skill,
                });
                continue;
            }
            if v.answer == Answer::Undo && !snoozed(&out_key) {
                out.push(Card {
                    key: out_key,
                    model: m.name.clone(),
                    kind: "move-out".into(),
                    title: format!("Undo the promotion of {}?", m.name),
                    why: v.why.clone(),
                    suggest: "unpromote".into(),
                });
                continue;
            }
        }
        if st.group != Group::InUse || snoozed(&out_key) {
            continue;
        }
        let cutoff = now - Duration::days(UNUSED_DAYS);
        let unused = m.first_seen < cutoff && last_runs.get(&m.name).is_none_or(|at| *at < cutoff);
        if unused {
            out.push(Card {
                key: out_key,
                model: m.name.clone(),
                kind: "move-out".into(),
                title: format!("Move {} to Reserve?", m.name),
                why: format!(
                    "Forge hasn't picked it for {UNUSED_DAYS} days. In Reserve it stays on the PC but out of the way; nothing is deleted."
                ),
                suggest: "reserve".into(),
            });
            continue;
        }
        let value = |name: &str| {
            let mine: Vec<&Score> = scores.iter().filter(|s| s.model == name).collect();
            let runs: i64 = mine.iter().map(|s| s.runs).sum();
            let done: i64 = mine.iter().map(|s| s.done).sum();
            (runs >= 6).then_some(done as f64 / runs as f64)
        };
        if let Some(mine) = value(&m.name) {
            let twins = crate::variety::twins_of(store, &m.name, &names)?;
            if let Some((t, v)) = twins
                .iter()
                .filter_map(|t| value(t).map(|v| (t, v)))
                .find(|(_, v)| *v > mine + 0.1)
            {
                out.push(Card {
                    key: out_key,
                    model: m.name.clone(),
                    kind: "move-out".into(),
                    title: format!("Move {} to Reserve?", m.name),
                    why: format!(
                        "{t} answers much like it (a near twin on the variety map) and finishes more of its work ({:.0}% against {:.0}%).",
                        v * 100.0,
                        mine * 100.0
                    ),
                    suggest: "reserve".into(),
                });
            }
        }
    }
    out.truncate(MAX_CARDS);
    Ok(out)
}

/// "Not now" on a card.
pub fn snooze(store: &Store, key: &str) -> Result<()> {
    let mut l = load(store)?;
    l.snoozed
        .insert(key.to_string(), Utc::now() + Duration::days(SNOOZE_DAYS));
    save(store, &l)
}

/// The whole line-up for the Models page.
pub fn all(store: &Store, installed: &[ModelRecord]) -> Result<Vec<Standing>> {
    let l = load(store)?;
    let scores = store.scorecards(None)?;
    let avoided =
        crate::reputation::avoided(&crate::reputation::load_avoid(store)?, installed, &scores);
    let trial = on_trial(store)?;
    let mut seen: HashMap<&str, ()> = HashMap::new();
    let mut out = Vec::new();
    for m in installed {
        if m.capabilities.iter().any(|c| c == "embedding") || seen.insert(&m.name, ()).is_some() {
            continue;
        }
        out.push(standing(&l, &m.name, &avoided, &trial));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn avoided(m: &str) -> Avoided {
        Avoided {
            model: m.into(),
            reason: "too small".into(),
            by: "reputation".into(),
        }
    }

    #[test]
    fn a_model_stands_where_you_put_it_else_where_forge_would() {
        let store = Store::open_in_memory().unwrap();
        let l = load(&store).unwrap();
        let avoid = [avoided("tiny:1b")];
        assert_eq!(standing(&l, "qwen3:8b", &avoid, &[]).group, Group::InUse);
        assert_eq!(standing(&l, "tiny:1b", &avoid, &[]).group, Group::Reserve);
        assert_eq!(
            standing(&l, "new:9b", &avoid, &["new:9b".into()]).group,
            Group::OnTrial
        );

        // Your moves win, and an avoided model you put In use is allowed.
        place(
            &store,
            "tiny:1b",
            Group::InUse,
            vec![],
            "it's fine for sums",
        )
        .unwrap();
        place(&store, "molmoweb2:4b", Group::Specialist, vec![], "").unwrap();
        place(&store, "qwen3:8b", Group::InUse, vec!["coding".into()], "").unwrap();
        assert!(place(&store, "x", Group::InUse, vec!["juggling".into()], "").is_err());
        let l = load(&store).unwrap();
        assert_eq!(standing(&l, "tiny:1b", &avoid, &[]).group, Group::InUse);
        let never = never(&l, &avoid, &["new:9b".into()]);
        let names: Vec<&str> = never.iter().map(|a| a.model.as_str()).collect();
        assert!(!names.contains(&"tiny:1b"), "{names:?}");
        assert!(names.contains(&"molmoweb2:4b"));
        assert!(names.contains(&"new:9b"));
        assert_eq!(promoted(&l, "coding").as_deref(), Some("qwen3:8b"));
        assert_eq!(promoted(&l, "writing"), None);

        unplace(&store, "tiny:1b").unwrap();
        let l = load(&store).unwrap();
        assert_eq!(standing(&l, "tiny:1b", &avoid, &[]).group, Group::Reserve);
    }

    #[test]
    fn one_model_is_promoted_for_each_kind_of_work() {
        let store = Store::open_in_memory().unwrap();
        place(
            &store,
            "a",
            Group::InUse,
            vec!["coding".into(), "writing".into()],
            "",
        )
        .unwrap();
        let l = load(&store).unwrap();
        assert_eq!(
            replaces(&l, "b", &["coding".into()]),
            vec![("coding".to_string(), "a".to_string())]
        );
        place(&store, "b", Group::InUse, vec!["coding".into()], "").unwrap();
        let l = load(&store).unwrap();
        assert_eq!(promoted(&l, "coding").as_deref(), Some("b"));
        assert_eq!(promoted(&l, "writing").as_deref(), Some("a"));
        assert_eq!(l.placed["a"].promoted_for, vec!["writing".to_string()]);
        let p = promotions(&l);
        assert_eq!(p.len(), 2);

        // Undo one kind, then all; the model stays in use.
        unpromote(&store, "a", "writing").unwrap();
        let l = load(&store).unwrap();
        assert_eq!(promoted(&l, "writing"), None);
        assert_eq!(l.placed["a"].group, Group::InUse);
        unpromote(&store, "b", "").unwrap();
        assert!(promotions(&load(&store).unwrap()).is_empty());

        // A removed model leaves the line-up.
        place(&store, "b", Group::InUse, vec!["coding".into()], "").unwrap();
        set_takes_turns(&store, "b", true).unwrap();
        forget(&store, "b").unwrap();
        let l = load(&store).unwrap();
        assert!(!l.placed.contains_key("b") && !l.usage.contains_key("b"));
    }

    #[test]
    fn a_tried_model_waiting_for_you_stays_on_trial() {
        let store = Store::open_in_memory().unwrap();
        let mut s = crate::scout::load(&store).unwrap();
        let mut t = crate::scout::Trial::new("new:9b", None, "fills a gap");
        t.state = "tried".into();
        s.trials.push(t);
        crate::scout::save(&store, &s).unwrap();
        let trial = on_trial(&store).unwrap();
        assert_eq!(trial, vec!["new:9b".to_string()]);
        let l = load(&store).unwrap();
        assert_eq!(standing(&l, "new:9b", &[], &trial).group, Group::OnTrial);
        assert!(never(&l, &[], &trial).iter().any(|a| a.model == "new:9b"));
        crate::scout::decide(&store, "new:9b", true).unwrap();
        assert!(on_trial(&store).unwrap().is_empty());
    }

    #[test]
    fn models_set_to_use_more_get_a_turn() {
        let store = Store::open_in_memory().unwrap();
        set_turn(&store, "coding", 0.9).unwrap();
        let l = load(&store).unwrap();
        assert_eq!(l.turns["coding"], MAX_TURN_SHARE);
        let usable = vec![
            ("best".to_string(), 0.8),
            ("b".into(), 0.7),
            ("c".into(), 0.6),
            ("weak".into(), 0.2),
        ];
        // Nobody set to use more: no turn.
        assert_eq!(turn_for(&l, "coding", &usable, "best", 0.1), None);
        set_usage(&store, "b", Usage::More).unwrap();
        set_usage(&store, "c", Usage::Lots).unwrap();
        set_usage(&store, "weak", Usage::Lots).unwrap();
        let l = load(&store).unwrap();
        // Half the work goes to b and c, a third of it to b; never to a
        // model much weaker at it.
        assert_eq!(
            turn_for(&l, "coding", &usable, "best", 0.1).as_deref(),
            Some("b")
        );
        assert_eq!(
            turn_for(&l, "coding", &usable, "best", 0.3).as_deref(),
            Some("c")
        );
        assert_eq!(turn_for(&l, "coding", &usable, "best", 0.6), None);
        // Without More turns for writing, their own shares: 0.15 + 0.3.
        assert_eq!(
            turn_for(&l, "writing", &usable, "best", 0.4).as_deref(),
            Some("c")
        );
        assert_eq!(turn_for(&l, "writing", &usable, "best", 0.46), None);
        // Normal again: off.
        set_usage(&store, "b", Usage::Normal).unwrap();
        set_usage(&store, "c", Usage::Normal).unwrap();
        assert_eq!(
            turn_for(&load(&store).unwrap(), "coding", &usable, "best", 0.0),
            None
        );
    }

    #[test]
    fn an_old_ticked_box_reads_as_use_more() {
        let store = Store::open_in_memory().unwrap();
        store
            .set_setting(
                KEY,
                &serde_json::json!({"turn_models": ["b"], "turns": {"coding": 0.2}}),
            )
            .unwrap();
        let l = load(&store).unwrap();
        assert_eq!(usage(&l, "b"), Usage::More);
        assert!(l.turn_models.is_empty());
        assert!(standing(&l, "b", &[], &[]).takes_turns);
    }

    #[test]
    fn a_model_set_to_use_less_is_passed_over_half_the_time() {
        let store = Store::open_in_memory().unwrap();
        let task = store
            .add_task(&crate::store::NewTask {
                project: "p".into(),
                title: "Fix the bug".into(),
                ..Default::default()
            })
            .unwrap();
        set_usage(&store, "best", Usage::Less).unwrap();
        let l = load(&store).unwrap();
        let mut c = choice("best");
        steer(&l, &mut c, Some(&task), 0.2);
        assert_eq!(c.model, "promo");
        assert!(c.why.contains("use less"), "{}", c.why);
        let mut c = choice("best");
        steer(&l, &mut c, Some(&task), 0.7);
        assert_eq!(c.model, "best");
        // Not on the Models page's table, nor when you promoted it.
        let mut c = choice("best");
        steer(&l, &mut c, None, 0.2);
        assert_eq!(c.model, "best");
        place(&store, "best", Group::InUse, vec!["coding".into()], "").unwrap();
        let mut c = choice("best");
        steer(&load(&store).unwrap(), &mut c, Some(&task), 0.2);
        assert_eq!(c.model, "best");
    }

    fn choice(model: &str) -> crate::router::Choice {
        let cand = |m: &str, runs| crate::router::Candidate {
            model: m.into(),
            size_mb: None,
            loaded: false,
            runs,
            done: runs,
            value: 0.5,
            prior: 0.5,
            basis: String::new(),
            tokens_per_second: None,
            excluded: None,
        };
        crate::router::Choice {
            model: model.into(),
            why: "best for coding".into(),
            skill: "coding".into(),
            trying: false,
            ranking: vec![cand("best", 20), cand("promo", 4), cand("fresh", 1)],
        }
    }

    #[test]
    fn promotions_and_turns_steer_the_router() {
        let store = Store::open_in_memory().unwrap();
        let task = store
            .add_task(&crate::store::NewTask {
                project: "p".into(),
                title: "Fix the bug".into(),
                ..Default::default()
            })
            .unwrap();
        let mut c = choice("best");
        steer(&load(&store).unwrap(), &mut c, Some(&task), 0.0);
        assert_eq!(c.model, "best");

        place(&store, "promo", Group::InUse, vec!["coding".into()], "").unwrap();
        let mut c = choice("best");
        steer(&load(&store).unwrap(), &mut c, Some(&task), 0.9);
        assert_eq!(c.model, "promo");
        assert!(c.why.contains("promoted for coding"), "{}", c.why);

        set_turn(&store, "coding", 0.3).unwrap();
        set_usage(&store, "fresh", Usage::More).unwrap();
        let l = load(&store).unwrap();
        let mut c = choice("best");
        steer(&l, &mut c, Some(&task), 0.1);
        assert_eq!(c.model, "fresh");
        assert!(c.why.contains("giving fresh a turn"), "{}", c.why);
        // Not on the Models page's table, which passes no task.
        let mut c = choice("best");
        steer(&l, &mut c, None, 0.1);
        assert_eq!(c.model, "promo");
    }

    #[test]
    fn only_low_risk_tasks_take_turns() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&crate::store::NewTask {
                project: "p".into(),
                title: "Write a poem".into(),
                ..Default::default()
            })
            .unwrap();
        assert!(may_take_turn(&t));
        let mut step = t.clone();
        step.epic_id = Some(1);
        assert!(!may_take_turn(&step));
        let mut merges = t;
        merges.profile = Some("builder".into());
        assert!(!may_take_turn(&merges));
    }
}
