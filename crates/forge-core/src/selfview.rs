//! my_context: the model sees and manages its own history and budget. It
//! can list its conversation so far, fold a stretch of it into a summary
//! it writes, drop a stretch it no longer needs, and read its budget
//! meter (tokens, cost, turns, time, and the epic's budget).
//!
//! Folded and dropped steps are kept whole for recall_steps, so nothing is
//! lost for good. The task itself (the instructions and the first ask) and
//! the turn being answered are never touched, and a tool call is never
//! split from its result.
//!
//! Strong models only at first: freehand runs get it, and so do models
//! whose tuning turns it on (a tuning trial variant, so the bench decides).

use serde_json::{json, Value};

use crate::chat::ChatMessage;

pub const TOOL: &str = "my_context";

pub fn spec() -> crate::chat::ToolSpec {
    crate::tools::spec(
        TOOL,
        "See and manage your own conversation and budget. action \"view\" lists every message so far with its number, \
         who wrote it, its size in tokens and how it starts. \"fold\" replaces messages from..to with a summary you write \
         (keep what you still need: names, numbers, decisions). \"drop\" removes messages from..to you no longer need. \
         \"budget\" shows tokens, context, cost, turns, time and the epic's budget. Folded and dropped messages can be \
         found again with recall_steps. The task itself and your current turn can't be folded.",
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["view", "fold", "drop", "budget"]},
                "from": {"type": "integer", "description": "First message number (from view)."},
                "to": {"type": "integer", "description": "Last message number, included."},
                "summary": {"type": "string", "description": "For fold: what the folded messages did and found."}
            },
            "required": ["action"]
        }),
    )
}

fn tokens(m: &ChatMessage) -> u64 {
    let calls: usize = m
        .tool_calls
        .iter()
        .map(|c| c.name.len() + c.arguments.to_string().len())
        .sum();
    ((m.content.len() + calls) / 4) as u64 + 4
}

fn who(m: &ChatMessage) -> String {
    match m.role.as_str() {
        "assistant" if !m.tool_calls.is_empty() => format!(
            "you, calling {}",
            m.tool_calls
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        "assistant" => "you".into(),
        "tool" => "tool result".into(),
        "user" => "Forge / the person".into(),
        other => other.to_string(),
    }
}

/// Messages that may be folded or dropped: after the task's opening
/// (system and first ask), before the turn being answered now.
fn movable(messages: &[ChatMessage]) -> std::ops::Range<usize> {
    let start = messages
        .iter()
        .position(|m| m.role == "user")
        .map_or(messages.len(), |i| i + 1);
    let end = messages
        .iter()
        .rposition(|m| m.role == "assistant" && !m.tool_calls.is_empty())
        .unwrap_or(messages.len());
    start..end.max(start)
}

/// The list "view" shows.
pub fn view(messages: &[ChatMessage]) -> String {
    let ok = movable(messages);
    let total: u64 = messages.iter().map(tokens).sum();
    let mut out = format!(
        "{} messages, about {total} tokens. Messages {}..{} can be folded or dropped.\n",
        messages.len(),
        ok.start,
        ok.end.saturating_sub(1)
    );
    for (i, m) in messages.iter().enumerate() {
        let first: String = m
            .content
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(90)
            .collect();
        out.push_str(&format!(
            "{i}. {} · {} tokens · {}\n",
            who(m),
            tokens(m),
            if first.is_empty() {
                "(no text)"
            } else {
                &first
            }
        ));
    }
    out
}

/// Widen from..=to so no tool call is parted from its results.
fn whole_calls(messages: &[ChatMessage], from: usize, to: usize) -> (usize, usize) {
    let mut from = from;
    while from > 0 && messages[from].role == "tool" {
        from -= 1;
    }
    let mut to = to;
    while to + 1 < messages.len() && messages[to + 1].role == "tool" {
        to += 1;
    }
    (from, to)
}

/// Fold (with a summary) or drop messages from..=to. Returns the messages
/// taken out, to keep for recall_steps, and what to tell the model.
pub fn cut(
    messages: &mut Vec<ChatMessage>,
    from: usize,
    to: usize,
    summary: Option<&str>,
) -> Result<(Vec<ChatMessage>, String), String> {
    let ok = movable(messages);
    if from > to {
        return Err("from must not be after to".into());
    }
    let (from, to) = whole_calls(messages, from, to);
    if from < ok.start || to >= ok.end {
        return Err(format!(
            "only messages {}..{} can be folded or dropped (not the task itself or your current turn)",
            ok.start,
            ok.end.saturating_sub(1)
        ));
    }
    let freed: u64 = messages[from..=to].iter().map(tokens).sum();
    let n = to - from + 1;
    let note = match summary.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => {
            format!("[You folded messages {from}..{to} ({n} messages) into this summary:]\n{s}")
        }
        None => format!(
            "[You dropped messages {from}..{to} ({n} messages); recall_steps can find them.]"
        ),
    };
    let taken: Vec<ChatMessage> = messages
        .splice(from..=to, [ChatMessage::user(note)])
        .collect();
    Ok((
        taken,
        format!(
            "{} messages {from}..{to}, about {freed} tokens freed. Numbers after them have moved: view again before the next fold.",
            if summary.is_some() { "Folded" } else { "Dropped" }
        ),
    ))
}

/// The arguments' action, from and to.
pub fn args(v: &Value) -> (String, Option<usize>, Option<usize>, Option<String>) {
    let n = |k: &str| v.get(k).and_then(Value::as_u64).map(|x| x as usize);
    (
        v.get("action")
            .and_then(Value::as_str)
            .unwrap_or("view")
            .to_string(),
        n("from"),
        n("to"),
        v.get("summary").and_then(Value::as_str).map(str::to_string),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ToolCall;

    fn call(id: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: "run_command".into(),
            arguments: json!({"command": "ls"}),
        }
    }

    fn convo() -> Vec<ChatMessage> {
        vec![
            ChatMessage::system("rules"),
            ChatMessage::user("Task: do it"),
            ChatMessage::assistant("", vec![call("a")]),
            ChatMessage::tool_result(&call("a"), "a long listing ".repeat(50)),
            ChatMessage::assistant("", vec![call("b")]),
            ChatMessage::tool_result(&call("b"), "more"),
            ChatMessage::assistant("", vec![call("c")]),
        ]
    }

    #[test]
    fn view_numbers_every_message_and_says_what_can_move() {
        let v = view(&convo());
        assert!(v.contains("Messages 2..5 can be folded"), "{v}");
        assert!(v.contains("2. you, calling run_command"), "{v}");
        assert!(v.contains("3. tool result"), "{v}");
    }

    #[test]
    fn a_fold_keeps_calls_with_their_results_and_spares_the_task() {
        let mut m = convo();
        // Asking for 3..3 takes its call (2) with it.
        let (taken, said) = cut(&mut m, 3, 3, Some("listed: 40 files")).unwrap();
        assert_eq!(taken.len(), 2);
        assert!(said.starts_with("Folded messages 2..3"), "{said}");
        assert_eq!(m.len(), 6);
        assert!(m[2].content.contains("listed: 40 files"));
        assert_eq!(m[3].tool_calls[0].id, "b");
        // The task and the current turn stay.
        assert!(cut(&mut m, 1, 2, None).is_err());
        let last = m.len() - 1;
        assert!(cut(&mut m, last, last, None).is_err());
        let (_, said) = cut(&mut m, 3, 4, None).unwrap();
        assert!(said.starts_with("Dropped"), "{said}");
    }
}
