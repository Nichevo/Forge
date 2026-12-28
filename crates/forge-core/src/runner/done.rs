//! What happens after a model says it is done: the project's check, the
//! alignment review and the git step.

use super::*;

/// Run the project's own check, or the usual one for its folder where the
/// task may run it, and hand the work back when it fails. Skipped when the
/// answer is already handed back. Returns the check that counts.
#[allow(clippy::too_many_arguments)]
pub(super) async fn final_check<H: RunHooks>(
    store: &mut Store,
    data_dir: &Path,
    task: &Task,
    ws: Option<&Workspace>,
    fb: &crate::feedback::FeedbackSettings,
    planning: bool,
    toolbox: &Toolbox,
    hooks: &mut H,
    run_id: i64,
    checked_in_run: Option<CheckResult>,
    outcome: &mut Outcome,
) -> Result<Option<CheckResult>> {
    // 1. The project's own check command, run by Forge, or, when it
    // has none, the usual one for its folder where the task may run it.
    // (Skipped when the answer is already handed back.)
    let set_cmd = if *outcome == Outcome::Done
        && !matches!(task.kind.as_str(), "plan" | "replan" | "verify")
    {
        store
            .get_project(&task.project)?
            .and_then(|p| p.check_cmd)
            .filter(|c| !c.trim().is_empty())
            // The guardrails kit set up in its folder counts as set by you.
            .or_else(|| ws.and_then(|w| crate::guardrails::command_in(&w.path)))
    } else {
        None
    };
    // A step whose spec names files it must leave behind is handed back
    // when any is missing or empty.
    if let Some(w) = ws.filter(|_| *outcome == Outcome::Done) {
        let want = crate::checks::expected_files(&task.spec);
        let missing = crate::checks::missing_files(&w.path, &want);
        store.add_event(
            run_id,
            "note",
            &json!({"expected_files": want, "missing": missing}),
        )?;
        if !want.is_empty() && !missing.is_empty() {
            *outcome = Outcome::HandedBack(format!(
                "these files the step should leave are missing or empty: {}",
                missing.join(", ")
            ));
        }
    }
    let guessed = match (&set_cmd, ws) {
        (None, Some(w)) if *outcome == Outcome::Done && fb.guess_check && !planning => {
            crate::feedback::guess_check(&w.path).filter(|c| {
                toolbox
                    .guard
                    .check(&crate::permissions::Action::Run(c.clone()))
                    == Decision::Allow
            })
        }
        _ => None,
    };
    let is_guess = set_cmd.is_none() && guessed.is_some();
    let check_cmd = set_cmd.or(guessed);
    let (Some(w), Some(cmd)) = (ws, check_cmd) else {
        return Ok(None);
    };
    hooks.event("check", &json!({"command": cmd, "guessed": is_guess}));
    // It passed just now, as the model finished: no need to run it twice.
    let started = std::time::Instant::now();
    let mut c = match checked_in_run.filter(|c| c.command == cmd) {
        Some(c) => c,
        None => Box::pin(crate::checks::run_where(toolbox, &w.path, &cmd)).await,
    };
    let first_took = started.elapsed();
    // Passing in the task's folder may lean on leftovers: run it again on
    // a fresh copy of the branch.
    let mut fresh_failed = false;
    if c.passed && fb.fresh_check && !toolbox.contained(&cmd) {
        hooks.event("check", &json!({"command": cmd, "fresh_copy": true}));
        match Box::pin(crate::checks::fresh_check(w, &cmd)).await {
            Ok(Some(f)) if !f.passed => {
                fresh_failed = true;
                c = CheckResult {
                    command: cmd.clone(),
                    passed: false,
                    output: format!(
                        "It passes in the task's folder but fails on a fresh copy of the branch \
                         (only the saved changes and new files, nothing git ignores). Something \
                         it needs is left over in the folder or ignored by git:\n{}",
                        f.output
                    ),
                };
            }
            Ok(_) => {}
            // Could not make the copy: the first run stands.
            Err(e) => {
                store.add_event(
                    run_id,
                    "note",
                    &json!({"fresh_copy_error": format!("{e:#}")}),
                )?;
            }
        }
    }
    // Busy or broken: a failure is run again on its own before it counts.
    let rerun = if !c.passed
        && !fresh_failed
        && fb.rerun_red
        && first_took < crate::checks::rerun::MAX_FIRST
        && crate::checks::rerun::worth_rerunning(&c.output)
    {
        Some(rerun_check(store, task, toolbox, hooks, w, &mut c).await?)
    } else {
        None
    };
    let mut data = serde_json::to_value(&c)?;
    data["guessed"] = json!(is_guess);
    data["fresh_failed"] = json!(fresh_failed);
    data["rerun"] = json!(rerun);
    store.add_event(run_id, "check", &data)?;
    // A passing check that the step changed the tests of, or the check
    // itself, is run with the old files too.
    if c.passed && fb.kept_checks {
        kept_check(
            store, data_dir, task, toolbox, hooks, run_id, w, &cmd, outcome,
        )
        .await?;
    }
    // A guessed check may have failed before the task began: it hands back
    // once, then only says so (and no longer counts against the model).
    let handed_before = is_guess
        && store
            .list_notes(task.id)?
            .iter()
            .any(|n| n.kind == "hand-back" && n.body.contains(GUESSED_CHECK));
    if !c.passed && !handed_before {
        *outcome = Outcome::HandedBack(format!(
            "the check `{}`{} failed:\n{}{}",
            c.command,
            if is_guess { GUESSED_CHECK } else { "" },
            c.output,
            rerun
                .as_ref()
                .map(|r| format!("\n{}", r.words()))
                .unwrap_or_default()
        ));
    } else if !c.passed {
        store.add_note(
            task.id,
            "forge",
            "message",
            &format!("`{}` still fails. It may have failed before this task began, so the task is not handed back again; look at the failures before relying on it.", c.command),
        )?;
        return Ok(None);
    }
    Ok(Some(c))
}

/// Read this try's answers to the reviewer's points that wait for one, and
/// say in the conversation what they came to.
pub(super) async fn settle_points(
    store: &mut Store,
    data_dir: &Path,
    task: &Task,
    ws: Option<&Workspace>,
    run_id: i64,
    reply: &str,
) -> Result<()> {
    if !crate::findings::load(store, task.id)?
        .iter()
        .any(|p| p.answer.is_none())
    {
        return Ok(());
    }
    // Only coding work on a branch needs a changed file to call a point
    // fixed: an answer's wording is fixed in the answer itself.
    let changed = match ws.filter(|w| w.branch.is_some()) {
        Some(w) => Some(step_changed(data_dir, &w.path).await),
        None => None,
    };
    if let Some(r) = crate::findings::settle(store, task.id, run_id, reply, changed)? {
        store.add_event(run_id, crate::findings::EVENT, &serde_json::to_value(&r)?)?;
        store.add_note(task.id, "forge", "message", &r.words())?;
    }
    Ok(())
}

/// Whether this step changed any files, by the step history. Counted as
/// changed when the history can't tell.
async fn step_changed(data_dir: &Path, folder: &Path) -> bool {
    let Some(h) = crate::history::History::open(data_dir, folder) else {
        return true;
    };
    let Some(tip) = h.tip().await else {
        return true;
    };
    match h.now().await {
        Ok(now) => h.files(&tip, &now).await.map_or(true, |f| !f.is_empty()),
        Err(_) => true,
    }
}

/// Run a failed check again on its own, up to three times, stopping at the
/// first failure. Passing every time makes it count as passed, as flaky.
async fn rerun_check<H: RunHooks>(
    store: &mut Store,
    task: &Task,
    toolbox: &Toolbox,
    hooks: &mut H,
    w: &Workspace,
    c: &mut CheckResult,
) -> Result<crate::checks::rerun::Rerun> {
    use crate::checks::rerun::{self, Rerun, RUNS};
    hooks.event("check", &json!({"command": c.command, "rerun": RUNS}));
    let mut r = Rerun { passes: 0, runs: 0 };
    while r.runs < RUNS {
        r.runs += 1;
        let again = Box::pin(crate::checks::run_where(toolbox, &w.path, &c.command)).await;
        if !again.passed {
            break;
        }
        r.passes += 1;
    }
    if r.flaky() {
        let first = std::mem::take(&mut c.output);
        rerun::note(store, &task.project, &c.command, &first)?;
        c.passed = true;
        c.output = format!("{}\n\nThe first run's failure:\n{first}", r.words());
        store.add_note(
            task.id,
            "forge",
            "message",
            &format!(
                "`{}` failed once and then passed {RUNS} times in a row on its own, so it counts as passed. It looks flaky, or upset by a busy PC; it is listed under Settings › Feedback loop › Flaky checks.",
                c.command
            ),
        )?;
    }
    Ok(r)
}

/// What the step did to its tests and check, kept as an event. Loosened
/// ones hand back once; the second time you are told to look.
#[allow(clippy::too_many_arguments)]
async fn kept_check<H: RunHooks>(
    store: &mut Store,
    data_dir: &Path,
    task: &Task,
    toolbox: &Toolbox,
    hooks: &mut H,
    run_id: i64,
    w: &Workspace,
    cmd: &str,
    outcome: &mut Outcome,
) -> Result<()> {
    use crate::checks::kept;
    let since = store
        .get_run(run_id)?
        .map_or(std::time::SystemTime::UNIX_EPOCH, |r| r.started_at.into());
    let k = match kept::look(data_dir, &w.path, cmd, since, toolbox).await {
        Ok(Some(k)) => k,
        Ok(None) => return Ok(()),
        Err(e) => {
            store.add_event(run_id, "note", &json!({"kept_error": format!("{e:#}")}))?;
            return Ok(());
        }
    };
    hooks.event(kept::EVENT, &json!({"loosened": k.loosened()}));
    store.add_event(run_id, kept::EVENT, &serde_json::to_value(&k)?)?;
    if !k.loosened() || *outcome != Outcome::Done {
        return Ok(());
    }
    let before = store
        .list_notes(task.id)?
        .iter()
        .any(|n| n.kind == "hand-back" && n.body.contains(kept::MARK));
    if before {
        store.add_note(
            task.id,
            "forge",
            "message",
            &format!(
                "This step changed its tests or check again. Look at what changed before you rely on it or merge it:\n{}",
                k.findings().join("\n")
            ),
        )?;
    } else {
        *outcome = Outcome::HandedBack(k.hand_back(cmd));
    }
    Ok(())
}

/// The alignment review by a different model, when the task names a
/// reviewer. A review that does not accept hands the work back.
#[allow(clippy::too_many_arguments)]
pub(super) async fn alignment_review<H: RunHooks>(
    store: &mut Store,
    backend: &Backend,
    task: &Task,
    model: &str,
    ws: Option<&Workspace>,
    notes: &[Note],
    content: &str,
    review_prompt: &str,
    number_points: bool,
    hooks: &mut H,
    run_id: i64,
    outcome: &mut Outcome,
) -> Result<Option<Verdict>> {
    // 2. The alignment review, by a different model.
    if *outcome == Outcome::Done {
        if let Some(reviewer) = task.reviewer.as_deref() {
            let changes = match ws {
                Some(w) if w.branch.is_some() => crate::tools::run_git(
                    &w.path,
                    &[
                        "diff".into(),
                        "HEAD".into(),
                        "--stat".into(),
                        "--patch".into(),
                    ],
                    Duration::from_secs(60),
                )
                .await
                .ok(),
                _ => None,
            };
            hooks.event("review", &json!({"reviewer": reviewer}));
            // Its earlier points and the answers, to check with the work.
            let earlier = if number_points {
                crate::findings::for_reviewer(&crate::findings::load(store, task.id)?)
            } else {
                String::new()
            };
            let content = format!("{content}{earlier}");
            match review::review(
                backend,
                reviewer,
                model,
                task,
                notes,
                &content,
                changes.as_deref(),
                review_prompt,
            )
            .await
            {
                Ok(v) => {
                    store.add_event(run_id, "review", &serde_json::to_value(&v)?)?;
                    let points = if !v.accept && number_points {
                        crate::findings::add(store, task.id, reviewer, &v)?
                    } else {
                        Vec::new()
                    };
                    if !v.accept && !points.is_empty() {
                        *outcome =
                            Outcome::HandedBack(crate::findings::hand_back(reviewer, &points));
                    } else if !v.accept {
                        let mut why = v.reasons.join("; ");
                        if !v.unmet.is_empty() {
                            why.push_str(&format!(" Not met: {}", v.unmet.join("; ")));
                        }
                        *outcome = Outcome::HandedBack(format!(
                            "the reviewer ({reviewer}) handed it back: {why}"
                        ));
                    }
                    return Ok(Some(v));
                }
                Err(e) => {
                    store.add_event(run_id, "review", &json!({"error": format!("{e:#}")}))?;
                    *outcome = Outcome::Waiting(format!("the review could not run: {e:#}"));
                }
            }
        }
    }
    Ok(None)
}

/// Commit, merge and push as far as the profile's git freedom allows.
/// Returns what the git step did, in words.
pub(super) async fn commit_work(
    store: &mut Store,
    task: &Task,
    ws: Option<&Workspace>,
    profile: &Profile,
    check: Option<&CheckResult>,
    outcome: &Outcome,
    run_id: i64,
) -> Result<Option<String>> {
    // 3. Commit, merge and push as far as the git freedom allows.
    if let Some(w) = ws {
        let message = format!("Forge task {}: {}", task.id, task.title.trim());
        let green = *outcome == Outcome::Done;
        match workspace::finish(
            w,
            profile.git_freedom,
            &message,
            green && check.map(|c| c.passed).unwrap_or(true),
        )
        .await
        {
            Ok(o) => {
                store.add_event(run_id, "git", &serde_json::to_value(&o)?)?;
                return Ok(Some(o.summary));
            }
            Err(e) => return Ok(Some(format!("git step failed: {e:#}"))),
        }
    }
    Ok(None)
}
