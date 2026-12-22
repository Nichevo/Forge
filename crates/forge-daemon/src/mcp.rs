//! Forge as an MCP server, so Claude Code (or any MCP client) can hand
//! Forge jobs for the local models: start a task, see how it went, answer
//! its question, stop it. `forge mcp` runs it over stdin/stdout and talks
//! to the background service on this PC.
//!
//! Add it to Claude Code with:
//! `claude mcp add forge -- forge mcp`

use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

/// The background service, called with this PC's token.
#[derive(Clone)]
pub struct Daemon {
    pub base: String,
    pub token: String,
    pub http: reqwest::Client,
}

impl Daemon {
    pub fn new(base: String, token: String) -> Self {
        Self {
            base,
            token,
            http: reqwest::Client::new(),
        }
    }

    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value> {
        let mut req = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .timeout(Duration::from_secs(30));
        if let Some(b) = body {
            req = req.json(&b);
        }
        let resp = req
            .send()
            .await
            .context("Forge's background service is not running on this PC; start it with `forge serve` or open the Forge window")?;
        let status = resp.status();
        let v: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            bail!("{}", v["error"].as_str().unwrap_or(status.as_str()));
        }
        Ok(v)
    }

    async fn get(&self, path: &str) -> Result<Value> {
        self.call(reqwest::Method::GET, path, None).await
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value> {
        self.call(reqwest::Method::POST, path, Some(body)).await
    }
}

const INSTRUCTIONS: &str = "Forge runs jobs on the person's own PCs with local models (free to run, private, slower and less capable than you). Hand it self-contained jobs that don't need you watching: drafting, summarising, boilerplate, tests, research, long batch work. Say everything the job needs in the task text; Forge's model can't see this conversation. A started task runs in the background: check it later with forge_task, or pass wait_seconds to wait for it. Forge also keeps the person's ready-made commands (Docker, Git, Ollama, conda, their own tools): find one with forge_tools and run it with forge_tool_run instead of guessing a command.";

fn tools() -> Value {
    json!([
        {"name": "forge_run",
         "description": "Start a job on Forge's local models. Returns the task's number at once; it runs in the background. The task text must stand alone: say what to do, which files, and what done looks like.",
         "inputSchema": {"type": "object", "properties": {
            "task": {"type": "string", "description": "What to do, in full."},
            "title": {"type": "string", "description": "A short name; the task's first line if left out."},
            "project": {"type": "string", "description": "Forge project. Left out: the project whose folder is the current folder, else the inbox."},
            "role": {"type": "string", "description": "A Forge role, such as coder, researcher or tester."},
            "model": {"type": "string", "description": "A model to use; left out, Forge picks the best one for the job."},
            "wait_seconds": {"type": "integer", "description": "Wait up to this long (at most 600) for it to finish and return the result."}},
          "required": ["task"]}},
        {"name": "forge_task",
         "description": "How a Forge task is going: its status, its result, the question it is waiting on, and its branch. Pass wait_seconds to wait for it to finish.",
         "inputSchema": {"type": "object", "properties": {
            "id": {"type": "integer"},
            "wait_seconds": {"type": "integer"}},
          "required": ["id"]}},
        {"name": "forge_answer",
         "description": "Answer the question a Forge task is waiting on, or send it a correction; it carries on with it.",
         "inputSchema": {"type": "object", "properties": {
            "id": {"type": "integer"},
            "answer": {"type": "string"}},
          "required": ["id", "answer"]}},
        {"name": "forge_tasks",
         "description": "Recent Forge tasks with their status.",
         "inputSchema": {"type": "object", "properties": {
            "project": {"type": "string"},
            "status": {"type": "string", "enum": ["queued", "running", "waiting", "done", "failed", "needs-review"]},
            "limit": {"type": "integer"}}}},
        {"name": "forge_status",
         "description": "What Forge is doing now on each PC, what is queued, and the local models it has.",
         "inputSchema": {"type": "object", "properties": {}}},
        {"name": "forge_health",
         "description": "Forge's health report: how its runs went this week against last week and release against release (checked pass rate, hand-backs, waits, failed tool calls, notifications), which tools get used and why others don't. Read it before suggesting changes to Forge.",
         "inputSchema": {"type": "object", "properties": {}}},
        {"name": "forge_house_rules",
         "description": "The person's house rules and what they said about how they like to work, for this folder's project. They are in your instructions already; read them again here if they seem missing or you need them in full.",
         "inputSchema": {"type": "object", "properties": {}}},
        {"name": "forge_stop",
         "description": "Stop a running Forge task.",
         "inputSchema": {"type": "object", "properties": {"id": {"type": "integer"}}, "required": ["id"]}},
        {"name": "forge_tools",
         "description": "Find ready-made commands on the person's PC: Forge's tools library (Docker, Git, Ollama, uv, WSL, GPU, conda), their own tools and their projects' saved commands. Search in plain words, e.g. \"container logs\" or \"free disk space\". Each shows its command, the values it needs and how careful to be.",
         "inputSchema": {"type": "object", "properties": {
            "query": {"type": "string", "description": "What you want to do."}}}},
        {"name": "forge_tool_run",
         "description": "Run one of those tools by name on the person's PC. It shows in their Forge Terminal panel and command history. A tool marked 'changes things' first answers with its exact command: check with the person, then call again with sure: true.",
         "inputSchema": {"type": "object", "properties": {
            "name": {"type": "string"},
            "values": {"type": "object", "description": "The values it needs, by label, e.g. {\"Container\": \"open-webui\"}.", "additionalProperties": {"type": "string"}},
            "project": {"type": "string", "description": "A project whose saved commands to look in first."},
            "sure": {"type": "boolean"},
            "wait_seconds": {"type": "integer", "description": "Wait up to this long (at most 600, default 60) for it to end."}},
          "required": ["name"]}}
    ])
}

/// Answer one MCP request; `None` for a notification. `cwd` is the folder
/// the client runs in, to find the project.
pub async fn handle(d: &Daemon, cwd: &str, req: &Value) -> Option<Value> {
    let id = req.get("id")?.clone();
    let method = req["method"].as_str().unwrap_or("");
    let result: Result<Value> = match method {
        "initialize" => Ok(json!({
            "protocolVersion": req["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "forge", "version": env!("CARGO_PKG_VERSION")},
            "instructions": with_house_rules(&house_rules(d, cwd).await),
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => call(d, cwd, &req["params"])
            .await
            .map(|text| json!({"content": [{"type": "text", "text": text}]})),
        _ => {
            return Some(json!({"jsonrpc": "2.0", "id": id,
                "error": {"code": -32601, "message": format!("unknown method {method}")}}))
        }
    };
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err(e) => json!({"jsonrpc": "2.0", "id": id, "result": {
            "content": [{"type": "text", "text": format!("Error: {e:#}")}], "isError": true}}),
    })
}

/// The person's house rules for the project of this folder (see
/// `forge_core::house_rules`); empty when there are none or Forge is off.
async fn house_rules(d: &Daemon, cwd: &str) -> String {
    let project = project_for(d, cwd).await;
    d.get(&format!("/api/house-rules?project={}", urlencode(&project)))
        .await
        .ok()
        .and_then(|v| v["text"].as_str().map(str::to_string))
        .unwrap_or_default()
}

/// Forge's own instructions, then the house rules, so every session that
/// starts with Forge connected works the person's way.
fn with_house_rules(rules: &str) -> String {
    if rules.trim().is_empty() {
        INSTRUCTIONS.to_string()
    } else {
        format!("{INSTRUCTIONS}\n\n{rules}")
    }
}

fn same_folder(a: &str, b: &str) -> bool {
    let norm = |p: &str| {
        let p = p.trim().replace('\\', "/");
        let p = p.trim_end_matches('/').to_string();
        if cfg!(windows) {
            p.to_lowercase()
        } else {
            p
        }
    };
    !a.trim().is_empty() && norm(a) == norm(b)
}

/// The project whose folder holds `cwd`, the deepest one if several do.
async fn project_for(d: &Daemon, cwd: &str) -> String {
    let Ok(v) = d.get("/api/projects").await else {
        return "inbox".into();
    };
    let cwd_n = cwd.replace('\\', "/");
    v["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some((p["name"].as_str()?, p["root"].as_str()?)))
        .filter(|(_, root)| {
            let r = root.replace('\\', "/");
            let r = r.trim_end_matches('/');
            same_folder(&cwd_n, r) || {
                let (c, r) = if cfg!(windows) {
                    (cwd_n.to_lowercase(), r.to_lowercase())
                } else {
                    (cwd_n.clone(), r.to_string())
                };
                c.starts_with(&format!("{r}/"))
            }
        })
        .max_by_key(|(_, root)| root.len())
        .map(|(name, _)| name.to_string())
        .unwrap_or_else(|| "inbox".into())
}

fn settled(status: &str) -> bool {
    !matches!(status, "queued" | "running" | "checking" | "handed-back")
}

async fn wait_for(d: &Daemon, id: i64, seconds: u64) -> Result<Value> {
    let until = std::time::Instant::now() + Duration::from_secs(seconds.min(600));
    loop {
        let t = d.get(&format!("/api/tasks/{id}")).await?;
        let status = t["task"]["status"].as_str().unwrap_or("");
        // A step split into parts is queued while they run; keep waiting.
        if settled(status) || std::time::Instant::now() >= until {
            return Ok(t);
        }
        tokio::time::sleep(Duration::from_millis(if seconds > 30 { 2000 } else { 300 })).await;
    }
}

fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let head: String = text.chars().take(max).collect();
    format!("{head}\n[… cut; the whole result is on the task's page in Forge]")
}

/// A task, in words for the calling model.
fn describe(d: &Value) -> String {
    let t = &d["task"];
    let id = t["id"].as_i64().unwrap_or(0);
    let status = t["status"].as_str().unwrap_or("?");
    let mut out = format!(
        "Forge task #{id} \"{}\" (project {}): {status}.",
        t["title"].as_str().unwrap_or(""),
        t["project"].as_str().unwrap_or("?")
    );
    let runs = d["runs"].as_array().cloned().unwrap_or_default();
    let latest = runs.iter().max_by_key(|r| r["id"].as_i64().unwrap_or(0));
    if let Some(r) = latest {
        let model = r["model"].as_str().unwrap_or("");
        let backend = r["backend"].as_str().unwrap_or("");
        if !model.is_empty() {
            out.push_str(&format!(" Last run: {model} on {backend}."));
        }
    }
    if let Some(kids) = d["children"].as_array().filter(|k| !k.is_empty()) {
        let done = kids.iter().filter(|k| k["status"] == "done").count();
        out.push_str(&format!(
            "\nIt was split into {} parts; {done} done.",
            kids.len()
        ));
    }
    match status {
        "queued" | "handed-back" => out
            .push_str("\nIt has not started yet (or is waiting for its parts). Check again later."),
        "running" | "checking" => {
            if let Some(live) = d["live"].as_str().filter(|l| !l.trim().is_empty()) {
                let tail: Vec<&str> = live.lines().rev().take(8).collect();
                out.push_str("\nWorking now. Latest:\n");
                out.push_str(&tail.into_iter().rev().collect::<Vec<_>>().join("\n"));
            } else {
                out.push_str("\nWorking now.");
            }
        }
        _ => {}
    }
    if !d["waiting"].is_null() {
        out.push_str(&format!(
            "\nWaiting: {} Answer it with forge_answer (or ask the person).",
            d["waiting"]["why"]
                .as_str()
                .unwrap_or("it needs an answer.")
        ));
    }
    if settled(status) {
        if let Some(text) = latest
            .and_then(|r| r["output"].as_str())
            .filter(|o| !o.trim().is_empty())
        {
            out.push_str("\n\nResult:\n");
            out.push_str(&cut(text.trim(), 8000));
        } else if let Some(e) = latest.and_then(|r| r["error"].as_str()) {
            out.push_str(&format!("\n\nError: {e}"));
        }
    }
    if let (Some(branch), Some(ws)) = (t["branch"].as_str(), t["workspace"].as_str()) {
        out.push_str(&format!("\n\nIts changes are on branch {branch}, in {ws}."));
    }
    out
}

/// The tools found, as text for the model.
fn describe_tools(v: &Value) -> String {
    let mut out = Vec::new();
    let needs = |slots: &Value| -> String {
        let labels: Vec<String> = slots
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|x| match (x["label"].as_str(), x["pick"].as_str()) {
                        (Some(l), Some(k)) => format!("{l} (one of the {k})"),
                        (Some(l), None) => l.to_string(),
                        _ => String::new(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        if labels.is_empty() {
            String::new()
        } else {
            format!(" Needs: {}.", labels.join(", "))
        }
    };
    for t in v["mine"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(v["saved"].as_array().into_iter().flatten())
    {
        let place = t["project"]
            .as_str()
            .map_or("My tools".to_string(), |p| format!("project {p}"));
        out.push(format!(
            "- {} ({place}): `{}` {}{}",
            t["name"].as_str().unwrap_or(""),
            t["command"].as_str().unwrap_or(""),
            t["note"].as_str().unwrap_or(""),
            needs(&t["slots"]),
        ));
    }
    for t in v["tools"].as_array().into_iter().flatten().take(15) {
        let risk = match t["risk"].as_str().unwrap_or("") {
            "safe" => "only looks",
            "changes" => "changes things",
            _ => "starts or opens something",
        };
        out.push(format!(
            "- {} [{}, {risk}]: {} `{}`{}{}",
            t["name"].as_str().unwrap_or(""),
            t["group"].as_str().unwrap_or(""),
            t["what"].as_str().unwrap_or(""),
            t["command"].as_str().unwrap_or(""),
            needs(&t["slots"]),
            if t["have"] == false {
                " (its program isn't on this PC)"
            } else {
                ""
            }
        ));
    }
    if out.is_empty() {
        return "No tools match. Try other words.".into();
    }
    format!(
        "Run one with forge_tool_run by its name.\n{}",
        out.join("\n")
    )
}

/// How a tool run went, as text for the model.
fn describe_tool_run(r: &Value) -> String {
    if r["ran"] == false {
        return r["said"].as_str().unwrap_or("It did not run.").to_string();
    }
    let line = r["line"].as_str().unwrap_or("");
    if r["done"] != true {
        return format!("Started `{line}`; it is still running in the person's Forge Terminal panel (session {}).", r["session"]);
    }
    let how = if r["timed_out"] == true {
        "It ran out of time.".to_string()
    } else {
        format!("Exit code {}.", r["exit_code"])
    };
    format!(
        "Ran `{line}`. {how}\n\n{}",
        r["output"].as_str().unwrap_or("")
    )
}

async fn call(d: &Daemon, cwd: &str, params: &Value) -> Result<String> {
    let args = &params["arguments"];
    let s = |k: &str| {
        args[k]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    let id = || args["id"].as_i64().context("say which task: id");
    let wait = args["wait_seconds"].as_u64().unwrap_or(0);
    match params["name"].as_str().unwrap_or("") {
        "forge_house_rules" => {
            let r = house_rules(d, cwd).await;
            Ok(if r.is_empty() {
                "No house rules are set (or sharing them is turned off in Forge's Connections page).".into()
            } else {
                r
            })
        }
        "forge_run" => {
            let task = s("task").context("say what to do: task")?;
            let project = match s("project") {
                Some(p) => p,
                None => project_for(d, cwd).await,
            };
            let title = s("title").unwrap_or_else(|| {
                let first = task.lines().next().unwrap_or("").trim();
                first.chars().take(80).collect()
            });
            let t = d
                .post(
                    "/api/tasks",
                    json!({"project": project, "title": title, "spec": task,
                           "role": s("role"), "model": s("model"), "queue": true}),
                )
                .await?;
            let n = t["id"].as_i64().unwrap_or(0);
            if wait > 0 {
                return Ok(describe(&wait_for(d, n, wait).await?));
            }
            Ok(format!(
                "Started Forge task #{n} \"{title}\" in project {project}. It runs in the background on the person's PC; check it with forge_task (id {n})."
            ))
        }
        "forge_tools" => {
            let q = s("query").unwrap_or_default();
            let v = d.get(&format!("/api/tools?q={}", urlencode(&q))).await?;
            Ok(describe_tools(&v))
        }
        "forge_tool_run" => {
            let name = s("name").context("say which tool: name")?;
            let r = d
                .post(
                    "/api/tools/run-by-name",
                    json!({"name": name, "values": args["values"], "project": s("project"),
                           "sure": args["sure"].as_bool().unwrap_or(false),
                           "wait_seconds": if wait == 0 { 60 } else { wait }}),
                )
                .await?;
            Ok(describe_tool_run(&r))
        }
        "forge_task" => {
            let n = id()?;
            let t = if wait > 0 {
                wait_for(d, n, wait).await?
            } else {
                d.get(&format!("/api/tasks/{n}")).await?
            };
            Ok(describe(&t))
        }
        "forge_answer" => {
            let n = id()?;
            let answer = s("answer").context("write the answer")?;
            let t = d.get(&format!("/api/tasks/{n}")).await?;
            let kind = if t["task"]["status"] == "waiting" {
                "answer"
            } else {
                "message"
            };
            let r = d
                .post(
                    &format!("/api/tasks/{n}/notes"),
                    json!({"kind": kind, "body": answer}),
                )
                .await?;
            Ok(if r["requeued"] == true {
                format!("Sent to task #{n}; it carries on.")
            } else {
                format!("Sent to task #{n}.")
            })
        }
        "forge_tasks" => {
            let mut q = Vec::new();
            if let Some(p) = s("project") {
                q.push(format!("project={}", urlencode(&p)));
            }
            if let Some(st) = s("status") {
                q.push(format!("status={}", urlencode(&st)));
            }
            let path = if q.is_empty() {
                "/api/tasks".to_string()
            } else {
                format!("/api/tasks?{}", q.join("&"))
            };
            let v = d.get(&path).await?;
            let limit = args["limit"].as_u64().unwrap_or(15).clamp(1, 100) as usize;
            let list = v.as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                return Ok("No tasks.".into());
            }
            Ok(list
                .iter()
                .take(limit)
                .map(|t| {
                    format!(
                        "#{} [{}] {} (project {})",
                        t["id"],
                        t["status"].as_str().unwrap_or("?"),
                        t["title"].as_str().unwrap_or(""),
                        t["project"].as_str().unwrap_or("?")
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        "forge_health" => {
            let r = d.get("/api/health-report").await?;
            Ok(r["markdown"].as_str().unwrap_or("").to_string())
        }
        "forge_status" => {
            let a = d.get("/api/activity").await?;
            let mut out = Vec::new();
            for l in a["lanes"].as_array().into_iter().flatten() {
                let running: Vec<String> = l["running"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| {
                        format!(
                            "#{} {} ({})",
                            r["task_id"],
                            r["title"].as_str().unwrap_or(""),
                            r["model"].as_str().unwrap_or("")
                        )
                    })
                    .collect();
                out.push(format!(
                    "{}{}: {}",
                    l["name"].as_str().unwrap_or("?"),
                    if l["cloud"] == true { " (cloud)" } else { "" },
                    if running.is_empty() {
                        "idle".to_string()
                    } else {
                        running.join("; ")
                    }
                ));
            }
            let queued = a["queued"].as_array().map_or(0, |q| q.len())
                + a["lanes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|l| l["queued"].as_array().map_or(0, |q| q.len()))
                    .sum::<usize>();
            out.push(format!(
                "Queued: {queued}. Waiting for the person: {}.",
                a["waiting"].as_array().map_or(0, |w| w.len())
            ));
            if let Ok(m) = d.get("/api/models").await {
                let names: Vec<String> = m
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x["name"].as_str().map(str::to_string))
                    .take(30)
                    .collect();
                if !names.is_empty() {
                    out.push(format!("Models Forge knows: {}.", names.join(", ")));
                }
            }
            Ok(out.join("\n"))
        }
        "forge_stop" => {
            let n = id()?;
            d.post(&format!("/api/tasks/{n}/stop"), json!({})).await?;
            Ok(format!("Stopped task #{n}."))
        }
        other => bail!("there is no tool named {other}"),
    }
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Serve MCP over stdin/stdout until stdin closes.
pub async fn serve_stdio(d: Daemon) -> Result<()> {
    use std::io::{BufRead, Write};
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    // Read stdin on its own thread so the runtime stays free.
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    while let Some(line) = rx.recv().await {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(reply) = handle(&d, &cwd, &req).await {
            let mut out = std::io::stdout().lock();
            writeln!(out, "{reply}")?;
            out.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn house_rules_follow_forges_own_instructions() {
        assert_eq!(with_house_rules("  "), INSTRUCTIONS);
        let t = with_house_rules("House rules: - be brief");
        assert!(t.starts_with(INSTRUCTIONS) && t.ends_with("be brief"));
    }

    #[test]
    fn folders_match_across_slashes() {
        assert!(same_folder("C:\\code\\app\\", "C:/code/app"));
        assert!(!same_folder("", ""));
        assert_eq!(urlencode("needs review"), "needs%20review");
    }

    #[test]
    fn a_task_is_described_with_its_result_and_question() {
        let d = json!({"task": {"id": 4, "title": "Sum it", "project": "p", "status": "waiting", "branch": "forge/task-4", "workspace": "/w"},
            "runs": [{"id": 1, "model": "qwen", "backend": "main-pc", "output": "Which file?"}],
            "waiting": {"why": "It asked you: Which file?"}, "children": []});
        let text = describe(&d);
        assert!(text.contains("#4 \"Sum it\" (project p): waiting"));
        assert!(text.contains("Waiting: It asked you: Which file?"));
        assert!(text.contains("branch forge/task-4"));
    }
}
