//! Commands added in Phase 1: the conversation, approvals, the background
//! service, schedules, profiles and secrets.

use std::io::Write;
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use forge_core::backend::ForgeConfig;
use forge_core::config;
use forge_core::permissions::{builtin_profiles, lint, Mode};
use forge_core::runner::{Answer, Env, RunHooks};
use forge_core::secrets::{reference_name, Secrets};
use forge_core::store::{ApprovalStatus, Store, TaskStatus, TaskTemplate};
use serde_json::{json, Value};

use crate::{truncate, DeviceCommand, DocsCommand, RulesCommand, ScheduleCommand, SecretsCommand};

/// Settings and services for a run started from the terminal.
pub fn env(cfg: &ForgeConfig) -> Result<Env> {
    Ok(Env {
        config: cfg.clone(),
        secrets: Arc::new(Secrets::new(cfg.secrets.clone())),
        data_dir: config::data_dir()?,
    })
}

/// Shows the run as it happens and asks approvals in the terminal.
pub struct TerminalHooks {
    at_line_start: bool,
}

impl TerminalHooks {
    pub fn new() -> Self {
        Self {
            at_line_start: true,
        }
    }

    fn line(&mut self, text: &str) {
        if !self.at_line_start {
            eprintln!();
        }
        eprintln!("{text}");
        self.at_line_start = true;
    }
}

impl RunHooks for TerminalHooks {
    fn token(&mut self, text: &str) {
        let mut out = std::io::stdout();
        let _ = out.write_all(text.as_bytes());
        let _ = out.flush();
        self.at_line_start = text.ends_with('\n');
    }

    fn event(&mut self, kind: &str, data: &Value) {
        match kind {
            "tool-call" => {
                let args = data["arguments"].to_string();
                self.line(&format!(
                    "  → {} {}",
                    data["name"].as_str().unwrap_or(""),
                    truncate(&args, 100)
                ));
            }
            "decision" => {
                let d = data["decision"].as_str().unwrap_or("");
                if d.starts_with("Deny") {
                    self.line(&format!("  ✗ refused: {}", truncate(d, 140)));
                }
            }
            "tool-result" => {
                let first = data["result"]
                    .as_str()
                    .unwrap_or("")
                    .lines()
                    .next()
                    .unwrap_or("")
                    .to_string();
                self.line(&format!("    {}", truncate(&first, 100)));
            }
            "check" => self.line(&format!(
                "  ✓ running check `{}`",
                data["command"].as_str().unwrap_or("")
            )),
            "review" => self.line(&format!(
                "  ✓ review by {}",
                data["reviewer"].as_str().unwrap_or("")
            )),
            "question" => self.line(&format!("  ? {}", data["question"].as_str().unwrap_or(""))),
            _ => {}
        }
    }

    fn approve(
        &mut self,
        id: i64,
        action: &str,
        reason: &str,
        details: &forge_core::explain::Details,
    ) -> impl std::future::Future<Output = Answer> + Send {
        self.line(&format!("\n  Approval #{id}: {action}"));
        for l in details.lines().lines() {
            self.line(&format!("  {l}"));
        }
        self.line(&format!("  Asking because {reason}"));
        async move {
            let answer = tokio::task::spawn_blocking(|| {
                eprint!("  Allow? [y]es / [n]o / [l]ater: ");
                let _ = std::io::stderr().flush();
                let mut line = String::new();
                std::io::stdin().read_line(&mut line).ok();
                line.trim().to_ascii_lowercase()
            })
            .await
            .unwrap_or_default();
            match answer.as_str() {
                "y" | "yes" => Answer::Allow {
                    by: "terminal".into(),
                },
                "l" | "later" | "" => Answer::Later,
                _ => {
                    eprint!("  Anything to tell the model? (Enter to skip): ");
                    let _ = std::io::stderr().flush();
                    let note = tokio::task::spawn_blocking(|| {
                        let mut line = String::new();
                        std::io::stdin().read_line(&mut line).ok();
                        line.trim().to_string()
                    })
                    .await
                    .unwrap_or_default();
                    Answer::Deny {
                        by: "terminal".into(),
                        note: Some(note).filter(|n| !n.is_empty()),
                    }
                }
            }
        }
    }
}

fn daemon_base(cfg: &ForgeConfig) -> String {
    format!("http://{}", cfg.daemon.listen)
}

/// Call the background service's API with this PC's token.
pub async fn api(
    cfg: &ForgeConfig,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> Result<Value> {
    let token = forge_daemon::read_local_token(&config::data_dir()?)
        .context("the background service has not been started on this PC; run `forge serve`")?;
    let mut req = reqwest::Client::new()
        .request(method, format!("{}{path}", daemon_base(cfg)))
        .bearer_auth(token)
        .timeout(std::time::Duration::from_secs(30));
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req
        .send()
        .await
        .context("the background service is not running; start it with `forge serve`")?;
    let status = resp.status();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        bail!("{}", v["error"].as_str().unwrap_or(status.as_str()));
    }
    Ok(v)
}

async fn daemon_running(cfg: &ForgeConfig) -> bool {
    reqwest::Client::new()
        .get(format!("{}/api/health", daemon_base(cfg)))
        .timeout(std::time::Duration::from_secs(2))
        .send()
        .await
        .is_ok()
}

pub async fn serve_hint(cfg: &ForgeConfig) -> &'static str {
    if daemon_running(cfg).await {
        ""
    } else {
        " The background service is not running; start it with `forge serve`."
    }
}

/// The queue part of `forge status`.
pub async fn daemon_summary(cfg: &ForgeConfig) {
    println!();
    let Ok(s) = api(cfg, reqwest::Method::GET, "/api/status", None).await else {
        println!("Background service: not running (start it with `forge serve`).");
        return;
    };
    let running = s["running"].as_array().cloned().unwrap_or_default();
    let waiting = s["waiting"].as_array().map(|v| v.len()).unwrap_or(0);
    let approvals = s["pending_approvals"]
        .as_array()
        .map(|v| v.len())
        .unwrap_or(0);
    println!(
        "Background service: {} running, {} queued, {} waiting for you, {} approval(s) pending",
        running.len(),
        s["queued"],
        waiting,
        approvals
    );
    for r in running {
        println!(
            "  task {:>4}  {:<28} on {} / {}",
            r["task_id"],
            truncate(r["title"].as_str().unwrap_or(""), 28),
            r["backend"].as_str().unwrap_or(""),
            r["model"].as_str().unwrap_or("")
        );
    }
    for m in s["missed_schedules"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        println!(
            "  caught up: schedule '{}' missed {} run(s); see task {}",
            m["schedule"].as_str().unwrap_or(""),
            m["missed"],
            m["caught_up_as_task"]
        );
    }
    for a in s["agents"].as_array().cloned().unwrap_or_default() {
        let name = a["backend"].as_str().unwrap_or("");
        if let Some(e) = a["error"].as_str() {
            println!("  {name}: agent not reachable ({e})");
            continue;
        }
        for g in a["report"]["gpus"].as_array().cloned().unwrap_or_default() {
            println!(
                "  {name}: {} {} / {} MB VRAM used",
                g["name"].as_str().unwrap_or("GPU"),
                g["vram_used_mb"],
                g["vram_total_mb"]
            );
        }
    }
    if let Some(v) = s["update_available"]["version"].as_str() {
        println!("Forge {v} is available. Run `forge update` to install it.");
    }
}

/// A full path for something on this PC, which must exist.
pub fn local_path(raw: &str) -> Result<String> {
    let p = forge_core::permissions::resolve(std::path::Path::new("."), std::path::Path::new(raw));
    if !p.exists() {
        bail!("{raw} was not found");
    }
    Ok(p.to_string_lossy().into_owned())
}

/// Share a file, folder or link with a task.
pub fn attach(store: &Store, task: i64, what: &str) -> Result<()> {
    let w = what.trim();
    let body = if w.starts_with("http://") || w.starts_with("https://") {
        w.to_string()
    } else {
        local_path(w)?
    };
    store.add_note(task, "you", "attachment", &body)?;
    Ok(())
}

pub fn say(store: &Store, task: i64, kind: &str, text: &str) -> Result<()> {
    store.add_note(task, "you", kind, text)?;
    let t = store.get_task(task)?.expect("note was added");
    if t.status == TaskStatus::Waiting {
        store.set_task_status(task, TaskStatus::Queued)?;
        println!(
            "Added to task {task}. It was waiting, so it is queued again: `forge serve` picks it up, or run it here with `forge run {task}`."
        );
    } else {
        println!("Added to task {task}.");
    }
    Ok(())
}

pub fn task_list(store: &Store, project: Option<&str>, status: Option<&str>) -> Result<()> {
    let tasks = match status {
        Some(s) => store.tasks_with_status(s.parse()?)?,
        None => store.list_tasks(project)?,
    };
    if tasks.is_empty() {
        println!("No tasks. Add one with: forge task add \"Title\" --spec \"what to do\"");
        return Ok(());
    }
    println!(
        "{:>5}  {:<12} {:<14} {:<10} {:<20} TITLE",
        "ID", "STATUS", "PROJECT", "PROFILE", "MODEL"
    );
    for t in tasks {
        println!(
            "{:>5}  {:<12} {:<14} {:<10} {:<20} {}",
            t.id,
            t.status.as_str(),
            truncate(&t.project, 14),
            truncate(t.profile.as_deref().unwrap_or("-"), 10),
            truncate(t.model.as_deref().unwrap_or("-"), 20),
            t.title
        );
    }
    Ok(())
}

pub fn task_show(store: &Store, id: i64) -> Result<()> {
    let t = store
        .get_task(id)?
        .with_context(|| format!("no task with id {id}"))?;
    println!("Task {}: {}", t.id, t.title);
    println!(
        "  project {}   status {}   kind {}",
        t.project, t.status, t.kind
    );
    let mut pins = Vec::new();
    if let Some(m) = &t.model {
        pins.push(format!("model {m}"));
    }
    if let Some(b) = &t.backend {
        pins.push(format!("on {b}"));
    }
    if let Some(p) = &t.profile {
        pins.push(format!("profile {p}"));
    }
    if let Some(r) = &t.reviewer {
        pins.push(format!("reviewed by {r}"));
    }
    if t.handbacks > 0 {
        pins.push(format!("handed back {}x", t.handbacks));
    }
    if !pins.is_empty() {
        println!("  {}", pins.join("   "));
    }
    if let Some(w) = &t.workspace {
        println!(
            "  workspace {w}{}",
            t.branch
                .as_deref()
                .map(|b| format!("  (branch {b})"))
                .unwrap_or_default()
        );
    }
    if !t.spec.is_empty() {
        println!("\n{}\n", t.spec);
    }
    let notes = store.list_notes(id)?;
    if !notes.is_empty() {
        println!("Conversation:");
        for n in notes {
            println!(
                "  {} {:<10} {:<11} {}",
                n.at.with_timezone(&chrono::Local).format("%d %b %H:%M"),
                truncate(&n.author, 10),
                n.kind,
                n.body.trim()
            );
        }
        println!();
    }
    let runs = store.list_runs(Some(id))?;
    if runs.is_empty() {
        println!("No runs yet. Run it with: forge run {id} --model <model>");
    }
    for r in runs {
        println!(
            "Run {} (try {}) {} on {} via {}{}",
            r.id,
            r.attempt,
            r.status.as_str(),
            r.model,
            r.backend.as_deref().unwrap_or("-"),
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

pub fn project_list(store: &Store) -> Result<()> {
    let projects = store.list_projects()?;
    if projects.is_empty() {
        println!("No projects yet. Tasks create them; set a folder with `forge project set <name> --root <folder>`.");
    }
    for p in projects {
        println!(
            "{:<16} {:<7} folder {}   check {}",
            p.name,
            forge_core::queue::priority_name(p.priority),
            p.root.as_deref().unwrap_or("-"),
            p.check_cmd.as_deref().unwrap_or("-")
        );
    }
    Ok(())
}

/// List a project's task branches; with `clean`, delete the merged ones
/// (and with `all`, unmerged ones too) whose task is finished.
pub async fn project_branches(store: &Store, name: &str, clean: bool, all: bool) -> Result<()> {
    let p = store
        .get_project(name)?
        .with_context(|| format!("there is no project {name}"))?;
    let root = p
        .root
        .map(std::path::PathBuf::from)
        .with_context(|| format!("{name} has no folder"))?;
    let branches = forge_core::workspace::task_branches(&root).await?;
    if branches.is_empty() {
        println!("No task branches in {name}.");
        return Ok(());
    }
    let finished = |id: Option<i64>| {
        id.and_then(|id| store.get_task(id).ok().flatten())
            .is_none_or(|t| {
                matches!(
                    t.status,
                    TaskStatus::Done
                        | TaskStatus::Failed
                        | TaskStatus::Cancelled
                        | TaskStatus::NeedsReview
                        | TaskStatus::Ready
                )
            })
    };
    let mut deleted = 0;
    for b in &branches {
        let state = if b.merged {
            "merged".to_string()
        } else {
            format!("{} not merged", b.ahead)
        };
        let gone = clean && (b.merged || all) && finished(b.task_id);
        if gone {
            forge_core::workspace::delete_task_branch(&root, &b.name).await?;
            deleted += 1;
        }
        println!(
            "{:<24} {:<14} {}{}",
            b.name,
            state,
            b.task_id
                .and_then(|id| store.get_task(id).ok().flatten())
                .map(|t| format!("task {}: {}", t.id, truncate(&t.title, 50)))
                .unwrap_or_else(|| "no task".into()),
            if gone { "  (deleted)" } else { "" }
        );
    }
    if clean {
        println!("Deleted {deleted} branch(es).");
    } else {
        let merged = branches.iter().filter(|b| b.merged).count();
        if merged > 0 {
            println!("{merged} merged; delete them with `forge project branches {name} --clean`.");
        }
    }
    Ok(())
}

/// Print a run's event log.
pub fn events(store: &Store, run: i64, full: bool) -> Result<()> {
    let events = store.list_events(run)?;
    if events.is_empty() {
        bail!("run {run} has no events (runs before Forge 0.2 were not logged)");
    }
    let width = if full { usize::MAX } else { 110 };
    for e in events {
        let t = e.at.with_timezone(&chrono::Local).format("%H:%M:%S");
        let line = match e.kind.as_str() {
            "message" => {
                let role = e.data["role"].as_str().unwrap_or("");
                let mut text = e.data["content"].as_str().unwrap_or("").replace('\n', " ");
                if let Some(calls) = e.data["tool_calls"].as_array() {
                    for c in calls {
                        text.push_str(&format!(
                            " [calls {} {}]",
                            c["name"].as_str().unwrap_or(""),
                            c["arguments"]
                        ));
                    }
                }
                format!("{role:<9} {text}")
            }
            "decision" => format!(
                "decision  {} {} {}",
                e.data["decision"].as_str().unwrap_or(""),
                e.data["action"].as_str().unwrap_or(""),
                e.data["reason"].as_str().unwrap_or("")
            ),
            other => format!("{other:<9} {}", e.data),
        };
        println!("{:>4}  {t}  {}", e.seq, truncate(&line, width));
    }
    println!("\nRewind and retry from any step: forge fork {run} --at <number> --say \"what to do instead\"");
    Ok(())
}

pub fn approvals(store: &Store, all: bool) -> Result<()> {
    let list = store.list_approvals(if all {
        None
    } else {
        Some(ApprovalStatus::Pending)
    })?;
    if list.is_empty() {
        println!("Nothing waiting for approval.");
        return Ok(());
    }
    for a in list {
        println!(
            "#{:<4} task {:<4} {:<8} {}{}",
            a.id,
            a.task_id,
            a.status.as_str(),
            a.action,
            a.decided_by
                .as_ref()
                .map(|b| format!("   (by {b})"))
                .unwrap_or_default()
        );
        if let Some(d) = &a.details {
            for l in d.lines().lines() {
                println!("       {l}");
            }
        }
        println!("       asking because {}", a.reason);
    }
    println!("\nAnswer with `forge approve <#>` or `forge deny <#> --note \"why\"`.");
    Ok(())
}

/// Approve or refuse. Goes through the background service when it is
/// running, so a waiting run carries on at once.
pub async fn decide(cfg: &ForgeConfig, id: i64, allow: bool, note: Option<String>) -> Result<()> {
    if daemon_running(cfg).await {
        api(
            cfg,
            reqwest::Method::POST,
            &format!("/api/approvals/{id}"),
            Some(serde_json::json!({"allow": allow, "note": note})),
        )
        .await?;
    } else {
        let store = Store::open(&config::db_path()?)?;
        let a = store.decide_approval(id, allow, "terminal", note.as_deref())?;
        if store.get_task(a.task_id)?.map(|t| t.status) == Some(TaskStatus::Waiting) {
            store.set_task_status(a.task_id, TaskStatus::Queued)?;
        }
        println!("Recorded. Carry on with `forge run {}`.", a.task_id);
    }
    println!(
        "{} approval #{id}.",
        if allow { "Allowed" } else { "Refused" }
    );
    Ok(())
}

pub async fn devices(cfg: &ForgeConfig, cmd: DeviceCommand) -> Result<()> {
    match cmd {
        DeviceCommand::List => {
            let v = api(cfg, reqwest::Method::GET, "/api/devices", None).await?;
            for d in v.as_array().cloned().unwrap_or_default() {
                println!(
                    "{:<16} {:<7} {}{}",
                    d["name"].as_str().unwrap_or(""),
                    d["role"].as_str().unwrap_or(""),
                    d["last_seen_at"]
                        .as_str()
                        .map(|s| format!("last seen {s}"))
                        .unwrap_or_else(|| "never used".into()),
                    if d["revoked"] == true {
                        "   revoked"
                    } else {
                        ""
                    }
                );
            }
        }
        DeviceCommand::Pair { name } => {
            let v = api(
                cfg,
                reqwest::Method::POST,
                "/api/devices",
                Some(serde_json::json!({"name": name})),
            )
            .await?;
            println!(
                "Paired '{}'. Its token (shown once, keep it in Bitwarden):\n\n  {}\n",
                name,
                v["token"].as_str().unwrap_or("")
            );
            println!("To reach Forge from that device over Tailscale, run on this PC:\n  tailscale serve --bg {}", cfg.daemon.listen.rsplit(':').next().unwrap_or("7171"));
            println!("Then call https://<this-pc>.<your-tailnet>.ts.net/api/... with the header\n  Authorization: Bearer <token>");
        }
        DeviceCommand::MetricsKey { name } => {
            let v = api(
                cfg,
                reqwest::Method::POST,
                "/api/memory/keys",
                Some(serde_json::json!({"name": name, "access": "metrics"})),
            )
            .await?;
            println!(
                "Metrics key '{name}', shown once. It opens /metrics and nothing else:\n\n  {}\n\nSave it to a file and give Prometheus that file as credentials_file. Remove it with `forge memory keys remove {name}`.",
                v["key"].as_str().unwrap_or("")
            );
        }
        DeviceCommand::Revoke { name } => {
            api(
                cfg,
                reqwest::Method::DELETE,
                &format!("/api/devices/{name}"),
                None,
            )
            .await?;
            println!("Revoked '{name}'.");
        }
    }
    Ok(())
}

pub fn schedule(store: &Store, cfg: &ForgeConfig, cmd: ScheduleCommand) -> Result<()> {
    match cmd {
        ScheduleCommand::Add {
            name,
            cron,
            title,
            spec,
            project,
            profile,
            model,
            on,
        } => {
            if let Some(p) = &profile {
                forge_core::permissions::find_profile(&cfg.profiles, p)?;
            }
            if let Some(b) = &on {
                cfg.pick(Some(b))?;
            }
            let tpl = TaskTemplate {
                project,
                title,
                spec,
                kind: None,
                model,
                backend: on,
                profile,
                ..Default::default()
            };
            let cron = forge_core::schedule::from_words(&cron)?;
            store.add_schedule(&name, &cron, &tpl)?;
            let next = forge_core::schedule::next_after(
                &forge_core::schedule::parse_cron(&cron)?,
                chrono::Utc::now(),
            );
            println!(
                "Added schedule '{name}', {}. Next run: {}. The background service (`forge serve`) creates the tasks.",
                forge_core::schedule::describe(&cron),
                next.map(|n| n.with_timezone(&chrono::Local).format("%a %d %b %H:%M").to_string()).unwrap_or_else(|| "never".into())
            );
        }
        ScheduleCommand::List => {
            let list = store.list_schedules()?;
            if list.is_empty() {
                println!("No schedules. Add one with: forge schedule add nightly --cron \"0 2 * * *\" --title \"...\"");
            }
            for s in list {
                let next = s.next_run(chrono::Utc::now());
                println!(
                    "{:<16} {:<14} {:<7} next {:<16} {}",
                    s.name,
                    if s.cron.is_empty() {
                        s.plan.kind.as_str()
                    } else {
                        s.cron.as_str()
                    },
                    if s.enabled { "on" } else { "paused" },
                    next.map(|n| n
                        .with_timezone(&chrono::Local)
                        .format("%a %d %b %H:%M")
                        .to_string())
                        .unwrap_or_default(),
                    s.template.title
                );
            }
        }
        ScheduleCommand::Pause { name } => {
            store.set_schedule_enabled(&name, false)?;
            println!("Paused '{name}'.");
        }
        ScheduleCommand::Resume { name } => {
            store.set_schedule_enabled(&name, true)?;
            println!("Resumed '{name}'. Runs missed while paused are not caught up.");
            let s = store
                .list_schedules()?
                .into_iter()
                .find(|s| s.name == name)
                .expect("exists");
            store.set_schedule_fired(s.id, chrono::Utc::now())?;
        }
        ScheduleCommand::Remove { name } => {
            store.delete_schedule(&name)?;
            println!("Removed '{name}'.");
        }
    }
    Ok(())
}

fn mode_mark(m: Mode) -> &'static str {
    match m {
        Mode::Off => "·",
        Mode::Ask => "ask",
        Mode::Allow => "yes",
    }
}

pub fn profiles(cfg: &ForgeConfig) -> Result<()> {
    let mut all = builtin_profiles();
    for p in &cfg.profiles {
        all.retain(|b| b.name != p.name);
        all.push(p.clone());
    }
    let default = cfg.default_profile.as_deref().unwrap_or("chat");
    println!(
        "{:<11} {:>5} {:>5} {:>5} {:>5} {:>6} {:>6} {:>5}  {:<14} DESCRIPTION",
        "PROFILE", "READ", "WRITE", "SHELL", "GIT", "SEARCH", "FETCH", "ACT", "GIT FREEDOM"
    );
    let mut problems = 0;
    for p in &all {
        println!(
            "{:<11} {:>5} {:>5} {:>5} {:>5} {:>6} {:>6} {:>5}  {:<14} {}{}",
            p.name,
            mode_mark(p.read_files),
            mode_mark(p.write_files),
            mode_mark(p.shell),
            mode_mark(p.git),
            mode_mark(p.web_search),
            mode_mark(p.web_fetch),
            mode_mark(p.act),
            p.git_freedom.as_str(),
            p.description,
            if p.name == default { "  [default]" } else { "" }
        );
        for w in lint(p) {
            problems += 1;
            println!(
                "    {} {}",
                if w.blocking { "BLOCKED:" } else { "warning:" },
                w.message
            );
        }
    }
    println!(
        "\nWhatever the profile: paths stay in the task's workspace, destructive commands ask,"
    );
    println!("and once a task reads the web its outward actions ask too.");
    if problems == 0 {
        println!("No problems found.");
    }
    Ok(())
}

/// Every secret name forge.toml refers to.
fn referenced_secrets(cfg: &ForgeConfig) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut add = |name: &str, used_by: String| {
        if let Some(e) = out.iter_mut().find(|(n, _)| n == name) {
            e.1.push_str(&format!(", {used_by}"));
        } else {
            out.push((name.to_string(), used_by));
        }
    };
    if let Some(n) = reference_name(&cfg.search.api_key) {
        add(n, "web search".into());
    }
    for b in &cfg.backends {
        if let Some(n) = b.api_key.as_deref().and_then(reference_name) {
            add(n, format!("backend {}", b.name));
        }
    }
    if let Some(n) = cfg.memory.sync_key.as_deref().and_then(reference_name) {
        add(n, "memory sync".into());
    }
    let mut profiles = builtin_profiles();
    profiles.extend(cfg.profiles.iter().cloned());
    for p in profiles {
        for s in &p.secrets {
            add(s, format!("profile {}", p.name));
        }
    }
    out
}

pub fn secrets(cfg: &ForgeConfig, cmd: SecretsCommand) -> Result<()> {
    let store = Secrets::new(cfg.secrets.clone());
    match cmd {
        SecretsCommand::List => {
            let names = referenced_secrets(cfg);
            println!(
                "Secrets are looked up in: environment (FORGE_SECRET_<NAME>), Windows Credential Manager, {}{}.",
                if cfg.secrets.bitwarden { format!("Bitwarden folder '{}'", cfg.secrets.bitwarden_folder) } else { "(Bitwarden off)".into() },
                if cfg.secrets.secrets_manager { ", Bitwarden Secrets Manager" } else { "" }
            );
            if cfg.secrets.bitwarden && std::env::var("BW_SESSION").is_err() {
                println!("Bitwarden is locked for this terminal: run `bw unlock` and set BW_SESSION as it shows.");
            }
            println!();
            for (name, used_by) in names {
                let found = match store.get(&name) {
                    Ok((_, src)) => format!("found ({})", src.label()),
                    Err(_) => "not found".into(),
                };
                println!("{name:<16} {found:<38} used by {used_by}");
            }
        }
        SecretsCommand::Test { name } => {
            let (value, src) = store.get(&name)?;
            println!(
                "'{name}' found in {} ({} characters). The value is not shown.",
                src.label(),
                value.chars().count()
            );
        }
        SecretsCommand::Set { name } => {
            if !cfg!(windows) {
                bail!(
                    "on this system, set the environment variable FORGE_SECRET_{} or add '{name}' to Bitwarden",
                    name.to_uppercase().replace(['-', '.'], "_")
                );
            }
            eprint!("Paste the value for '{name}' and press Enter (it is not shown again): ");
            let mut value = String::new();
            std::io::stdin().read_line(&mut value)?;
            Secrets::save_on_this_pc(&name, value.trim())?;
            println!("Saved '{name}' in Windows Credential Manager on this PC.");
        }
        SecretsCommand::Forget => {
            let names: Vec<String> = referenced_secrets(cfg)
                .into_iter()
                .map(|(n, _)| n)
                .collect();
            store.clear_cache(&names);
            println!(
                "Cleared cached values for {} secret(s). Bitwarden will be asked again next time.",
                names.len()
            );
        }
    }
    Ok(())
}

/// `forge notify`: send a notification through the background service, or
/// run a command and send one when it ends, saying how it went and how long
/// it took. The command's exit code is passed on.
/// An outside tool says how it is (see `forge_core::outside`). With
/// `--stdin` it reads a Claude Code hook's JSON and never fails the hook:
/// a hook that errors would show in Claude Code for nothing.
pub async fn outside(
    cfg: &ForgeConfig,
    state: &str,
    tool: &str,
    note: Option<String>,
    folder: Option<String>,
    session: Option<String>,
    stdin: bool,
) -> Result<()> {
    let hook: Value = if stdin {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut std::io::stdin().lock(), &mut text);
        serde_json::from_str(&text).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let body = outside_body(state, tool, note, folder, session, &hook);
    let call = api(cfg, reqwest::Method::POST, "/api/outside", Some(body));
    // A hook runs at every tool step, so it never holds Claude Code up
    // for long when the service is slow to answer.
    let sent = if stdin {
        tokio::time::timeout(std::time::Duration::from_secs(3), call)
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("no answer in 3 seconds")))
    } else {
        call.await
    };
    match sent {
        Ok(_) => Ok(()),
        Err(e) if stdin => {
            eprintln!("Forge didn't get this ({e:#}); carrying on.");
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// What `forge outside` sends: the flags, filled in from a hook's JSON.
fn outside_body(
    state: &str,
    tool: &str,
    note: Option<String>,
    folder: Option<String>,
    session: Option<String>,
    hook: &Value,
) -> Value {
    let from = |k: &str| {
        hook[k]
            .as_str()
            .map(str::to_string)
            .filter(|s| !s.is_empty())
    };
    // Claude Code's Notification hook carries the line it showed you; a
    // prompt you sent says what it is now working on.
    let note = note
        .or_else(|| from("message"))
        .or_else(|| from("prompt").map(|p| p.chars().take(200).collect()))
        .unwrap_or_default();
    let folder = folder.or_else(|| from("cwd")).unwrap_or_else(|| {
        std::env::current_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default()
    });
    let session = session.or_else(|| from("session_id")).unwrap_or_default();
    let mut body =
        json!({"tool": tool, "state": state, "note": note, "folder": folder, "session": session});
    // Claude Code's tool and helper hooks: what the step is, and helpers
    // started or finished.
    match hook["hook_event_name"].as_str().unwrap_or("") {
        "PreToolUse" => {
            let name = hook["tool_name"].as_str().unwrap_or("");
            body["doing"] = json!(tool_step(name, &hook["tool_input"]));
            if matches!(name, "Task" | "Agent") {
                body["helpers"] = json!(1);
            }
        }
        "SubagentStop" => body["helpers"] = json!(-1),
        _ => {}
    }
    body
}

/// A Claude Code tool step in plain words: "Editing main.rs",
/// "Running cargo test", "Started a helper: review the diff".
fn tool_step(name: &str, input: &Value) -> String {
    let s = |k: &str| input[k].as_str().map(str::trim).filter(|v| !v.is_empty());
    let file = || {
        s("file_path")
            .or_else(|| s("notebook_path"))
            .or_else(|| s("path"))
            .map(|p| p.rsplit(['/', '\\']).next().unwrap_or(p).to_string())
    };
    let short = |v: &str| {
        let one = v.split_whitespace().collect::<Vec<_>>().join(" ");
        if one.chars().count() > 60 {
            format!("{}…", one.chars().take(59).collect::<String>())
        } else {
            one
        }
    };
    let with = |verb: &str, what: Option<String>| match what {
        Some(w) => format!("{verb} {w}"),
        None => verb.to_string(),
    };
    match name {
        "Edit" | "MultiEdit" | "NotebookEdit" => with("Editing", file()),
        "Write" => with("Writing", file()),
        "Read" => with("Reading", file()),
        "Bash" | "PowerShell" => with(
            "Running",
            s("description").or_else(|| s("command")).map(short),
        ),
        "Grep" | "Glob" => with("Searching for", s("pattern").map(short)),
        "WebFetch" => with("Reading", s("url").map(short)),
        "WebSearch" => with("Searching the web for", s("query").map(short)),
        "Task" | "Agent" => match s("description").map(short) {
            Some(d) => format!("Started a helper: {d}"),
            None => "Started a helper".into(),
        },
        "TodoWrite" => "Updating its plan".into(),
        "" => String::new(),
        other => {
            // MCP tools read as mcp__server__tool.
            let plain = other.rsplit("__").next().unwrap_or(other).replace('_', " ");
            format!("Using {plain}")
        }
    }
}

pub async fn notify(
    cfg: &ForgeConfig,
    message: Option<String>,
    title: Option<String>,
    done: bool,
    failed: bool,
    command: Vec<String>,
) -> Result<()> {
    let (body, kind, code) = if command.is_empty() {
        let body = message.context("say what to send, like `forge notify \"Backup finished\"`")?;
        let kind = if failed {
            "failed"
        } else if done {
            "done"
        } else {
            "info"
        };
        (body, kind, 0)
    } else {
        let started = std::time::Instant::now();
        let status = std::process::Command::new(&command[0])
            .args(&command[1..])
            .status()
            .with_context(|| format!("could not start `{}`", command[0]))?;
        let took = format_duration(started.elapsed());
        let shown = truncate(&command.join(" "), 80);
        let code = status.code().unwrap_or(1);
        let line = if status.success() {
            format!("`{shown}` finished in {took}.")
        } else {
            format!("`{shown}` failed (exit code {code}) after {took}.")
        };
        let body = match message {
            Some(m) => format!("{m}\n{line}"),
            None => line,
        };
        (body, if status.success() { "done" } else { "failed" }, code)
    };
    let sent = api(
        cfg,
        reqwest::Method::POST,
        "/api/notify/send",
        Some(serde_json::json!({"title": title, "body": body, "kind": kind})),
    )
    .await;
    match sent {
        Ok(_) if command.is_empty() => println!("Sent."),
        Ok(_) => {}
        // The command's result matters more than the notification.
        Err(e) if !command.is_empty() => eprintln!("forge: could not send the notification: {e:#}"),
        Err(e) => return Err(e),
    }
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

fn format_duration(d: std::time::Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, (s % 3600) / 60),
    }
}

/// `forge rules`: list, add or remove the rules tasks follow.
pub fn rules(store: &Store, cmd: RulesCommand) -> Result<()> {
    use forge_core::rules::Rules;
    let mut rules = Rules::load(store)?;
    match cmd {
        RulesCommand::List => {
            if rules.all.is_empty() && rules.projects.is_empty() {
                println!("No rules yet. Add one with `forge rules add \"Show money in NZD\"`.");
            }
            if !rules.all.is_empty() {
                println!("Every project:");
                for r in &rules.all {
                    println!("  - {r}");
                }
            }
            for (p, list) in &rules.projects {
                println!("{p}:");
                for r in list {
                    println!("  - {r}");
                }
            }
        }
        RulesCommand::Add { text, project } => {
            let text = rules.add(project.as_deref(), &text)?;
            rules.save(store)?;
            println!(
                "Added for {}: {text}",
                project.as_deref().unwrap_or("every project")
            );
        }
        RulesCommand::Remove { text, project } => {
            if !rules.remove(project.as_deref(), &text) {
                bail!("no such rule; `forge rules list` shows them");
            }
            rules.save(store)?;
            println!("Removed.");
        }
    }
    Ok(())
}

/// `forge docs`: reference docs that tasks can search.
pub async fn docs(cfg: &ForgeConfig, store: &Store, cmd: DocsCommand) -> Result<()> {
    use forge_core::docs::{Library, Links, PackState, Source, SourceKind, CATALOG};
    let env = env(cfg)?;
    let lib = Library::new(&env.data_dir).with_reader(forge_core::reading::Reader::for_task(
        store,
        cfg,
        &env.secrets,
        &env.data_dir,
        None,
    )?);
    let mut links = Links::load(store)?;
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .user_agent(concat!(
            "Forge/",
            env!("CARGO_PKG_VERSION"),
            " (docs library)"
        ))
        .build()?;
    let build = |slug: String| {
        let lib = lib.clone();
        let http = http.clone();
        async move {
            lib.start_build(&slug)?;
            println!("Building {slug}…");
            let p = lib.build(&slug, &http).await?;
            match p.state {
                PackState::Ready => println!(
                    "Ready: {} document(s), {} section(s){}.",
                    p.documents,
                    p.sections,
                    if p.skipped.is_empty() {
                        String::new()
                    } else {
                        format!("; {} skipped", p.skipped.len())
                    }
                ),
                _ => bail!(
                    "{} could not be built: {}",
                    p.name,
                    p.error.unwrap_or_default()
                ),
            }
            anyhow::Ok(())
        }
    };
    match cmd {
        DocsCommand::List => {
            let packs = lib.list()?;
            if packs.is_empty() {
                println!("No doc packs yet. Add one with `forge docs get python` or `forge docs add \"My notes\" C:\\notes`.");
            }
            for p in &packs {
                let used = links.used_for(&p.slug);
                let mut uses: Vec<String> = Vec::new();
                if used["all"] == true {
                    uses.push("every task".into());
                }
                for k in ["projects", "roles"] {
                    for v in used[k].as_array().into_iter().flatten() {
                        uses.push(format!(
                            "{} {}",
                            &k[..k.len() - 1],
                            v.as_str().unwrap_or("")
                        ));
                    }
                }
                println!(
                    "{:<18} {:<8} {:>5} sections  {}{}",
                    p.slug,
                    format!("{:?}", p.state).to_lowercase(),
                    p.sections,
                    p.name,
                    if p.private() { "  (private)" } else { "" }
                );
                println!(
                    "{:<18} used for: {}",
                    "",
                    if uses.is_empty() {
                        "tasks that pick it".into()
                    } else {
                        uses.join(", ")
                    }
                );
            }
            println!("\nReady-made (forge docs get NAME):");
            for c in CATALOG {
                println!("  {:<16} {}", c.slug, c.name);
            }
        }
        DocsCommand::Add {
            name,
            sources,
            site,
            pages,
            description,
        } => {
            let sources = sources
                .iter()
                .map(|s| {
                    let mut src = Source::guess(s);
                    if matches!(src.kind, SourceKind::Url | SourceKind::Site) {
                        src.kind = if site {
                            SourceKind::Site
                        } else {
                            SourceKind::Url
                        };
                    }
                    src
                })
                .collect();
            let mut p = lib.create(&name, &description, sources)?;
            if let Some(n) = pages {
                p.max_pages = n.clamp(1, 2000);
                lib.save(&p)?;
            }
            println!("Added {} as `{}`.", p.name, p.slug);
            build(p.slug.clone()).await?;
            println!(
                "Use it with `forge docs use {} --project NAME` (or --role, or --all).",
                p.slug
            );
        }
        DocsCommand::Get { slug } => {
            let p = lib.add_from_catalog(&slug)?;
            if let Some(c) = forge_core::docs::catalog_entry(&slug) {
                let used = links.used_for(&p.slug);
                if used["all"] == false
                    && used["projects"] == serde_json::json!([])
                    && used["roles"] == serde_json::json!([])
                    && !c.roles.is_empty()
                {
                    let roles: Vec<String> = c.roles.iter().map(|r| r.to_string()).collect();
                    links.set_for_pack(&p.slug, false, &[], &roles);
                    links.save(store)?;
                    println!("Used for role(s): {}.", roles.join(", "));
                }
            }
            build(p.slug.clone()).await?;
        }
        DocsCommand::Build { slug } => build(slug).await?,
        DocsCommand::Use {
            slug,
            all,
            projects,
            roles,
        } => {
            lib.get(&slug)?;
            links.set_for_pack(&slug, all, &projects, &roles);
            links.save(store)?;
            let mut uses: Vec<String> = Vec::new();
            if all {
                uses.push("every task".into());
            }
            uses.extend(projects.iter().map(|p| format!("project {p}")));
            uses.extend(roles.iter().map(|r| format!("role {r}")));
            println!(
                "{slug} is used for: {}",
                if uses.is_empty() {
                    "tasks that pick it".into()
                } else {
                    uses.join(", ")
                }
            );
        }
        DocsCommand::Search { query, pack } => {
            let slugs: Vec<String> = match pack {
                Some(p) => vec![p],
                None => lib.list()?.into_iter().map(|p| p.slug).collect(),
            };
            let hits = lib.search(&slugs, &query, 8)?;
            if hits.is_empty() {
                println!("Nothing matched.");
            }
            for h in hits {
                println!(
                    "[{}] {}\n  {}\n  {}\n",
                    h.reference(),
                    h.place(),
                    h.location,
                    truncate(&h.text.replace('\n', " "), 200)
                );
            }
        }
        DocsCommand::Remove { slug } => {
            lib.remove(&slug)?;
            links.forget(&slug);
            links.save(store)?;
            println!("Removed {slug}.");
        }
    }
    Ok(())
}

/// `forge mcp`: Forge's tools for Claude Code and other MCP clients.
/// Nothing but MCP messages may go to stdout.
pub async fn mcp(cfg: &ForgeConfig) -> Result<()> {
    let token = forge_daemon::read_local_token(&config::data_dir()?)
        .context("the background service has not been started on this PC; run `forge serve`")?;
    forge_daemon::mcp::serve_stdio(forge_daemon::mcp::Daemon::new(daemon_base(cfg), token)).await
}

/// `forge sessions`: Claude Code and Codex sessions and their cost.
pub fn sessions(store: &Store, cfg: &ForgeConfig, days: i64) -> Result<()> {
    let since = chrono::Utc::now() - chrono::Duration::days(days.clamp(1, 365));
    let costs = forge_core::costs::effective(store, &cfg.costs)?;
    let list = forge_core::sessions::scan(&cfg.sessions, &cfg.cloud, since);
    let looked: Vec<String> = forge_core::sessions::claude_dirs(&cfg.sessions)
        .into_iter()
        .chain(forge_core::sessions::codex_dirs(&cfg.sessions))
        .map(|d| d.display().to_string())
        .collect();
    if list.is_empty() {
        if looked.is_empty() {
            println!("No Claude Code or Codex logs found on this PC. If they run in WSL, add their folders under [sessions] claude_dirs / codex_dirs in forge.toml.");
        } else {
            println!(
                "No sessions in the last {days} days (looked in {}).",
                looked.join(", ")
            );
        }
        return Ok(());
    }
    let money = |usd: f64| format!("{:.2} {}", usd * costs.per_usd + 0.0, costs.currency);
    for s in &list {
        let models: Vec<&str> = s.models.iter().map(|u| u.model.as_str()).collect();
        println!(
            "{}  {:<11} {:>12}  {:>9} tokens  {}  {}",
            s.ended
                .with_timezone(&chrono::Local)
                .format("%a %d %b %H:%M"),
            s.tool,
            money(s.cost_usd) + if s.unpriced { "+" } else { "" },
            s.tokens(),
            truncate(&s.title, 50),
            models.join(", ")
        );
    }
    let total = |tool: &str| {
        list.iter()
            .filter(|s| s.tool == tool)
            .map(|s| s.cost_usd)
            .sum::<f64>()
            + 0.0
    };
    println!(
        "\n{} sessions in the last {days} days. At API prices: Claude Code {}, Codex {}.",
        list.len(),
        money(total("claude-code")),
        money(total("codex"))
    );
    println!("On a subscription you don't pay per token; this is what the same work would cost through the API. \"+\" means a model's price is unknown: add it under [cloud] prices.");
    Ok(())
}

/// `forge undo N`: put a folder without git back as it was before task N.
pub async fn undo(cfg: &ForgeConfig, task: i64) -> Result<()> {
    let snap = api(
        cfg,
        reqwest::Method::GET,
        &format!("/api/tasks/{task}/snapshot"),
        None,
    )
    .await?;
    if snap["exists"] != true {
        bail!(
            "task {task} has no changes kept to undo (only tasks in folders without git keep them)"
        );
    }
    let changes = snap["changes"].as_array().cloned().unwrap_or_default();
    if changes.is_empty() {
        println!("Task {task} changed nothing that is still different.");
        return Ok(());
    }
    for c in &changes {
        println!(
            "  {:<8} {}",
            c["kind"].as_str().unwrap_or(""),
            c["path"].as_str().unwrap_or("")
        );
    }
    print!(
        "Undo these {} change(s) in {}? [y/N] ",
        changes.len(),
        snap["folder"].as_str().unwrap_or("the folder")
    );
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    if !line.trim().eq_ignore_ascii_case("y") {
        println!("Kept.");
        return Ok(());
    }
    let r = api(
        cfg,
        reqwest::Method::POST,
        &format!("/api/tasks/{task}/snapshot/undo"),
        Some(serde_json::json!({})),
    )
    .await?;
    println!(
        "Undone: {} file(s) put back, {} added file(s) removed.",
        r["undone"]["restored"], r["undone"]["removed"]
    );
    Ok(())
}

/// `forge read`: read a file the way tasks do.
pub async fn read(
    cfg: &ForgeConfig,
    store: &Store,
    file: Option<std::path::PathBuf>,
    setup_speech: bool,
    setup_ocr: bool,
) -> Result<()> {
    use forge_core::reading::Reader;
    let env = env(cfg)?;
    let reader = Reader::for_task(store, cfg, &env.secrets, &env.data_dir, None)?;
    if setup_ocr {
        println!("Fetching Forge's OCR models…");
        forge_core::ocr::download_models(&reader.http, &env.data_dir).await?;
        println!("OCR is ready.");
    }
    if setup_speech {
        let model = reader.settings.whisper_model.clone();
        println!("Setting up speech to text with Whisper {model}…");
        forge_core::transcribe::setup(
            &reader.http,
            &env.data_dir,
            &model,
            reader.settings.whisper_program.as_deref(),
            |what, done, total| {
                if total > 0 {
                    eprint!(
                        "\r{what}: {} of {} MB   ",
                        done / 1_048_576,
                        total / 1_048_576
                    );
                }
            },
        )
        .await?;
        eprintln!();
        println!("Speech to text is ready.");
    }
    let Some(file) = file else {
        if !setup_speech && !setup_ocr {
            anyhow::bail!("name a file to read, e.g. forge read scan.pdf");
        }
        return Ok(());
    };
    let r = reader.read(&file).await?;
    eprintln!("{} ({}). {}", r.file, r.kind, r.how);
    for p in &r.problems {
        eprintln!("Not read: {p}");
    }
    eprintln!("Took {:.1} s.\n", r.seconds);
    println!("{}", r.text);
    Ok(())
}

#[cfg(test)]
mod outside_tests {
    use super::*;

    #[test]
    fn tool_hooks_say_the_step_and_count_helpers() {
        let edit = json!({"hook_event_name": "PreToolUse", "session_id": "s", "cwd": "C:/a",
            "tool_name": "Edit", "tool_input": {"file_path": "C:\\code\\app\\src\\main.rs"}});
        let b = outside_body("working", "Claude Code", None, None, None, &edit);
        assert_eq!(b["doing"], "Editing main.rs");
        assert!(b.get("helpers").is_none());
        let task = json!({"hook_event_name": "PreToolUse", "tool_name": "Task",
            "tool_input": {"description": "Review the diff", "prompt": "..."}});
        let b = outside_body("working", "Claude Code", None, None, None, &task);
        assert_eq!(b["doing"], "Started a helper: Review the diff");
        assert_eq!(b["helpers"], 1);
        let stop = json!({"hook_event_name": "SubagentStop"});
        assert_eq!(
            outside_body("working", "Claude Code", None, None, None, &stop)["helpers"],
            -1
        );
        assert_eq!(
            tool_step("Bash", &json!({"command": "cargo   test --all"})),
            "Running cargo test --all"
        );
        assert_eq!(
            tool_step("mcp__forge__run_task", &json!({})),
            "Using run task"
        );
    }

    #[test]
    fn a_hook_fills_in_what_the_flags_leave_out() {
        let hook = json!({"session_id": "abc", "cwd": "C:/code/app", "message": "Claude needs your permission to use Bash"});
        let b = outside_body("waiting", "Claude Code", None, None, None, &hook);
        assert_eq!(b["session"], "abc");
        assert_eq!(b["folder"], "C:/code/app");
        assert_eq!(b["note"], "Claude needs your permission to use Bash");
        let b = outside_body(
            "done",
            "x",
            Some("all good".into()),
            Some("D:/f".into()),
            None,
            &Value::Null,
        );
        assert_eq!(b["note"], "all good");
        assert_eq!(b["folder"], "D:/f");
    }
}
