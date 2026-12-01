//! Why a task is waiting for you, in plain words, and what you can do
//! about it.
//!
//! A run that stops for you ends with a short reason ("asked: …",
//! "waiting for approval #3: …", a hand-back, a spend cap). The reason is
//! kept as the task's last question or hand-back note, so it can be shown
//! on the task, on Home and in the run's walkthrough.

use anyhow::Result;
use serde::Serialize;

use crate::store::{ApprovalStatus, Store, Task, TaskStatus};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Waiting {
    /// `question`, `approval`, `split` (a split or epic to decide on),
    /// `handed-back`, `review`, `cloud-cap`, `you` or `other`.
    pub kind: &'static str,
    /// Why it stopped, in a sentence.
    pub why: String,
    /// What you can do about it.
    pub todo: String,
    /// The approval it needs, if that is why.
    pub approval: Option<i64>,
    /// Why the model wants it, what it does and what happens next.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<crate::explain::Details>,
}

fn w(kind: &'static str, why: String, todo: &str) -> Waiting {
    Waiting {
        kind,
        why,
        todo: todo.to_string(),
        approval: None,
        details: None,
    }
}

/// Explain the reason a run gave for stopping.
pub fn explain(reason: &str) -> Waiting {
    let reason = reason.trim();
    if let Some(q) = reason.strip_prefix("asked:") {
        return w(
            "question",
            format!("It asked you: {}", q.trim()),
            "Type your answer in the box under Conversation and press Send. The task carries on from where it stopped.",
        );
    }
    if reason.starts_with("wants to split") || reason.starts_with("wants to become an epic") {
        return w(
            "split",
            format!("It {reason}."),
            "Split it into those parts (you can edit them first), make it an epic, or keep going as one step.",
        );
    }
    if let Some(rest) = reason.strip_prefix("waiting for approval #") {
        let (id, what) = rest.split_once(':').unwrap_or((rest, ""));
        let mut out = w(
            "approval",
            format!("It needs your OK to {}", what.trim()),
            "Allow or refuse it here or on Home. Allowing carries the task on; refusing tells the model it may not.",
        );
        out.approval = id.trim().parse().ok();
        return out;
    }
    if let Some(r) = reason.strip_prefix("the model handed it back:") {
        return w(
            "handed-back",
            format!("The model said it could not finish: {}", r.trim()),
            "Add a message with what it needs (more detail, a file, a different approach), then press Run. Or send it to a bigger model.",
        );
    }
    if reason.starts_with("handed back") {
        return w(
            "handed-back",
            format!("It was sent back too many times: {}", reason.trim_start_matches("handed back").trim()),
            "Read the last reason, add a message with a correction or more detail, then press Run. Or send it to a bigger model.",
        );
    }
    if let Some(e) = reason.strip_prefix("the review could not run:") {
        return w(
            "review",
            format!(
                "The work is done but its review could not run: {}",
                e.trim()
            ),
            "Check that the reviewer's model is available on Models, then press Run again.",
        );
    }
    if reason.contains("cloud spend")
        || reason.contains("on cloud models")
        || reason.contains("[cloud] prices")
    {
        return w(
            "cloud-cap",
            format!("It stopped at a cloud limit: {reason}"),
            "Raise the limit under Settings → Cloud if you are happy to spend more, or press Run to carry on with a local model.",
        );
    }
    w(
        "other",
        reason.to_string(),
        "Add a message if it needs anything, then press Run to try again.",
    )
}

/// Why a waiting task is waiting, or None if it is not waiting.
pub fn for_task(store: &Store, task: &Task) -> Result<Option<Waiting>> {
    if task.status != TaskStatus::Waiting {
        return Ok(None);
    }
    if task.backend.as_deref() == Some("you") {
        return Ok(Some(w(
            "you",
            "This step is yours to do.".into(),
            "Reply below with your decision or a question: a model picks it up from there and finishes the step. If you did it yourself, press Mark done. Or press Go with the defaults.",
        )));
    }
    if let Some(a) = store
        .list_approvals(Some(ApprovalStatus::Pending))?
        .into_iter()
        .find(|a| a.task_id == task.id)
    {
        let mut out = explain(&format!("waiting for approval #{}: {}", a.id, a.action));
        out.approval = Some(a.id);
        out.details = a.details;
        return Ok(Some(out));
    }
    if let Some(p) = crate::steps::open_proposal(store, task)? {
        return Ok(Some(explain(&crate::steps::waiting_reason(&p))));
    }
    let last = store.list_notes(task.id)?.into_iter().rev().find(|n| {
        n.kind == "question"
                || n.kind == "hand-back"
                // Forge's own notes, e.g. it could not reach the backend.
                || (n.author == "forge" && n.kind == "message")
    });
    Ok(Some(match last {
        Some(n) if n.kind == "question" => explain(&format!("asked: {}", n.body)),
        Some(n) => explain(&n.body),
        None => w(
            "other",
            "Forge did not record why it stopped.".into(),
            "Press Run to try again. If it stops the same way, use Copy diagnostics on Problems.",
        ),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_are_explained() {
        let q = explain("asked: Which folder?");
        assert_eq!(q.kind, "question");
        assert!(q.why.ends_with("Which folder?"));
        let a = explain("waiting for approval #7: run `rm -rf build`");
        assert_eq!((a.kind, a.approval), ("approval", Some(7)));
        assert!(a.why.contains("rm -rf build"));
        assert_eq!(
            explain("the model handed it back: no file").kind,
            "handed-back"
        );
        assert_eq!(
            explain("handed back 3 times; it needs you. Last reason: x").kind,
            "handed-back"
        );
        assert_eq!(explain("the review could not run: no model").kind, "review");
        assert_eq!(
            explain(
                "this task has spent $1.00 on cloud models, its cap of $1.00 ([cloud] task_usd)"
            )
            .kind,
            "cloud-cap"
        );
        assert_eq!(explain("something new").kind, "other");
    }
}
