//! `pc_check` and `explain_code`: What's wrong's checks and the code
//! explainer as task tools, so a task asked to troubleshoot Windows uses
//! Forge's fixed, read-only checks instead of writing its own PowerShell.
//! Fixes never run from a task: the model is told which ones Forge has,
//! and you press them on This PC › What's wrong, where Forge checks before
//! and after.

use anyhow::{anyhow, Result};
use serde_json::{json, Value};

use crate::chat::ToolSpec;

/// The tool names, so the runner can tell them from the others.
pub const NAMES: &[&str] = &["pc_check", "explain_code"];

pub fn specs() -> Vec<ToolSpec> {
    let problems: Vec<String> = super::PROBLEMS
        .iter()
        .map(|p| format!("{} ({})", p.id, p.title))
        .collect();
    let checks: Vec<&str> = super::probes::CHECKS.iter().map(|c| c.id).collect();
    vec![
        ToolSpec {
            name: "pc_check".into(),
            description: format!(
                "Troubleshoot this Windows PC with Forge's own read-only checks: give a problem in plain words or by id, \
                 or one check by id. It returns what each check found (fine, worth a look, problem, or couldn't check), \
                 the likely cause, and which fixes Forge can run. Use this instead of writing PowerShell or cmd yourself \
                 to diagnose Windows. It changes nothing; fixes are pressed by the person on This PC › What's wrong. \
                 Problems: {}. Checks: {}.",
                problems.join(", "),
                checks.join(", ")
            ),
            parameters: json!({"type":"object","properties":{
                "problem":{"type":"string","description":"The problem in plain words (\"no sound from speakers\") or a problem id."},
                "check":{"type":"string","description":"Optional: run just this one check by id instead."}}}),
        },
        ToolSpec {
            name: "explain_code".into(),
            description: "Explain Windows error codes in plain words, offline: HRESULTs and Windows Update codes \
                          (0x80070005, 0x8024402C), crash codes (0xC0000005, -1073741819), installer exit codes (1603, 3010), \
                          Device Manager codes (Code 43) and blue screen stop codes (stop 0x116). Give one or several in any text."
                .into(),
            parameters: json!({"type":"object","properties":{"code":{"type":"string"}},"required":["code"]}),
        },
    ]
}

/// Run one of the tools (blocking: run it off the async threads).
pub fn run(name: &str, args: &Value) -> Result<String> {
    let s = |k: &str| {
        args.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
    };
    match name {
        "explain_code" => Ok(crate::pccare::codes::as_text(
            &crate::pccare::codes::explain(s("code")),
        )),
        "pc_check" => {
            if !s("check").is_empty() {
                let c = super::run_check(s("check"), &[], chrono::Utc::now()).ok_or_else(|| {
                    anyhow!(
                        "there is no check called '{}'. Checks: {}",
                        s("check"),
                        super::probes::CHECKS
                            .iter()
                            .map(|c| c.id)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })?;
                let p = super::Problem {
                    id: "check",
                    title: "One check",
                    words: &[],
                    checks: &[],
                    focus: &[],
                    more: &[],
                    part: "",
                };
                return Ok(super::as_text(&super::finish(
                    &p,
                    vec![c],
                    chrono::Utc::now(),
                    "a task",
                    "",
                )));
            }
            let words = s("problem");
            let p = super::problem(words)
                .or_else(|| super::matching(words).first().map(|(p, _)| *p))
                .ok_or_else(|| {
                    anyhow!(
                        "Forge has no checks for '{words}'. Give one of: {}",
                        super::PROBLEMS
                            .iter()
                            .map(|p| p.id)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                })?;
            Ok(super::as_text(&super::diagnose(p, "a task", words)))
        }
        other => Err(anyhow!("there is no PC tool named '{other}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explains_and_refuses_unknown_problems() {
        let t = run("explain_code", &json!({"code": "0x80070005"})).unwrap();
        assert!(t.contains("E_ACCESSDENIED"));
        assert!(run("pc_check", &json!({"problem": "bake a cake"})).is_err());
        assert!(run("pc_check", &json!({"check": "nope"})).is_err());
        let one = run("pc_check", &json!({"check": "busy_now"})).unwrap();
        assert!(one.contains("How busy the PC is"), "{one}");
    }

    #[test]
    fn specs_name_every_problem() {
        let d = &specs()[0].description;
        assert!(super::super::PROBLEMS.iter().all(|p| d.contains(p.id)));
    }
}
