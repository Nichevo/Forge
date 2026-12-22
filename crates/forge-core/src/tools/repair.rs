//! Forgiving tool calls: small slips a model makes, put right before the
//! call is checked and run, so a sound call isn't thrown back over its form.
//!
//! What gets put right (each fix is told to the model and logged as a
//! `repaired` event for Settings › Health):
//! - a tool name another tool kit uses (`grep`, `glob`, `edit`, `bash`...)
//!   becomes Forge's own tool;
//! - a list or object sent as JSON text is read as JSON (a missing closing
//!   brace or bracket is added);
//! - a number or yes/no sent as text becomes one;
//! - a missing argument found under a near name (`why` for `query`);
//! - `request_tool` without a name gets one made from what it describes;
//! - a web address given to read_file or read_document goes to web_fetch.

use serde_json::{Map, Value};

use crate::chat::{ToolCall, ToolSpec};
use crate::feedback::tool_key;

/// Other tool kits' names for Forge's tools.
const NAMES: &[(&str, &str)] = &[
    ("grep", "search_files"),
    ("rg", "search_files"),
    ("ripgrep", "search_files"),
    ("find_in_files", "search_files"),
    ("search_code", "search_files"),
    ("glob", "list_dir"),
    ("ls", "list_dir"),
    ("list_files", "list_dir"),
    ("list_directory", "list_dir"),
    ("read", "read_file"),
    ("cat", "read_file"),
    ("view", "read_file"),
    ("open_file", "read_file"),
    ("write", "write_file"),
    ("create_file", "write_file"),
    ("edit", "replace_in_file"),
    ("edit_file", "replace_in_file"),
    ("str_replace", "replace_in_file"),
    ("str_replace_editor", "replace_in_file"),
    ("bash", "run_command"),
    ("shell", "run_command"),
    ("exec", "run_command"),
    ("execute_command", "run_command"),
    ("terminal", "run_command"),
    ("python", "run_python"),
    ("execute_python", "run_python"),
    ("fetch", "web_fetch"),
    ("fetch_url", "web_fetch"),
    ("open_url", "web_fetch"),
    ("browse", "web_fetch"),
    ("google", "web_search"),
    ("search", "web_search"),
    ("search_web", "web_search"),
    ("websearch", "web_search"),
    ("calculator", "calculate"),
    ("calc", "calculate"),
    ("todo_write", "update_checklist"),
    ("todowrite", "update_checklist"),
    ("update_todos", "update_checklist"),
];

/// Near names for an argument, by the argument a tool asks for.
const ARGS: &[(&str, &[&str])] = &[
    (
        "query",
        &[
            "q", "search", "question", "text", "keywords", "topic", "why", "term",
        ],
    ),
    (
        "fact",
        &["text", "content", "note", "memory", "query", "what"],
    ),
    (
        "path",
        &[
            "file",
            "file_path",
            "filepath",
            "filename",
            "folder",
            "dir",
            "directory",
            "target",
        ],
    ),
    ("pattern", &["regex", "query", "search", "glob", "text"]),
    (
        "content",
        &["text", "body", "contents", "data", "file_text"],
    ),
    ("command", &["cmd", "commands", "script", "shell"]),
    ("url", &["link", "href", "uri", "address", "page"]),
    (
        "expression",
        &["expr", "formula", "calculation", "sum", "input"],
    ),
    (
        "items",
        &["checklist", "steps", "list", "tasks", "todos", "plan"],
    ),
    (
        "old",
        &["old_string", "old_str", "old_text", "find", "search"],
    ),
    (
        "new",
        &[
            "new_string",
            "new_str",
            "new_text",
            "replace",
            "replacement",
        ],
    ),
    ("code", &["script", "python", "source"]),
    ("name", &["tool", "tool_name", "title"]),
    ("question", &["ask", "prompt", "text"]),
];

/// What one repair did, for the model and the log.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Repaired {
    /// The name the model used, when it was changed.
    pub was: Option<String>,
    /// Each fix in plain words.
    pub fixes: Vec<String>,
}

impl Repaired {
    pub fn is_empty(&self) -> bool {
        self.was.is_none() && self.fixes.is_empty()
    }

    /// One line for the model, ahead of the tool's result.
    pub fn note(&self) -> String {
        format!("[Forge put your call right: {}.]", self.fixes.join("; "))
    }
}

/// Put `call` right against the tools there are (`all`, hidden ones too).
pub fn fix(call: &mut ToolCall, all: &[ToolSpec]) -> Repaired {
    let mut r = Repaired::default();
    let known = |n: &str| all.iter().any(|s| s.name == n);
    // Arguments sent as one piece of JSON text.
    if let Value::String(text) = &call.arguments {
        if let Some(v) = parse_loose(text).filter(Value::is_object) {
            call.arguments = v;
            r.fixes
                .push("read the arguments sent as text as JSON".into());
        }
    }
    if call.arguments.is_null() {
        call.arguments = Value::Object(Map::new());
    }
    // Another tool kit's name.
    if !known(&call.name) {
        let key = tool_key(&call.name);
        if let Some((_, to)) = NAMES.iter().find(|(from, _)| *from == key) {
            if known(to) {
                r.fixes.push(format!(
                    "there is no tool called {}, so it ran {to}",
                    call.name
                ));
                r.was = Some(std::mem::replace(&mut call.name, (*to).to_string()));
                rename_for(&r.was, call);
            }
        }
    }
    // A web address to a file reader goes to web_fetch, when there is one.
    if matches!(call.name.as_str(), "read_file" | "read_document")
        && known("web_fetch")
        && call.arguments["path"]
            .as_str()
            .is_some_and(super::execute::is_web_address)
    {
        let url = call.arguments["path"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_string();
        r.fixes.push(format!(
            "{} reads files, so the web address went to web_fetch",
            call.name
        ));
        if r.was.is_none() {
            r.was = Some(call.name.clone());
        }
        call.name = "web_fetch".into();
        call.arguments = serde_json::json!({ "url": url });
    }
    let Some(spec) = all.iter().find(|s| s.name == call.name) else {
        return r;
    };
    let props = spec.parameters["properties"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let required: Vec<String> = spec.parameters["required"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let Some(args) = call.arguments.as_object_mut() else {
        return r;
    };
    // Near names for missing arguments.
    for (want, _) in &props {
        if args.get(want).is_some_and(|v| !v.is_null()) {
            continue;
        }
        let Some((_, near)) = ARGS.iter().find(|(a, _)| a == want) else {
            continue;
        };
        if let Some(got) = near
            .iter()
            .find(|n| !props.contains_key(**n) && args.get(**n).is_some_and(|v| !v.is_null()))
        {
            let v = args.remove(*got).unwrap_or(Value::Null);
            args.insert(want.clone(), v);
            r.fixes.push(format!("used '{got}' as '{want}'"));
        }
    }
    // request_tool with no name: make one from what it describes.
    if call.name == "request_tool"
        && args
            .get("name")
            .and_then(Value::as_str)
            .is_none_or(|n| n.trim().is_empty())
    {
        for from in ["reason", "description", "need", "purpose"] {
            if !args.contains_key("why") {
                if let Some(v) = args.remove(from) {
                    args.insert("why".into(), v);
                }
            }
        }
        let source = ["what", "why"]
            .iter()
            .find_map(|k| args.get(*k).and_then(Value::as_str).map(String::from));
        if let Some(text) = source {
            let name = short_name(&text);
            if !args.contains_key("what") {
                args.insert("what".into(), Value::String(text.clone()));
            }
            args.insert("name".into(), Value::String(name.clone()));
            r.fixes
                .push(format!("named the tool you asked for '{name}'"));
        }
    }
    // Values of the wrong type.
    for (key, schema) in &props {
        let Some(v) = args.get_mut(key) else { continue };
        let want = schema["type"].as_str().unwrap_or("");
        match (want, &*v) {
            ("array" | "object", Value::String(text)) => {
                if let Some(parsed) = parse_loose(text).filter(|p| {
                    (want == "array" && p.is_array()) || (want == "object" && p.is_object())
                }) {
                    *v = parsed;
                    r.fixes.push(format!(
                        "read '{key}' sent as text as a {}",
                        if want == "array" {
                            "list"
                        } else {
                            "set of values"
                        }
                    ));
                }
            }
            ("array", Value::Object(_)) if key == "items" => {
                *v = Value::Array(vec![v.take()]);
                r.fixes.push(format!("made '{key}' a list of one"));
            }
            ("integer" | "number", Value::String(text)) => {
                if let Ok(n) = text.trim().parse::<f64>() {
                    *v = if want == "integer" && n.fract() == 0.0 {
                        Value::from(n as i64)
                    } else {
                        Value::from(n)
                    };
                    r.fixes.push(format!("read '{key}' as a number"));
                }
            }
            ("boolean", Value::String(text)) => {
                let t = text.trim().to_ascii_lowercase();
                if matches!(t.as_str(), "true" | "yes" | "false" | "no") {
                    *v = Value::Bool(matches!(t.as_str(), "true" | "yes"));
                    r.fixes.push(format!("read '{key}' as {t}"));
                }
            }
            ("string", Value::Number(n)) => {
                *v = Value::String(n.to_string());
            }
            _ => {}
        }
    }
    // An empty key some models add alongside the real ones.
    if args.contains_key("") && required.iter().all(|k| args.contains_key(k)) {
        args.remove("");
    }
    r
}

/// Arguments that change name with the tool: grep's `pattern` stays,
/// glob's pattern says which folder to list, edit's old/new strings.
fn rename_for(was: &Option<String>, call: &mut ToolCall) {
    let Some(was) = was.as_deref().map(tool_key) else {
        return;
    };
    let Some(args) = call.arguments.as_object_mut() else {
        return;
    };
    if was == "glob" && !args.contains_key("path") {
        // "src/**/*.rs" lists src; "**/*" lists the top.
        let pattern = args.get("pattern").and_then(Value::as_str).unwrap_or("");
        let fixed: Vec<&str> = pattern
            .split('/')
            .take_while(|p| !p.contains('*') && !p.contains('?'))
            .collect();
        let dir = if fixed.is_empty() {
            ".".to_string()
        } else {
            fixed.join("/")
        };
        args.insert("path".into(), Value::String(dir));
    }
    // grep's `path` may be a file: search_files searches its folder.
    if matches!(was.as_str(), "grep" | "rg" | "ripgrep") {
        if let Some(p) = args.get("path").and_then(Value::as_str) {
            let looks_file = std::path::Path::new(p).extension().is_some();
            if looks_file {
                let parent = std::path::Path::new(p)
                    .parent()
                    .map(|d| d.to_string_lossy().replace('\\', "/"))
                    .filter(|d| !d.is_empty())
                    .unwrap_or_else(|| ".".into());
                args.insert("path".into(), Value::String(parent));
            }
        }
    }
}

/// A short tool name from a description: its first few words.
fn short_name(text: &str) -> String {
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2 && !STOP.contains(&w.to_ascii_lowercase().as_str()))
        .take(3)
        .map(str::to_ascii_lowercase)
        .collect();
    if words.is_empty() {
        "unnamed_tool".into()
    } else {
        words.join("_")
    }
}

const STOP: &[&str] = &[
    "the", "and", "for", "that", "this", "with", "into", "from", "tool", "need", "needs", "would",
    "could", "can", "able", "use", "like", "e.g", "some", "any", "are", "was",
];

/// JSON from text, putting right what models often get wrong: a closing
/// brace left out between list items, and closers left off the end.
pub fn parse_loose(text: &str) -> Option<Value> {
    let t = text.trim();
    if !(t.starts_with('[') || t.starts_with('{')) {
        return None;
    }
    if let Ok(v) = serde_json::from_str(t) {
        return Some(v);
    }
    let mut out = String::with_capacity(t.len() + 8);
    let mut stack: Vec<char> = Vec::new();
    let mut in_str = false;
    let mut escaped = false;
    let chars: Vec<char> = t.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' | '[' => {
                // `{` straight after a comma inside an object: the object
                // before it was never closed.
                if c == '{' && stack.last() == Some(&'{') {
                    let prev = out.trim_end();
                    if prev.ends_with(',') {
                        let cut = prev.len() - 1;
                        out.truncate(cut);
                        out.push_str("}, ");
                        stack.pop();
                    }
                }
                stack.push(c);
            }
            '}' | ']' => {
                if stack.pop().is_none() {
                    continue;
                }
            }
            _ => {}
        }
        out.push(c);
        let _ = i;
    }
    if in_str {
        out.push('"');
    }
    while let Some(open) = stack.pop() {
        out.push(if open == '{' { '}' } else { ']' });
    }
    serde_json::from_str(&out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn specs() -> Vec<ToolSpec> {
        let s = |name: &str, params: Value| ToolSpec {
            name: name.into(),
            description: String::new(),
            parameters: params,
        };
        vec![
            s(
                "search_files",
                json!({"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string"}},"required":["pattern"]}),
            ),
            s(
                "list_dir",
                json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}),
            ),
            s(
                "read_file",
                json!({"type":"object","properties":{"path":{"type":"string"},"lines":{"type":"integer"}},"required":["path"]}),
            ),
            s(
                "replace_in_file",
                json!({"type":"object","properties":{"path":{"type":"string"},"old":{"type":"string"},"new":{"type":"string"}},"required":["path","old","new"]}),
            ),
            s(
                "web_fetch",
                json!({"type":"object","properties":{"url":{"type":"string"}},"required":["url"]}),
            ),
            s(
                "recall",
                json!({"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}),
            ),
            s(
                "update_checklist",
                json!({"type":"object","properties":{"items":{"type":"array"},"note":{"type":"string"}}}),
            ),
            s(
                "request_tool",
                json!({"type":"object","properties":{"name":{"type":"string"},"what":{"type":"string"},"why":{"type":"string"}},"required":["name","what"]}),
            ),
        ]
    }

    fn call(name: &str, args: Value) -> ToolCall {
        ToolCall {
            id: "1".into(),
            name: name.into(),
            arguments: args,
        }
    }

    #[test]
    fn other_kits_names_become_forges() {
        let mut c = call(
            "grep",
            json!({"pattern": "IRD", "path": ".forge/output/004-web_fetch.txt"}),
        );
        let r = fix(&mut c, &specs());
        assert_eq!(c.name, "search_files");
        assert_eq!(r.was.as_deref(), Some("grep"));
        assert_eq!(c.arguments["path"], ".forge/output");
        let mut c = call("glob", json!({"pattern": "**/*.txt"}));
        fix(&mut c, &specs());
        assert_eq!(
            (c.name.as_str(), c.arguments["path"].as_str()),
            ("list_dir", Some("."))
        );
        let mut c = call(
            "edit",
            json!({"path": "a.py", "old_string": "x", "new_string": "y"}),
        );
        let r = fix(&mut c, &specs());
        assert_eq!(c.name, "replace_in_file");
        assert_eq!(
            (c.arguments["old"].as_str(), c.arguments["new"].as_str()),
            (Some("x"), Some("y"))
        );
        assert!(r.note().contains("no tool called edit"));
        // A name Forge doesn't know at all stays as it is.
        let mut c = call("frobnicate", json!({}));
        assert!(fix(&mut c, &specs()).is_empty());
    }

    #[test]
    fn web_addresses_go_to_web_fetch() {
        let mut c = call("read_file", json!({"path": "https://example.com/a.pdf"}));
        fix(&mut c, &specs());
        assert_eq!(c.name, "web_fetch");
        assert_eq!(c.arguments["url"], "https://example.com/a.pdf");
    }

    #[test]
    fn lists_sent_as_text_are_read() {
        // As flint:40b sent it: a list in a string, closing braces left out.
        let mut c = call(
            "update_checklist",
            json!({"items": "[{\"state\": \"todo\", \"text\": \"Remove G:\", {\"state\": \"todo\", \"text\": \"Delete G: key\"}]"}),
        );
        let r = fix(&mut c, &specs());
        assert_eq!(
            c.arguments["items"].as_array().map(Vec::len),
            Some(2),
            "{r:?}"
        );
        assert_eq!(c.arguments["items"][1]["text"], "Delete G: key");
        let mut c = call(
            "update_checklist",
            json!({"items": "[{\"text\": \"a\"}]", "": "x"}),
        );
        fix(&mut c, &specs());
        assert!(c.arguments.get("").is_none());
        let mut c = call("read_file", json!({"path": "a", "lines": "20"}));
        fix(&mut c, &specs());
        assert_eq!(c.arguments["lines"], 20);
    }

    #[test]
    fn near_names_and_unnamed_requests() {
        let mut c = call("recall", json!({"why": "the person's Forge repo"}));
        fix(&mut c, &specs());
        assert_eq!(c.arguments["query"], "the person's Forge repo");
        let mut c = call(
            "request_tool",
            json!({"reason": "run_command is off but the task must run tool.py"}),
        );
        let r = fix(&mut c, &specs());
        assert_eq!(c.arguments["name"], "run_command_off");
        assert!(c.arguments["what"].as_str().is_some());
        assert!(!r.is_empty());
        let mut c = call(
            "request_tool",
            json!({"what": "Git inside the sandbox to download a repository"}),
        );
        fix(&mut c, &specs());
        assert_eq!(c.arguments["name"], "git_inside_sandbox");
    }

    #[test]
    fn sound_calls_are_left_alone() {
        let mut c = call("read_file", json!({"path": "a.txt", "lines": 3}));
        assert!(fix(&mut c, &specs()).is_empty());
    }
}
