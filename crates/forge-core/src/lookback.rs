//! The weekly look back: Forge reads its own recent work for mistakes that
//! keep happening and turns each into a fix you can apply with one press.
//!
//! Most patterns are counted, not guessed: models that keep being handed
//! back or scoring low on a kind of work, finishing without running the
//! tests the check then fails on, a tool that keeps failing, the same
//! hand-back reason again and again, corrections you keep making, and tools
//! models wished for. Then, if you allow it, a local model reads the
//! lowest-scored answers and words a rule that would have prevented each.
//!
//! Nothing changes until you press a fix. A replay reruns past tasks you
//! rated good, so you can see whether a fix helped before relying on it.

use std::collections::{BTreeMap, HashMap};

use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use serde_json::{json, Value};

use crate::backend::ForgeConfig;
use crate::chat::ChatMessage;
use crate::secrets::Secrets;
use crate::store::{Finding, NewFinding, NewTask, Store, Task, TaskStatus};

/// When the look back last ran.
pub const LAST_KEY: &str = "lookback_last";
/// Days of work each look back reads.
pub const WINDOW_DAYS: i64 = 14;
/// Days between look backs.
pub const EVERY_DAYS: i64 = 7;
/// Most answers a local model reads for lessons in one look back.
pub const MAX_LESSONS: usize = 5;
/// Past tasks a replay reruns.
pub const REPLAY_TASKS: usize = 8;

/// What one look back found.
#[derive(Debug, Clone, Serialize, serde::Deserialize, Default)]
pub struct Report {
    pub at: Option<DateTime<Utc>>,
    pub tasks_read: usize,
    pub found: usize,
    pub new: usize,
    pub lessons: usize,
}

pub fn last_run(store: &Store) -> Result<Option<Report>> {
    Ok(store
        .get_setting(LAST_KEY)?
        .and_then(|v| serde_json::from_value::<Report>(v).ok()))
}

/// Is a look back due?
pub fn due(store: &Store) -> Result<bool> {
    let s = crate::feedback::load(store)?;
    if !s.lookback {
        return Ok(false);
    }
    Ok(match last_run(store)?.and_then(|r| r.at) {
        Some(at) => Utc::now() - at >= Duration::days(EVERY_DAYS),
        None => true,
    })
}

fn fix(options: Vec<Value>) -> Option<Value> {
    (!options.is_empty()).then(|| json!({ "options": options }))
}

fn pct(a: usize, b: usize) -> f64 {
    if b == 0 {
        0.0
    } else {
        a as f64 / b as f64
    }
}

/// The first few words of a hand-back reason, so the same reason in other
/// words of detail groups together.
fn reason_key(text: &str) -> String {
    let first = text.lines().next().unwrap_or("");
    let first = first.split(':').next().unwrap_or(first);
    first
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && w.chars().all(|c| !c.is_ascii_digit()))
        .take(6)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Find the patterns in the last `WINDOW_DAYS` of work. Counted only: no
/// model is asked.
pub fn find_patterns(store: &Store, cfg: &ForgeConfig) -> Result<(Vec<NewFinding>, usize)> {
    let s = crate::feedback::load(store)?;
    let since = Utc::now() - Duration::days(WINDOW_DAYS);
    let tasks: HashMap<i64, Task> = store
        .list_tasks(None)?
        .into_iter()
        .map(|t| (t.id, t))
        .collect();
    let runs: Vec<_> = store
        .list_runs(None)?
        .into_iter()
        .filter(|r| r.started_at >= since)
        .filter(|r| {
            r.outcome
                .as_deref()
                .is_some_and(|o| o != "waiting" && o != "split")
        })
        .collect();
    let grades = store.latest_grades()?;
    let is_cloud = |b: Option<&str>| b.and_then(|b| cfg.find(b)).is_some_and(|b| b.cloud);
    let mut out = Vec::new();
    let read: std::collections::HashSet<i64> = runs.iter().map(|r| r.task_id).collect();

    // 1. A local model that keeps failing a kind of work.
    #[derive(Default)]
    struct Tally {
        runs: usize,
        bad: usize,
        score_sum: f64,
        scored: usize,
        tasks: Vec<i64>,
    }
    let mut by: BTreeMap<(String, String), Tally> = BTreeMap::new();
    for r in runs.iter().filter(|r| !is_cloud(r.backend.as_deref())) {
        let Some(t) = tasks.get(&r.task_id) else {
            continue;
        };
        let skill = crate::reputation::skill_for(t.role.as_deref(), &t.kind, &t.title, &t.spec);
        let e = by.entry((r.model.clone(), skill.to_string())).or_default();
        e.runs += 1;
        if matches!(r.outcome.as_deref(), Some("handed-back" | "failed")) {
            e.bad += 1;
            if !e.tasks.contains(&r.task_id) {
                e.tasks.push(r.task_id);
            }
        }
        if let Some(score) = grades.get(&r.id).and_then(|g| g.score) {
            e.score_sum += score;
            e.scored += 1;
            if score < s.low_score && !e.tasks.contains(&r.task_id) {
                e.tasks.push(r.task_id);
            }
        }
    }
    let cloud_set = cfg.cloud.backend.is_some();
    for ((model, skill), t) in by {
        if t.runs < 3 {
            continue;
        }
        let avg = (t.scored > 0).then_some(t.score_sum / t.scored as f64);
        let weak_score = avg.is_some_and(|a| a < s.low_score);
        if pct(t.bad, t.runs) < 0.5 && !weak_score {
            continue;
        }
        let mut detail = format!(
            "{} of {} {skill} runs were handed back or failed",
            t.bad, t.runs
        );
        if let Some(a) = avg {
            detail.push_str(&format!("; the review model's average score is {a:.1}/10"));
        }
        detail.push('.');
        let mut options = vec![json!({
            "kind": "avoid", "model": model,
            "label": format!("Stop using {model}"),
            "reason": format!("look back: weak on {skill} work"),
        })];
        if cloud_set {
            options.insert(
                0,
                json!({"kind": "always", "skill": skill, "label": format!("Send {skill} work to Claude")}),
            );
        }
        options.push(json!({"kind": "replay", "label": "Test on the replay set"}));
        out.push(NewFinding {
            key: format!("weak:{model}:{skill}"),
            kind: "weak-model".into(),
            title: format!("{model} struggles with {skill} work"),
            detail,
            tasks: t.tasks,
            share: Some(pct(t.bad, t.runs).max(avg.map_or(0.0, |a| 1.0 - a / 10.0))),
            fix: fix(options),
        });
    }

    // 2. Finishing without running the tests the check then fails on.
    // Per model: runs that skipped the tests, checked runs, their tasks,
    // the check command, and the project when they share one.
    #[allow(clippy::type_complexity)]
    let mut skipped: BTreeMap<String, (usize, usize, Vec<i64>, String, Option<String>)> =
        BTreeMap::new();
    for r in &runs {
        let events = store.list_events(r.id)?;
        let Some(check) = events.iter().find(|e| e.kind == "check") else {
            continue;
        };
        let cmd = check.data["command"].as_str().unwrap_or("").to_string();
        let first = cmd.split_whitespace().next().unwrap_or("").to_string();
        let e = skipped
            .entry(r.model.clone())
            .or_insert_with(|| (0, 0, Vec::new(), cmd.clone(), None));
        e.1 += 1;
        if check.data["passed"].as_bool() == Some(true) {
            continue;
        }
        let ran_it = events.iter().any(|e| {
            e.kind == "decision"
                && e.data["action"].as_str().is_some_and(|a| {
                    a.starts_with("run `") && !first.is_empty() && a.contains(&first)
                })
        });
        if !ran_it {
            e.0 += 1;
            e.2.push(r.task_id);
            let project = tasks.get(&r.task_id).map(|t| t.project.clone());
            e.4 = match (&e.4, project) {
                (None, Some(p)) if e.0 == 1 => Some(p),
                (Some(a), Some(p)) if *a == p => Some(p),
                _ => None,
            };
        }
    }
    for (model, (n, total, task_ids, cmd, project)) in skipped {
        if n < 2 {
            continue;
        }
        let rule = format!(
            "Before you finish, run the tests (`{cmd}`) yourself and fix what fails; say what they printed."
        );
        out.push(NewFinding {
            key: format!("no-tests:{model}"),
            kind: "no-tests".into(),
            title: format!("{model} finishes without running the tests"),
            detail: format!(
                "{n} of {total} checked runs failed `{cmd}` without the model running it first."
            ),
            tasks: task_ids,
            share: Some(pct(n, total)),
            fix: fix(vec![
                json!({"kind": "rule", "project": project, "text": rule, "label": "Add the rule: run the tests before finishing"}),
                json!({"kind": "replay", "label": "Test on the replay set"}),
            ]),
        });
    }

    // 3. A tool that keeps failing for a model.
    let gaps = store.tool_gaps_since(since)?;
    let mut errors: BTreeMap<(String, String), (Vec<i64>, String)> = BTreeMap::new();
    for g in gaps.iter().filter(|g| g.kind == "error") {
        let e = errors
            .entry((g.name.clone(), g.model.clone()))
            .or_insert_with(|| (Vec::new(), g.detail.clone()));
        if let Some(t) = g.task_id.filter(|t| !e.0.contains(t)) {
            e.0.push(t);
        }
    }
    for ((tool, model), (task_ids, detail)) in errors {
        if task_ids.len() < 2 {
            continue;
        }
        out.push(NewFinding {
            key: format!("tool-errors:{tool}:{model}"),
            kind: "tool-errors".into(),
            title: format!("{model} keeps getting {tool} wrong"),
            detail: format!(
                "It failed three or more times in a row on {} tasks. Last error: {}",
                task_ids.len(),
                crate::tools::truncate_middle(&detail, 200)
            ),
            share: Some(pct(task_ids.len(), read.len().max(1))),
            tasks: task_ids,
            fix: fix(vec![json!({
                "kind": "rule", "project": null,
                "text": format!("When {tool} gives an error, read the error, fix the arguments it names, and if it fails twice try another way instead of repeating the call."),
                "label": format!("Add a rule for {tool} errors"),
            })]),
        });
    }

    // 4. The same hand-back reason again and again.
    let mut reasons: BTreeMap<String, (Vec<i64>, String)> = BTreeMap::new();
    for n in store.notes_of_kind("hand-back", 500)? {
        if n.at < since {
            continue;
        }
        let key = reason_key(&n.body);
        if key.split(' ').count() < 3 {
            continue;
        }
        let e = reasons
            .entry(key)
            .or_insert_with(|| (Vec::new(), n.body.clone()));
        if !e.0.contains(&n.task_id) {
            e.0.push(n.task_id);
        }
    }
    for (key, (task_ids, example)) in reasons {
        if task_ids.len() < 3 {
            continue;
        }
        let first = example.lines().next().unwrap_or("").to_string();
        out.push(NewFinding {
            key: format!("handback:{key}"),
            kind: "hand-back".into(),
            title: format!(
                "Handed back again and again: {}",
                crate::tools::truncate_middle(&first, 90)
            ),
            detail: format!("The same reason on {} tasks.", task_ids.len()),
            share: Some(pct(task_ids.len(), read.len().max(1))),
            tasks: task_ids,
            fix: fix(vec![
                json!({"kind": "replay", "label": "Test on the replay set"}),
            ]),
        });
    }

    // 5. Corrections you keep making.
    for sug in crate::rules::suggestions(store)? {
        out.push(NewFinding {
            key: format!("correction:{}", sug.text.to_lowercase()),
            kind: "correction".into(),
            title: format!("You keep correcting: \"{}\"", crate::tools::truncate_middle(&sug.text, 90)),
            detail: format!("You said this on {} tasks.", sug.tasks.len()),
            share: Some(pct(sug.tasks.len(), read.len().max(1)).min(1.0)),
            tasks: sug.tasks.clone(),
            fix: fix(vec![json!({"kind": "rule", "project": sug.project, "text": sug.text, "label": "Make it a rule"})]),
        });
    }

    // 6. Tools models wished for, more than once.
    let dismissed = dismissed_wishes(store)?;
    for w in crate::feedback::wishes(&gaps, &dismissed) {
        if w.count < 2 {
            continue;
        }
        out.push(NewFinding {
            key: format!("tool:{}", w.name),
            kind: "tool".into(),
            title: format!("Models wished for a tool: {}", w.name),
            detail: format!("Asked for or reached for {} times. {}", w.count, w.fix_text),
            share: Some(pct(w.tasks.len(), read.len().max(1)).min(1.0)),
            tasks: w.tasks.clone(),
            fix: fix(vec![
                json!({"kind": "tools", "label": "See wished-for tools"}),
            ]),
        });
    }

    // 7. Models that use the schedule tools badly: the wrong kind of
    // schedule, no report_outcome, or sleeping where check_back_later fits.
    out.extend(schedule_tool_findings(store, since)?);

    Ok((out, read.len()))
}

/// Look back findings from how models used the schedule tools.
fn schedule_tool_findings(store: &Store, since: chrono::DateTime<Utc>) -> Result<Vec<NewFinding>> {
    let scores = store.tool_scores_since(since)?;
    let mut models: Vec<String> = scores
        .iter()
        .map(|s| s.model.clone())
        .filter(|m| !m.is_empty())
        .collect();
    models.sort();
    models.dedup();
    let mut out = Vec::new();
    for model in models {
        let mine: Vec<_> = scores.iter().filter(|s| s.model == model).collect();
        let tally = |metric: &str| {
            let m: Vec<_> = mine
                .iter()
                .filter(|s| s.metric == metric && s.source == "task")
                .collect();
            (
                m.iter().filter(|s| s.ok).count(),
                m.len(),
                m.iter().filter_map(|s| s.task_id).collect::<Vec<_>>(),
            )
        };
        // The newest answer to each practice question.
        let mut practice: BTreeMap<&str, bool> = BTreeMap::new();
        for p in mine.iter().filter(|s| s.metric == "practice") {
            practice.insert(p.detail.as_str(), p.ok);
        }
        let missed: Vec<&str> = practice
            .iter()
            .filter(|(_, ok)| !**ok)
            .map(|(k, _)| *k)
            .collect();
        let (k_ok, k_n, k_tasks) = tally("kind");
        let kind_bad = k_n >= 3 && (k_ok as f64) < 0.6 * k_n as f64;
        if kind_bad || missed.len() >= 2 {
            let rule = missed
                .iter()
                .map(|id| crate::schedule_plan::drill_rule(id))
                .collect::<Vec<_>>()
                .join(" ");
            let rule = if rule.is_empty() {
                crate::schedule_plan::drill_rule("when-released").to_string()
            } else {
                rule
            };
            out.push(NewFinding {
                key: format!("schedule-kind:{model}"),
                kind: "tool-use".into(),
                title: format!("{model} often picks the wrong kind of schedule"),
                detail: format!(
                    "{}{}",
                    if k_n > 0 { format!("You added {k_ok} of the {k_n} schedules it suggested. ") } else { String::new() },
                    if practice.is_empty() {
                        String::new()
                    } else {
                        format!("Practice: {} of {} right{}.", practice.len() - missed.len(), practice.len(),
                            if missed.is_empty() { String::new() } else { format!("; missed {}", missed.join(", ")) })
                    }
                ),
                share: (k_n > 0).then(|| 1.0 - pct(k_ok, k_n)),
                tasks: k_tasks,
                fix: fix(vec![
                    json!({"kind": "rule", "project": null, "text": rule, "label": "Add worked examples as a rule"}),
                    json!({"kind": "replay", "label": "Test on the replay set"}),
                ]),
            });
        }
        let (o_ok, o_n, o_tasks) = tally("outcome");
        if o_n >= 3 && (o_ok as f64) < 0.7 * o_n as f64 {
            out.push(NewFinding {
                key: format!("schedule-outcome:{model}"),
                kind: "tool-use".into(),
                title: format!("{model} forgets to say how a scheduled run went"),
                detail: format!("{} of {o_n} runs of looping schedules ended without report_outcome, so Forge had to guess.", o_n - o_ok),
                share: Some(1.0 - pct(o_ok, o_n)),
                tasks: o_tasks,
                fix: fix(vec![json!({"kind": "rule", "project": null, "text": crate::schedule_plan::drill_rule("round-done"), "label": "Add the rule"})]),
            });
        }
        let waited: Vec<i64> = mine
            .iter()
            .filter(|s| s.metric == "wait" && !s.ok && s.source == "task")
            .filter_map(|s| s.task_id)
            .collect();
        if waited.len() >= 2 {
            out.push(NewFinding {
                key: format!("schedule-wait:{model}"),
                kind: "tool-use".into(),
                title: format!("{model} sleeps in commands to wait"),
                detail: format!("{} times it waited with sleep or polling, where check_back_later frees the GPU.", waited.len()),
                share: None,
                tasks: waited,
                fix: fix(vec![json!({"kind": "rule", "project": null, "text": crate::schedule_plan::drill_rule("ci-wait"), "label": "Add the rule"})]),
            });
        }
    }
    Ok(out)
}

/// Tool wishes you said no to.
pub fn dismissed_wishes(store: &Store) -> Result<Vec<String>> {
    Ok(store
        .get_setting(crate::feedback::DISMISSED_WISHES)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn dismiss_wish(store: &Store, name: &str) -> Result<()> {
    let mut d = dismissed_wishes(store)?;
    if !d.iter().any(|x| x == name) {
        d.push(name.to_string());
    }
    store.set_setting(crate::feedback::DISMISSED_WISHES, &json!(d))
}

/// What a local model is asked about a low-scored answer.
const LESSON_PROMPT: &str = "You review finished work for Forge, a local AI job runner, to learn from mistakes. \
You are given a task, the answer a model gave, and why a review model scored it low. Say in one sentence what went \
wrong, and write one short rule, an instruction for future tasks, that would have prevented it. The rule must be \
general (not about this task's details) and start with a verb. Reply with JSON only: \
{\"wrong\": \"...\", \"rule\": \"...\"}";

/// Answers to read for lessons: the lowest-scored recent ones, by a local
/// model, not read before.
fn lesson_candidates(
    store: &Store,
    cfg: &ForgeConfig,
    low: f64,
) -> Result<Vec<(Task, crate::store::Run, crate::store::Grade)>> {
    let since = Utc::now() - Duration::days(WINDOW_DAYS);
    let grades = store.latest_grades()?;
    let known: std::collections::HashSet<String> = store
        .list_lookback_findings()?
        .into_iter()
        .map(|f| f.key)
        .collect();
    let mut out = Vec::new();
    for r in store.list_runs(None)? {
        if r.started_at < since
            || r.backend
                .as_deref()
                .and_then(|b| cfg.find(b))
                .is_some_and(|b| b.cloud)
        {
            continue;
        }
        let Some(g) = grades
            .get(&r.id)
            .filter(|g| g.score.is_some_and(|s| s < low))
        else {
            continue;
        };
        if known.contains(&format!("lesson:{}", r.task_id)) {
            continue;
        }
        let Some(t) = store.get_task(r.task_id)? else {
            continue;
        };
        out.push((t, r, g.clone()));
    }
    out.sort_by(|a, b| {
        a.2.score
            .unwrap_or(10.0)
            .total_cmp(&b.2.score.unwrap_or(10.0))
    });
    out.dedup_by_key(|x| x.0.id);
    out.truncate(MAX_LESSONS);
    Ok(out)
}

/// Parse a lesson reply: JSON with `wrong` and `rule`.
pub fn parse_lesson(reply: &str) -> Option<(String, String)> {
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    let v: Value = serde_json::from_str(reply.get(start..=end)?).ok()?;
    let wrong = v["wrong"].as_str()?.trim().to_string();
    let rule = v["rule"].as_str()?.trim().to_string();
    (!wrong.is_empty() && !rule.is_empty() && rule.len() < 400).then_some((wrong, rule))
}

/// Run the look back: count the patterns, then (if allowed, and a local
/// review model is set) read the lowest-scored answers for lessons.
/// `busy` is asked before each model call; when it says the PC is in use,
/// the lessons stop for this time.
pub async fn run(
    db: &std::path::Path,
    cfg: &ForgeConfig,
    secrets: &Secrets,
    busy: impl Fn() -> bool,
) -> Result<Report> {
    let (patterns, read, settings, lessons, judge) = {
        let store = Store::open(db)?;
        let settings = crate::feedback::load(&store)?;
        let (mut patterns, read) = find_patterns(&store, cfg)?;
        patterns.extend(crate::holdout::playbook_findings(
            &store,
            cfg,
            &good_tasks(&store)?,
        )?);
        let grading = crate::grading::load(&store)?;
        let lessons = if settings.lessons {
            lesson_candidates(&store, cfg, settings.low_score)?
        } else {
            Vec::new()
        };
        let judge = crate::grading::pick_judge(cfg, &grading, &store, "", None)
            .ok()
            .filter(|j| !j.cloud);
        (patterns, read, settings, lessons, judge)
    };
    let mut report = Report {
        at: Some(Utc::now()),
        tasks_read: read,
        ..Default::default()
    };
    {
        let store = Store::open(db)?;
        for p in &patterns {
            let (_, new) = store.upsert_lookback_finding(p)?;
            report.found += 1;
            if new {
                report.new += 1;
            }
        }
    }
    if let Some(judge) = judge {
        for (task, run, grade) in lessons {
            if busy() {
                break;
            }
            let user = format!(
                "Task: {}\n{}\n\nAnswer ({}):\n{}\n\nScored {:.1}/10 by the review model, because: {}",
                task.title.trim(),
                task.spec.trim(),
                run.model,
                crate::tools::truncate_middle(run.output.trim(), 6000),
                grade.score.unwrap_or(0.0),
                grade.reason.trim()
            );
            let messages = vec![ChatMessage::system(LESSON_PROMPT), ChatMessage::user(user)];
            let Ok((reply, _)) = crate::grading::ask(cfg, secrets, &judge, &messages).await else {
                continue;
            };
            let Some((wrong, rule)) = parse_lesson(&reply) else {
                continue;
            };
            let store = Store::open(db)?;
            let (_, new) = store.upsert_lookback_finding(&NewFinding {
                key: format!("lesson:{}", task.id),
                kind: "lesson".into(),
                title: format!("Lesson from #{}: {}", task.id, crate::tools::truncate_middle(&wrong, 120)),
                detail: format!(
                    "{} scored {:.1}/10. {} read it and suggests a rule.",
                    run.model,
                    grade.score.unwrap_or(0.0),
                    judge.model
                ),
                tasks: vec![task.id],
                share: None,
                fix: fix(vec![
                    json!({"kind": "rule", "project": task.project, "text": rule, "label": "Add the rule for this project"}),
                    json!({"kind": "rule", "project": null, "text": rule, "label": "Add it for every project"}),
                ]),
            })?;
            report.lessons += 1;
            report.found += 1;
            if new {
                report.new += 1;
            }
        }
    }
    let store = Store::open(db)?;
    store.set_setting(LAST_KEY, &serde_json::to_value(&report)?)?;
    let _ = settings;
    Ok(report)
}

/// Apply one of a finding's fixes (`option` counts from 0). Returns what
/// was done, in a sentence.
pub fn apply(store: &Store, cfg: &ForgeConfig, id: i64, option: usize) -> Result<String> {
    let f = store
        .get_lookback_finding(id)?
        .ok_or_else(|| anyhow!("there is no finding {id}"))?;
    let opt = f
        .fix
        .as_ref()
        .and_then(|v| v["options"].as_array())
        .and_then(|o| o.get(option))
        .cloned()
        .ok_or_else(|| anyhow!("that finding has no fix number {option}"))?;
    let said = match opt["kind"].as_str().unwrap_or("") {
        "rule" => {
            let text = opt["text"].as_str().unwrap_or("").trim();
            if text.is_empty() {
                bail!("the rule is empty");
            }
            let project = opt["project"].as_str();
            let mut rules = crate::rules::Rules::load(store)?;
            rules.add(project, text)?;
            rules.save(store)?;
            match project {
                Some(p) => format!("Added the rule for {p}: {text}"),
                None => format!("Added the rule for every project: {text}"),
            }
        }
        "always" => {
            let skill = opt["skill"].as_str().unwrap_or("").to_string();
            let mut s = crate::feedback::load(store)?;
            if !s.always.contains(&skill) {
                s.always.push(skill.clone());
            }
            crate::feedback::save(store, &s)?;
            format!("New {skill} work goes to the cloud model, within the spend caps.")
        }
        "avoid" => {
            let model = opt["model"].as_str().unwrap_or("").to_string();
            let mut a = crate::reputation::load_avoid(store)?;
            if !a.avoid.iter().any(|e| e.model == model) {
                a.avoid.push(crate::reputation::AvoidEntry {
                    model: model.clone(),
                    reason: opt["reason"].as_str().unwrap_or("look back").to_string(),
                });
            }
            crate::reputation::save_avoid(store, &a)?;
            format!("{model} is on the avoid list; change that on the Models page.")
        }
        "replay" => {
            let (batch, n) = queue_replay(store, cfg, &format!("f{id}"))?;
            store.set_lookback_finding_replay(id, &batch)?;
            return Ok(format!(
                "Queued {n} past tasks to run again; their scores show under Look back › Replay set."
            ));
        }
        "tools" => return Ok("See the wished-for tools below.".into()),
        "playbook" => {
            let pb: crate::roles::Playbook = serde_json::from_value(opt["playbook"].clone())
                .map_err(|e| anyhow!("that playbook draft can't be read: {e}"))?;
            let name = pb.name.clone();
            crate::holdout::keep_playbook(store, pb)?;
            store.decide_lookback_finding(id, "applied")?;
            return Ok(format!(
                "Kept the playbook {name}; start it from Playbooks or `forge playbook run {name}`."
            ));
        }
        other => bail!("Forge does not know the fix '{other}'"),
    };
    store.decide_lookback_finding(id, "applied")?;
    // Rules and routing changes go on trial against the held-back half of
    // past good tasks, and are taken back if those get worse.
    if let Some(n) = crate::holdout::start(store, cfg, &f, &opt)? {
        return Ok(format!(
            "{said} On trial: {n} held-back past tasks run again with it; it is kept only if they don't get worse."
        ));
    }
    Ok(said)
}

/// Tasks rated good: a thumbs up, or a review score of 8 or more.
pub fn good_tasks(store: &Store) -> Result<std::collections::HashSet<i64>> {
    let mut good: std::collections::HashSet<i64> = store
        .latest_grades()?
        .into_values()
        .filter(|g| g.score.unwrap_or(0.0) >= 8.0)
        .map(|g| g.task_id)
        .collect();
    let ups: std::collections::HashSet<i64> = store.thumbs_up_runs()?.into_iter().collect();
    for r in store.list_runs(None)? {
        if ups.contains(&r.id) {
            good.insert(r.task_id);
        }
    }
    Ok(good)
}

/// Past tasks for a replay: finished, rated good (thumbs up or scored 8
/// or more), safe to run again, newest first.
pub fn replay_candidates(store: &Store, cfg: &ForgeConfig, n: usize) -> Result<Vec<Task>> {
    let grades = store.latest_grades()?;
    let runs = store.list_runs(None)?;
    let liked: std::collections::HashSet<i64> = store.thumbs_up_runs()?.into_iter().collect();
    let mut good: HashMap<i64, bool> = HashMap::new();
    for r in &runs {
        let scored = grades
            .get(&r.id)
            .and_then(|g| g.score)
            .is_some_and(|s| s >= 8.0);
        if scored || liked.contains(&r.id) {
            good.insert(r.task_id, true);
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut tasks = store.list_tasks(None)?;
    tasks.sort_by_key(|t| std::cmp::Reverse(t.id));
    for t in tasks {
        if out.len() >= n {
            break;
        }
        if t.status != TaskStatus::Done
            || t.batch.is_some()
            || t.epic_id.is_some()
            || t.parent_id.is_some()
            || !good.contains_key(&t.id)
            || !crate::models::safe_to_rerun(cfg, &t)
        {
            continue;
        }
        if seen.insert(t.title.clone()) {
            out.push(t);
        }
    }
    Ok(out)
}

/// Queue a replay: the good past tasks run again as they would now (the
/// router picks the model; today's rules and prompts apply), scored
/// automatically. Returns the batch and how many were queued.
pub fn queue_replay(store: &Store, cfg: &ForgeConfig, label: &str) -> Result<(String, usize)> {
    let tasks = replay_candidates(store, cfg, REPLAY_TASKS)?;
    if tasks.is_empty() {
        bail!("there are no finished tasks rated good to replay yet: give answers you like a thumbs up, or let the review model score them");
    }
    let batch = format!("replay-{label}-{}", Utc::now().format("%Y%m%d%H%M"));
    for t in &tasks {
        store.add_task(&NewTask {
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
    }
    Ok((batch, tasks.len()))
}

/// Findings grouped for the window.
pub fn findings(store: &Store) -> Result<Vec<Finding>> {
    store.list_lookback_findings()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_group_by_their_first_words() {
        assert_eq!(
            reason_key("the check `cargo test` failed:\nerror[E0308] at line 12"),
            "the check cargo test failed"
        );
        assert_eq!(
            reason_key("the check `cargo test` failed:\nsomething else"),
            reason_key("the check `cargo test` failed:\nerror 2")
        );
    }

    #[test]
    fn lessons_are_read_from_json() {
        assert_eq!(
            parse_lesson("Sure: {\"wrong\": \"It skipped the tests.\", \"rule\": \"Run the tests before finishing.\"}"),
            Some(("It skipped the tests.".into(), "Run the tests before finishing.".into()))
        );
        assert_eq!(parse_lesson("no json here"), None);
    }

    #[test]
    fn weak_models_and_corrections_become_findings_with_fixes() {
        let store = Store::open_in_memory().unwrap();
        let cfg = ForgeConfig::parse("").unwrap();
        for i in 0..4 {
            let t = store
                .add_task(&NewTask {
                    project: "p".into(),
                    title: format!("Fix the rust bug {i}"),
                    spec: "rust code".into(),
                    ..Default::default()
                })
                .unwrap();
            let run = store.start_run(t.id, "local", "tiny:1b", None).unwrap();
            store
                .finish_run(run, crate::store::RunStatus::Succeeded, "", None, None)
                .unwrap();
            store
                .set_run_result(
                    run,
                    &crate::store::RunResult {
                        outcome: if i < 3 {
                            "handed-back".into()
                        } else {
                            "done".into()
                        },
                        kind: "task".into(),
                        role: None,
                        check_passed: None,
                        review_accepted: None,
                        skill: Some("coding".into()),
                    },
                )
                .unwrap();
            store
                .add_note(t.id, "you", "correction", "Use NZD for every cost, not USD")
                .unwrap();
        }
        let (found, read) = find_patterns(&store, &cfg).unwrap();
        assert_eq!(read, 4);
        let weak = found
            .iter()
            .find(|f| f.kind == "weak-model")
            .expect("weak model");
        assert_eq!(weak.title, "tiny:1b struggles with coding work");
        assert_eq!(weak.tasks.len(), 3);
        let opts = weak.fix.as_ref().unwrap()["options"].as_array().unwrap();
        assert_eq!(opts[0]["kind"], "avoid");
        assert!(found.iter().any(|f| f.kind == "correction"));
        // A finding's fix applies, and it is marked applied.
        let (id, new) = store.upsert_lookback_finding(weak).unwrap();
        assert!(new);
        let said = apply(&store, &cfg, id, 0).unwrap();
        assert!(said.contains("avoid list"), "{said}");
        assert_eq!(
            store.get_lookback_finding(id).unwrap().unwrap().status,
            "applied"
        );
        assert!(crate::reputation::load_avoid(&store)
            .unwrap()
            .avoid
            .iter()
            .any(|a| a.model == "tiny:1b"));
        // Found again later, an applied finding stays as it was.
        let (again, new) = store.upsert_lookback_finding(weak).unwrap();
        assert_eq!(again, id);
        assert!(!new);
    }
}
