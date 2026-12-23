//! `forge memory`: look after the facts Forge remembers, share them with
//! other tools through a small MCP server, and export them for Claude.

use std::io::{BufRead, Write};

use anyhow::{bail, Context, Result};
use clap::Subcommand;
use forge_core::backend::{Backend, ForgeConfig};
use forge_core::memory::{Fact, Memory, NewFact, Privacy, Status};
use forge_core::memory_server::Access;
use forge_core::store::Store;
use serde_json::Value;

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
        /// Keep it to models on this PC: never synced, served or exported
        #[arg(long, conflicts_with = "private")]
        local: bool,
    },
    /// Approve a fact that is waiting (merged facts replace the ones they merge)
    Approve { ids: Vec<String> },
    /// Keep facts to models on your own PCs: never other tools or exports
    Private { ids: Vec<String> },
    /// Keep facts to models on this PC only: never your other PCs, other
    /// tools or exports
    Local { ids: Vec<String> },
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
    /// Run the memory server for other tools on this PC (MCP over
    /// stdin/stdout). Tools on other PCs use the background service's
    /// /mcp/memory with a memory key instead.
    Serve,
    /// Keys that let tools on your other PCs, or your other PCs, reach memory
    Keys {
        #[command(subcommand)]
        cmd: Option<KeysCommand>,
    },
    /// What other tools and PCs read from memory, newest first
    Reads {
        /// Only this key or tool
        #[arg(long)]
        by: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Sync now with the PC in [memory] sync_from
    Sync,
    /// Print where the memory folder is
    Where,
}

#[derive(Subcommand)]
pub enum KeysCommand {
    /// Make a key (shown once)
    Add {
        /// Who it is for, such as "laptop-claude" or "2080-pc"
        name: String,
        /// read: search and read shared facts. read-write: also add facts,
        /// which wait for your approval. pc: another of your PCs running
        /// Forge, to sync shared and private facts.
        #[arg(long, default_value = "read")]
        access: String,
    },
    /// Stop a key working
    Remove { name: String },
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

fn keys(store: &Store, cmd: Option<KeysCommand>) -> Result<()> {
    match cmd {
        None => {
            let keys = store.memory_keys()?;
            if keys.is_empty() {
                println!(
                    "No memory keys. Make one with `forge memory keys add <name> --access read`."
                );
            }
            for k in keys {
                println!(
                    "{:<24} {:<10} last used {}",
                    truncate(&k.name, 24),
                    k.access,
                    k.last_used_at
                        .map(|t| t
                            .with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M")
                            .to_string())
                        .unwrap_or_else(|| "never".into())
                );
            }
        }
        Some(KeysCommand::Add { name, access }) => {
            let token = forge_daemon::new_token()?;
            store.add_memory_key(&name, &forge_daemon::hash_token(&token), &access)?;
            println!("Key for {name} ({access}), shown once:\n\n  {token}\n");
            if access == "pc" {
                println!("On that PC, save it as a secret (for example `forge secrets set memory-sync`), then in its forge.toml:\n\n  [memory]\n  sync_from = \"https://<this PC>.<your tailnet>.ts.net\"\n  sync_key = \"secret:memory-sync\"");
            } else {
                println!("Give the tool this MCP server: https://<this PC>.<your tailnet>.ts.net/mcp/memory\nwith the header  Authorization: Bearer <the key>\nFor Claude Code:  claude mcp add --transport http forge-memory https://<this PC>.<your tailnet>.ts.net/mcp/memory --header \"Authorization: Bearer <the key>\"");
            }
        }
        Some(KeysCommand::Remove { name }) => {
            store.revoke_memory_key(&name)?;
            println!("The key {name} no longer works.");
        }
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
        MemoryCommand::Local { .. } => "local",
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
            local,
        } => {
            let f = mem.add(
                &NewFact {
                    body: text,
                    kind,
                    source: "you".into(),
                    confidence,
                    tags,
                    pending: false,
                    privacy: if local {
                        Some(Privacy::Local)
                    } else {
                        private.then_some(Privacy::Private)
                    },
                    project: String::new(),
                    ..Default::default()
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
        MemoryCommand::Private { ids }
        | MemoryCommand::Local { ids }
        | MemoryCommand::Share { ids } => {
            let p = Privacy::parse(cmd_kind).unwrap_or(Privacy::Shared);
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
        MemoryCommand::Serve => serve(&mem.clone().shared_only(), store, cfg, &env.secrets)?,
        MemoryCommand::Keys { cmd } => keys(store, cmd)?,
        MemoryCommand::Reads { by, limit } => {
            let reads = store.memory_reads(by.as_deref(), limit)?;
            if reads.is_empty() {
                println!("No tool or PC has read memory yet.");
            }
            for r in reads {
                let what = match r.action.as_str() {
                    "search" => format!("searched \"{}\", got {} fact(s)", r.detail, r.facts.len()),
                    "read" => format!("read {}", r.detail),
                    "write" => format!("added {} (waits for approval if set)", r.detail),
                    "sync" => format!("synced: {}", r.detail),
                    _ => format!("{} {}", r.action, r.detail),
                };
                println!(
                    "{}  {:<24} {}",
                    r.at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M"),
                    truncate(&r.reader, 24),
                    what
                );
            }
        }
        MemoryCommand::Sync => {
            let r = forge_core::memory_sync::sync(&mem, &cfg.memory, &env.secrets).await?;
            println!(
                "Synced: {} fact(s) received, {} sent.",
                r.received.len(),
                r.sent.len()
            );
            for s in r.skipped {
                println!("  skipped {s}");
            }
        }
    }
    Ok(())
}

/// A minimal MCP server over stdin/stdout, so other tools on this PC
/// (opencode, Open WebUI through mcpo, Claude Desktop) can use Forge's
/// memory. What they read is logged under the name they give.
fn serve(
    mem: &Memory,
    store: &Store,
    cfg: &ForgeConfig,
    secrets: &forge_core::secrets::Secrets,
) -> Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut access = Access {
        reader: "a tool on this PC".into(),
        write: true,
        approve_writes: cfg.memory.approve_tool_writes,
    };
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if req["method"] == "initialize" {
            if let Some(name) = req["params"]["clientInfo"]["name"].as_str() {
                let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
                access.reader = format!("{name} on this PC");
            }
        }
        let reply =
            forge_core::memory_server::handle(mem, &access, secrets, &req, &mut |(
                action,
                detail,
                ids,
            )| {
                let _ = store.log_memory_read(&access.reader, &action, &detail, &ids);
            });
        if let Some(reply) = reply {
            writeln!(stdout, "{reply}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}
