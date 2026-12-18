//! A task's pull request after it is opened: GitHub's checks on it, and
//! merging it when they pass. Uses your `github` token if one is kept,
//! else the GitHub CLI's own sign-in (`gh api`).

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use serde_json::Value;

use crate::quiet::NoWindow;

/// `owner/repo` and the number in a pull request's address.
pub fn parse_pr_url(url: &str) -> Option<(String, u64)> {
    let rest = url.trim().strip_prefix("https://github.com/")?;
    let mut parts = rest.split('/');
    let (owner, repo, pull, num) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let plain = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if pull != "pull" || !plain(owner) || !plain(repo) {
        return None;
    }
    let n: u64 = num.split(['#', '?']).next()?.parse().ok()?;
    Some((format!("{owner}/{repo}"), n))
}

/// The newest pull request address in a task's notes, if it has one.
pub fn pr_url_in(notes: &[crate::store::Note]) -> Option<String> {
    notes.iter().rev().find_map(|n| {
        n.body
            .split_whitespace()
            .map(|w| w.trim_end_matches(['.', ',', ')']))
            .find(|w| parse_pr_url(w).is_some())
            .map(String::from)
    })
}

/// One check on the pull request's newest commit.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Check {
    pub name: String,
    /// `queued`, `in_progress` or `completed`.
    pub status: String,
    /// When completed: `success`, `failure`, `neutral`, `skipped`, …
    pub conclusion: Option<String>,
    pub url: Option<String>,
}

/// Where a pull request stands.
#[derive(Debug, Clone, Serialize)]
pub struct PrStatus {
    pub url: String,
    /// `open` or `closed`.
    pub state: String,
    pub merged: bool,
    pub draft: bool,
    pub title: String,
    /// GitHub's view of whether it can merge (`clean`, `blocked`, `dirty`,
    /// `unstable`, `unknown`…).
    pub mergeable_state: String,
    pub checks: Vec<Check>,
    /// `passing`, `failing`, `running` or `none`, over all checks.
    pub overall: String,
    /// True when Merge can be offered: open, not a draft, checks passed
    /// (or there are none) and GitHub sees no conflict.
    pub can_merge: bool,
}

/// Sum up the checks: any failure fails, anything unfinished is running.
pub fn overall(checks: &[Check]) -> &'static str {
    if checks.is_empty() {
        return "none";
    }
    let bad = |c: &Check| {
        matches!(
            c.conclusion.as_deref(),
            Some("failure" | "timed_out" | "cancelled" | "action_required" | "startup_failure")
        )
    };
    if checks.iter().any(bad) {
        "failing"
    } else if checks.iter().any(|c| c.status != "completed") {
        "running"
    } else {
        "passing"
    }
}

/// Call GitHub's REST API: with the token when there is one, else through
/// the GitHub CLI's sign-in.
async fn github(
    method: &str,
    path: &str,
    body: Option<Value>,
    token: Option<&str>,
) -> Result<Value> {
    if let Some(t) = token.map(str::trim).filter(|t| !t.is_empty()) {
        let url = format!("https://api.github.com/{}", path.trim_start_matches('/'));
        let m = reqwest::Method::from_bytes(method.as_bytes())?;
        let mut req = reqwest::Client::new()
            .request(m, url)
            .bearer_auth(t)
            .header("User-Agent", "forge")
            .header("Accept", "application/vnd.github+json")
            .timeout(Duration::from_secs(30));
        if let Some(b) = &body {
            req = req.json(b);
        }
        let resp = req.send().await.context("reaching GitHub")?;
        let status = resp.status();
        let v: Value = resp.json().await.unwrap_or_default();
        if !status.is_success() {
            bail!(
                "GitHub said {status}: {}",
                v["message"].as_str().unwrap_or("no reason given")
            );
        }
        return Ok(v);
    }
    let mut cmd = tokio::process::Command::new("gh");
    cmd.no_window()
        .args(["api", "-X", method, path])
        .env("GH_PROMPT_DISABLED", "1")
        .kill_on_drop(true);
    if body.is_some() {
        cmd.args(["--input", "-"]);
    }
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().map_err(|_| {
        anyhow!("no GitHub sign-in: keep a token as the secret 'github', or install the GitHub CLI and run gh auth login")
    })?;
    if let Some(b) = &body {
        use tokio::io::AsyncWriteExt;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(b.to_string().as_bytes()).await?;
        }
    } else {
        drop(child.stdin.take());
    }
    let out = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output())
        .await
        .context("GitHub took longer than a minute to answer")??;
    let text = String::from_utf8_lossy(&out.stdout);
    let v: Value = serde_json::from_str(&text).unwrap_or_default();
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!(
            "the GitHub CLI said: {}",
            v["message"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| err.trim().to_string())
        );
    }
    Ok(v)
}

/// The checks GitHub ran on a commit: check runs (GitHub Actions and
/// apps) and the older commit statuses.
fn checks_from(runs: &Value, statuses: &Value) -> Vec<Check> {
    let mut out: Vec<Check> = runs["check_runs"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| Check {
            name: r["name"].as_str().unwrap_or("check").to_string(),
            status: r["status"].as_str().unwrap_or("completed").to_string(),
            conclusion: r["conclusion"].as_str().map(String::from),
            url: r["html_url"].as_str().map(String::from),
        })
        .collect();
    for s in statuses["statuses"].as_array().into_iter().flatten() {
        let name = s["context"].as_str().unwrap_or("status").to_string();
        if out.iter().any(|c| c.name == name) {
            continue;
        }
        let state = s["state"].as_str().unwrap_or("pending");
        out.push(Check {
            name,
            status: if state == "pending" {
                "in_progress".into()
            } else {
                "completed".into()
            },
            conclusion: match state {
                "success" => Some("success".into()),
                "failure" | "error" => Some("failure".into()),
                _ => None,
            },
            url: s["target_url"].as_str().map(String::from),
        });
    }
    out
}

/// Where the pull request at `url` stands, with its checks.
pub async fn status(url: &str, token: Option<&str>) -> Result<PrStatus> {
    let (repo, n) =
        parse_pr_url(url).ok_or_else(|| anyhow!("{url} is not a GitHub pull request"))?;
    let pr = github("GET", &format!("repos/{repo}/pulls/{n}"), None, token).await?;
    let sha = pr["head"]["sha"].as_str().unwrap_or_default().to_string();
    let (runs, statuses) = if sha.is_empty() {
        (Value::Null, Value::Null)
    } else {
        (
            github(
                "GET",
                &format!("repos/{repo}/commits/{sha}/check-runs?per_page=100"),
                None,
                token,
            )
            .await
            .unwrap_or_default(),
            github(
                "GET",
                &format!("repos/{repo}/commits/{sha}/status"),
                None,
                token,
            )
            .await
            .unwrap_or_default(),
        )
    };
    let checks = checks_from(&runs, &statuses);
    let overall = overall(&checks).to_string();
    let state = pr["state"].as_str().unwrap_or("open").to_string();
    let merged = pr["merged"].as_bool().unwrap_or(false);
    let draft = pr["draft"].as_bool().unwrap_or(false);
    let mergeable_state = pr["mergeable_state"]
        .as_str()
        .unwrap_or("unknown")
        .to_string();
    let can_merge = state == "open"
        && !merged
        && !draft
        && matches!(overall.as_str(), "passing" | "none")
        && !matches!(mergeable_state.as_str(), "dirty" | "blocked");
    Ok(PrStatus {
        url: pr["html_url"].as_str().unwrap_or(url).to_string(),
        state,
        merged,
        draft,
        title: pr["title"].as_str().unwrap_or_default().to_string(),
        mergeable_state,
        checks,
        overall,
        can_merge,
    })
}

/// Squash-merge the pull request on GitHub. Refuses unless its checks
/// passed (or it has none) and GitHub sees no conflict.
pub async fn merge(url: &str, token: Option<&str>) -> Result<String> {
    let s = status(url, token).await?;
    if s.merged {
        return Ok("It was already merged.".into());
    }
    if !s.can_merge {
        bail!(
            "not ready to merge: {}",
            match (
                s.state.as_str(),
                s.draft,
                s.overall.as_str(),
                s.mergeable_state.as_str()
            ) {
                ("closed", ..) => "it is closed".to_string(),
                (_, true, ..) => "it is still a draft".to_string(),
                (_, _, "failing", _) => "a check failed".to_string(),
                (_, _, "running", _) => "checks are still running".to_string(),
                (.., "dirty") => "it clashes with its base branch; update it first".to_string(),
                (.., m) => format!("GitHub says it is {m}"),
            }
        );
    }
    let (repo, n) = parse_pr_url(&s.url).ok_or_else(|| anyhow!("bad pull request address"))?;
    let v = github(
        "PUT",
        &format!("repos/{repo}/pulls/{n}/merge"),
        Some(serde_json::json!({"merge_method": "squash"})),
        token,
    )
    .await?;
    Ok(v["message"]
        .as_str()
        .unwrap_or("Pull request merged")
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_pull_request_addresses() {
        assert_eq!(
            parse_pr_url("https://github.com/o/r/pull/12"),
            Some(("o/r".into(), 12))
        );
        assert_eq!(
            parse_pr_url("https://github.com/o/r/pull/12#issuecomment-1"),
            Some(("o/r".into(), 12))
        );
        assert_eq!(parse_pr_url("https://github.com/o/r/compare/a...b"), None);
        assert_eq!(parse_pr_url("https://gitlab.com/o/r/pull/1"), None);
    }

    #[test]
    fn sums_up_checks() {
        let runs = json!({"check_runs": [
            {"name": "build", "status": "completed", "conclusion": "success"},
            {"name": "test", "status": "in_progress", "conclusion": null},
        ]});
        let statuses = json!({"statuses": [{"context": "ci/old", "state": "success"}]});
        let c = checks_from(&runs, &statuses);
        assert_eq!(c.len(), 3);
        assert_eq!(overall(&c), "running");
        let failed = checks_from(
            &json!({"check_runs": [{"name": "t", "status": "completed", "conclusion": "failure"}]}),
            &Value::Null,
        );
        assert_eq!(overall(&failed), "failing");
        assert_eq!(overall(&checks_from(&runs["x"], &statuses)), "passing");
        assert_eq!(overall(&[]), "none");
    }

    #[test]
    fn finds_the_newest_pr_in_notes() {
        let n = |b: &str| crate::store::Note {
            id: 0,
            task_id: 1,
            at: chrono::Utc::now(),
            author: "you".into(),
            kind: "message".into(),
            body: b.into(),
        };
        let notes = vec![
            n("Opened a pull request into main: https://github.com/o/r/pull/3"),
            n("Pushed forge/task-1; open the pull request at https://github.com/o/r/compare/main...x"),
            n("Opened a pull request into main: https://github.com/o/r/pull/4."),
        ];
        assert_eq!(
            pr_url_in(&notes).as_deref(),
            Some("https://github.com/o/r/pull/4")
        );
    }
}
