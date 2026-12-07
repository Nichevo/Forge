//! Forge's notes in a task's conversation, so a long step reads as what
//! happened rather than a wall of tool calls: **Progress** (a line done,
//! with what shows it), **Found**, **Decided** (which you can correct),
//! **Stuck**, and the **Result** (the answer itself). They come from the
//! model's checklist changes, plus the optional one-line `note` it may
//! give with `update_checklist`. Tool calls are folded under the note
//! they led to.

use serde_json::{json, Value};

/// The note kind a task keeps them under.
pub const NOTE: &str = "step_note";

/// Kinds a model may give its own note.
pub const KINDS: [&str; 4] = ["progress", "found", "decided", "stuck"];

fn items(v: Option<&Value>) -> Vec<(String, String, String)> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|i| {
            (
                i["text"].as_str().unwrap_or("").trim().to_string(),
                i["state"].as_str().unwrap_or("todo").to_string(),
                i["evidence"].as_str().unwrap_or("").trim().to_string(),
            )
        })
        .filter(|(t, _, _)| !t.is_empty())
        .collect()
}

/// The notes one checklist change makes: each line newly done (with its
/// evidence), the line now being worked on, and the model's own note.
pub fn from_checklist(prev: Option<&Value>, new: &Value, note: Option<(&str, &str)>) -> Vec<Value> {
    let before = items(prev);
    let state_of = |text: &str| {
        before
            .iter()
            .find(|(t, _, _)| t == text)
            .map(|(_, s, _)| s.as_str())
    };
    let mut out = Vec::new();
    for (text, state, evidence) in items(Some(new)) {
        let was = state_of(&text);
        if state == "done" && was != Some("done") {
            let mut n = json!({"kind": "progress", "text": format!("Done: {text}")});
            if !evidence.is_empty() {
                n["evidence"] = json!(evidence);
            }
            out.push(n);
        } else if state == "doing" && was != Some("doing") {
            out.push(json!({"kind": "progress", "text": format!("Working on: {text}")}));
        }
    }
    if prev.is_none() && out.is_empty() {
        let n = items(Some(new)).len();
        if n > 0 {
            out.push(json!({"kind": "progress", "text": format!("Planned {n} step{}", if n == 1 { "" } else { "s" })}));
        }
    }
    if let Some((kind, text)) = note {
        let text = text.trim();
        if !text.is_empty() {
            let kind = if KINDS.contains(&kind) {
                kind
            } else {
                "progress"
            };
            out.push(json!({"kind": kind, "text": crate::tools::truncate_middle(text, 300)}));
        }
    }
    out
}

/// The model's own note from an `update_checklist` call, if any.
pub fn note_of(args: &Value) -> Option<(String, String)> {
    let text = args["note"].as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    let kind = args["note_kind"].as_str().unwrap_or("progress");
    Some((kind.to_string(), text.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checklist_changes_become_notes() {
        let first =
            json!([{"text": "Read the data", "state": "doing"}, {"text": "Write the report"}]);
        let n = from_checklist(None, &first, None);
        assert_eq!(
            n,
            vec![json!({"kind": "progress", "text": "Working on: Read the data"})]
        );
        let next = json!([
            {"text": "Read the data", "state": "done", "evidence": "read data.csv: 120 rows"},
            {"text": "Write the report", "state": "doing"}
        ]);
        let n = from_checklist(
            Some(&first),
            &next,
            Some(("decided", "Using the 2025 figures only")),
        );
        assert_eq!(n.len(), 3);
        assert_eq!(n[0]["text"], "Done: Read the data");
        assert_eq!(n[0]["evidence"], "read data.csv: 120 rows");
        assert_eq!(n[1]["text"], "Working on: Write the report");
        assert_eq!(n[2]["kind"], "decided");
        // Nothing changed and no note: nothing to say.
        assert!(from_checklist(Some(&next), &next, None).is_empty());
        // An unknown kind is progress.
        let n = from_checklist(Some(&next), &next, Some(("shout", "hi")));
        assert_eq!(n[0]["kind"], "progress");
    }

    #[test]
    fn a_first_plan_with_nothing_started_says_so() {
        let n = from_checklist(None, &json!([{"text": "a"}, {"text": "b"}]), None);
        assert_eq!(n[0]["text"], "Planned 2 steps");
    }
}
