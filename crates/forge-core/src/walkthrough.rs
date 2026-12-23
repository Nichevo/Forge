//! Walkthroughs: a short Markdown page per run saying what happened, so you
//! can check a finished task without reading the raw log. It covers the
//! model and why it was picked, what the task ran and changed, the check
//! and review, any screenshots or images it made, and its answer.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::Value;

use crate::store::{RunEvent, Store};

/// Where a run's walkthrough is written.
pub fn path_for(data_dir: &Path, task_id: i64, run_id: i64) -> PathBuf {
    data_dir
        .join("walkthroughs")
        .join(format!("task-{task_id}"))
        .join(format!("run-{run_id}.md"))
}

/// Write the walkthrough for a finished run and return its path. Pictures
/// the run made are copied next to it so the page shows them.
pub fn write(store: &Store, data_dir: &Path, run_id: i64, outcome: &str) -> Result<PathBuf> {
    let run = store
        .get_run(run_id)?
        .ok_or_else(|| anyhow::anyhow!("no run {run_id}"))?;
    let task = store
        .get_task(run.task_id)?
        .ok_or_else(|| anyhow::anyhow!("no task {}", run.task_id))?;
    let events = store.list_events(run_id)?;
    let path = path_for(data_dir, task.id, run_id);
    let dir = path.parent().unwrap_or(data_dir).to_path_buf();
    std::fs::create_dir_all(&dir)?;

    let mut md = format!("# Task {}: {}\n\n", task.id, task.title.trim());
    md.push_str(&format!(
        "**Result:** {outcome}  \n**Run:** {run_id}, attempt {}, on {} with {}",
        run.attempt,
        run.backend.as_deref().unwrap_or("?"),
        run.model
    ));
    if let Some(role) = &task.role {
        md.push_str(&format!(" as the {role}"));
    }
    md.push_str("  \n");
    if let Some(why) = find(&events, "route").and_then(|e| e.data["why"].as_str()) {
        md.push_str(&format!("**Why this model:** {why}  \n"));
    }
    if let (Some(tps), Some(ms)) = (run.tokens_per_second, run.total_ms) {
        md.push_str(&format!(
            "**Speed:** {tps:.1} tokens/s, {:.1} minutes of model time  \n",
            ms as f64 / 60000.0
        ));
    }

    // What it did: every tool decision, in order.
    let steps: Vec<String> = events
        .iter()
        .filter(|e| e.kind == "decision")
        .map(|e| {
            let d = &e.data;
            let mark = match d["decision"].as_str().unwrap_or("") {
                "allow" => "",
                "ask" => " (asked you)",
                _ => " (refused)",
            };
            format!("- {}{mark}", d["action"].as_str().unwrap_or(""))
        })
        .collect();
    if !steps.is_empty() {
        md.push_str("\n## What it did\n\n");
        md.push_str(&steps.join("\n"));
        md.push('\n');
    }

    let pictures: Vec<String> = events
        .iter()
        .filter(|e| e.kind == "image")
        .flat_map(|e| {
            e.data["files"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|f| f.as_str().map(str::to_string))
        })
        .collect();
    if !pictures.is_empty() {
        md.push_str("\n## Pictures\n\n");
        for (i, p) in pictures.iter().enumerate() {
            let src = Path::new(p);
            let name = format!(
                "{run_id}-{i}-{}",
                src.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("image.png")
            );
            if std::fs::copy(src, dir.join(&name)).is_ok() {
                md.push_str(&format!("![{}]({name})\n\n", src.display()));
            }
        }
    }

    if let Some(c) = find(&events, "check") {
        let passed = c.data["passed"].as_bool().unwrap_or(false);
        md.push_str(&format!(
            "\n## Check\n\n`{}`: {}\n",
            c.data["command"].as_str().unwrap_or(""),
            if passed { "passed" } else { "failed" }
        ));
        if !passed {
            md.push_str(&format!(
                "\n```\n{}\n```\n",
                crate::tools::truncate_middle(c.data["output"].as_str().unwrap_or(""), 3000)
            ));
        }
    }
    if let Some(r) = find(&events, "review") {
        md.push_str("\n## Review\n\n");
        if let Some(err) = r.data["error"].as_str() {
            md.push_str(&format!("The review could not run: {err}\n"));
        } else {
            let accept = r.data["accept"].as_bool().unwrap_or(false);
            md.push_str(if accept {
                "Accepted.\n"
            } else {
                "Handed back.\n"
            });
            for reason in strings(&r.data["reasons"]) {
                md.push_str(&format!("- {reason}\n"));
            }
            for unmet in strings(&r.data["unmet"]) {
                md.push_str(&format!("- Not met: {unmet}\n"));
            }
        }
    }
    if let Some(c) = find(&events, "contract") {
        md.push_str(&format!(
            "\n## Missing sections\n\nThe answer did not have: {}\n",
            strings(&c.data["missing"]).join(", ")
        ));
    }
    if let Some(g) = find(&events, "git") {
        if let Some(summary) = g.data["summary"].as_str() {
            md.push_str(&format!("\n## Git\n\n{summary}\n"));
        }
    }
    let looked = crate::shown::Report::of(&events)
        .map(|r| r.lines())
        .unwrap_or_default();
    if !looked.is_empty() {
        md.push_str("\n## What Forge looked at itself\n\n");
        for l in &looked {
            md.push_str(&format!("- {l}\n"));
        }
    }
    let unchecked = not_checked(&events, &run.output);
    if !unchecked.is_empty() {
        md.push_str("\n## Not checked\n\n");
        for u in &unchecked {
            md.push_str(&format!("- {u}\n"));
        }
    }
    if !run.output.trim().is_empty() {
        md.push_str("\n## Answer\n\n");
        md.push_str(run.output.trim());
        md.push('\n');
    } else if let Some(e) = &run.error {
        md.push_str(&format!("\n## Error\n\n{e}\n"));
    }
    std::fs::write(&path, md)?;
    Ok(path)
}

/// What nobody verified in a run, so you know what to look at yourself:
/// changes no check ran on, an answer no other model reviewed, facts from
/// the web, commands the answer claims but the run never ran, assumptions,
/// and steps that were summarised or nudged.
pub fn not_checked(events: &[RunEvent], output: &str) -> Vec<String> {
    let did = |prefix: &str| {
        events.iter().any(|e| {
            e.kind == "decision"
                && e.data["decision"] == "allow"
                && e.data["action"]
                    .as_str()
                    .is_some_and(|a| a.split(", ").any(|one| one.starts_with(prefix)))
        })
    };
    let answered = !output.trim().is_empty();
    let mut out = Vec::new();
    let changed = did("write ") || did("git commit") || did("git apply");
    if changed && find(events, "check").is_none() {
        out.push("No check ran on the changes, so nothing proves they work (set a check command for the project).".to_string());
    }
    if answered && find(events, "review").is_none() {
        out.push("No second model reviewed the answer.".into());
    }
    let shown = crate::shown::Report::of(events).unwrap_or_default();
    out.extend(shown.not_checked());
    // Quotations and links were checked: what is left is whether the pages
    // themselves are right.
    let checked = !shown.sources.is_empty();
    if checked && (did("search the web") || did("open ")) {
        out.push("Forge matched its quotations and links to the pages it read, not whether those pages are right.".into());
    } else if did("search the web") || did("open ") {
        out.push("Facts taken from the web were not cross-checked; open the sources to confirm what matters.".into());
    }
    let lower = output.to_ascii_lowercase();
    let claims_runs =
        lower.contains("what i ran") || lower.contains("i ran ") || lower.contains("tests pass");
    if claims_runs && !did("run `") && !did("run Python") {
        out.push("The answer talks about running things, but no command ran during this run: treat those results as unverified.".into());
    }
    if output
        .lines()
        .any(|l| l.trim_start().starts_with("Assumptions:"))
    {
        out.push("The assumptions at the top of the answer were not confirmed with you.".into());
    }
    let compacted = events.iter().filter(|e| e.kind == "compacted").count();
    if compacted > 0 {
        out.push(format!("Older steps were summarised {compacted} time(s) to save room; details from them may have been lost."));
    }
    let nudges = events.iter().filter(|e| e.kind == "nudge").count();
    if nudges > 0 {
        out.push(format!(
            "The model stopped short and was asked to carry on {nudges} time(s)."
        ));
    }
    out
}

fn find<'a>(events: &'a [RunEvent], kind: &str) -> Option<&'a RunEvent> {
    events.iter().rev().find(|e| e.kind == kind)
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(kind: &str, data: Value) -> RunEvent {
        RunEvent {
            run_id: 1,
            seq: 0,
            at: chrono::Utc::now(),
            kind: kind.into(),
            data,
        }
    }

    #[test]
    fn unverified_parts_of_a_run_are_listed() {
        let events = vec![
            ev(
                "decision",
                json!({"action": "read a.rs, write a.rs", "decision": "allow"}),
            ),
            ev(
                "decision",
                json!({"action": "search the web for \"x\"", "decision": "allow"}),
            ),
            ev("nudge", json!({})),
            ev("compacted", json!({})),
        ];
        let out = not_checked(
            &events,
            "Assumptions: Rust 1.80\n\nI ran the tests and they pass.",
        );
        let all = out.join("\n");
        assert!(all.contains("No check ran"), "{all}");
        assert!(all.contains("No second model"));
        assert!(all.contains("from the web"));
        assert!(all.contains("no command ran"));
        assert!(all.contains("assumptions"));
        assert!(all.contains("summarised 1"));
        assert!(all.contains("carry on 1"));
    }

    #[test]
    fn a_checked_reviewed_run_has_little_to_flag() {
        let events = vec![
            ev(
                "decision",
                json!({"action": "write a.rs", "decision": "allow"}),
            ),
            ev(
                "decision",
                json!({"action": "run `cargo test`", "decision": "allow"}),
            ),
            ev("check", json!({"passed": true})),
            ev("review", json!({"passed": true})),
        ];
        assert!(not_checked(&events, "I ran cargo test; tests pass.").is_empty());
    }
}
