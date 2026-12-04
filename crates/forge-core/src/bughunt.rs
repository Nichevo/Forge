//! Bug hunt: a second model reads a task's changes looking only for bugs,
//! and lists each one with the file and line, how bad it is and why. The
//! findings show on the diff in the code view. It does not judge whether
//! the task did what was asked (the review and the score do that).
//!
//! The model is the review model from Settings > Scoring answers, never
//! the one that wrote the code, and a cloud one only within the spend cap.

use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::backend::{Backend, ForgeConfig};
use crate::chat::{ChatMessage, ChatOptions};
use crate::grading::Judge;
use crate::secrets::Secrets;
use crate::store::{Store, Task};

/// Settings key of a task's bug hunt.
pub fn key(task_id: i64) -> String {
    format!("bughunt:{task_id}")
}

/// Most of the diff the model reads.
const DIFF_CHARS: usize = 40_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub file: String,
    #[serde(default)]
    pub line: Option<u32>,
    /// high, medium or low.
    pub severity: String,
    /// The bug, in a sentence.
    pub what: String,
    /// Why it is a bug: what goes wrong, with which input.
    #[serde(default)]
    pub why: String,
    /// A fix, if the model has one.
    #[serde(default)]
    pub fix: Option<String>,
}

/// A task's bug hunt, as kept.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Hunt {
    /// running, done or failed.
    pub state: String,
    pub at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub backend: Option<String>,
    #[serde(default)]
    pub findings: Vec<Finding>,
    /// The model's word on the whole change, a line or two.
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub usd: Option<f64>,
    /// The diff was longer than the model reads.
    #[serde(default)]
    pub cut: bool,
}

pub fn load(store: &Store, task_id: i64) -> Option<Hunt> {
    store
        .get_setting(&key(task_id))
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
}

pub fn save(store: &Store, task_id: i64, h: &Hunt) -> Result<()> {
    store.set_setting(&key(task_id), &serde_json::to_value(h)?)
}

const PROMPT: &str = "You review code changes for bugs, and only bugs. \
Read the diff and list each real defect: wrong logic, off-by-one, a missed case or error, \
unsafe input handling, a race, a resource left open, a broken call, a test that cannot fail. \
Do not list style, naming, missing comments or ideas for features. \
Do not list something unless you can say what input or situation makes it go wrong. \
For each bug give the file as in the diff, the line number in the new file, \
a severity (high: wrong results, data loss or a security hole; medium: fails in some cases; low: an edge case), \
what the bug is in one sentence, why (the input or situation that breaks it), and a fix if you have one. \
If there are no bugs, return an empty list: that is a good answer. \
Reply with JSON only: {\"findings\": [{\"file\", \"line\", \"severity\", \"what\", \"why\", \"fix\"}], \"summary\": \"one or two sentences\"}.";

/// Messages for the model.
pub fn messages(task: &Task, diff: &str) -> (Vec<ChatMessage>, bool) {
    let cut = diff.len() > DIFF_CHARS;
    let user = format!(
        "## What the task was asked\n{}\n\n{}\n\n## The changes\n```diff\n{}\n```\n",
        task.title.trim(),
        crate::tools::truncate_middle(task.spec.trim(), 4_000),
        crate::tools::truncate_middle(diff.trim(), DIFF_CHARS),
    );
    (
        vec![ChatMessage::system(PROMPT), ChatMessage::user(user)],
        cut,
    )
}

#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    findings: Vec<RawFinding>,
    #[serde(default)]
    summary: String,
}

#[derive(Deserialize)]
struct RawFinding {
    #[serde(default)]
    file: String,
    #[serde(default)]
    line: Option<serde_json::Value>,
    #[serde(default)]
    severity: String,
    #[serde(default)]
    what: String,
    #[serde(default)]
    why: String,
    #[serde(default)]
    fix: Option<String>,
}

/// Read the model's reply: the first JSON object in it. Findings with no
/// file or no words are dropped; the worst come first.
pub fn parse(text: &str) -> Result<(Vec<Finding>, String)> {
    let (Some(s), Some(e)) = (text.find('{'), text.rfind('}')) else {
        return Err(anyhow!(
            "the model did not reply with JSON: {}",
            text.trim()
        ));
    };
    let raw: Raw = serde_json::from_str(&text[s..=e])
        .map_err(|err| anyhow!("the model's JSON could not be read ({err})"))?;
    let mut out: Vec<Finding> = raw
        .findings
        .into_iter()
        .filter(|f| !f.file.trim().is_empty() && !f.what.trim().is_empty())
        .map(|f| {
            let line = match f.line {
                Some(serde_json::Value::Number(n)) => n.as_u64().map(|n| n as u32),
                Some(serde_json::Value::String(s)) => s
                    .trim()
                    .trim_start_matches('L')
                    .split(|c: char| !c.is_ascii_digit())
                    .next()
                    .and_then(|n| n.parse().ok()),
                _ => None,
            }
            .filter(|n| *n > 0);
            let severity = match f.severity.trim().to_ascii_lowercase().as_str() {
                "high" | "critical" | "major" => "high",
                "low" | "minor" | "info" => "low",
                _ => "medium",
            }
            .to_string();
            let file = f
                .file
                .trim()
                .trim_start_matches("a/")
                .trim_start_matches("b/")
                .trim_start_matches("./")
                .replace('\\', "/");
            Finding {
                file,
                line,
                severity,
                what: f.what.trim().to_string(),
                why: f.why.trim().to_string(),
                fix: f
                    .fix
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty()),
            }
        })
        .collect();
    let rank = |s: &str| match s {
        "high" => 0,
        "medium" => 1,
        _ => 2,
    };
    out.sort_by_key(|f| rank(&f.severity));
    out.truncate(30);
    Ok((out, raw.summary.trim().to_string()))
}

fn schema() -> serde_json::Value {
    serde_json::json!({"type": "object", "properties": {
        "findings": {"type": "array", "items": {"type": "object", "properties": {
            "file": {"type": "string"}, "line": {"type": "integer"},
            "severity": {"type": "string", "enum": ["high", "medium", "low"]},
            "what": {"type": "string"}, "why": {"type": "string"}, "fix": {"type": "string"}},
            "required": ["file", "severity", "what", "why"]}},
        "summary": {"type": "string"}},
        "required": ["findings", "summary"]})
}

/// Hunt for bugs in `diff`. Cloud spend is recorded against the task.
pub async fn hunt(
    store_path: &std::path::Path,
    cfg: &ForgeConfig,
    secrets: &Secrets,
    judge: &Judge,
    task: &Task,
    diff: &str,
) -> Hunt {
    let mut h = Hunt {
        state: "done".into(),
        at: Some(Utc::now()),
        model: Some(judge.model.clone()),
        backend: Some(judge.backend.clone()),
        ..Default::default()
    };
    if diff.trim().is_empty() {
        h.summary = "The task changed no files, so there is nothing to look at.".into();
        return h;
    }
    let (msgs, cut) = messages(task, diff);
    h.cut = cut;
    let result = async {
        let bc = cfg
            .find(&judge.backend)
            .ok_or_else(|| anyhow!("there is no backend called '{}'", judge.backend))?;
        let backend = Backend::connect_with(bc, Some(secrets))?;
        let opts = ChatOptions {
            num_ctx: Some(24_576),
            temperature: Some(0.0),
            ..Default::default()
        };
        tokio::time::timeout(
            std::time::Duration::from_secs(900),
            backend.chat_json(&judge.model, &msgs, &opts, schema()),
        )
        .await
        .map_err(|_| anyhow!("the model took more than 15 minutes"))?
    }
    .await;
    match result {
        Ok(reply) => {
            if judge.cloud {
                if let Ok(usd) = cfg.cloud.cost(&judge.model, &reply.stats) {
                    if let Ok(store) = Store::open(store_path) {
                        let _ = store.add_spend(
                            Some(task.id),
                            None,
                            &judge.backend,
                            &judge.model,
                            reply.stats.prompt_tokens,
                            reply.stats.completion_tokens,
                            usd,
                        );
                    }
                    h.usd = Some(usd);
                }
            }
            match parse(&crate::runner::visible(&reply.content)) {
                Ok((findings, summary)) => {
                    h.findings = findings;
                    h.summary = summary;
                }
                Err(e) => {
                    h.state = "failed".into();
                    h.error = Some(format!("{e:#}"));
                }
            }
        }
        Err(e) => {
            h.state = "failed".into();
            h.error = Some(format!("{e:#}"));
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn findings_are_read_tidied_and_worst_first() {
        let (f, summary) = parse(
            "Here you go:\n```json\n{\"findings\":[\
             {\"file\":\"b/src/a.py\",\"line\":\"L12\",\"severity\":\"minor\",\"what\":\"Empty list crashes\",\"why\":\"max([])\"},\
             {\"file\":\"src/b.py\",\"line\":40,\"severity\":\"critical\",\"what\":\"Off by one\",\"why\":\"range(n-1) skips the last\",\"fix\":\"range(n)\"},\
             {\"file\":\"\",\"severity\":\"high\",\"what\":\"no file\"}],\
             \"summary\":\"Two bugs.\"}\n```",
        )
        .unwrap();
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].file, "src/b.py");
        assert_eq!(f[0].severity, "high");
        assert_eq!(f[0].fix.as_deref(), Some("range(n)"));
        assert_eq!(f[1].file, "src/a.py");
        assert_eq!(f[1].line, Some(12));
        assert_eq!(f[1].severity, "low");
        assert_eq!(summary, "Two bugs.");
        assert!(parse("no bugs!").is_err());
        assert!(parse("{\"findings\":[],\"summary\":\"Clean.\"}")
            .unwrap()
            .0
            .is_empty());
    }

    #[test]
    fn the_model_is_told_to_hunt_bugs_only() {
        let store = Store::open_in_memory().unwrap();
        let t = store
            .add_task(&crate::store::NewTask {
                project: "p".into(),
                title: "Skip big files".into(),
                ..Default::default()
            })
            .unwrap();
        let (m, cut) = messages(&t, "+x = 1\n");
        assert!(!cut);
        assert!(m[0].content.contains("only bugs"));
        assert!(m[1].content.contains("Skip big files") && m[1].content.contains("+x = 1"));
        let (_, cut) = messages(&t, &"+y\n".repeat(20_000));
        assert!(cut);
    }
}
