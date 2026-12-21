//! Tool calls that change Forge itself: checklists, new tasks, schedules, check-backs, and asking a stronger model.

use super::*;

/// Ask the stronger cloud model one question for a local model, within
/// the cloud caps, recording what it cost. Its answer is the tool's result.
pub(super) async fn ask_stronger(
    store: &mut Store,
    env: &Env,
    task: &Task,
    run_id: i64,
    stronger: Option<&(String, String)>,
    messages: &[ChatMessage],
    call: &ToolCall,
) -> String {
    let Some((backend, model)) = stronger else {
        return "Error: there is no stronger model to ask for this task.".into();
    };
    if let Err(why) = crate::cloud::may_spend(store, &env.config.cloud, task.id, model) {
        return format!("Not asked: {why}. Carry on with what you have, or call hand_back.");
    }
    let question = call.arguments["question"].as_str().unwrap_or("");
    let context = crate::feedback::steps_taken(messages, 20).join("\n");
    match crate::feedback::consult(
        &env.config,
        &env.secrets,
        backend,
        model,
        task,
        &context,
        question,
    )
    .await
    {
        Ok((answer, stats)) => {
            let usd = env.config.cloud.cost(model, &stats).unwrap_or(0.0);
            // Unrecorded spend would slip past the spend cap: say so on the
            // Problems page rather than lose it quietly.
            if let Err(e) = store.add_spend(
                Some(task.id),
                Some(run_id),
                backend,
                model,
                stats.prompt_tokens,
                stats.completion_tokens,
                usd,
            ) {
                let p = crate::problems::NewProblem::from_error("cloud", &e)
                    .task(task.id, Some(run_id))
                    .context(json!({"model": model, "usd": usd, "what": "spend not recorded"}));
                let _ = store.add_problem(&p);
            }
            let _ = store.add_event(
                run_id,
                "asked-stronger",
                &json!({"model": model, "question": question, "usd": usd}),
            );
            format!("{model} says:\n{answer}")
        }
        Err(e) => format!("Error: could not ask {model}: {e:#}. Carry on without it."),
    }
}

/// True when the task is set to run on a cloud backend.
pub(super) fn backend_is_cloud(env: &Env, task: &Task) -> bool {
    task.backend
        .as_deref()
        .and_then(|b| env.config.find(b))
        .is_some_and(|b| b.cloud)
}

/// Marks a hand-back from a check Forge worked out from the folder.
pub(super) const GUESSED_CHECK: &str =
    " (Forge's usual check for this folder; the project sets none)";

/// Repeated errors from the same tool in one run before it counts as a gap.
pub(super) const TOOL_ERRORS_FOR_GAP: usize = 3;

/// Note tools a model reached for and did not have: a tool that is not
/// offered to it, the same tool failing again and again, or a dig through
/// Forge's own files. Each is noted once per run.
#[allow(clippy::too_many_arguments)]
pub(super) fn note_gaps(
    store: &Store,
    env: &Env,
    task: &Task,
    run_id: i64,
    model: &str,
    call: &ToolCall,
    result: &str,
    specs: &[crate::chat::ToolSpec],
    errors: &mut std::collections::HashMap<String, usize>,
    noted: &mut std::collections::HashSet<String>,
) -> Result<()> {
    let mut add = |kind: &str, name: String, detail: String| -> Result<()> {
        if noted.insert(format!("{kind}:{name}")) {
            store.add_tool_gap(Some(task.id), Some(run_id), model, kind, &name, &detail)?;
        }
        Ok(())
    };
    if !specs.iter().any(|s| s.name == call.name) {
        let args = crate::tools::truncate_middle(&call.arguments.to_string(), 200);
        add("unknown", crate::feedback::tool_key(&call.name), args)?;
        return Ok(());
    }
    if let Some(what) = crate::feedback::workaround(&call.arguments, &env.data_dir) {
        let detail = format!(
            "{} {}",
            call.name,
            crate::tools::truncate_middle(&call.arguments.to_string(), 200)
        );
        add("workaround", format!("forge_{what}"), detail)?;
    }
    if result.trim_start().starts_with("Error") {
        let n = errors.entry(call.name.clone()).or_insert(0);
        *n += 1;
        if *n == TOOL_ERRORS_FOR_GAP {
            add(
                "error",
                call.name.clone(),
                crate::tools::truncate_middle(result.trim(), 300),
            )?;
        }
    }
    Ok(())
}

/// Add the schedule a model asked for, once the person has said yes. It
/// runs in the task's project with the task's profile.
/// The checklist an `update_checklist` call gives, as stored: a list of
/// {text, state}.
pub(super) fn checklist_from_call(call: &ToolCall) -> Result<Value> {
    let items: Vec<Value> = call
        .arguments
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("update_checklist needs an 'items' list"))?
        .iter()
        .filter_map(|i| {
            let text = i
                .get("text")
                .and_then(Value::as_str)
                .or_else(|| i.as_str())?
                .trim();
            let state = match i.get("state").and_then(Value::as_str) {
                Some("done") => "done",
                Some("doing") => "doing",
                _ => "todo",
            };
            let evidence = i
                .get("evidence")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            (!text.is_empty()).then(|| {
                let mut item =
                    json!({"text": crate::tools::truncate_middle(text, 200), "state": state});
                if !evidence.is_empty() {
                    item["evidence"] = json!(crate::tools::truncate_middle(evidence, 300));
                }
                item
            })
        })
        .take(12)
        .collect();
    if items.is_empty() {
        anyhow::bail!("give at least one item, each with a 'text'");
    }
    Ok(Value::Array(items))
}

/// How full the context (in tenths) when a task that may split is told so.
pub(super) const SPLIT_NUDGE_TENTHS: u64 = 6;

/// Most follow-up tasks one task may suggest.
pub const MAX_SUGGESTED: usize = 3;

/// How a suggested task is marked, and the start of the note on the task
/// that suggested it.
pub const SUGGESTED_NOTE: &str = "suggested";

/// Save a follow-up task a model suggested, for you to start or drop.
pub(super) fn queue_task_from_call(
    store: &Store,
    task: &Task,
    model: &str,
    call: &ToolCall,
) -> Result<String> {
    let arg = |k: &str| {
        call.arguments
            .get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let (title, spec, reason) = (arg("title"), arg("spec"), arg("reason"));
    if title.is_empty() {
        anyhow::bail!("queue_task needs a 'title'");
    }
    let made = store
        .list_notes(task.id)?
        .iter()
        .filter(|n| {
            n.kind == "message"
                && n.author == "forge"
                && n.body.starts_with("Suggested a follow-up task #")
        })
        .count();
    if made >= MAX_SUGGESTED {
        anyhow::bail!("this task already suggested {MAX_SUGGESTED} follow-up tasks; mention any others in your answer");
    }
    let t = store.add_task(&crate::store::NewTask {
        project: task.project.clone(),
        title: crate::tools::truncate_middle(&title, 120),
        spec: if spec.is_empty() { title.clone() } else { spec },
        queued: false,
        ..Default::default()
    })?;
    store.add_note(
        t.id,
        model,
        SUGGESTED_NOTE,
        &format!(
            "Suggested by task #{} \"{}\"{}",
            task.id,
            task.title.trim(),
            if reason.is_empty() {
                String::new()
            } else {
                format!(": {reason}")
            }
        ),
    )?;
    store.add_note(
        task.id,
        "forge",
        "message",
        &format!(
            "Suggested a follow-up task #{} \"{}\". It waits on Home for you to start or drop.",
            t.id, t.title
        ),
    )?;
    Ok(format!(
        "Saved as task #{}. It does not run until the person starts it; carry on with this task.",
        t.id
    ))
}

pub(super) fn add_schedule_from_call(
    store: &Store,
    task: &Task,
    model: &str,
    call: &ToolCall,
    default_profile: Option<&str>,
    folder: Option<String>,
) -> Result<String> {
    let ask = call
        .arguments
        .get("ask")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if ask.is_empty() {
        anyhow::bail!("create_schedule needs an 'ask'");
    }
    let now = chrono::Utc::now();
    let (mut plan, cron) = crate::schedule_plan::plan_from_args(&call.arguments, now)?;
    plan.made_by_task = Some(task.id);
    plan.made_by_model = model.to_string();
    let name = crate::schedule::name_for(&ask);
    let title: String = ask
        .lines()
        .next()
        .unwrap_or(&ask)
        .chars()
        .take(80)
        .collect();
    store.add_schedule_with(
        &name,
        cron.as_deref().unwrap_or(""),
        &crate::store::TaskTemplate {
            project: task.project.clone(),
            title: title.clone(),
            spec: ask.clone(),
            // Its own words decide too: an ask made in a chat task (no web)
            // that needs the news still gets the web on every run.
            profile: task.profile.clone().or_else(|| {
                crate::permissions::web_profile_for(
                    &title,
                    &ask,
                    task.role.as_deref(),
                    None,
                    default_profile,
                )
                .map(|(p, _)| p.to_string())
            }),
            // Each run works as this task did: with its role (so the
            // commands it may run) and in its folder.
            role: task.role.clone(),
            folder,
            ..Default::default()
        },
        &plan,
    )?;
    let s = store
        .get_schedule(&name)?
        .ok_or_else(|| anyhow::anyhow!("the schedule was not saved"))?;
    let next = s
        .next_run(now)
        .map(|n| {
            n.with_timezone(&chrono::Local)
                .format("%a %d %b %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "never".into());
    Ok(format!(
        "Added schedule '{name}' ({}): {} Next run {next}. The person can pause, skip or delete it on the Schedules page.",
        plan.kind.as_str(),
        s.summary()
    ))
}

/// Most check_back_later calls per task.
pub(super) const MAX_CHECK_BACKS: usize = 3;

/// check_back_later: when the task is picked up again, its note, and what
/// the model is told. The worker puts the task back in the queue for that
/// time once this run ends.
pub(super) fn check_back_from_call(
    store: &Store,
    task: &Task,
    run_id: i64,
    model: &str,
    call: &ToolCall,
) -> Result<(chrono::DateTime<chrono::Utc>, String, String)> {
    let arg = |k: &str| {
        call.arguments
            .get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let now = chrono::Utc::now();
    let at = crate::schedule::start_time(&arg("in"), chrono::Local::now())?;
    if at - now > chrono::Duration::hours(24) {
        anyhow::bail!("that is more than 24 hours away; for longer, ask the person with ask_human or suggest a schedule");
    }
    let earlier = store
        .list_runs(Some(task.id))?
        .iter()
        .map(|r| {
            store
                .list_events(r.id)
                .map(|e| e.iter().filter(|e| e.kind == "check-back").count())
                .unwrap_or(0)
        })
        .sum::<usize>();
    if earlier >= MAX_CHECK_BACKS {
        anyhow::bail!("this task has already checked back {earlier} times; finish with what you have, or ask the person with ask_human");
    }
    let note = crate::tools::truncate_middle(&arg("note"), 400);
    store.add_event(run_id, "check-back", &json!({"at": at, "note": note}))?;
    store.add_tool_score(model, "wait", true, Some(task.id), "task", &note)?;
    let local = at.with_timezone(&chrono::Local).format("%H:%M");
    let mins = (at - now).num_minutes().max(1);
    Ok((
        at,
        note,
        format!(
            "Forge will pick this task up again at {local} (in {}) with your note. The GPU is freed meanwhile. Finish your turn now: say briefly where you are and what is left.",
            crate::schedule_plan::minutes_words(mins)
        ),
    ))
}

/// Change the schedule a model asked to change, once the person has said yes.
pub(super) fn update_schedule_from_call(store: &Store, call: &ToolCall) -> Result<String> {
    let name = call
        .arguments
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let change = crate::schedule::Change::from_args(&call.arguments)?;
    store.update_schedule(&name, &change)?;
    let now = store
        .list_schedules()?
        .into_iter()
        .find(|s| s.name == name)
        .map(|s| crate::schedule::listing(&[s]))
        .unwrap_or_default();
    Ok(format!("Changed schedule '{name}'. It is now:\n{now}"))
}

/// The outcome for the walkthrough: a waiting run says why and what to do.
pub(super) fn outcome_text(o: &Outcome) -> String {
    match o {
        Outcome::Waiting(why) => {
            let w = crate::waiting::explain(why);
            format!("waiting for you. {}  \n**What to do:** {}", w.why, w.todo)
        }
        Outcome::Failed(e) => format!("failed: {e}"),
        Outcome::HandedBack(why) => format!("handed back, will be retried: {why}"),
        Outcome::Split(why) => format!("{why}; it runs again once they are done"),
        Outcome::Done => "done".into(),
    }
}

pub(super) fn outcome_name(o: &Outcome) -> &'static str {
    match o {
        Outcome::Done => "done",
        Outcome::Failed(_) => "failed",
        Outcome::Waiting(_) => "waiting",
        Outcome::HandedBack(_) => "handed-back",
        Outcome::Split(_) => "split",
    }
}
