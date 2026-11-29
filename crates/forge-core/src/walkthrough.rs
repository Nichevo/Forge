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
