//! `forge`: the command-line front end for Forge.

use std::io::Write;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use forge_core::backend::{Backend, ForgeConfig};
use forge_core::config;
use forge_core::monitor::Monitor;
use forge_core::runner::{run_task, RunOptions};
use forge_core::store::{NewTask, RunStatus, Store};

#[derive(Parser)]
#[command(
    name = "forge",
    version,
    about = "Run local AI models on tasks, and track what they did"
)]
struct Cli {
    /// Which backend to use, by its name in forge.toml (see `forge backends`)
    #[arg(long, short, global = true, env = "FORGE_BACKEND")]
    backend: Option<String>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show this PC's GPU, VRAM and RAM, and the models a backend has loaded
    Status,
    /// List the models a backend offers
    Models,
    /// List the configured backends and whether each can be reached
    Backends {
        /// Print an example forge.toml instead
        #[arg(long)]
        example: bool,
    },
    /// Create, list and show tasks
    #[command(subcommand)]
    Task(TaskCommand),
    /// Run a task once with a model and store the result
    Run {
        /// Task id (see `forge task list`)
        id: i64,
        #[command(flatten)]
        model: ModelArgs,
    },
    /// Create a task from a prompt and run it straight away
    Ask {
        /// What you want done
        prompt: String,
        /// Project to file the task under
        #[arg(long, short, default_value = "inbox")]
        project: String,
        #[command(flatten)]
        model: ModelArgs,
    },
    /// List past runs, newest first
    Runs {
        /// Only runs of this task
        #[arg(long)]
        task: Option<i64>,
        /// How many to show
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Print where Forge keeps its database and settings
    Where,
}

#[derive(Subcommand)]
enum TaskCommand {
    /// Add a task
    Add {
        /// Short title
        title: String,
        /// Longer description of what to do
        #[arg(long, default_value = "")]
        spec: String,
        #[arg(long, short, default_value = "inbox")]
        project: String,
        /// Kind of task, e.g. code-edit, plan, summarise, docs, research
        #[arg(long)]
        kind: Option<String>,
        /// Pin this task to a model
        #[arg(long, short)]
        model: Option<String>,
        /// Pin this task to a backend (a name from forge.toml)
        #[arg(long = "on")]
        on: Option<String>,
    },
    /// List tasks
    List {
        #[arg(long, short)]
        project: Option<String>,
    },
    /// Show one task and its runs
    Show { id: i64 },
}

#[derive(clap::Args)]
struct ModelArgs {
    /// Model to use (default: the task's model, then FORGE_MODEL)
    #[arg(long, short)]
    model: Option<String>,
    /// Context window in tokens, e.g. 32768
    #[arg(long)]
    ctx: Option<u32>,
}

#[tokio::main]
async fn main() {
    if let Err(e) = real_main().await {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

async fn real_main() -> Result<()> {
    let cli = Cli::parse();
    let cfg = ForgeConfig::load(&config::config_path()?)?;
    let wanted = cli.backend.as_deref();

    match cli.command {
        Command::Status => status(&Backend::connect(cfg.pick(wanted)?)?).await,
        Command::Models => models(&Backend::connect(cfg.pick(wanted)?)?).await,
        Command::Backends { example } => {
            if example {
                print!("{EXAMPLE_CONFIG}");
                Ok(())
            } else {
                backends(&cfg).await
            }
        }
        Command::Where => {
            println!("database  {}", config::db_path()?.display());
            let path = config::config_path()?;
            let note = if path.exists() {
                ""
            } else {
                "  (not created yet; defaults in use)"
            };
            println!("settings  {}{note}", path.display());
            Ok(())
        }
        Command::Task(cmd) => {
            let store = open_store()?;
            match cmd {
                TaskCommand::Add {
                    title,
                    spec,
                    project,
                    kind,
                    model,
                    on,
                } => {
                    if let Some(b) = &on {
                        cfg.pick(Some(b))?;
                    }
                    let t = store.add_task(&NewTask {
                        project,
                        title,
                        spec,
                        kind,
                        model,
                        backend: on,
                    })?;
                    println!("Added task {} to {}: {}", t.id, t.project, t.title);
                    Ok(())
                }
                TaskCommand::List { project } => task_list(&store, project.as_deref()),
                TaskCommand::Show { id } => task_show(&store, id),
            }
        }
        Command::Run { id, model } => {
            let mut store = open_store()?;
            run(&mut store, &cfg, wanted, id, &model).await
        }
        Command::Ask {
            prompt,
            project,
            model,
        } => {
            let mut store = open_store()?;
            let title: String = prompt
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(80)
                .collect();
            let spec = if title == prompt {
                String::new()
            } else {
                prompt.clone()
            };
            let t = store.add_task(&NewTask {
                project,
                title,
                spec,
                kind: None,
                model: None,
                backend: None,
            })?;
            println!("Task {} created in {}.", t.id, t.project);
            run(&mut store, &cfg, wanted, t.id, &model).await
        }
        Command::Runs { task, limit } => {
            let store = open_store()?;
            runs(&store, task, limit)
        }
    }
}

fn open_store() -> Result<Store> {
    Store::open(&config::db_path()?)
}

async fn status(backend: &Backend) -> Result<()> {
    let mut monitor = Monitor::new();
    let gpus = monitor.gpus();
    if gpus.is_empty() {
        let why = monitor
            .gpu_unavailable_reason()
            .unwrap_or("no NVIDIA GPU found");
        println!("GPU    not available ({why})");
    }
    for g in &gpus {
        println!("GPU {}  {}", g.index, g.name);
        println!(
            "  VRAM   {} {} / {}",
            bar(g.vram_used_mb, g.vram_total_mb, 24),
            gb(g.vram_used_mb),
            gb(g.vram_total_mb)
        );
        let mut extra = Vec::new();
        if let Some(u) = g.util_percent {
            extra.push(format!("busy {u}%"));
        }
        if let Some(t) = g.temperature_c {
            extra.push(format!("{t}°C"));
        }
        if let Some(p) = g.power_w {
            extra.push(format!("{p:.0} W"));
        }
        if !extra.is_empty() {
            println!("  {}", extra.join("   "));
        }
    }
    // Give the CPU reading a moment so it is not zero.
    std::thread::sleep(std::time::Duration::from_millis(250));
    let sys = monitor.system();
    println!(
        "RAM      {} {} / {}   CPU {:.0}%",
        bar(sys.ram_used_mb, sys.ram_total_mb, 24),
        gb(sys.ram_used_mb),
        gb(sys.ram_total_mb),
        sys.cpu_percent
    );

    println!();
    let label = format!("Backend {} ({})", backend.name(), backend.url());
    match backend.loaded_models().await {
        Ok(None) => match backend.list_models().await {
            Ok(ms) => println!(
                "{label}: reachable, {} available (this kind of server doesn't report what is loaded)",
                plural(ms.len(), "model")
            ),
            Err(e) => println!("{label}: {e}. Is it running?"),
        },
        Ok(Some(models)) if models.is_empty() => {
            println!("{label}: running, no models loaded")
        }
        Ok(Some(models)) => {
            println!("{label}: {} loaded", plural(models.len(), "model"));
            for m in models {
                let place = if m.is_spilled() {
                    format!(
                        "{:.0}% GPU, {} spilled to RAM (slow)",
                        m.gpu_fraction() * 100.0,
                        gb_bytes(m.size - m.size_vram)
                    )
                } else {
                    "100% GPU".to_string()
                };
                let ctx = m
                    .context_length
                    .map(|c| format!("  ctx {c}"))
                    .unwrap_or_default();
                println!("  {:<28} {:>9}  {place}{ctx}", m.name, gb_bytes(m.size));
            }
        }
        Err(e) => println!("{label}: {e}. Is it running?"),
    }
    Ok(())
}

async fn models(backend: &Backend) -> Result<()> {
    let mut models = backend.list_models().await?;
    if models.is_empty() {
        println!("No models on backend {}.", backend.name());
        return Ok(());
    }
    models.sort_by(|a, b| a.name.cmp(&b.name));
    println!(
        "{:<34} {:>9}  {:<8} {:<8}",
        "MODEL", "SIZE", "PARAMS", "QUANT"
    );
    for m in models {
        println!(
            "{:<34} {:>9}  {:<8} {:<8}",
            m.name,
            m.size_bytes.map(gb_bytes).unwrap_or_else(|| "-".into()),
            m.parameter_size.unwrap_or_default(),
            m.quantization.unwrap_or_default()
        );
    }
    Ok(())
}

const EXAMPLE_CONFIG: &str = r#"# forge.toml: the places Forge can send work.
# Run `forge where` to see where this file lives.

default_backend = "main-pc"

# Ollama on this PC.
[[backends]]
name = "main-pc"
kind = "ollama"
url = "http://127.0.0.1:11434"
vram_gb = 32
note = "RTX 5090"

# Ollama on a second PC. On that PC, set OLLAMA_HOST=0.0.0.0 so it listens on the network.
[[backends]]
name = "office-pc"
kind = "ollama"
url = "http://192.168.1.50:11434"
vram_gb = 8
note = "RTX 2080"

# Any OpenAI-compatible server: llama.cpp, LM Studio, vLLM, LocalAI.
[[backends]]
name = "lmstudio"
kind = "openai"
url = "http://127.0.0.1:1234/v1"

# A cloud API with an OpenAI-compatible endpoint. The key is read from the
# environment variable named here; it is never stored in this file.
[[backends]]
name = "cloud"
kind = "openai"
url = "https://api.example.com/v1"
api_key_env = "CLOUD_API_KEY"
cloud = true
"#;

async fn backends(cfg: &ForgeConfig) -> Result<()> {
    let default = cfg.pick(None)?.name.clone();
    println!(
        "{:<14} {:<7} {:<34} {:>6}  STATUS",
        "NAME", "KIND", "URL", "VRAM"
    );
    for b in &cfg.backends {
        let state = match Backend::connect(b)?.list_models().await {
            Ok(ms) => format!("ok, {}", plural(ms.len(), "model")),
            Err(_) => "not reachable".to_string(),
        };
        let mut tags = Vec::new();
        if b.name == default {
            tags.push("default");
        }
        if b.cloud {
            tags.push("cloud");
        }
        let tags = if tags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", tags.join(", "))
        };
        println!(
            "{:<14} {:<7} {:<34} {:>6}  {state}{tags}{}",
            truncate(&b.name, 14),
            b.kind.as_str(),
            truncate(&b.url, 34),
            b.vram_gb
                .map(|v| format!("{v:.0} GB"))
                .unwrap_or_else(|| "-".into()),
            b.note
                .as_deref()
                .map(|n| format!("  {n}"))
                .unwrap_or_default()
        );
    }
    if !config::config_path()?.exists() {
        println!("\nNo forge.toml yet, so only the local Ollama is set up.");
        println!(
            "See `forge backends --example` for adding a second PC, LM Studio or a cloud API."
        );
    }
    Ok(())
}

fn task_list(store: &Store, project: Option<&str>) -> Result<()> {
    let tasks = store.list_tasks(project)?;
    if tasks.is_empty() {
        println!("No tasks yet. Add one with: forge task add \"Title\" --spec \"what to do\"");
        return Ok(());
    }
    println!(
        "{:>5}  {:<13} {:<14} {:<22} TITLE",
        "ID", "STATUS", "PROJECT", "MODEL"
    );
    for t in tasks {
        println!(
            "{:>5}  {:<13} {:<14} {:<22} {}",
            t.id,
            t.status.as_str(),
            truncate(&t.project, 14),
            truncate(t.model.as_deref().unwrap_or("-"), 22),
            t.title
        );
    }
    Ok(())
}

fn task_show(store: &Store, id: i64) -> Result<()> {
    let t = store
        .get_task(id)?
        .with_context(|| format!("no task with id {id}"))?;
    println!("Task {}: {}", t.id, t.title);
    println!(
        "  project {}   status {}   kind {}",
        t.project, t.status, t.kind
    );
    if let Some(m) = &t.model {
        println!("  model   {m}");
    }
    if !t.spec.is_empty() {
        println!("\n{}\n", t.spec);
    }
    let runs = store.list_runs(Some(id))?;
    if runs.is_empty() {
        println!("No runs yet. Run it with: forge run {id} --model <model>");
    }
    for r in runs {
        println!(
            "Run {} (try {}) {} on {}{}",
            r.id,
            r.attempt,
            r.status.as_str(),
            r.model,
            r.tokens_per_second
                .map(|t| format!(", {t:.1} tok/s"))
                .unwrap_or_default()
        );
        if let Some(e) = &r.error {
            println!("  error: {e}");
        }
        if !r.output.is_empty() {
            println!("{}\n", r.output.trim_end());
        }
    }
    Ok(())
}

async fn run(
    store: &mut Store,
    cfg: &ForgeConfig,
    wanted_backend: Option<&str>,
    id: i64,
    args: &ModelArgs,
) -> Result<()> {
    let task = store
        .get_task(id)?
        .with_context(|| format!("no task with id {id}"))?;
    // The task's own pin wins, then --backend, then the default.
    let backend = Backend::connect(cfg.pick(task.backend.as_deref().or(wanted_backend))?)?;
    let Some(model) = config::resolve_model(task.model.as_deref(), args.model.as_deref()) else {
        let hint = match backend.list_models().await {
            Ok(ms) if !ms.is_empty() => {
                let names: Vec<_> = ms.iter().take(6).map(|m| m.name.as_str()).collect();
                format!(" Available on {}: {}", backend.name(), names.join(", "))
            }
            _ => String::new(),
        };
        bail!("no model chosen. Pass --model, pin one on the task, or set FORGE_MODEL.{hint}");
    };

    let mut opts = RunOptions::new(&model);
    opts.num_ctx = args.ctx;
    eprintln!(
        "Running task {} on {model} via {}...\n",
        task.id,
        backend.name()
    );

    let mut out = std::io::stdout();
    let report = run_task(store, &backend, task.id, &opts, |tok| {
        let _ = out.write_all(tok.as_bytes());
        let _ = out.flush();
    })
    .await?;
    println!();

    match report.status {
        RunStatus::Succeeded => {
            let mut parts = vec![format!("Run {} stored", report.run_id)];
            if let Some(s) = &report.stats {
                parts.push(format!("{} tokens", s.completion_tokens));
                if let Some(tps) = s.tokens_per_second() {
                    parts.push(format!("{tps:.1} tok/s"));
                }
                if s.load_ns > 500_000_000 {
                    parts.push(format!("load {:.1} s", s.load_ns as f64 / 1e9));
                }
            }
            if let Some(v) = report.resources.peak_vram_mb {
                parts.push(format!("peak VRAM {}", gb(v)));
            }
            parts.push(format!("peak RAM {}", gb(report.resources.peak_ram_mb)));
            eprintln!("\n{}.", parts.join(" · "));
            Ok(())
        }
        _ => bail!(
            "run {} failed: {}",
            report.run_id,
            report.error.unwrap_or_else(|| "unknown error".into())
        ),
    }
}

fn runs(store: &Store, task: Option<i64>, limit: usize) -> Result<()> {
    let runs = store.list_runs(task)?;
    if runs.is_empty() {
        println!("No runs yet.");
        return Ok(());
    }
    println!(
        "{:>5}  {:>5}  {:<10} {:<12} {:<24} {:>8} {:>9}  STARTED",
        "RUN", "TASK", "STATUS", "BACKEND", "MODEL", "TOK/S", "TOKENS"
    );
    for r in runs.into_iter().take(limit) {
        println!(
            "{:>5}  {:>5}  {:<10} {:<12} {:<24} {:>8} {:>9}  {}",
            r.id,
            r.task_id,
            r.status.as_str(),
            truncate(r.backend.as_deref().unwrap_or("-"), 12),
            truncate(&r.model, 24),
            r.tokens_per_second
                .map(|t| format!("{t:.1}"))
                .unwrap_or_else(|| "-".into()),
            r.completion_tokens
                .map(|t| t.to_string())
                .unwrap_or_else(|| "-".into()),
            r.started_at
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
        );
    }
    Ok(())
}

fn bar(used: u64, total: u64, width: usize) -> String {
    let filled = if total == 0 {
        0
    } else {
        ((used as f64 / total as f64) * width as f64).round() as usize
    }
    .min(width);
    format!("[{}{}]", "█".repeat(filled), "░".repeat(width - filled))
}

fn gb(mb: u64) -> String {
    format!("{:.1} GB", mb as f64 / 1024.0)
}

fn gb_bytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1024f64.powi(3))
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bars_are_clamped() {
        assert_eq!(bar(0, 0, 4), "[░░░░]");
        assert_eq!(bar(2, 4, 4), "[██░░]");
        assert_eq!(bar(9, 4, 4), "[████]");
    }

    #[test]
    fn truncates_on_char_boundaries() {
        assert_eq!(truncate("qwen3-coder:30b", 8), "qwen3-c…");
        assert_eq!(truncate("°C°C", 10), "°C°C");
    }
}
