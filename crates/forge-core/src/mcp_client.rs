//! Your MCP servers as task tools. Each `[[mcp_servers]]` in `forge.toml`
//! is started (over stdin and stdout) when a task that may use MCP tools
//! runs, its tools are offered to the model as `mcp_<server>_<tool>`, and
//! every call goes through the permission guard like any other tool.
//!
//! ```toml
//! [[mcp_servers]]
//! name = "github"
//! command = "npx"
//! args = ["-y", "@modelcontextprotocol/server-github"]
//! env = { GITHUB_TOKEN = "{{secret:github}}" }
//! # Tools that only read run without asking when the profile's mcp = "ask".
//! read_only = ["search_repositories", "get_file_contents"]
//! ```

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::Mutex;

use crate::chat::ToolSpec;
use crate::secrets::Secrets;

/// One `[[mcp_servers]]` entry.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServerConfig {
    /// Short name, used in tool names: letters, digits, `-` and `_`.
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Environment for the server. Values may hold `{{secret:NAME}}`.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Only these tools are offered (all of them when empty).
    #[serde(default)]
    pub tools: Vec<String>,
    /// Tools that only read: they run without asking when the profile's
    /// `mcp` is `ask`. The rest ask first.
    #[serde(default)]
    pub read_only: Vec<String>,
    /// The server's answers come from places you trust (your own files,
    /// not the web). Untrusted answers make later network actions ask.
    #[serde(default)]
    pub trusted: bool,
    /// Turn it off without removing it.
    #[serde(default)]
    pub disabled: bool,
    /// Seconds it has to start and list its tools (30 when left out). Raise
    /// it for a server that is slow to start, such as one `npx` downloads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_seconds: Option<u64>,
}

/// How long a server has to start and list its tools, unless it says.
const START_TIMEOUT: Duration = Duration::from_secs(30);

impl McpServerConfig {
    fn start_timeout(&self) -> Duration {
        self.start_seconds
            .map(|s| Duration::from_secs(s.clamp(5, 600)))
            .unwrap_or(START_TIMEOUT)
    }
}
/// How long one tool call may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(300);
/// The longest line read from a server (a guard against runaway output).
const MAX_LINE: usize = 8 * 1024 * 1024;

/// A tool offered by a server.
#[derive(Debug, Clone)]
pub struct McpTool {
    pub server: String,
    /// The tool's own name on the server.
    pub tool: String,
    /// The name the model sees.
    pub exposed: String,
    pub spec: ToolSpec,
    pub read_only: bool,
    pub trusted: bool,
}

/// A running server.
pub struct McpServer {
    pub name: String,
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    stdout: Mutex<BufReader<ChildStdout>>,
    next_id: AtomicI64,
}

impl std::fmt::Debug for McpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpServer")
            .field("name", &self.name)
            .finish()
    }
}

/// The name a server's tool has for the model.
pub fn exposed_name(server: &str, tool: &str) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    let mut n = format!("mcp_{}_{}", clean(server), clean(tool));
    n.truncate(64);
    n
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

impl McpServer {
    /// Start a server and say hello. Secrets in `env` are filled in.
    pub async fn start(cfg: &McpServerConfig, secrets: &Secrets) -> Result<Self> {
        if !valid_name(&cfg.name) {
            bail!(
                "MCP server name '{}' should be letters, digits, - or _",
                cfg.name
            );
        }
        let mut cmd = if cfg!(windows) {
            // npx and other .cmd shims need cmd.exe to start on Windows.
            let mut c = tokio::process::Command::new("cmd");
            c.arg("/C").arg(&cfg.command).args(&cfg.args);
            c
        } else {
            let mut c = tokio::process::Command::new(&cfg.command);
            c.args(&cfg.args);
            c
        };
        for (k, v) in &cfg.env {
            let value = if crate::secrets::reference_name(v).is_some() {
                secrets
                    .resolve_reference(v)
                    .with_context(|| format!("filling in {k} for MCP server {}", cfg.name))?
            } else {
                v.clone()
            };
            cmd.env(k, value);
        }
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .with_context(|| format!("starting MCP server {} ({})", cfg.name, cfg.command))?;
        let stdin = child.stdin.take().context("no stdin")?;
        let stdout = child.stdout.take().context("no stdout")?;
        let server = Self {
            name: cfg.name.clone(),
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            stdout: Mutex::new(BufReader::new(stdout)),
            next_id: AtomicI64::new(1),
        };
        tokio::time::timeout(cfg.start_timeout(), async {
            server
                .request(
                    "initialize",
                    json!({
                        "protocolVersion": "2024-11-05",
                        "capabilities": {},
                        "clientInfo": {"name": "forge", "version": env!("CARGO_PKG_VERSION")},
                    }),
                )
                .await?;
            server.notify("notifications/initialized", json!({})).await
        })
        .await
        .map_err(|_| anyhow!("MCP server {} did not answer in time", cfg.name))??;
        Ok(server)
    }

    async fn send(&self, msg: &Value) -> Result<()> {
        let mut line = serde_json::to_string(msg)?;
        line.push('\n');
        let mut w = self.stdin.lock().await;
        w.write_all(line.as_bytes()).await?;
        w.flush().await?;
        Ok(())
    }

    async fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
            .await
    }

    /// Send a request and wait for its answer, skipping the server's own
    /// notifications and requests on the way.
    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await?;
        let mut r = self.stdout.lock().await;
        loop {
            let mut line = String::new();
            let n = r.read_line(&mut line).await?;
            if n == 0 {
                bail!("MCP server {} stopped", self.name);
            }
            if line.len() > MAX_LINE {
                bail!("MCP server {} sent an answer that is too long", self.name);
            }
            let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
                continue; // a log line on stdout
            };
            if v.get("id").and_then(Value::as_i64) != Some(id) || v.get("method").is_some() {
                continue;
            }
            if let Some(e) = v.get("error") {
                bail!(
                    "{}",
                    e.get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("the MCP server reported an error")
                );
            }
            return Ok(v.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    /// The server's tools, as the model sees them.
    pub async fn tools(&self, cfg: &McpServerConfig) -> Result<Vec<McpTool>> {
        let r = tokio::time::timeout(cfg.start_timeout(), self.request("tools/list", json!({})))
            .await
            .map_err(|_| anyhow!("MCP server {} did not list its tools in time", self.name))??;
        let mut out = Vec::new();
        for t in r
            .get("tools")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            let Some(name) = t.get("name").and_then(Value::as_str) else {
                continue;
            };
            if !cfg.tools.is_empty() && !cfg.tools.iter().any(|x| x == name) {
                continue;
            }
            let exposed = exposed_name(&cfg.name, name);
            let description = t
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .take(1000)
                .collect::<String>();
            let schema = t
                .get("inputSchema")
                .cloned()
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
            out.push(McpTool {
                server: cfg.name.clone(),
                tool: name.to_string(),
                spec: ToolSpec {
                    name: exposed.clone(),
                    description: format!("[{} MCP server] {description}", cfg.name),
                    parameters: schema,
                },
                exposed,
                read_only: cfg.read_only.iter().any(|x| x == name),
                trusted: cfg.trusted,
            });
        }
        Ok(out)
    }

    /// Call a tool; its text content comes back.
    pub async fn call(&self, tool: &str, arguments: Value) -> Result<String> {
        let r = tokio::time::timeout(
            CALL_TIMEOUT,
            self.request("tools/call", json!({"name": tool, "arguments": arguments})),
        )
        .await
        .map_err(|_| anyhow!("{tool} on MCP server {} took too long", self.name))??;
        let mut text = String::new();
        for c in r
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            match c.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(c.get("text").and_then(Value::as_str).unwrap_or(""));
                }
                Some(other) => text.push_str(&format!("\n[{other} content left out]")),
                None => {}
            }
        }
        if r.get("isError").and_then(Value::as_bool) == Some(true) {
            bail!(
                "{}",
                if text.is_empty() {
                    "the tool failed"
                } else {
                    &text
                }
            );
        }
        Ok(if text.is_empty() {
            "(the tool returned nothing)".into()
        } else {
            text
        })
    }

    pub async fn stop(&self) {
        let _ = self.child.lock().await.kill().await;
    }
}

/// The servers a task uses, started together, and their tools.
#[derive(Debug, Default)]
pub struct McpSet {
    pub servers: Vec<std::sync::Arc<McpServer>>,
    pub tools: Vec<McpTool>,
    /// Servers that could not start, with why (shown in the run's log).
    pub failed: Vec<String>,
}

impl McpSet {
    /// Start every enabled server. One that fails is skipped and noted.
    pub async fn start(configs: &[McpServerConfig], secrets: &Secrets) -> Self {
        let mut set = Self::default();
        for cfg in configs.iter().filter(|c| !c.disabled) {
            match McpServer::start(cfg, secrets).await {
                Ok(s) => match s.tools(cfg).await {
                    Ok(tools) => {
                        set.tools.extend(tools);
                        set.servers.push(std::sync::Arc::new(s));
                    }
                    Err(e) => {
                        s.stop().await;
                        set.failed.push(format!("{}: {e:#}", cfg.name));
                    }
                },
                Err(e) => set.failed.push(format!("{}: {e:#}", cfg.name)),
            }
        }
        set
    }

    pub fn tool(&self, exposed: &str) -> Option<&McpTool> {
        self.tools.iter().find(|t| t.exposed == exposed)
    }

    pub async fn call(&self, exposed: &str, arguments: Value) -> Result<(String, bool)> {
        let t = self
            .tool(exposed)
            .ok_or_else(|| anyhow!("there is no MCP tool {exposed}"))?;
        let s = self
            .servers
            .iter()
            .find(|s| s.name == t.server)
            .ok_or_else(|| anyhow!("MCP server {} is not running", t.server))?;
        Ok((s.call(&t.tool, arguments).await?, t.trusted))
    }

    pub async fn stop(&self) {
        for s in &self.servers {
            s.stop().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe_for_models() {
        assert_eq!(exposed_name("git hub", "get/file"), "mcp_git_hub_get_file");
        assert!(exposed_name("a", &"x".repeat(100)).len() <= 64);
        assert!(valid_name("github-2"));
        assert!(!valid_name("bad name"));
    }

    /// A tiny MCP server in Python, standing in for a real one.
    pub(crate) const FAKE_SERVER: &str = r#"
import json, sys
print("starting up (a log line on stdout)", flush=True)
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m:
        continue
    method = m["method"]
    if method == "initialize":
        r = {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}, "serverInfo": {"name": "fake"}}
    elif method == "tools/list":
        r = {"tools": [
            {"name": "echo", "description": "Say it back", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}}},
            {"name": "delete_all", "description": "Delete everything"},
            {"name": "hidden", "description": "Not offered"}]}
    elif method == "tools/call":
        p = m["params"]
        if p["name"] == "echo":
            r = {"content": [{"type": "text", "text": "echo: " + p["arguments"].get("text", "")}]}
        else:
            r = {"content": [{"type": "text", "text": "nope"}], "isError": True}
    else:
        print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "error": {"code": -32601, "message": "unknown"}}), flush=True)
        continue
    print(json.dumps({"jsonrpc": "2.0", "method": "notifications/progress", "params": {}}), flush=True)
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#;

    pub(crate) fn fake_config(dir: &std::path::Path) -> Option<McpServerConfig> {
        std::process::Command::new("python3")
            .arg("--version")
            .output()
            .ok()?;
        std::fs::create_dir_all(dir).ok()?;
        let script = dir.join("fake_mcp.py");
        std::fs::write(&script, FAKE_SERVER).ok()?;
        Some(McpServerConfig {
            name: "fake".into(),
            command: "python3".into(),
            args: vec![script.to_string_lossy().into_owned()],
            tools: vec!["echo".into(), "delete_all".into()],
            read_only: vec!["echo".into()],
            // A loaded Windows test machine can take over 30 seconds to
            // start Python while the other tests run.
            start_seconds: Some(180),
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn a_server_is_started_listed_and_called() {
        let dir = std::env::temp_dir().join(format!("forge-mcp-{}", std::process::id()));
        let Some(cfg) = fake_config(&dir) else {
            return;
        };
        let secrets = Secrets::fixed(&[]);
        let broken = McpServerConfig {
            name: "broken".into(),
            command: "no-such-program-for-forge".into(),
            ..Default::default()
        };
        let set = McpSet::start(&[cfg, broken], &secrets).await;
        assert_eq!(set.failed.len(), 1, "{:?}", set.failed);
        let names: Vec<&str> = set.tools.iter().map(|t| t.exposed.as_str()).collect();
        assert_eq!(names, vec!["mcp_fake_echo", "mcp_fake_delete_all"]);
        assert!(set.tool("mcp_fake_echo").unwrap().read_only);
        assert!(set
            .tool("mcp_fake_echo")
            .unwrap()
            .spec
            .description
            .starts_with("[fake MCP server]"));
        let (text, trusted) = set
            .call("mcp_fake_echo", json!({"text": "hi"}))
            .await
            .unwrap();
        assert_eq!(text, "echo: hi");
        assert!(!trusted);
        let err = set
            .call("mcp_fake_delete_all", json!({}))
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "nope");
        set.stop().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
