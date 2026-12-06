//! Tool calls written as text. Some models (often small ones, or a server
//! without a tool-call parser) write the call into their answer instead of
//! making it: `<tool_call>{"name": …, "arguments": …}</tool_call>`, a JSON
//! block, or just the JSON. When the name is one of the tools offered,
//! Forge runs it as a call; anything else stays an answer.

use serde_json::Value;

use crate::chat::ToolCall;

/// The calls written in `text` for tools named in `offered`, and the text
/// left once they are taken out. Empty when there are none.
pub(super) fn rescue(text: &str, offered: &[&str]) -> (Vec<ToolCall>, String) {
    let mut calls = Vec::new();
    let mut rest = text.to_string();
    // Where each candidate JSON object starts.
    let mut starts: Vec<usize> = Vec::new();
    for marker in ["<tool_call>", "```json", "```tool_call", "```"] {
        let mut from = 0;
        while let Some(i) = text[from..].find(marker) {
            let at = from + i + marker.len();
            if let Some(j) = text[at..].find('{') {
                // Only when the object follows the marker closely.
                if text[at..at + j].trim().is_empty() {
                    starts.push(at + j);
                }
            }
            from = at;
        }
    }
    // The whole reply is one JSON object.
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') {
        starts.push(text.len() - trimmed.len());
    }
    starts.sort_unstable();
    starts.dedup();
    let mut taken: Vec<(usize, usize)> = Vec::new();
    for s in starts {
        if taken.iter().any(|(a, b)| s >= *a && s < *b) {
            continue;
        }
        let Some(v) = crate::specialist::json_at(text, s) else {
            continue;
        };
        let Some((name, args)) = call_of(&v) else {
            continue;
        };
        if !offered.contains(&name.as_str()) {
            continue;
        }
        let len = object_len(&text[s..]);
        taken.push((s, s + len));
        calls.push(ToolCall {
            id: format!("text_call_{}", calls.len() + 1),
            name,
            arguments: args,
        });
    }
    if calls.is_empty() {
        return (calls, rest);
    }
    // Take the calls (and their wrappers) out of the text.
    for (a, b) in taken.iter().rev() {
        rest.replace_range(*a..*b, "");
    }
    for w in [
        "<tool_call>",
        "</tool_call>",
        "```json",
        "```tool_call",
        "```",
    ] {
        rest = rest.replace(w, "");
    }
    (calls, rest.trim().to_string())
}

/// The length of the JSON object at the start of `s`.
fn object_len(s: &str) -> usize {
    let (mut depth, mut in_str, mut esc) = (0i32, false, false);
    for (i, c) in s.char_indices() {
        if in_str {
            match (esc, c) {
                (true, _) => esc = false,
                (false, '\\') => esc = true,
                (false, '"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
    }
    s.len()
}

/// A tool name and its arguments, in the shapes models write them.
fn call_of(v: &Value) -> Option<(String, Value)> {
    let v = v.get("function").filter(|f| f.is_object()).unwrap_or(v);
    let name = ["name", "tool", "tool_name"]
        .iter()
        .find_map(|k| v.get(*k).and_then(Value::as_str))?
        .to_string();
    let args = ["arguments", "parameters", "args", "input"]
        .iter()
        .find_map(|k| v.get(*k))
        .cloned()
        .unwrap_or(Value::Object(Default::default()));
    // Arguments sent as a JSON string.
    let args = match args {
        Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::Object(Default::default())),
        other => other,
    };
    args.is_object().then_some((name, args))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OFFERED: &[&str] = &["read_file", "write_file"];

    #[test]
    fn qwen_style_calls_in_text_are_run() {
        let (c, rest) = rescue(
            "I'll read it first.\n<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.py\"}}\n</tool_call>",
            OFFERED,
        );
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].name, "read_file");
        assert_eq!(c[0].arguments["path"], "a.py");
        assert_eq!(rest, "I'll read it first.");
    }

    #[test]
    fn json_blocks_and_bare_json_too() {
        let (c, _) = rescue(
            "```json\n{\"name\":\"write_file\",\"parameters\":{\"path\":\"x\",\"content\":\"{}\"}}\n```",
            OFFERED,
        );
        assert_eq!(c[0].name, "write_file");
        assert_eq!(c[0].arguments["content"], "{}");
        let (c, rest) = rescue(
            r#"{"function": {"name": "read_file", "arguments": "{\"path\": \"b\"}"}}"#,
            OFFERED,
        );
        assert_eq!(c[0].arguments["path"], "b");
        assert_eq!(rest, "");
    }

    #[test]
    fn answers_and_unknown_tools_stay_answers() {
        let (c, _) = rescue("The config is {\"debug\": true}.", OFFERED);
        assert!(c.is_empty());
        let (c, _) = rescue(
            "<tool_call>{\"name\": \"delete_everything\", \"arguments\": {}}</tool_call>",
            OFFERED,
        );
        assert!(c.is_empty());
        let (c, _) = rescue("```json\n{\"name\": \"Ann\", \"age\": 3}\n```", OFFERED);
        assert!(c.is_empty());
    }
}
