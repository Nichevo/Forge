//! How a run ends: settling the task, failures, unanswered questions and nudges.

use super::*;

/// Set the task's status from the outcome, counting hand-backs.
pub(super) fn settle_task(
    store: &Store,
    env: &Env,
    task: &Task,
    outcome: Outcome,
) -> Result<Outcome> {
    Ok(match outcome {
        Outcome::Done => {
            store.set_task_status(task.id, TaskStatus::Done)?;
            Outcome::Done
        }
        Outcome::Failed(e) => {
            store.set_task_status(task.id, TaskStatus::Failed)?;
            Outcome::Failed(e)
        }
        // Queued again: it starts once its child steps are done.
        Outcome::Split(why) => {
            store.set_task_status(task.id, TaskStatus::Queued)?;
            Outcome::Split(why)
        }
        Outcome::Waiting(why) if container_retry(store, task, &why)?.is_some() => {
            Outcome::HandedBack(container_retry_note(store, task)?)
        }
        Outcome::Waiting(why) => {
            store.set_task_status(task.id, TaskStatus::Waiting)?;
            if !why.starts_with("asked:") && !why.starts_with("wants to ") {
                note_hand_back(store, task.id, &why)?;
            }
            Outcome::Waiting(why)
        }
        Outcome::HandedBack(why) => {
            note_hand_back(store, task.id, &why)?;
            let n = store.add_handback(task.id)?;
            let cloud_cfg = &env.config.cloud;
            let escalate = (cloud_cfg.escalate_after_handbacks > 0
                && n >= cloud_cfg.escalate_after_handbacks
                && !crate::bench::is_bench(task))
            .then(|| crate::cloud::escalation(&env.config, store, task).ok())
            .flatten();
            if let Some((to, model)) = escalate {
                store.route_task(task.id, &to, &model)?;
                store.add_note(
                    task.id,
                    "forge",
                    "message",
                    &format!(
                        "Handed back {n} times on this PC, so it goes to {model} on {to}, within the cloud spend caps."
                    ),
                )?;
                store.set_task_status(task.id, TaskStatus::HandedBack)?;
                Outcome::HandedBack(why)
            } else {
                // Stuck on this PC and not sent to the cloud on its own:
                // suggest asking Claude.
                if n >= 2 && !backend_is_cloud(env, task) && !crate::bench::is_bench(task) {
                    let first = why.lines().next().unwrap_or("");
                    let _ = crate::feedback::offer(
                        store,
                        &env.config,
                        task,
                        "stuck",
                        &format!(
                            "Handed back {n} times on this PC. Last reason: {}",
                            crate::tools::truncate_middle(first, 200)
                        ),
                    );
                }
                if n >= MAX_HANDBACKS {
                    store.set_task_status(task.id, TaskStatus::Waiting)?;
                    Outcome::Waiting(format!(
                        "handed back {n} times; it needs you. Last reason: {why}"
                    ))
                } else {
                    store.set_task_status(task.id, TaskStatus::HandedBack)?;
                    Outcome::HandedBack(why)
                }
            }
        }
    })
}

pub(super) async fn finish_failed(
    store: &mut Store,
    task: &Task,
    backend: &Backend,
    run_id: i64,
    msg: &str,
    steps: usize,
) -> Result<RunReport> {
    store.add_event(run_id, "error", &json!({"error": msg}))?;
    store.finish_run(run_id, RunStatus::Failed, "", Some(msg), None)?;
    store.set_run_result(
        run_id,
        &RunResult {
            outcome: "failed".into(),
            kind: task.kind.clone(),
            role: task.role.clone(),
            skill: Some(skill_of(task)),
            ..Default::default()
        },
    )?;
    store.set_task_status(task.id, TaskStatus::Failed)?;
    Ok(RunReport {
        run_id,
        backend: backend.name().to_string(),
        task_id: task.id,
        status: RunStatus::Failed,
        outcome: Outcome::Failed(msg.to_string()),
        output: String::new(),
        error: Some(msg.to_string()),
        stats: None,
        resources: store.resource_summary(run_id)?,
        steps,
        workspace: None,
        check: None,
        review: None,
        git: None,
        walkthrough: None,
    })
}

/// Tool calls in the last assistant message that have no result yet.
pub(super) fn unanswered_calls(messages: &[ChatMessage]) -> Vec<ToolCall> {
    let Some(pos) = messages.iter().rposition(|m| m.role == "assistant") else {
        return Vec::new();
    };
    let answered: Vec<&str> = messages[pos + 1..]
        .iter()
        .filter_map(|m| m.tool_call_id.as_deref())
        .collect();
    messages[pos]
        .tool_calls
        .iter()
        .filter(|c| !answered.contains(&c.id.as_str()))
        .cloned()
        .collect()
}

/// A call that was going when Forge stopped (an update, a restart, a
/// crash): it may or may not have happened, so it is not run again blindly.
pub(super) const MAY_HAVE_HAPPENED: &str = "[Forge: Forge stopped (an update, a restart or a crash) while this call was going, \
so it may or may not have happened. Check its effect first (read the file, list the folder, look at the result) \
and only do it again if it did not happen.]";

/// What the model is told when it carries on after Forge stopped midway.
pub(super) const CARRY_ON_AFTER_STOP: &str = "[Forge: Forge stopped (an update, a restart or a crash) while you were working \
and has started again. Carry on from where you were. Your last step may or may not have taken effect: check before repeating it.]";

/// Tools that only read, so running them again after a stop does no harm.
pub(super) fn safe_to_redo(tool: &str) -> bool {
    matches!(
        tool,
        "read_file"
            | "read_document"
            | "look_at"
            | "list_dir"
            | "search_files"
            | "web_search"
            | "web_fetch"
            | "recall_steps"
            | "search_docs"
            | "read_doc"
            | "current_time"
            | "calculate"
            | "system_info"
            | "forge_activity"
            | "read_connection"
            | "more_tools"
            | "list_schedules"
    )
}

/// Split the calls left unanswered when Forge stopped midway: those that
/// only read run again; the rest are answered with [`MAY_HAVE_HAPPENED`].
pub(super) fn after_stop(pending: Vec<ToolCall>) -> (Vec<ToolCall>, Vec<ChatMessage>) {
    let (redo, skip): (Vec<ToolCall>, Vec<ToolCall>) =
        pending.into_iter().partition(|c| safe_to_redo(&c.name));
    let answered = skip
        .iter()
        .map(|c| ChatMessage::tool_result(c, MAY_HAVE_HAPPENED))
        .collect();
    (redo, answered)
}

/// What the model is told when you run a task again without answering
/// its question.
pub(super) const NO_ANSWER: &str = "The person chose to carry on without answering. Make sensible assumptions, \
list them at the start of your answer under \"Assumptions:\" (one per line starting with \"- \") so they can \
correct them, and carry on. Do not ask again.";

/// A turn that may not ask the person (a research pair's) asked anyway.
pub(super) const NO_ASKING: &str = "Nobody can answer questions in this step: your answer goes straight to \
another model, not to the person. Do not ask again and do not save files. Go with your recommended answer \
(or a sensible assumption), say in one line what you assumed, and finish by writing your whole answer as \
your reply. Your recommended answers, if any:";

/// Carrying on without an answer when the question had recommended answers.
pub(super) const NO_ANSWER_RECOMMENDED: &str = "The person chose to carry on without answering, so go with the answers \
you recommended (and where you recommended none, make a sensible assumption), list them at the start of your answer under \"Assumptions:\" (one per line starting with \"- \") \
so they can correct them, and carry on. Do not ask again. Your recommended answers:";

/// True if the model asked this question on an earlier run.
pub(super) fn already_asked(notes: &[Note], question: &str) -> bool {
    notes
        .iter()
        .any(|n| n.kind == "question" && n.body.trim() == question.trim())
}

/// Your answer to a question the model asked, if you have given one.
pub(super) fn answer_after_question(notes: &[Note], question: &str) -> Option<String> {
    let q = notes
        .iter()
        .rposition(|n| n.kind == "question" && n.body.trim() == question.trim())?;
    let answers: Vec<&str> = notes[q + 1..]
        .iter()
        .filter(|n| {
            n.author == "you" && matches!(n.kind.as_str(), "answer" | "message" | "correction")
        })
        .map(|n| n.body.trim())
        .collect();
    (!answers.is_empty()).then(|| format!("The person answered: {}", answers.join("\n")))
}

/// What a model that handed back is told when the task runs again
/// without a reply from you.
/// Note a hand-back, unless the last thing on the task is the very same
/// one: pressing Run again on a stuck task shows one card, not a pile.
pub(super) fn note_hand_back(store: &Store, task_id: i64, why: &str) -> Result<()> {
    let notes = store.list_notes(task_id)?;
    let same = notes
        .iter()
        .rev()
        .find(|n| n.kind != crate::feedback::LAST_TRY_NOTE)
        .is_some_and(|n| n.kind == "hand-back" && n.body == why);
    if !same {
        store.add_note(task_id, "forge", "hand-back", why)?;
    }
    Ok(())
}

/// How many times a task whose container would not start tries again by
/// itself before it waits for you, and how long it waits between tries.
pub const CONTAINER_RETRIES: usize = 3;
pub const CONTAINER_RETRY_MINUTES: i64 = 5;
/// How the note for each try starts, so the tries can be counted.
const CONTAINER_RETRY_NOTE: &str = "Docker may still be starting:";

/// Whether a run that stopped because its container would not start
/// should try again by itself: Docker may still be starting (after a
/// restart it can take minutes), so a scheduled task isn't left waiting
/// for you over something that sorts itself out. `Some(tries so far)`.
fn container_retry(store: &Store, task: &Task, why: &str) -> Result<Option<usize>> {
    // A folder Docker can't see won't fix itself by waiting.
    if !why.starts_with(CONTAINER_DOWN_START) || why.contains(CANT_SEE) {
        return Ok(None);
    }
    let tries = store
        .list_notes(task.id)?
        .iter()
        .filter(|n| n.author == "forge" && n.body.starts_with(CONTAINER_RETRY_NOTE))
        .count();
    Ok((tries < CONTAINER_RETRIES).then_some(tries))
}

/// Queue the task again a few minutes from now, with a note saying so.
fn container_retry_note(store: &Store, task: &Task) -> Result<String> {
    let tries = store
        .list_notes(task.id)?
        .iter()
        .filter(|n| n.author == "forge" && n.body.starts_with(CONTAINER_RETRY_NOTE))
        .count()
        + 1;
    let at = chrono::Utc::now() + chrono::Duration::minutes(CONTAINER_RETRY_MINUTES);
    let why = format!(
        "{CONTAINER_RETRY_NOTE} its container would not start, so Forge tries again in \
         {CONTAINER_RETRY_MINUTES} minutes (try {tries} of {CONTAINER_RETRIES}) before asking you"
    );
    store.add_note(task.id, "forge", "message", &why)?;
    store.set_not_before(task.id, Some(at))?;
    store.set_task_status(task.id, TaskStatus::Queued)?;
    crate::log_out!("task {}: {why}", task.id);
    Ok(why)
}

const CONTAINER_DOWN_START: &str = "its container would not start";
const CANT_SEE: &str = "Docker can't see one of the folders";

/// What a stopped run says when its container would not start: plain
/// steps for you, not the model's guesses.
pub(super) fn container_down_ask(why: &str) -> String {
    let mut s = format!("{CONTAINER_DOWN_START}, so it stopped. ");
    let lower = why.to_lowercase();
    if lower.contains("bind source path does not exist") || lower.contains("invalid mount") {
        s.push_str(&format!(
            "{CANT_SEE} or drives it was given to read. Remove it in the epic's \
             Setup (Can also read), or restart Docker Desktop, then press Run."
        ));
    } else if lower.contains("docker")
        && (lower.contains("not running") || lower.contains("daemon"))
    {
        s.push_str("Docker isn't running. Start Docker Desktop, then press Run.");
    } else {
        s.push_str("Restart Docker Desktop, then press Run.");
    }
    s.push_str(&format!(
        " (Docker said: {})",
        crate::tools::truncate_middle(why.trim(), 300)
    ));
    s
}

pub(super) const RUN_AGAIN_AFTER_HAND_BACK: &str = "You handed this back earlier, and the person ran it again without \
a reply. Look again at what is in front of you now (something may have changed) and try once more, another way if \
you can. If you still cannot go on, call hand_back again and say exactly what is missing.";

/// Your reply to the model's last hand-back, as the answer to it.
pub(super) fn reply_after_hand_back(notes: &[Note]) -> Option<String> {
    let at = notes.iter().rposition(|n| n.kind == "hand-back")?;
    let replies: Vec<&str> = notes[at + 1..]
        .iter()
        .filter(|n| {
            n.author == "you" && matches!(n.kind.as_str(), "answer" | "message" | "correction")
        })
        .map(|n| n.body.trim())
        .filter(|b| !b.is_empty())
        .collect();
    (!replies.is_empty()).then(|| {
        format!(
            "You handed this back earlier. The person replied:\n{}\nGo on with that now. If something you need is \
still missing, call hand_back again and say exactly what.",
            replies.join("\n")
        )
    })
}

/// Record a task done by you (a task on the `human` backend).
pub fn complete_by_human(
    store: &mut Store,
    task_id: i64,
    backend: &str,
    result: &str,
) -> Result<i64> {
    let task = store
        .get_task(task_id)?
        .ok_or_else(|| anyhow!("no task with id {task_id}"))?;
    let run_id = store.start_run(task.id, backend, "you", None)?;
    store
        .finish_run(run_id, RunStatus::Succeeded, result, None, None)
        .context("recording your result")?;
    if !result.trim().is_empty() {
        store.add_note(task.id, "you", "result", result)?;
    }
    store.set_task_status(task.id, TaskStatus::Done)?;
    Ok(run_id)
}

/// The skill a task needs, as its runs are scored.
pub(super) fn skill_of(task: &Task) -> String {
    crate::reputation::skill_for(task.role.as_deref(), &task.kind, &task.title, &task.spec).into()
}

/// A reply's text without any `<think>…</think>` part.
pub fn visible(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    loop {
        match rest.find("<think>") {
            Some(i) => {
                out.push_str(&rest[..i]);
                match rest[i..].find("</think>") {
                    Some(j) => rest = &rest[i + j + "</think>".len()..],
                    // Thinking that never closed: nothing after it was said.
                    None => break,
                }
            }
            None => {
                out.push_str(rest);
                break;
            }
        }
    }
    out.trim().to_string()
}

/// Why a reply with no tool calls is not a real answer, if it is not:
/// empty, only thinking, or announcing a step it then did not take.
pub fn unfinished(text: &str, has_tools: bool) -> Option<&'static str> {
    let v = visible(text);
    if v.is_empty() {
        return Some(if text.contains("<think>") {
            "only thought, and gave no answer"
        } else {
            "gave no answer"
        });
    }
    if !has_tools || v.len() > 600 {
        return None;
    }
    let last = v
        .rsplit(['\n', '.', '!', '?'])
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
        .to_ascii_lowercase();
    let announces = [
        "let me ", "i'll ", "i will ", "now i ", "next, i ", "next i ", "i am going to ",
        "i'm going to ", "first, i ", "first i ",
    ]
    .iter()
    .any(|p| last.starts_with(p))
        // "I'll be brief: the answer is 42" goes on to answer.
        && !last.contains(':');
    (v.trim_end().ends_with(':') || announces)
        .then_some("said what it would do next, but did not do it")
}

pub(super) fn nudge_text(why: &str, has_tools: bool) -> String {
    if has_tools {
        format!(
            "You stopped there: you {why}. Carry on. Call the tool you need now, or give your final answer. If you cannot do the task, call hand_back and say why."
        )
    } else {
        format!("You stopped there: you {why}. Carry on and give your final answer now.")
    }
}

/// A line for a step that needed no permission, for the walkthrough.
pub(super) fn quiet_step(tool: &str, args: &serde_json::Value) -> String {
    let arg = |k: &str| {
        args.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    match tool {
        "search_docs" => format!("search the docs for \"{}\"", arg("query")),
        "read_doc" => format!("read {} in the docs", arg("ref")),
        "calculate" => format!("work out {}", arg("expression")),
        "current_time" => "check the date and time".into(),
        // What it says it is doing now, from its checklist.
        "update_checklist" => args
            .get("items")
            .and_then(|v| v.as_array())
            .and_then(|items| {
                items
                    .iter()
                    .find(|i| i.get("state").and_then(|s| s.as_str()) == Some("doing"))
            })
            .and_then(|i| i.get("text").and_then(|t| t.as_str()))
            .map(|t| t.trim().to_string())
            .unwrap_or_else(|| "update its checklist".into()),
        "queue_task" => format!("suggest a follow-up task: {}", arg("title")),
        other => format!("use {}", other.replace('_', " ")),
    }
}
