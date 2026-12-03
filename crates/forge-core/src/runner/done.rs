//! What happens after a model says it is done: the project's check, the
//! alignment review and the git step.

use super::*;

/// Run the project's own check, or the usual one for its folder where the
/// task may run it, and hand the work back when it fails. Skipped when the
/// answer is already handed back. Returns the check that counts.
#[allow(clippy::too_many_arguments)]
pub(super) async fn final_check<H: RunHooks>(
    store: &mut Store,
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
        store.get_project(&task.project)?.and_then(|p| p.check_cmd)
    } else {
        None
    };
    let guessed = match (&set_cmd, ws) {
        (None, Some(w))
            if *outcome == Outcome::Done && fb.guess_check && !planning && w.repo.is_some() =>
        {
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
    if let (Some(w), Some(cmd)) = (ws, check_cmd) {
        hooks.event("check", &json!({"command": cmd, "guessed": is_guess}));
        // It passed just now, as the model finished: no need to run
        // it twice.
        let c = match checked_in_run.filter(|c| c.command == cmd) {
            Some(c) => c,
            None => workspace::run_check(&w.path, &cmd)
                .await
                .unwrap_or_else(|e| CheckResult {
                    command: cmd.clone(),
                    passed: false,
                    output: format!("{e:#}"),
                }),
        };
        let mut data = serde_json::to_value(&c)?;
        data["guessed"] = json!(is_guess);
        store.add_event(run_id, "check", &data)?;
        // A guessed check may have failed before the task began:
        // it hands back once, then only says so.
        let handed_before = is_guess
            && store
                .list_notes(task.id)?
                .iter()
                .any(|n| n.kind == "hand-back" && n.body.contains(GUESSED_CHECK));
        if !c.passed && !handed_before {
            *outcome = Outcome::HandedBack(format!(
                "the check `{}`{} failed:\n{}",
                c.command,
                if is_guess { GUESSED_CHECK } else { "" },
                c.output
            ));
        } else if !c.passed {
            store.add_note(
                task.id,
                "forge",
                "message",
                &format!("`{}` still fails. It may have failed before this task began, so the task is not handed back again; look at the failures before relying on it.", c.command),
            )?;
        }
        if is_guess {
            // A guessed check does not count against the model.
            return Ok(None);
        } else {
            return Ok(Some(c));
        }
    }
    Ok(None)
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
            match review::review(
                backend,
                reviewer,
                model,
                task,
                notes,
                content,
                changes.as_deref(),
                review_prompt,
            )
            .await
            {
                Ok(v) => {
                    store.add_event(run_id, "review", &serde_json::to_value(&v)?)?;
                    if !v.accept {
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
