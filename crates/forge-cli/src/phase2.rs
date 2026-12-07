//! Commands added in Phase 2: roles, playbooks, scorecards, ratings, the
//! router and bake-offs.

use anyhow::{bail, Context, Result};
use forge_core::backend::{Backend, ForgeConfig};
use forge_core::roles::{all_playbooks, all_roles, find_playbook, start_playbook, PlaybookStart};
use forge_core::store::{NewTask, Store, TaskStatus};

use crate::{truncate, PlaybookCommand};

pub fn roles(cfg: &ForgeConfig) -> Result<()> {
    for r in all_roles(&cfg.roles) {
        println!("{:<11} {}", r.name, r.description);
        let mut extra = vec![format!("profile {}", r.profile)];
        if !r.output.is_empty() {
            extra.push(format!("hands back: {}", r.output.join(", ")));
        }
        if let Some(m) = &r.model {
            extra.push(format!("model {m}"));
        }
        if let Some(b) = &r.backend {
            extra.push(format!("on {b}"));
        }
        println!("            {}", extra.join("; "));
    }
    println!("\nHand a task to a role with `forge task add ... --role tester` or `forge run <id> --role tester`.");
    println!("Change a role or add your own under [[roles]] in forge.toml.");
    Ok(())
}

pub fn playbook(store: &Store, cfg: &ForgeConfig, cmd: PlaybookCommand) -> Result<()> {
    match cmd {
        PlaybookCommand::List => {
            for p in all_playbooks(&forge_core::holdout::custom_playbooks(store, cfg)) {
                println!("{:<12} {}", p.name, p.description);
                let steps: Vec<String> = p
                    .steps
                    .iter()
                    .map(|s| {
                        if s.role == "you" {
                            "you".into()
                        } else {
                            s.role.clone()
                        }
                    })
                    .collect();
                println!("             {}", steps.join(" -> "));
            }
            Ok(())
        }
        PlaybookCommand::Run {
            name,
            goal,
            project,
            spec,
            on,
        } => {
            if let Some(b) = &on {
                cfg.pick(Some(b))?;
            }
            let pb = find_playbook(&forge_core::holdout::custom_playbooks(store, cfg), &name)?;
            let (batch, tasks) = start_playbook(
                store,
                &cfg.roles,
                &pb,
                &PlaybookStart {
                    project,
                    goal,
                    spec,
                    backend: on,
                    queued: true,
                },
            )?;
            println!("Started playbook {} as {batch}:", pb.name);
            for t in &tasks {
                println!(
                    "  task {:>4}  {:<10} {}",
                    t.id,
                    t.role.as_deref().unwrap_or("you"),
                    t.title
                );
            }
            println!("\nThe background service (`forge serve`) runs each step when the one before is done.");
            println!("Follow it with `forge playbook show {batch}`.");
            Ok(())
        }
        PlaybookCommand::Show { batch } => {
            let tasks = store.tasks_in_batch(&batch)?;
            if tasks.is_empty() {
                bail!("no playbook run or bake-off called '{batch}'");
            }
            for t in tasks {
                let model = store
                    .list_runs(Some(t.id))?
                    .first()
                    .map(|r| r.model.clone())
                    .unwrap_or_default();
                println!(
                    "  task {:>4}  {:<11} {:<10} {:<22} {}",
                    t.id,
                    t.status.as_str(),
                    t.role.as_deref().unwrap_or("you"),
                    truncate(&model, 22),
                    t.title
                );
            }
            Ok(())
        }
    }
}

pub fn scores(store: &Store, kind: Option<&str>) -> Result<()> {
    let scores = store.scorecards(kind)?;
    if scores.is_empty() {
        println!(
            "No finished runs to score yet. Scores appear as tasks finish, or run a bake-off."
        );
        return Ok(());
    }
    let mut last_key = String::new();
    for s in scores {
        if s.key != last_key {
            println!("\n{}", s.key);
            println!(
                "  {:<30} {:<12} {:>5} {:>6} {:>6} {:>7} {:>7} {:>6}",
                "MODEL", "BACKEND", "RUNS", "DONE", "BACK", "TOK/S", "MIN", "RATED"
            );
            last_key = s.key.clone();
        }
        println!(
            "  {:<30} {:<12} {:>5} {:>5.0}% {:>6} {:>7} {:>7} {:>+6}",
            truncate(&s.model, 30),
            truncate(&s.backend, 12),
            s.runs,
            100.0 * s.done as f64 / s.runs.max(1) as f64,
            s.handed_back,
            s.tokens_per_second
                .map(|t| format!("{t:.1}"))
                .unwrap_or_else(|| "-".into()),
            s.minutes
                .map(|m| format!("{m:.1}"))
                .unwrap_or_else(|| "-".into()),
            s.thumbs_up - s.thumbs_down
        );
    }
    println!("\nDONE is the share finished first time or after a retry; BACK counts hand-backs.");
    Ok(())
}

pub fn rate(store: &Store, run: i64, verdict: &str, note: Option<&str>) -> Result<()> {
    let up = match verdict.to_ascii_lowercase().as_str() {
        "up" | "good" | "yes" | "+" | "+1" => true,
        "down" | "bad" | "no" | "-" | "-1" => false,
        other => bail!("'{other}' is not up or down"),
    };
    store.rate_run(run, up, note)?;
    println!("Run {run} rated {}.", if up { "up" } else { "down" });
    Ok(())
}

pub async fn route(
    store: &mut Store,
    cfg: &ForgeConfig,
    wanted: Option<&str>,
    task_id: i64,
) -> Result<()> {
    let task = store
        .get_task(task_id)?
        .with_context(|| format!("no task with id {task_id}"))?;
    let env = crate::commands::env(cfg)?;
    let role_backend = env.role_for(&task)?.and_then(|r| r.backend);
    let bcfg = cfg.pick(
        task.backend
            .as_deref()
            .or(role_backend.as_deref())
            .or(wanted),
    )?;
    let backend = Backend::connect_with(bcfg, Some(&env.secrets))?;
    let Some(choice) = forge_core::router::pick_model(store, &env, &backend, &task).await? else {
        println!(
            "No model can be chosen for task {task_id} on {}.",
            backend.name()
        );
        return Ok(());
    };
    println!(
        "Task {task_id} would run on {} with {}",
        backend.name(),
        choice.model
    );
    println!("  why: {}", choice.why);
    if !choice.ranking.is_empty() {
        println!(
            "\n  {:<30} {:>8} {:>6} {:>8}  NOTE",
            "MODEL", "SIZE", "RUNS", "SCORE"
        );
        for c in &choice.ranking {
            let mut note = Vec::new();
            if c.loaded {
                note.push("loaded".to_string());
            }
            if let Some(x) = &c.excluded {
                note.push(format!("left out: {x}"));
            }
            println!(
                "  {:<30} {:>8} {:>6} {:>7.0}%  {}",
                truncate(&c.model, 30),
                c.size_mb
                    .map(|m| format!("{:.1} GB", m as f64 / 1024.0))
                    .unwrap_or_else(|| "-".into()),
                c.runs,
                c.value * 100.0,
                note.join(", ")
            );
        }
    }
    Ok(())
}

pub fn bakeoff(
    store: &Store,
    cfg: &ForgeConfig,
    kind: &str,
    models: &[String],
    count: usize,
) -> Result<()> {
    let models: Vec<&String> = models.iter().filter(|m| !m.trim().is_empty()).collect();
    if models.len() < 2 {
        bail!("name at least two models to compare, e.g. --models qwen3:30b,devstral");
    }
    let past: Vec<_> = store
        .list_tasks(None)?
        .into_iter()
        .filter(|t| t.status == TaskStatus::Done)
        .filter(|t| {
            t.batch
                .as_deref()
                .map(|b| !b.starts_with("bakeoff-"))
                .unwrap_or(true)
        })
        .filter(|t| t.role.as_deref() == Some(kind) || (t.role.is_none() && t.kind == kind))
        .filter(|t| {
            !cfg.find(t.backend.as_deref().unwrap_or(""))
                .map(|b| b.kind == forge_core::backend::BackendKind::Human)
                .unwrap_or(false)
        })
        .take(count)
        .collect();
    if past.is_empty() {
        bail!("there are no finished '{kind}' tasks to use yet. Finish a few tasks of that kind first.");
    }
    let mut suffix = [0u8; 3];
    getrandom_fill(&mut suffix);
    let batch = format!(
        "bakeoff-{kind}-{}",
        suffix
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    let mut made = 0;
    for t in &past {
        for m in &models {
            store.add_task(&NewTask {
                project: t.project.clone(),
                title: format!("[bake-off] {}", t.title),
                spec: t.spec.clone(),
                kind: Some(t.kind.clone()),
                model: Some(m.to_string()),
                backend: t.backend.clone(),
                profile: t.profile.clone(),
                reviewer: t.reviewer.clone().filter(|r| r != *m),
                role: t.role.clone(),
                batch: Some(batch.clone()),
                queued: true,
                ..Default::default()
            })?;
            made += 1;
        }
    }
    println!(
        "Queued {made} tasks: {} past '{kind}' task(s) on each of {}.",
        past.len(),
        models
            .iter()
            .map(|m| m.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!("The background service runs them; results go into `forge scores --kind {kind}`.");
    println!("Follow them with `forge playbook show {batch}`.");
    Ok(())
}

fn getrandom_fill(buf: &mut [u8]) {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for (i, b) in buf.iter_mut().enumerate() {
        *b = (t >> (i * 8)) as u8 ^ (std::process::id() >> (i % 4)) as u8;
    }
}

/// Record the backend's models in the registry and show what it knows.
pub async fn sync_models(store: &mut Store, backend: &Backend) -> Result<()> {
    let Ok(installed) = backend.list_models().await else {
        return Ok(());
    };
    forge_core::router::sync_registry(store, backend, &installed).await;
    let known = store.list_models(Some(backend.name()))?;
    let with_caps: Vec<_> = known
        .iter()
        .filter(|m| installed.iter().any(|i| i.name == m.name) && !m.capabilities.is_empty())
        .collect();
    if !with_caps.is_empty() {
        println!();
        for m in with_caps {
            println!(
                "{:<34} {}{}",
                m.name,
                m.capabilities.join(", "),
                m.context_length
                    .map(|c| format!("; context {}K", c / 1024))
                    .unwrap_or_default()
            );
        }
    }
    Ok(())
}

pub fn walkthrough(store: &Store, task: i64, run: Option<i64>, open: bool) -> Result<()> {
    let run = match run {
        Some(r) => r,
        None => store
            .list_runs(Some(task))?
            .first()
            .map(|r| r.id)
            .with_context(|| format!("task {task} has not run yet"))?,
    };
    let data = forge_core::config::data_dir()?;
    let path = forge_core::walkthrough::path_for(&data, task, run);
    if !path.exists() {
        let outcome = store
            .get_task(task)?
            .map(|t| t.status.as_str().to_string())
            .unwrap_or_default();
        forge_core::walkthrough::write(store, &data, run, &outcome)?;
    }
    if open {
        open_file(&path)?;
        println!("Opened {}", path.display());
    } else {
        print!("{}", std::fs::read_to_string(&path)?);
        println!("\n({})", path.display());
    }
    Ok(())
}

/// Open a file with the program Windows (or macOS, or Linux) uses for it.
pub fn open_file(path: &std::path::Path) -> Result<()> {
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]).arg(path);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg(path);
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(path);
        c
    };
    cmd.spawn().context("opening the file")?;
    Ok(())
}

pub async fn image(
    cfg: &ForgeConfig,
    prompt: Option<String>,
    mut req: forge_core::images::ImageRequest,
    out: Option<String>,
    list: bool,
) -> Result<()> {
    let data = forge_core::config::data_dir()?;
    let comfy = forge_core::images::Comfy::new(&cfg.images, &data)?;
    if list {
        println!(
            "Templates: {}",
            forge_core::images::template_names(comfy.templates_dir()).join(", ")
        );
        println!(
            "Add your own: export a workflow from ComfyUI in API format, put {{{{prompt}}}}, {{{{seed}}}} etc. where values go, and save it in {}",
            comfy.templates_dir().display()
        );
        return Ok(());
    }
    req.prompt = prompt
        .context("say what the picture should show, e.g. forge image \"a forge at night\"")?;
    if cfg.images.free_gpu && cfg.images.is_local() {
        for b in cfg
            .backends
            .iter()
            .filter(|b| b.kind == forge_core::backend::BackendKind::Ollama && b.is_local())
        {
            if let Ok(n) = Backend::connect(b)?.unload_all().await {
                if n > 0 {
                    println!("Unloaded {n} model(s) from {} to free the GPU.", b.name);
                }
            }
        }
    }
    let dir = out
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| data.join("images"));
    println!("Asking ComfyUI at {}...", cfg.images.url);
    for m in comfy.generate(&req, &dir).await? {
        println!("  {} (seed {})", m.file, m.seed);
    }
    Ok(())
}

/// `forge grade`: answer scores from a review model.
pub async fn grade(
    store: &Store,
    db: &std::path::Path,
    cfg: &ForgeConfig,
    cmd: crate::GradeCommand,
) -> Result<()> {
    use forge_core::grading;
    match cmd {
        crate::GradeCommand::Task { id, model, on } => {
            let run = store
                .list_runs(Some(id))?
                .into_iter()
                .filter(|r| !r.output.trim().is_empty())
                .max_by_key(|r| r.id)
                .ok_or_else(|| anyhow::anyhow!("task {id} has no answer to score yet"))?;
            let secrets = forge_core::secrets::Secrets::new(cfg.secrets.clone());
            let backend = on.or_else(|| cfg.pick(None).ok().map(|b| b.name.clone()));
            let wanted = model
                .as_deref()
                .map(|m| (backend.as_deref().unwrap_or(""), m));
            let g = grading::score_run(db, cfg, &secrets, run.id, wanted).await?;
            println!(
                "{}/10 from {}{}",
                g.score
                    .map(|s| format!("{s:.1}"))
                    .unwrap_or_else(|| "-".into()),
                g.judge,
                g.usd.map(|u| format!(" (${u:.4})")).unwrap_or_default()
            );
            for p in &g.parts {
                println!("  {:<24} {:>4.1}", p.name, p.score);
            }
            if !g.reason.is_empty() {
                println!("\n{}", g.reason);
            }
            Ok(())
        }
        crate::GradeCommand::Compare { days, kind } => {
            let since = chrono::Utc::now() - chrono::Duration::days(days.max(1));
            let q = grading::quality(store, cfg, since, kind.as_deref())?;
            if q.models.is_empty() {
                println!(
                    "No scored answers in the last {days} days. {}",
                    if q.settings.on() {
                        "Trials, bake-offs and A/B tests are scored as they finish; `forge grade past` scores older answers."
                    } else {
                        "Choose a review model first: `forge grade use <model> --on <backend>`."
                    }
                );
                return Ok(());
            }
            println!(
                "  {:<30} {:<12} {:>6} {:>5} {:>8} {:>12}",
                "MODEL",
                "BACKEND",
                "SCORE",
                "N",
                "SEC/ANS",
                format!("{}/ANS", q.currency)
            );
            for m in &q.models {
                println!(
                    "  {:<30} {:<12} {:>6.1} {:>5} {:>8} {:>12} {}",
                    truncate(&m.model, 30),
                    truncate(m.backend.as_deref().unwrap_or("-"), 12),
                    m.avg_score,
                    m.scored,
                    m.seconds
                        .map(|s| format!("{s:.0}"))
                        .unwrap_or_else(|| "-".into()),
                    m.cost
                        .map(|c| format!("{c:.4}"))
                        .unwrap_or_else(|| "-".into()),
                    m.badges.join(", ")
                );
            }
            for t in q.tests.iter().filter(|t| t.scored > 0) {
                let before = t
                    .before
                    .map(|b| {
                        format!(
                            " (first runs {b:.1}; better {}, same {}, worse {})",
                            t.better, t.same, t.worse
                        )
                    })
                    .unwrap_or_default();
                println!(
                    "\n{}: {} scored {:.1}/10 over {} answers{before}",
                    t.batch,
                    t.models.join(", "),
                    t.avg_score.unwrap_or(0.0),
                    t.scored
                );
            }
            if q.waiting > 0 {
                println!("\n{} answers are waiting to be scored.", q.waiting);
            }
            Ok(())
        }
        crate::GradeCommand::Past { days, limit } => {
            if !grading::load(store)?.on() {
                bail!("choose a review model first: `forge grade use <model> --on <backend>`");
            }
            let n = grading::queue_past(store, days, limit)?;
            println!("Queued {n} answers. The background service scores them a few at a time.");
            Ok(())
        }
        crate::GradeCommand::Use {
            model,
            on,
            second,
            second_on,
        } => {
            let mut s = grading::load(store)?;
            s.model = Some(model);
            s.backend = on;
            s.second_model = second;
            s.second_backend = second_on;
            let s = grading::save(store, cfg, &s)?;
            println!(
                "Answers are now scored by {}{}.",
                s.model.as_deref().unwrap_or("-"),
                s.second_model
                    .as_deref()
                    .map(|m| format!(", or {m} for its own answers"))
                    .unwrap_or_default()
            );
            Ok(())
        }
    }
}
