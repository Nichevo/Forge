//! `forge memory`: look after the facts Forge remembers, share them with
//! other tools through a small MCP server, and export them for Claude.

use std::io::{BufRead, Write};

use anyhow::{bail, Context, Result};
use clap::Subcommand;
use forge_core::backend::{Backend, ForgeConfig};
use forge_core::memory::{Fact, Memory, NewFact, Status};
use forge_core::store::Store;
use serde_json::{json, Value};

use crate::truncate;

#[derive(Subcommand)]
pub enum MemoryCommand {
    /// List facts (active and waiting for approval)
    List {
        /// Only facts waiting for your approval
        #[arg(long)]
        pending: bool,
        /// Include archived facts
        #[arg(long)]
        all: bool,
    },
    /// Show one fact
    Show { id: String },
    /// Search facts
    Search { query: String },
    /// Remember something
    Add {
        text: String,
        /// user, preference, project, reference or fact
        #[arg(long = "type", default_value = "fact")]
        kind: String,
        /// high, medium or low
        #[arg(long, default_value = "high")]
        confidence: String,
        #[arg(long, value_delimiter = ',')]
        tags: Vec<String>,
        /// Keep it to models on your own PCs (facts about you are private anyway)
        #[arg(long)]
        private: bool,
    },
    /// Approve a fact that is waiting (merged facts replace the ones they merge)
    Approve { ids: Vec<String> },
    /// Keep facts to models on your own PCs: never other tools or exports
    Private { ids: Vec<String> },
    /// Let other tools and exports use facts
    Share { ids: Vec<String> },
    /// Every saved version of a fact
    History {
        /// A fact id; leave out for the latest changes to the memory
        id: Option<String>,
    },
    /// Bring back a fact as it was in an earlier version (see `history`)
    Restore { id: String, version: String },
    /// Stop using a fact; it is kept, marked archived
    Archive { ids: Vec<String> },
    /// Write every active fact as one Markdown file, to give to Claude
    Export {
        /// File to write; prints to the screen if not given. You see the
        /// file and confirm before it is written.
        #[arg(long, short)]
        out: Option<String>,
        /// Write the file without showing it first
        #[arg(long, short)]
        yes: bool,
    },
    /// Facts that may be out of date: not confirmed in 90 days, or naming a
    /// file, folder or model that is gone
    Stale,
    /// Say facts are still true, so they are not flagged for a while
    Confirm { ids: Vec<String> },
    /// Facts that disagree, found by the tidy
    Clashes,
    /// Settle a clash: keep the fact that is right (the others are
    /// archived), or leave --keep out when they are all right
    Settle {
        clash: String,
        #[arg(long)]
        keep: Option<String>,
    },
    /// Read facts from a Markdown or text file (each bullet or paragraph); they wait for approval
    Import {
        file: String,
        /// Where they came from, e.g. claude
        #[arg(long, default_value = "import")]
        from: String,
    },
    /// Have a model merge duplicates, flag out-of-date facts and write a summary
    Tidy {
        #[arg(long, short)]
        model: Option<String>,
    },
    /// Run the memory server for other tools (MCP over stdin/stdout)
    Serve,
    /// Print where the memory folder is
    Where,
}

/// `forge backup`: make one now, or list them.
pub fn backup(store: &Store, cfg: &ForgeConfig, list: bool) -> Result<()> {
    let data = forge_core::config::data_dir()?;
    if !list {
        let mem = open(store, cfg).ok();
        let config = forge_core::config::config_path()?;
        let b = forge_core::backup::run(
            store,
            &cfg.backup,
            &data,
            Some(&config),
            mem.as_ref().map(|m| m.dir.as_path()),
        )?;
        println!(
            "Backed up to {} ({:.1} MB).",
            b.path.display(),
            b.bytes as f64 / 1e6
        );
    }
    let all = forge_core::backup::list(&cfg.backup, &data);
    println!(
        "{} backup(s) in {}, the newest {} kept:",
        all.len(),
        forge_core::backup::dir(&cfg.backup, &data).display(),
        cfg.backup.keep
    );
    for b in all {
        println!("  {}  {:>8.1} MB", b.made, b.bytes as f64 / 1e6);
    }
    Ok(())
}

fn open(store: &Store, cfg: &ForgeConfig) -> Result<Memory> {
    crate::commands::env(cfg)?.memory(store)
}

fn print_fact(f: &Fact) {
    let mark = match f.status {
        Status::Active => " ",
        Status::Pending => "?",
        Status::Archived => "x",
    };
    println!(
        "{mark} {:<36} {:<10} {}",
        truncate(&f.id, 36),
        f.kind,
        truncate(f.body.lines().next().unwrap_or(""), 70)
    );
}

pub async fn run(
    store: &Store,
    cfg: &ForgeConfig,
    wanted: Option<&str>,
    cmd: MemoryCommand,
) -> Result<()> {
    let env = crate::commands::env(cfg)?;
    let mem = open(store, cfg)?;
    let cmd_kind = match &cmd {
        MemoryCommand::Private { .. } => "private",
        _ => "",
    };
    match cmd {
        MemoryCommand::Where => {
            println!("{}", mem.dir.display());
            println!("Facts are Markdown files in facts/. To keep a history, run `git init` there and push only to a private repository.");
        }
        MemoryCommand::List { pending, all } => {
            let facts: Vec<Fact> = mem
                .all()?
                .into_iter()
                .filter(|f| match f.status {
                    Status::Pending => true,
                    Status::Active => !pending,
                    Status::Archived => all && !pending,
                })
                .collect();
            if facts.is_empty() {
                println!(
                    "{}",
                    if pending {
                        "Nothing waiting for approval."
                    } else {
                        "Nothing remembered yet. Add a fact with `forge memory add \"...\"`."
                    }
                );
            }
            for f in &facts {
                print_fact(f);
            }
            let waiting = facts.iter().filter(|f| f.status == Status::Pending).count();
            if waiting > 0 {
                println!("\n? = waiting for you: `forge memory approve <id>` or `forge memory archive <id>`.");
            }
        }
        MemoryCommand::Show { id } => {
            let f = mem.get(&id)?;
            print!("{}", f.render());
        }
        MemoryCommand::Search { query } => {
            for f in mem.search(&query, 20)? {
                print_fact(&f);
            }
        }
        MemoryCommand::Add {
            text,
            kind,
            confidence,
            tags,
            private,
        } => {
            let f = mem.add(
                &NewFact {
                    body: text,
                    kind,
                    source: "you".into(),
                    confidence,
                    tags,
                    pending: false,
                    privacy: private.then_some(forge_core::memory::Privacy::Private),
                },
                &env.secrets,
            )?;
            println!("Remembered as {}.", f.id);
        }
        MemoryCommand::Approve { ids } => {
            for id in ids {
                let replaced = mem.approve(&id)?;
                println!("Approved {id}.");
                if !replaced.is_empty() {
                    println!("  It replaces {}, now archived.", replaced.join(", "));
                }
            }
        }
        MemoryCommand::Private { ids } | MemoryCommand::Share { ids } => {
            let p = if matches!(cmd_kind, "private") {
                forge_core::memory::Privacy::Private
            } else {
                forge_core::memory::Privacy::Shared
            };
            for id in ids {
                mem.set_privacy(&id, p)?;
                println!("{id} is now {}.", p.as_str());
            }
        }
        MemoryCommand::History { id } => {
            if !mem.has_history() {
                println!("No history: install git (https://git-scm.com) and Forge keeps every change from then on.");
            }
            let list = match &id {
                Some(id) => mem.history(id)?,
                None => mem.changes(30),
            };
            for c in list {
                println!(
                    "{}  {}  {}",
                    &c.commit[..c.commit.len().min(8)],
                    c.date.get(..16).unwrap_or(&c.date).replace('T', " "),
                    c.message
                );
            }
            if let Some(id) = id {
                println!("\nBring one back with `forge memory restore {id} <version>`.");
            }
        }
        MemoryCommand::Restore { id, version } => {
            mem.restore(&id, &version)?;
            println!("Brought back {id} as it was in {version}.");
        }
        MemoryCommand::Archive { ids } => {
            for id in ids {
                mem.set_status(&id, Status::Archived)?;
                println!("Archived {id}.");
            }
        }
        MemoryCommand::Stale => {
            let models: Vec<String> = store
                .list_models(None)?
                .into_iter()
                .map(|m| m.name)
                .collect();
            let stale = mem.stale(&models)?;
            if stale.is_empty() {
                println!("Nothing looks out of date.");
            }
            for (f, why) in &stale {
                print_fact(f);
                println!("      {}", why.join("; "));
            }
            if !stale.is_empty() {
                println!("Still true: `forge memory confirm <id>`. Out of date: `forge memory archive <id>`.");
            }
        }
        MemoryCommand::Confirm { ids } => {
            for id in ids {
                mem.confirm(&id)?;
                println!("Confirmed {id}.");
            }
        }
        MemoryCommand::Clashes => {
            let list = mem.conflicts();
            if list.is_empty() {
                println!("No facts disagree.");
            }
            for (c, facts) in list {
                println!("{}\n  {}", c.id, c.question);
                for f in facts {
                    println!(
                        "    {}  {}",
                        f.id,
                        truncate(f.body.lines().next().unwrap_or(""), 70)
                    );
                }
            }
        }
        MemoryCommand::Settle { clash, keep } => {
            let archived = mem.settle(&clash, keep.as_deref())?;
            if archived.is_empty() {
                println!("Settled: every fact kept.");
            } else {
                println!("Settled: archived {}.", archived.join(", "));
            }
        }
        MemoryCommand::Export { out, yes } => {
            let text = mem.export()?;
            match out {
                Some(path) if !yes => {
                    use std::io::IsTerminal;
                    if !std::io::stdin().is_terminal() {
                        bail!("add --yes to write {path} without looking at it first");
                    }
                    println!("{text}");
                    print!("Write this to {path}? [y/N] ");
                    std::io::stdout().flush()?;
                    let mut answer = String::new();
                    std::io::stdin().lock().read_line(&mut answer)?;
                    if !answer.trim().eq_ignore_ascii_case("y") {
                        println!("Not written.");
                        return Ok(());
                    }
                    std::fs::write(&path, &text).with_context(|| format!("writing {path}"))?;
                    println!("Wrote {path}. Paste it into a Claude project's instructions, or attach it to a chat.");
                }
                Some(path) => {
                    std::fs::write(&path, &text).with_context(|| format!("writing {path}"))?;
                    println!("Wrote {path}. Paste it into a Claude project's instructions, or attach it to a chat.");
                }
                None => print!("{text}"),
            }
        }
        MemoryCommand::Import { file, from } => {
            let text = std::fs::read_to_string(&file).with_context(|| format!("reading {file}"))?;
            let (n, skipped) = mem.import(&text, &format!("import:{from}"), &env.secrets)?;
            println!(
                "Imported {n} fact(s), waiting for your approval (`forge memory list --pending`)."
            );
            for s in skipped {
                println!("  skipped {s}");
            }
        }
        MemoryCommand::Tidy { model } => {
            let backend = Backend::connect_with(cfg.pick(wanted)?, Some(&env.secrets))?;
            let model = model
                .or_else(|| cfg.memory.tidy_model.clone())
                .or_else(|| cfg.default_model.clone())
                .context(
                    "say which model tidies the memory: --model, or tidy_model under [memory]",
                )?;
            for n in forge_core::memory::tidy(&mem, &backend, &model, &env.secrets).await? {
                println!("{n}");
            }
            println!("Nothing changes until you approve: `forge memory list --pending`.");
        }
        // Other tools (and the cloud models behind them) never see private facts.
        MemoryCommand::Serve => serve(&mem.clone().shared_only(), cfg, &env.secrets)?,
    }
    Ok(())
}

/// A minimal MCP server over stdin/stdout, so other tools (opencode, Open
/// WebUI through mcpo, Claude Desktop) can use Forge's memory.
fn serve(mem: &Memory, cfg: &ForgeConfig, secrets: &forge_core::secrets::Secrets) -> Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(reply) = handle_mcp(mem, cfg, secrets, &req) {
            writeln!(stdout, "{reply}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

/// Answer one MCP request; `None` for notifications.
pub fn handle_mcp(
    mem: &Memory,
    cfg: &ForgeConfig,
    secrets: &forge_core::secrets::Secrets,
    req: &Value,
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
        "tools/list" => Ok(json!({"tools": [
            {"name": "memory_search", "description": "Search remembered facts about the person, their preferences, setup and projects.",
             "inputSchema": {"type": "object", "properties": {"query": {"type": "string"}, "limit": {"type": "integer"}}, "required": ["query"]}},
            {"name": "memory_read", "description": "Read one fact in full by its id.",
             "inputSchema": {"type": "object", "properties": {"id": {"type": "string"}}, "required": ["id"]}},
            {"name": "memory_write", "description": "Save one short, lasting fact (a preference, decision, or where something is). Never secrets.",
             "inputSchema": {"type": "object", "properties": {
                "fact": {"type": "string"},
                "type": {"type": "string", "enum": ["user", "preference", "project", "reference", "fact"]},
                "confidence": {"type": "string", "enum": ["high", "medium", "low"]},
                "source_url": {"type": "string", "description": "Set this if the fact came from a web page."}},
              "required": ["fact"]}},
        ]})),
        "tools/call" => call_tool(mem, cfg, secrets, &req["params"]),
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
    cfg: &ForgeConfig,
    secrets: &forge_core::secrets::Secrets,
    params: &Value,
) -> Result<Value> {
    let args = &params["arguments"];
    let s = |k: &str| args[k].as_str().unwrap_or("").to_string();
    let text = match params["name"].as_str().unwrap_or("") {
        "memory_search" => {
            let limit = args["limit"].as_u64().unwrap_or(10).clamp(1, 50) as usize;
            let found = mem.search(&s("query"), limit)?;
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
            f.render()
        }
        "memory_write" => {
            let url = s("source_url");
            let client = "tool";
            let f = mem.add(
                &NewFact {
                    body: s("fact"),
                    kind: s("type"),
                    confidence: s("confidence"),
                    source: if url.is_empty() {
                        client.into()
                    } else {
                        format!("web:{url}")
                    },
                    pending: cfg.memory.approve_tool_writes,
                    ..Default::default()
                },
                secrets,
            )?;
            if f.status == Status::Pending {
                format!(
                    "Saved as {}; the person approves it before it is used.",
                    f.id
                )
            } else {
                format!("Remembered as {}.", f.id)
            }
        }
        other => bail!("there is no tool named {other}"),
    };
    Ok(json!({"content": [{"type": "text", "text": text}]}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_memory_server_answers_mcp_requests() {
        let d = std::env::temp_dir().join(format!("forge-mcp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let cfg = ForgeConfig::parse("").unwrap();
        let mem = Memory::open(&cfg.memory, &d, &[]).unwrap();
        let secrets = forge_core::secrets::Secrets::fixed(&[]);
        let ask = |v: Value| handle_mcp(&mem, &cfg, &secrets, &v);

        let init = ask(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}})).unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "forge-memory");
        assert!(ask(json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
        let tools = ask(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).unwrap();
        assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 3);

        let w = ask(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"memory_write","arguments":{"fact":"Prefers British spelling","type":"preference"}}})).unwrap();
        let text = w["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("approves it"), "{text}");
        // Pending facts are not found until approved.
        let id = mem.all().unwrap()[0].id.clone();
        let q = json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"memory_search","arguments":{"query":"spelling"}}});
        assert!(ask(q.clone()).unwrap()["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Nothing"));
        mem.approve(&id).unwrap();
        assert!(ask(q).unwrap()["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("British"));

        let bad = ask(json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"memory_write","arguments":{"fact":"token ghp_abcdefghijklmnopqrstuvwxyz0123456789"}}})).unwrap();
        assert_eq!(bad["result"]["isError"], true);
    }
}
