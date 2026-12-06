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
pub fn fit_to_window(messages: &mut [ChatMessage], budget: u64) -> usize {
    let mut shortened = std::collections::BTreeSet::new();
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
        ChatMessage::system(
            "Summarise the earlier steps of a task for the model doing it: what was tried, what was found (names, numbers, paths), what was changed, and what is still to do. Keep every fact the rest of the task may need. Plain text, under 300 words.",
        ),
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
