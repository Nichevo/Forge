//! Holdout for look-back fixes, and playbooks drafted from good runs.
//!
//! A fix the look back suggests (a rule, sending a kind of work to the
//! cloud, avoiding a model) is drawn from some tasks. Whether it helps
//! there says little about the rest. So when you apply one, Forge also
//! runs again a held-back half of your good past tasks that the finding
//! did not come from, with the fix in place, and compares their scores
//! with before. The fix stays only if they don't get worse; otherwise it
//! is taken back and the finding says why.
//!
//! Playbooks: a good finished task that was split into steps with roles is
//! a recipe that worked. The look back drafts it as a playbook you can keep;
//! a kept draft lists with the others and starts the same way.

use std::collections::HashSet;

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::backend::ForgeConfig;
use crate::roles::{Playbook, Step};
use crate::store::{Finding, NewFinding, NewTask, Store, Task, TaskStatus};

const TRIALS: &str = "lookback_trials";
const PLAYBOOKS: &str = "drafted_playbooks";
/// The most the held-back tasks' average score may drop for a fix to stay.
pub const MAX_DROP: f64 = 0.5;
/// Fewer held-back tasks than this and the fix is applied without a test.
pub const MIN_HOLDOUT: usize = 2;
/// The most held-back tasks run for one fix.
pub const MAX_HOLDOUT: usize = 6;
/// After this long, a trial is judged on what was scored.
const GIVE_UP_DAYS: i64 = 3;

/// One fix on trial.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Trial {
    pub finding: i64,
    pub batch: String,
    /// The fix option that was applied, to take it back.
    pub option: Value,
    /// (past task, its replay, its score before).
    pub pairs: Vec<(i64, i64, f64)>,
    pub started: DateTime<Utc>,
    /// Set once judged: what happened, in words.
    pub verdict: Option<String>,
    pub kept: Option<bool>,
}

pub fn trials(store: &Store) -> Result<Vec<Trial>> {
    Ok(store
        .get_setting(TRIALS)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

fn save_trials(store: &Store, t: &[Trial]) -> Result<()> {
    // Keep the open ones and the last 30 judged.
    let mut keep: Vec<Trial> = t.iter().filter(|x| x.verdict.is_none()).cloned().collect();
    let mut judged: Vec<Trial> = t.iter().filter(|x| x.verdict.is_some()).cloned().collect();
    judged.sort_by_key(|x| std::cmp::Reverse(x.started));
    judged.truncate(30);
    keep.extend(judged);
    store.set_setting(TRIALS, &json!(keep))
}

/// How good a past task was: its best review score, or 8 for a thumbs up.
fn score_before(
    store: &Store,
    task: &Task,
    liked: &HashSet<i64>,
    grades: &std::collections::HashMap<i64, crate::store::Grade>,
) -> Result<Option<f64>> {
    let mut best: Option<f64> = None;
    for r in store.list_runs(Some(task.id))? {
        let s = grades
            .get(&r.id)
            .and_then(|g| g.score)
            .or(liked.contains(&r.id).then_some(8.0));
        if let Some(s) = s {
            best = Some(best.map_or(s, |b: f64| b.max(s)));
        }
    }
    Ok(best)
}

/// The held-back half: good past tasks the finding did not come from,
/// every other one, at most `MAX_HOLDOUT`.
pub fn held_back(candidates: &[Task], from: &[i64]) -> Vec<Task> {
    candidates
        .iter()
        .filter(|t| !from.contains(&t.id))
        .enumerate()
        .filter(|(i, _)| i % 2 == 0)
        .map(|(_, t)| t.clone())
        .take(MAX_HOLDOUT)
        .collect()
}

/// Start a trial for an applied fix: queue the held-back tasks to run
/// again. `None` when there are too few good past tasks to hold back.
pub fn start(
    store: &Store,
    cfg: &ForgeConfig,
    f: &Finding,
    option: &Value,
) -> Result<Option<usize>> {
    if !matches!(option["kind"].as_str(), Some("rule" | "always" | "avoid")) {
        return Ok(None);
    }
    let candidates = crate::lookback::replay_candidates(store, cfg, MAX_HOLDOUT * 3)?;
    let hold = held_back(&candidates, &f.tasks);
    if hold.len() < MIN_HOLDOUT {
        return Ok(None);
    }
    let liked: HashSet<i64> = store.thumbs_up_runs()?.into_iter().collect();
    let grades = store.latest_grades()?;
    let batch = format!(
        "replay-holdout-f{}-{}",
        f.id,
        Utc::now().format("%Y%m%d%H%M")
    );
    let mut pairs = Vec::new();
    for t in &hold {
        let Some(before) = score_before(store, t, &liked, &grades)? else {
            continue;
        };
        let r = store.add_task(&NewTask {
            project: t.project.clone(),
            title: format!("[replay] {}", t.title),
            spec: t.spec.clone(),
            kind: Some(t.kind.clone()),
            profile: t.profile.clone(),
            reviewer: t.reviewer.clone(),
            role: t.role.clone(),
            batch: Some(batch.clone()),
            queued: true,
            ..Default::default()
        })?;
        pairs.push((t.id, r.id, before));
    }
    if pairs.len() < MIN_HOLDOUT {
        // Too few had a score to compare with: drop the queued replays.
        for (_, r, _) in &pairs {
            store.set_task_status(*r, TaskStatus::Cancelled)?;
        }
        return Ok(None);
    }
    store.set_lookback_finding_replay(f.id, &batch)?;
    store.decide_lookback_finding(f.id, "on trial")?;
    let mut all = trials(store)?;
    all.push(Trial {
        finding: f.id,
        batch,
        option: option.clone(),
        pairs: pairs.clone(),
        started: Utc::now(),
        verdict: None,
        kept: None,
    });
    save_trials(store, &all)?;
    Ok(Some(pairs.len()))
}

/// The average before and after for a trial's pairs that have an answer:
/// a replay that failed counts as 0; one not scored yet, or cancelled, is
/// left out.
/// Also whether every replay is finished and scored.
fn compare(store: &Store, t: &Trial) -> Result<(f64, f64, usize, bool)> {
    let grades = store.latest_grades()?;
    let (mut before, mut after, mut n, mut all) = (0.0, 0.0, 0usize, true);
    for (_, replay, base) in &t.pairs {
        let Some(task) = store.get_task(*replay)? else {
            continue;
        };
        let now = match task.status {
            // A replay you cancelled says nothing about the fix.
            TaskStatus::Cancelled => continue,
            TaskStatus::Failed => Some(0.0),
            TaskStatus::Done => store
                .list_runs(Some(task.id))?
                .iter()
                .find_map(|r| grades.get(&r.id).and_then(|g| g.score)),
            _ => None,
        };
        match now {
            Some(s) => {
                before += base;
                after += s;
                n += 1;
            }
            None => all = false,
        }
    }
    if n == 0 {
        return Ok((0.0, 0.0, 0, all));
    }
    Ok((before / n as f64, after / n as f64, n, all))
}

/// Take a fix back.
fn undo(store: &Store, option: &Value) -> Result<()> {
    match option["kind"].as_str().unwrap_or("") {
        "rule" => {
            let mut rules = crate::rules::Rules::load(store)?;
            rules.remove(
                option["project"].as_str(),
                option["text"].as_str().unwrap_or(""),
            );
            rules.save(store)?;
        }
        "always" => {
            let skill = option["skill"].as_str().unwrap_or("");
            let mut s = crate::feedback::load(store)?;
            s.always.retain(|k| k != skill);
            crate::feedback::save(store, &s)?;
        }
        "avoid" => {
            let model = option["model"].as_str().unwrap_or("");
            let mut a = crate::reputation::load_avoid(store)?;
            a.avoid.retain(|e| e.model != model);
            crate::reputation::save_avoid(store, &a)?;
        }
        _ => {}
    }
    Ok(())
}

/// Judge the trials whose replays are in (or that waited too long): keep
/// each fix whose held-back tasks didn't get worse, take back the rest.
/// Returns what happened, one line each, for a notice.
pub fn judge(store: &Store) -> Result<Vec<String>> {
    let mut all = trials(store)?;
    let mut said = Vec::new();
    for t in all.iter_mut().filter(|t| t.verdict.is_none()) {
        let (before, after, n, done) = compare(store, t)?;
        let late = Utc::now() - t.started > Duration::days(GIVE_UP_DAYS);
        if !done && !late {
            continue;
        }
        // Judged late: replays that never ran are not needed any more.
        for (_, replay, _) in &t.pairs {
            if let Some(r) = store.get_task(*replay)? {
                if matches!(
                    r.status,
                    TaskStatus::Queued | TaskStatus::Ready | TaskStatus::HandedBack
                ) {
                    store.set_task_status(r.id, TaskStatus::Cancelled)?;
                }
            }
        }
        let title = store
            .get_lookback_finding(t.finding)?
            .map_or_else(|| format!("finding {}", t.finding), |f| f.title);
        if n == 0 {
            t.verdict = Some(
                "kept: none of the held-back tasks could be scored, so it stays as you applied it"
                    .into(),
            );
            t.kept = Some(true);
            store.decide_lookback_finding(t.finding, "applied")?;
            said.push(format!(
                "Kept \"{title}\": the held-back tasks could not be scored."
            ));
            continue;
        }
        if after + MAX_DROP >= before {
            t.verdict = Some(format!(
                "kept: {n} held-back tasks scored {after:.1} with it, {before:.1} before"
            ));
            t.kept = Some(true);
            store.decide_lookback_finding(t.finding, "kept")?;
            said.push(format!(
                "Kept \"{title}\": held-back tasks scored {after:.1} (before {before:.1})."
            ));
        } else {
            undo(store, &t.option)?;
            t.verdict = Some(format!(
                "taken back: {n} held-back tasks scored {after:.1} with it, down from {before:.1}"
            ));
            t.kept = Some(false);
            store.decide_lookback_finding(t.finding, "undone")?;
            said.push(format!(
                "Took back \"{title}\": held-back tasks got worse ({before:.1} → {after:.1})."
            ));
        }
    }
    save_trials(store, &all)?;
    Ok(said)
}

// ---------- playbooks drafted from good runs ----------

pub fn drafted(store: &Store) -> Result<Vec<Playbook>> {
    Ok(store
        .get_setting(PLAYBOOKS)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn keep_playbook(store: &Store, p: Playbook) -> Result<()> {
    let mut all = drafted(store)?;
    all.retain(|x| x.name != p.name);
    all.push(p);
    store.set_setting(PLAYBOOKS, &json!(all))
}

pub fn remove_playbook(store: &Store, name: &str) -> Result<bool> {
    let mut all = drafted(store)?;
    let before = all.len();
    all.retain(|x| x.name != name);
    store.set_setting(PLAYBOOKS, &json!(all))?;
    Ok(all.len() != before)
}

/// Your playbooks from forge.toml and the ones you kept from drafts.
pub fn custom_playbooks(store: &Store, cfg: &ForgeConfig) -> Vec<Playbook> {
    let mut all = cfg.playbooks.clone();
    for p in drafted(store).unwrap_or_default() {
        if !all.iter().any(|x| x.name == p.name) {
            all.push(p);
        }
    }
    all
}

/// A short name from a title: its first words, lower case, dashed.
fn slug(title: &str) -> String {
    let words: Vec<String> = title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(3)
        .map(str::to_lowercase)
        .collect();
    if words.is_empty() {
        "from-a-good-run".into()
    } else {
        words.join("-")
    }
}

/// A step title made general: the task's own title becomes `{goal}`.
fn general(step: &str, goal: &str) -> String {
    let g = goal.trim();
    if !g.is_empty() && step.contains(g) {
        return step.replace(g, "{goal}");
    }
    format!("{}: {{goal}}", step.trim().trim_end_matches('.'))
}

/// Playbook drafts from good finished tasks that were split into steps
/// with roles, as look-back findings.
pub fn playbook_findings(
    store: &Store,
    cfg: &ForgeConfig,
    good: &HashSet<i64>,
) -> Result<Vec<NewFinding>> {
    let known: Vec<String> = crate::roles::all_playbooks(&custom_playbooks(store, cfg))
        .into_iter()
        .map(|p| p.name)
        .collect();
    let mut out = Vec::new();
    for t in store.list_tasks(None)? {
        if t.status != TaskStatus::Done
            || t.parent_id.is_some()
            || t.epic_id.is_some()
            || !good.contains(&t.id)
        {
            continue;
        }
        let kids = store.children_of(t.id)?;
        let steps: Vec<Step> = kids
            .iter()
            .filter(|k| k.status == TaskStatus::Done && k.minds == 0)
            .filter_map(|k| {
                k.role.as_ref().map(|r| Step {
                    role: r.clone(),
                    title: general(&k.title, &t.title),
                })
            })
            .collect();
        if steps.len() < 2 || steps.len() != kids.len() {
            continue;
        }
        let name = format!("draft-{}", slug(&t.title));
        if known.contains(&name) {
            continue;
        }
        let roles: Vec<String> = steps.iter().map(|s| s.role.clone()).collect();
        let pb = Playbook {
            name: name.clone(),
            description: format!(
                "Drafted from task #{} ({}), which went well: {}.",
                t.id,
                t.title.trim(),
                roles.join(", then ")
            ),
            steps,
        };
        out.push(NewFinding {
            key: format!("playbook:{}", t.id),
            kind: "playbook".into(),
            title: format!("Make \"{}\" a playbook", t.title.trim()),
            detail: format!(
                "Task #{} went well and was done in {} steps by {}. Keeping it as the playbook {name} lets you start the same recipe on a new goal in one go.",
                t.id,
                pb.steps.len(),
                roles.join(", then ")
            ),
            tasks: vec![t.id],
            share: None,
            fix: Some(json!({"options": [
                {"kind": "playbook", "label": "Keep it as a playbook", "playbook": pb},
            ]})),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::RunStatus;

    fn done_task(store: &Store, title: &str, score: f64) -> Task {
        let t = store
            .add_task(&NewTask {
                project: "p".into(),
                title: title.into(),
                ..Default::default()
            })
            .unwrap();
        let run = store.start_run(t.id, "local", "m", None).unwrap();
        store
            .finish_run(run, RunStatus::Succeeded, "answer", None, None)
            .unwrap();
        store.set_task_status(t.id, TaskStatus::Done).unwrap();
        store
            .add_grade(&crate::store::NewGrade {
                run_id: run,
                score: Some(score),
                ..Default::default()
            })
            .unwrap();
        store.get_task(t.id).unwrap().unwrap()
    }

    #[test]
    fn the_held_back_half_leaves_out_the_findings_own_tasks() {
        let store = Store::open_in_memory().unwrap();
        let ts: Vec<Task> = (0..6)
            .map(|i| done_task(&store, &format!("t{i}"), 9.0))
            .collect();
        let hold = held_back(&ts, &[ts[0].id]);
        let ids: Vec<i64> = hold.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![ts[1].id, ts[3].id, ts[5].id]);
    }

    #[test]
    fn a_fix_that_makes_held_back_tasks_worse_is_taken_back() {
        let store = Store::open_in_memory().unwrap();
        let cfg = ForgeConfig::default();
        for i in 0..6 {
            done_task(&store, &format!("Task {i}"), 9.0);
        }
        let mut rules = crate::rules::Rules::load(&store).unwrap();
        rules.add(None, "Always answer in French").unwrap();
        rules.save(&store).unwrap();
        let id = store
            .upsert_lookback_finding(&NewFinding {
                key: "k".into(),
                kind: "lesson".into(),
                title: "Low scores on lists".into(),
                ..Default::default()
            })
            .unwrap()
            .0;
        let f = store.get_lookback_finding(id).unwrap().unwrap();
        let opt = json!({"kind": "rule", "text": "Always answer in French"});
        let n = start(&store, &cfg, &f, &opt).unwrap().unwrap();
        assert_eq!(n, 3);
        assert_eq!(
            store.get_lookback_finding(id).unwrap().unwrap().status,
            "on trial"
        );
        assert!(judge(&store).unwrap().is_empty(), "waits for the replays");
        // The replays come back worse.
        for (_, replay, _) in &trials(&store).unwrap()[0].pairs {
            let run = store.start_run(*replay, "local", "m", None).unwrap();
            store
                .finish_run(run, RunStatus::Succeeded, "x", None, None)
                .unwrap();
            store.set_task_status(*replay, TaskStatus::Done).unwrap();
            store
                .add_grade(&crate::store::NewGrade {
                    run_id: run,
                    score: Some(5.0),
                    ..Default::default()
                })
                .unwrap();
        }
        let said = judge(&store).unwrap();
        assert!(said[0].starts_with("Took back"), "{said:?}");
        assert_eq!(
            store.get_lookback_finding(id).unwrap().unwrap().status,
            "undone"
        );
        assert!(crate::rules::Rules::load(&store)
            .unwrap()
            .for_project("p")
            .is_empty());
        assert_eq!(trials(&store).unwrap()[0].kept, Some(false));
    }

    #[test]
    fn cancelled_replays_dont_count_and_late_leftovers_are_cancelled() {
        let store = Store::open_in_memory().unwrap();
        let cfg = ForgeConfig::default();
        for i in 0..6 {
            done_task(&store, &format!("Task {i}"), 9.0);
        }
        let mut rules = crate::rules::Rules::load(&store).unwrap();
        rules.add(None, "Be brief").unwrap();
        rules.save(&store).unwrap();
        let id = store
            .upsert_lookback_finding(&NewFinding {
                key: "k2".into(),
                kind: "lesson".into(),
                title: "Too long".into(),
                ..Default::default()
            })
            .unwrap()
            .0;
        let f = store.get_lookback_finding(id).unwrap().unwrap();
        let opt = json!({"kind": "rule", "text": "Be brief"});
        start(&store, &cfg, &f, &opt).unwrap().unwrap();
        let pairs = trials(&store).unwrap()[0].pairs.clone();
        // You cancel one replay; one scores as well as before; one never runs.
        store
            .set_task_status(pairs[0].1, TaskStatus::Cancelled)
            .unwrap();
        let run = store.start_run(pairs[1].1, "local", "m", None).unwrap();
        store
            .finish_run(run, RunStatus::Succeeded, "x", None, None)
            .unwrap();
        store.set_task_status(pairs[1].1, TaskStatus::Done).unwrap();
        store
            .add_grade(&crate::store::NewGrade {
                run_id: run,
                score: Some(9.0),
                ..Default::default()
            })
            .unwrap();
        // Three days later it is judged on what came in.
        let mut all = trials(&store).unwrap();
        all[0].started = Utc::now() - Duration::days(4);
        save_trials(&store, &all).unwrap();
        let said = judge(&store).unwrap();
        assert!(said[0].starts_with("Kept"), "{said:?}");
        assert_eq!(
            store.get_task(pairs[2].1).unwrap().unwrap().status,
            TaskStatus::Cancelled,
            "the replay that never ran is not left in the queue"
        );
    }

    #[test]
    fn a_good_split_task_is_drafted_as_a_playbook() {
        let store = Store::open_in_memory().unwrap();
        let cfg = ForgeConfig::default();
        let parent = done_task(&store, "Add dark mode", 9.0);
        for (role, title) in [
            ("researcher", "Research Add dark mode"),
            ("coder", "Build it"),
        ] {
            let k = store
                .add_task(&NewTask {
                    project: "p".into(),
                    title: title.into(),
                    role: Some(role.into()),
                    ..Default::default()
                })
                .unwrap();
            store.set_parent(k.id, parent.id).unwrap();
            store.set_task_status(k.id, TaskStatus::Done).unwrap();
        }
        let good: HashSet<i64> = [parent.id].into();
        let found = playbook_findings(&store, &cfg, &good).unwrap();
        assert_eq!(found.len(), 1);
        let pb: Playbook = serde_json::from_value(
            found[0].fix.as_ref().unwrap()["options"][0]["playbook"].clone(),
        )
        .unwrap();
        assert_eq!(pb.name, "draft-add-dark-mode");
        assert_eq!(pb.steps[0].title, "Research {goal}");
        assert_eq!(pb.steps[1].title, "Build it: {goal}");
        keep_playbook(&store, pb).unwrap();
        assert!(custom_playbooks(&store, &cfg)
            .iter()
            .any(|p| p.name == "draft-add-dark-mode"));
        assert!(
            playbook_findings(&store, &cfg, &good).unwrap().is_empty(),
            "not drafted twice"
        );
    }
}
