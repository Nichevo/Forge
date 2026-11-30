//! Forge's memory as an MCP server, for other tools: over stdin/stdout
//! (`forge memory serve`) on this PC, or over HTTP from the background
//! service for tools on your other PCs, with a memory key.
//!
//! Tools see shared facts only. Writes are held for your approval unless
//! `[memory] approve_tool_writes = false`. Every search and read is logged
//! with the reader's name, so you can see what each tool looked at.

use anyhow::{bail, Result};
use serde_json::{json, Value};

use crate::memory::{Memory, NewFact, Status};
use crate::secrets::Secrets;

/// Who is asking, and what they may do.
#[derive(Debug, Clone)]
pub struct Access {
    /// Shown in the read log: the key's name, or the tool on this PC.
    pub reader: String,
    /// May add facts.
    pub write: bool,
    /// Facts it adds wait for your approval.
    pub approve_writes: bool,
}

/// Something read: `(action, detail, fact ids)`.
pub type Read = (String, String, Vec<String>);

/// Answer one MCP request; `None` for notifications. `log` is told about
/// each search, read and write.
pub fn handle(
    mem: &Memory,
    access: &Access,
    secrets: &Secrets,
    req: &Value,
    log: &mut dyn FnMut(Read),
) -> Option<Value> {
    let id = req.get("id")?.clone();
    let method = req["method"].as_str().unwrap_or("");
    let result: Result<Value> = match method {
        "initialize" => Ok(json!({
            "protocolVersion": req["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "forge-memory", "version": env!("CARGO_PKG_VERSION")},
            "instructions": "Facts about the person and their work, kept by Forge. Search before asking the person something they may have said before. Add only lasting facts, never secrets."
        })),
        "ping" => Ok(json!({})),
        "tools/list" => {
            let mut tools = vec![
                json!({"name": "memory_search", "description": "Search remembered facts about the person, their preferences, setup and projects.",
                 "inputSchema": {"type": "object", "properties": {"query": {"type": "string"}, "limit": {"type": "integer"}}, "required": ["query"]}}),
                json!({"name": "memory_read", "description": "Read one fact in full by its id.",
                 "inputSchema": {"type": "object", "properties": {"id": {"type": "string"}}, "required": ["id"]}}),
            ];
            if access.write {
                tools.push(json!({"name": "memory_write", "description": "Save one short, lasting fact (a preference, decision, or where something is). Never secrets.",
                 "inputSchema": {"type": "object", "properties": {
                    "fact": {"type": "string"},
                    "type": {"type": "string", "enum": ["user", "preference", "project", "reference", "fact"]},
                    "confidence": {"type": "string", "enum": ["high", "medium", "low"]},
                    "source_url": {"type": "string", "description": "Set this if the fact came from a web page."}},
                  "required": ["fact"]}}));
            }
            Ok(json!({ "tools": tools }))
        }
        "tools/call" => call_tool(mem, access, secrets, &req["params"], log),
        _ => {
            return Some(
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("unknown method {method}")}}),
            )
        }
    };
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err(e) => json!({"jsonrpc": "2.0", "id": id, "result": {
            "content": [{"type": "text", "text": format!("Error: {e:#}")}], "isError": true}}),
    })
}

fn call_tool(
    mem: &Memory,
    access: &Access,
    secrets: &Secrets,
    params: &Value,
    log: &mut dyn FnMut(Read),
) -> Result<Value> {
    let args = &params["arguments"];
    let s = |k: &str| args[k].as_str().unwrap_or("").to_string();
    let text = match params["name"].as_str().unwrap_or("") {
        "memory_search" => {
            let limit = args["limit"].as_u64().unwrap_or(10).clamp(1, 50) as usize;
            let found = mem.search(&s("query"), limit)?;
            log((
                "search".into(),
                s("query"),
                found.iter().map(|f| f.id.clone()).collect(),
            ));
            if found.is_empty() {
                "Nothing remembered about that.".to_string()
            } else {
                found
                    .iter()
                    .map(|f| format!("- {} (id {})", f.line(), f.id))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        "memory_read" => {
            let f = mem.get(&s("id"))?;
            if f.status != Status::Active {
                bail!("that fact is not in use (it is {})", f.status.as_str());
            }
            log(("read".into(), f.id.clone(), vec![f.id.clone()]));
            f.render()
        }
        "memory_write" if access.write => {
            let url = s("source_url");
            let f = mem.add(
                &NewFact {
                    body: s("fact"),
                    kind: s("type"),
                    confidence: s("confidence"),
                    source: if url.is_empty() {
                        format!("tool:{}", access.reader)
                    } else {
                        format!("web:{url}")
                    },
                    pending: access.approve_writes,
                    ..Default::default()
                },
                secrets,
            )?;
            log(("write".into(), f.id.clone(), vec![f.id.clone()]));
            if f.status == Status::Pending {
                format!(
                    "Saved as {}; the person approves it before it is used.",
                    f.id
                )
            } else {
                format!("Remembered as {}.", f.id)
            }
        }
        "memory_write" => bail!("this key may only read memory"),
        other => bail!("there is no tool named {other}"),
    };
    Ok(json!({"content": [{"type": "text", "text": text}]}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::ForgeConfig;

    #[test]
    fn the_memory_server_answers_mcp_requests() {
        let d = std::env::temp_dir().join(format!("forge-memsrv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let cfg = ForgeConfig::parse("").unwrap();
        let mem = Memory::open(&cfg.memory, &d, &[]).unwrap().shared_only();
        let secrets = Secrets::fixed(&[]);
        let mut reads: Vec<Read> = Vec::new();
        let writer = Access {
            reader: "laptop".into(),
            write: true,
            approve_writes: true,
        };
        let mut ask = |a: &Access, v: Value| handle(&mem, a, &secrets, &v, &mut |r| reads.push(r));

        let init = ask(&writer, json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}})).unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "forge-memory");
        assert!(ask(
            &writer,
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .is_none());
        let tools = ask(
            &writer,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        )
        .unwrap();
        assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 3);
        let reader = Access {
            write: false,
            ..writer.clone()
        };
        let tools = ask(
            &reader,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        )
        .unwrap();
        assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 2);
        let refused = ask(&reader, json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"memory_write","arguments":{"fact":"x y z"}}})).unwrap();
        assert_eq!(refused["result"]["isError"], true);

        let w = ask(&writer, json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"memory_write","arguments":{"fact":"Prefers British spelling","type":"preference"}}})).unwrap();
        let text = w["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("approves it"), "{text}");
        // Pending facts are not found until approved.
        let id = mem.all().unwrap()[0].id.clone();
        assert_eq!(mem.get(&id).unwrap().source, "tool:laptop");
        let q = json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"memory_search","arguments":{"query":"spelling"}}});
        assert!(
            ask(&reader, q.clone()).unwrap()["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Nothing")
        );
        mem.approve(&id).unwrap();
        assert!(ask(&reader, q).unwrap()["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("British"));

        let bad = ask(&writer, json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"memory_write","arguments":{"fact":"token ghp_abcdefghijklmnopqrstuvwxyz0123456789"}}})).unwrap();
        assert_eq!(bad["result"]["isError"], true);
        let actions: Vec<&str> = reads.iter().map(|r| r.0.as_str()).collect();
        assert_eq!(actions, vec!["write", "search", "search"]);
        assert_eq!(reads[2].2, vec![id]);
    }
}
