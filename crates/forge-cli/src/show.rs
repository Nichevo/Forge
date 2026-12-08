//! `forge status`, `forge models`, `forge backends`, `forge run` and `forge runs`.

use super::*;

pub(super) async fn status(backend: &Backend) -> Result<()> {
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

pub(super) async fn models(backend: &Backend) -> Result<()> {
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

pub(super) const EXAMPLE_CONFIG: &str = r#"# forge.toml: the places Forge can send work.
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
# Run `forge agent serve` on that PC to report its GPU here (see `forge agent token`).
# agent_url = "http://office-pc.your-tailnet.ts.net:7172"
# agent_token = "secret:office-agent"

# Let both PCs work at once: a task that names no backend goes to the
# first of these with room and a model for it. Off by default.
# [placement]
# auto = true
# workers = ["main-pc", "office-pc"]

# Any OpenAI-compatible server: llama.cpp, LM Studio, vLLM, LocalAI.
[[backends]]
name = "lmstudio"
kind = "openai"
url = "http://127.0.0.1:1234/v1"

# Claude, through Anthropic's own API. The key is a secret reference:
# Forge looks it up in Bitwarden (item "anthropic" in your "Forge" folder)
# or Windows Credential Manager. Keys are never stored in this file.
[[backends]]
name = "claude"
kind = "anthropic"
api_key = "secret:anthropic"
cloud = true
effort = "high"             # low, medium, high, xhigh or max

# Gemini, through Google's OpenAI-compatible endpoint. Forge knows the
# current Gemini prices, so the spend caps count it. Uses gemini-3.5-flash
# unless a task names a model; send a task here with its "Send to gemini"
# button or `forge escalate <task> --to gemini`.
[[backends]]
name = "gemini"
kind = "openai"
url = "https://generativelanguage.googleapis.com/v1beta/openai"
api_key = "secret:gemini"
cloud = true

# You are always a backend too, named "you": `forge task add ... --on you`.

# Model used when a task does not name one.
# default_model = "qwen3:30b"

# Profile used when a task does not name one (see `forge profiles`).
# default_profile = "chat"

# Your time zone, for the date and time models are given. Unset: the one
# Windows is set to.
# timezone = "Pacific/Auckland"

[search]
provider = "brave"
api_key = "secret:brave"

[secrets]
bitwarden = true            # read keys with the `bw` CLI (run `bw unlock`, set BW_SESSION)
bitwarden_folder = "Forge"  # only items in this folder are read
secrets_manager = false     # Bitwarden Secrets Manager via `bws` (BWS_ACCESS_TOKEN)
cache = true                # keep fetched keys in Windows Credential Manager

[daemon]
listen = "127.0.0.1:7171"   # share with your devices: `tailscale serve 7171`
# ntfy_url = "https://ntfy.sh/your-secret-topic"

[limits]                    # so Forge never overloads this PC; the window's This PC page shows them
max_running = 1             # tasks running at once
vram_reserve_mb = 1024      # VRAM always left free for Windows and other apps
allow_cpu_offload = false   # a model too big for VRAM waits instead of spilling into RAM
min_free_ram_mb = 4096      # start no task when less RAM than this is free
max_cpu_percent = 90        # or when the CPU is busier than this
max_gpu_temp_c = 83         # or when the GPU is hotter than this
min_free_disk_mb = 5120     # or when the data folder's disk has less free
max_task_minutes = 60       # stop a task that works longer (waiting for you does not count)
max_web_mb_per_task = 200   # most a task may download
min_schedule_minutes = 5    # schedules never fire more often
max_log_mb = 10             # start the service log afresh past this size
keep_samples_days = 180     # PC readings taken during runs are kept this long (0: for good)
keep_worktrees_days = 7     # remove finished tasks' worktree folders after this (branches stay)
step_aside = true           # pause for full-screen games and apps, and for busy programs
# step_aside_for = ["Resolve.exe"]  # pause while these run and you are at the PC or they keep it busy
max_other_cpu_percent = 60  # pause while other programs use more of the CPU than this
max_other_vram_mb = 4096    # or hold more VRAM than this while busy or the GPU is nearly full
max_other_gpu_percent = 50  # or keep the GPU busier than this while Forge is not using it
unload_when_stepping_aside = true  # free the VRAM of Forge's models while it waits
lower_model_priority = true # run the model server at below-normal priority
step_aside_on_battery = true  # on a laptop, wait for mains power
away_minutes = 10           # "When I'm away" tasks start after this long without keyboard or mouse

[cloud]                     # paid models: off until you name a backend
# backend = "claude"        # where tasks go after repeated hand-backs, or with `forge escalate`
# model = "claude-opus-5-5" # the default on a Claude backend
escalate_after_handbacks = 2  # 0: only when you ask
monthly_usd = 20            # no cloud run starts, and running ones stop, past this each month
task_usd = 2                # or past this for one task
# [[cloud.prices]]          # for models Forge does not know, per million tokens
# model = "gemini-x"
# input_per_mtok = 1.25
# output_per_mtok = 10

[report]
cron = "0 7 * * *"          # the morning report, local time; "" turns it off

[costs]                     # what runs cost; the window's Settings page can change these
electricity_per_kwh = 0.30  # in your currency
currency = "USD"            # e.g. "NZD"
per_usd = 1.0               # how much of your currency one US dollar buys
compare = ["claude-opus-5-5", "claude-sonnet-5-5", "claude-haiku-5-5"]  # cloud models to price every run against

[sessions]                  # your Claude Code and Codex sessions, on the Models page and in `forge sessions`
# claude_dirs = ['\\wsl.localhost\Ubuntu\home\you\.claude']  # more places, e.g. inside WSL
# codex_dirs = []
# off = true                # leave them out

[models]                    # managing the models on each PC (the Models page)
trials = true               # try new models overnight on a few past tasks
trial_hours = "1-6"         # local hours; "22-5" runs over midnight
unused_days = 30            # suggest removing a model unused this long
context = 16384             # context window for local runs, in tokens; counted in the GPU fit

[sandbox]                   # Python in Docker; the Containers page can change most of this
enabled = true
default_profile = "python"  # or "data", or one of yours
idle_minutes = 10           # stop the shared container after this long unused
cpus = 2.0
memory_mb = 4096
timeout_seconds = 120       # per run of a model's code

# A container profile of your own:
# [[sandbox.profiles]]
# name = "web"
# packages = ["requests", "beautifulsoup4"]   # installed when the image is built; containers have no internet

[update]
check = true                # the service looks once a day and tells you; it never installs by itself
# repo = "owner/name"       # only needed for a copy you built yourself

[router]
enabled = true              # pick models from their measured results (`forge scores`)
explore = 0.2               # share of runs that try a well-regarded runner-up
prefer_loaded_within = 0.05 # take a model already in memory if it scores this close

[memory]
# dir = "D:/private/forge-memory"   # anywhere private; never inside a project folder
approve_tool_writes = true  # facts added by models wait for `forge memory approve`
tidy_cron = "0 3 * * 0"     # a local model tidies and summarises the memory weekly ("" = off)
recall = 6                  # facts put in each task's prompt

[images]
url = "http://127.0.0.1:8188"           # ComfyUI
checkpoint = "sd_xl_base_1.0.safetensors"
free_gpu = true             # unload Ollama models before making images

# A role of your own (see `forge roles` for the built-in ones):
# [[roles]]
# name = "translator"
# description = "Translates documents"
# method = "Read the file, translate it, keep the formatting."
# profile = "writer"
# output = ["Translation", "Notes"]

# A playbook: roles in order; `you` waits for your sign-off.
# [[playbooks]]
# name = "translate"
# steps = [
#   { role = "translator", title = "Translate {goal}" },
#   { role = "you", title = "Check the translation of {goal}" },
# ]

# A profile of your own:
# [[profiles]]
# name = "notes"
# read_files = "allow"
# write_files = "allow"
# folders = ["~/Documents/notes"]
"#;

pub(super) async fn backends(cfg: &ForgeConfig) -> Result<()> {
    let default = cfg.pick(None)?.name.clone();
    println!(
        "{:<14} {:<7} {:<34} {:>6}  STATUS",
        "NAME", "KIND", "URL", "VRAM"
    );
    for b in &cfg.backends {
        if b.kind == forge_core::backend::BackendKind::Human {
            println!(
                "{:<14} {:<7} {:<34} {:>6}  tasks wait in your list",
                b.name, "human", "-", "-"
            );
            continue;
        }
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

#[allow(clippy::too_many_arguments)]
pub(super) async fn run(
    store: &mut Store,
    cfg: &ForgeConfig,
    wanted_backend: Option<&str>,
    id: i64,
    args: &ModelArgs,
    resume_from: Option<(i64, Option<i64>)>,
    correction: Option<String>,
) -> Result<()> {
    let task = store
        .get_task(id)?
        .with_context(|| format!("no task with id {id}"))?;
    // The task's own pin wins, then --backend, then the default.
    let backend_cfg = cfg.pick(task.backend.as_deref().or(wanted_backend))?;
    let env = commands::env(cfg)?;
    let backend = Backend::connect_with(backend_cfg, Some(&env.secrets))?;
    if backend.is_human() {
        bail!("task {id} is assigned to you; mark it done with `forge done {id} \"what you did\"`");
    }
    let env = commands::env(cfg)?;
    let (model, why) = match args.model.as_deref().filter(|m| !m.trim().is_empty()) {
        Some(m) if task.model.is_none() => (m.to_string(), "given with --model".to_string()),
        _ => match forge_core::router::pick_model(store, &env, &backend, &task).await? {
            Some(c) => (c.model, c.why),
            None => {
                let hint = match backend.list_models().await {
                    Ok(ms) if !ms.is_empty() => {
                        let names: Vec<_> = ms.iter().take(6).map(|m| m.name.as_str()).collect();
                        format!(" Available on {}: {}", backend.name(), names.join(", "))
                    }
                    _ => String::new(),
                };
                bail!("no model chosen. Pass --model, pin one on the task, or set default_model in forge.toml.{hint}");
            }
        },
    };

    let mut opts = RunOptions::new(&model);
    opts.why_model = Some(why.clone());
    opts.num_ctx = args.ctx;
    opts.resume_from = resume_from;
    opts.correction = correction;
    let profile = env.profile_for(&task)?;
    eprintln!(
        "Running task {} on {model} via {} (profile: {}{})...\n  model: {why}\n",
        task.id,
        backend.name(),
        profile.name,
        task.role
            .as_deref()
            .map(|r| format!(", role: {r}"))
            .unwrap_or_default()
    );
    store.set_task_resume(task.id, None)?;
    let mut hooks = commands::TerminalHooks::new();
    let report = run_task(store, &env, &backend, task.id, &opts, &mut hooks).await?;
    println!();

    let mut parts = vec![format!("Run {} stored", report.run_id)];
    if report.steps > 1 {
        parts.push(format!("{} turns", report.steps));
    }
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
    if report.resources.samples > 0 {
        parts.push(format!("peak RAM {}", gb(report.resources.peak_ram_mb)));
    }
    eprintln!("\n{}.", parts.join(" · "));
    if let Some(c) = &report.check {
        eprintln!(
            "Check `{}`: {}",
            c.command,
            if c.passed { "passed" } else { "failed" }
        );
    }
    if let Some(v) = &report.review {
        eprintln!(
            "Review: {}",
            if v.accept { "accepted" } else { "handed back" }
        );
    }
    if let Some(g) = &report.git {
        eprintln!("Git: {g}");
    }
    if report.walkthrough.is_some() {
        eprintln!("Walkthrough: forge walkthrough {} --open", task.id);
    }
    match report.outcome {
        Outcome::Done => Ok(()),
        Outcome::Waiting(why) => {
            store.set_task_resume(task.id, Some(report.run_id))?;
            eprintln!("Task {} is waiting for you: {why}", task.id);
            eprintln!(
                "Answer with `forge answer {} \"...\"`, then `forge run {}` to carry on.",
                task.id, task.id
            );
            Ok(())
        }
        Outcome::Split(why) => {
            eprintln!(
                "Task {} was {why}. `forge serve` runs them, then this one again.",
                task.id
            );
            Ok(())
        }
        Outcome::HandedBack(why) => {
            eprintln!("Handed back: {why}");
            eprintln!("Run it again with `forge run {}`, or add a correction with `forge say {} --correction \"...\"`.", task.id, task.id);
            Ok(())
        }
        Outcome::Failed(e) => bail!("run {} failed: {e}", report.run_id),
    }
}

pub(super) fn runs(store: &Store, task: Option<i64>, limit: usize) -> Result<()> {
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
