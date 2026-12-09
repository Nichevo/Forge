//! Keeping the conversation inside the model's context window.

use super::*;

/// Messages kept as they are at the end of a run's conversation when
/// older ones are folded into a summary.
pub(super) const KEEP_RECENT: usize = 6;

/// The window an OpenAI-compatible server of your own runs a model with,
/// when it says (SGLang and vLLM do). Hosted APIs are left alone: their
/// windows are far bigger than anything a task sends.
pub(super) async fn server_window(backend: &Backend, model: &str) -> Option<u32> {
    let cfg = backend.config();
    if cfg.kind != crate::backend::BackendKind::OpenAi || cfg.cloud {
        return None;
    }
    let facts = backend.model_facts(model).await.ok()??;
    facts
        .context_length
        .map(|n| n.min(u64::from(u32::MAX)) as u32)
}

/// The older messages to fold into a summary: everything after the system
/// prompt and the task, up to the last few, starting the kept part at a
/// model turn so tool results stay with their calls.
pub fn compact_range(messages: &[ChatMessage]) -> Option<std::ops::Range<usize>> {
    let head = 2.min(messages.len());
    let mut tail = messages.len().saturating_sub(KEEP_RECENT);
    while tail < messages.len() && messages[tail].role == "tool" {
        tail += 1;
    }
    (tail > head + 1).then_some(head..tail)
}

/// A rough count of the tokens a conversation takes. It errs high (about
/// three characters a token) so a window is never overfilled by surprise.
pub fn estimate_tokens(messages: &[ChatMessage]) -> u64 {
    messages
        .iter()
        .map(|m| {
            let calls: usize = m
                .tool_calls
                .iter()
                .map(|c| c.name.len() + c.arguments.to_string().len())
                .sum();
            ((m.content.chars().count() + calls) / 3 + 8) as u64
        })
        .sum()
}

/// How many tokens of a window the conversation may use, leaving the rest
/// for the model's thinking and answer.
pub fn prompt_budget(window: u32) -> u64 {
    window as u64 * 3 / 4
}

/// Tool results are never shortened below this many characters.
pub(super) const MIN_TOOL_RESULT: usize = 1_500;

/// Shorten the longest tool results until the conversation fits `budget`
/// tokens, each at most once. The system prompt and the task (the first
/// two messages) are never touched, so the model always sees what it was asked. Returns how
/// many messages were shortened.
///
/// Once it has to cut, it cuts to a fifth under `budget`, so the next few
/// turns fit as they are: each cut changes the start of the conversation,
/// which makes a model server read all of it again instead of reusing
/// what it already read (its prompt cache).
pub fn fit_to_window(messages: &mut [ChatMessage], budget: u64) -> usize {
    let mut shortened = std::collections::BTreeSet::new();
    if estimate_tokens(messages) <= budget {
        return 0;
    }
    let budget = budget * 4 / 5;
    loop {
        let estimate = estimate_tokens(messages);
        if estimate <= budget {
            break;
        }
        let Some((i, len)) = messages
            .iter()
            .enumerate()
            .skip(2)
            .filter(|(i, m)| m.role == "tool" && !shortened.contains(i))
            .map(|(i, m)| (i, m.content.chars().count()))
            .filter(|(_, len)| *len > MIN_TOOL_RESULT)
            // The longest; the oldest of equals, as the model has used it.
            .max_by_key(|(i, len)| (*len, std::cmp::Reverse(*i)))
        else {
            break;
        };
        // Cut what is over, plus room for the note, but keep both ends.
        let over = ((estimate - budget) * 3) as usize + 200;
        let keep = len.saturating_sub(over).max(MIN_TOOL_RESULT);
        let m = &mut messages[i];
        m.content = format!(
            "[Forge: shortened to fit the model's context window; ask again for a narrower part if you need the rest.]\n{}",
            crate::tools::truncate_middle(&m.content, keep)
        );
        shortened.insert(i);
    }
    shortened.len()
}

/// How folded steps are summarised: fixed headings, so nothing the rest
/// of the task needs is left to chance.
const SUMMARY_PROMPT: &str =
    "Summarise the earlier steps of a task for the model doing it, under these headings, \
each with short bullet points (write \"- none\" when a heading has nothing):\n\
Done so far: what was tried and what worked.\n\
Found: facts the rest of the task needs, exactly (names, numbers, paths, error messages).\n\
Changed: files written or edited, and how.\n\
Decided: choices made and why.\n\
Still to do: what is left, in order.\n\
Plain text, under 350 words.";

/// Files the folded steps wrote or edited, in order, once each.
pub(super) fn files_changed(steps: &[ChatMessage]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in steps.iter().flat_map(|m| m.tool_calls.iter()) {
        if !matches!(
            c.name.as_str(),
            "write_file" | "replace_in_file" | "append_file"
        ) {
            continue;
        }
        if let Some(p) = c.arguments["path"].as_str() {
            let p = p.trim().to_string();
            out.retain(|x| x != &p);
            out.push(p);
        }
    }
    out
}

/// The note that replaces folded steps: the summary, then what Forge
/// knows for sure: the files changed (with the start of each as it is
/// now, so the model needn't read them again) and the checklist.
pub(super) fn compaction_note(
    n: usize,
    summary: &str,
    steps: &[ChatMessage],
    checklist: Option<&Value>,
    workspace: Option<&std::path::Path>,
) -> String {
    let mut out = format!(
        "[Forge: to save room, {n} earlier messages were folded into this summary. Their full text is kept: \
         look it up with recall_steps. Your task is still the first message above.]\n{}",
        summary.trim()
    );
    let files = files_changed(steps);
    if !files.is_empty() {
        out.push_str("\n\nFiles changed in those steps (Forge's record):");
        for f in files.iter().rev().take(8) {
            out.push_str(&format!("\n- {f}"));
        }
        // The newest few as they are now.
        for f in files.iter().rev().take(RELOAD_FILES) {
            let Some(text) = workspace
                .map(|w| w.join(f))
                .and_then(|p| std::fs::read_to_string(p).ok())
            else {
                continue;
            };
            out.push_str(&format!(
                "\n\n{f} as it is now:\n{}",
                crate::tools::truncate_middle(&text, RELOAD_CHARS)
            ));
        }
    }
    if let Some(items) = checklist.and_then(Value::as_array) {
        out.push_str("\n\nYour checklist:");
        for i in items {
            let state = i["state"].as_str().unwrap_or("todo");
            out.push_str(&format!(
                "\n- [{}] {}",
                if state == "done" {
                    "x"
                } else if state == "doing" {
                    "~"
                } else {
                    " "
                },
                i["text"].as_str().unwrap_or("")
            ));
        }
    }
    out
}

/// Files shown again after a fold, and how much of each.
const RELOAD_FILES: usize = 2;
const RELOAD_CHARS: usize = 2_000;

/// A short summary of earlier steps, from the run's own model; if that
/// fails, the steps shortened by hand.
pub(super) async fn summarise_steps(
    backend: &Backend,
    model: &str,
    steps: &[ChatMessage],
    opts: &ChatOptions,
) -> String {
    let mut text = String::new();
    for m in steps {
        let body: String = m.content.chars().take(4000).collect();
        let calls: Vec<String> = m
            .tool_calls
            .iter()
            .map(|c| format!("{}({})", c.name, c.arguments))
            .collect();
        text.push_str(&format!(
            "[{}] {}{}\n",
            m.role,
            body,
            if calls.is_empty() {
                String::new()
            } else {
                format!(" calls: {}", calls.join(", "))
            }
        ));
    }
    let ask = vec![
        ChatMessage::system(SUMMARY_PROMPT),
        ChatMessage::user(text.clone()),
    ];
    match backend.chat(model, &ask, &[], opts, |_| {}).await {
        Ok(r) if !visible(&r.content).is_empty() => visible(&r.content),
        _ => steps
            .iter()
            .map(|m| {
                let short: String = m.content.chars().take(300).collect();
                format!("[{}] {short}", m.role)
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// A resumed run starts from the earlier run's conversation: drop the
/// turns where the model said nothing, and Forge's "carry on" asks after
/// them, so the new run does not start with a window full of dead ends.
/// Returns how many messages went.
pub fn drop_empty_turns(messages: &mut Vec<ChatMessage>) -> usize {
    let before = messages.len();
    let mut out: Vec<ChatMessage> = Vec::with_capacity(messages.len());
    let mut after_empty = false;
    for m in messages.drain(..) {
        let empty = m.role == "assistant"
            && m.tool_calls.is_empty()
            && super::visible(&m.content).is_empty();
        if empty {
            after_empty = true;
            continue;
        }
        if after_empty
            && m.role == "user"
            && (m.content.starts_with("You stopped there:")
                || m.content
                    .starts_with("[Forge: your last turn ran out of room"))
        {
            continue;
        }
        after_empty = false;
        out.push(m);
    }
    *messages = out;
    before - messages.len()
}
