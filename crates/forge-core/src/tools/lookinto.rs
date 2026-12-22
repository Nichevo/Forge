//! The `look_into` tool: hand a look-up to a helper with a fresh window
//! (see `helpers.rs`). Every call the helper makes is planned and checked
//! by this task's guard; only calls that go ahead without asking run, and
//! only the reading tools are offered at all.

use super::*;
use crate::chat::{ChatMessage, ChatOptions};
use crate::helpers::{self, Run};
use crate::Locked;

impl Toolbox {
    /// The tool, when the task has a helper and may read.
    pub(super) fn look_into_spec(&self) -> Option<ToolSpec> {
        let h = self.look_helper.as_ref()?;
        // Only when it may read something (not helper_specs(): that asks
        // specs(), which asks this).
        let p = self.guard.profile();
        if p.read_files == Mode::Off && p.web_fetch == Mode::Off {
            return None;
        }
        Some(spec(
            "look_into",
            &format!(
                "Hand a look-up to a helper ({}) with a fresh, empty context window. It reads files, searches and \
                 fetches pages with your reading tools, then gives you a short report with where each fact came from. \
                 Use it for anything that takes 3 or more steps of looking (finding where something is in a big folder, \
                 reading several pages, comparing sources), so your own window stays clear for the work. \
                 The helper sees only the question: say everything it needs.",
                h.model
            ),
            json!({"type":"object","properties":{
                "question":{"type":"string","description":"What to find out, in full: what you need, where to look if you know, and what the answer is for."}},
                "required":["question"]}),
        ))
    }

    /// The reading tools a helper is offered: this task's, minus the rest.
    fn helper_specs(&self) -> Vec<ToolSpec> {
        self.specs()
            .into_iter()
            .filter(|s| helpers::READ_ONLY.contains(&s.name.as_str()))
            .collect()
    }

    /// Run the call: a short loop on the helper's model, then its report.
    pub(super) async fn tool_look_into(&self, call: &ToolCall) -> Result<ToolOutput> {
        let h = self
            .look_helper
            .clone()
            .ok_or_else(|| anyhow!("no helper model is on hand for this task"))?;
        let question = call.arguments["question"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_string();
        if question.is_empty() {
            bail!("look_into needs a 'question': what to find out, in full");
        }
        let started = std::time::Instant::now();
        let tools = self.helper_specs();
        let mut run = Run {
            question: question.clone(),
            model: h.model.clone(),
            backend: h.backend.name().to_string(),
            ..Default::default()
        };
        let options = ChatOptions {
            num_ctx: Some(helpers::HELPER_CTX),
            temperature: Some(0.2),
            ..Default::default()
        };
        let mut messages = vec![
            ChatMessage::system(helpers::PROMPT),
            ChatMessage::user(question),
        ];
        let mut from_web = false;
        let mut answered = false;
        for _ in 0..helpers::MAX_TURNS {
            let calls_left = helpers::MAX_CALLS.saturating_sub(run.calls.len());
            let offered: &[ToolSpec] = if calls_left == 0 { &[] } else { &tools };
            let reply = h
                .backend
                .chat(&h.model, &messages, offered, &options, |_| {})
                .await
                .with_context(|| format!("asking the helper {}", h.model))?;
            run.stats.add(&reply.stats);
            if reply.tool_calls.is_empty() {
                run.report = crate::variety::strip_thinking(&reply.content)
                    .trim()
                    .to_string();
                answered = !run.report.is_empty();
                break;
            }
            messages.push(ChatMessage::assistant(
                reply.content.clone(),
                reply.tool_calls.clone(),
            ));
            for c in &reply.tool_calls {
                let (text, web) = self
                    .helper_call(c, run.calls.len() >= helpers::MAX_CALLS)
                    .await;
                from_web |= web;
                run.calls.push(json!({
                    "name": c.name,
                    "args": truncate_middle(&c.arguments.to_string(), 200),
                    "result": truncate_middle(&text, 300),
                }));
                messages.push(ChatMessage::tool_result(c, text));
            }
        }
        if !answered {
            // Out of turns or calls: one last turn with no tools, to write up.
            run.cut_short = true;
            messages.push(ChatMessage::user(
                "Stop looking now. Write your report from what you found: the answer if you have it, what you found, and what is still unknown.",
            ));
            if let Ok(reply) = h
                .backend
                .chat(&h.model, &messages, &[], &options, |_| {})
                .await
            {
                run.stats.add(&reply.stats);
                run.report = crate::variety::strip_thinking(&reply.content)
                    .trim()
                    .to_string();
            }
        }
        run.tokens = run.stats.prompt_tokens + run.stats.completion_tokens;
        run.secs = started.elapsed().as_secs_f64();
        let text = helpers::handed_back(&run);
        self.helper_runs.locked().push(run);
        Ok(ToolOutput {
            text,
            from_web,
            images: Vec::new(),
        })
    }

    /// One call of the helper's: only reading tools, only what this task's
    /// guard allows without asking. Returns the text and whether it came
    /// from the web.
    async fn helper_call(&self, c: &ToolCall, over_limit: bool) -> (String, bool) {
        if over_limit {
            return (
                "Not run: you have used all your tool calls. Write your report now.".into(),
                false,
            );
        }
        if !helpers::READ_ONLY.contains(&c.name.as_str()) {
            return (
                format!(
                    "Not run: a helper can only read ({}).",
                    helpers::READ_ONLY.join(", ")
                ),
                false,
            );
        }
        let plan = match self.plan(c) {
            Ok(Plan::Act(actions)) => actions,
            Ok(_) => {
                return (
                    "Not run: that isn't something a helper can do.".into(),
                    false,
                )
            }
            Err(e) => return (format!("Error: {e:#}"), false),
        };
        match self.decide(&plan) {
            Decision::Allow => {}
            Decision::Ask(why) | Decision::Deny(why) => {
                return (
                    format!("Not run: it needs the person's OK ({why}), which a helper can't ask for. Say in your report what you would need."),
                    false,
                )
            }
        }
        match Box::pin(self.execute_inner(c)).await {
            Ok(out) => {
                let text = truncate_middle(&self.secrets.redact(&out.text), MAX_OUTPUT_CHARS / 2);
                let text = if out.from_web {
                    label_source(c, &text)
                } else {
                    text
                };
                (text, out.from_web)
            }
            Err(e) => (format!("Error: {e:#}"), false),
        }
    }
}
