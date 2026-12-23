//! Setting up what a run may use: its tools, folder, container, memory,
//! docs, connections and MCP servers.

use super::*;

/// What setting up a run's tools decided, for the rest of the run.
pub(super) struct Setup {
    pub toolbox: Toolbox,
    /// What kind of folder the task works in.
    pub space_kind: Option<crate::space::Kind>,
    /// A bench task: measured as it is, so no splitting or follow-ups.
    pub bench: bool,
    pub fb: crate::feedback::FeedbackSettings,
    /// Planning or checking: reads only.
    pub planning: bool,
    /// The kind of schedule this run is for, if it is one.
    pub schedule_kind: Option<crate::schedule_plan::Kind>,
    /// The stronger model it may ask once when stuck: (backend, model).
    pub stronger: Option<(String, String)>,
    /// The model runs in the cloud.
    pub cloud: bool,
    /// Why there is no Python container, when the profile allows Python
    /// but none could be set up; the task is told, so it does not go
    /// looking for Python on the PC.
    pub no_sandbox: Option<String>,
}

/// Build the toolbox for one run of `task` from its permission profile.
/// `store` is `&mut` only so the future stays `Send` (a `&Store` is not).
#[allow(clippy::too_many_arguments)]
pub(super) async fn set_up_tools(
    store: &mut Store,
    env: &Env,
    backend: &Backend,
    task: &Task,
    opts: &RunOptions,
    profile: &Profile,
    ws: Option<&Workspace>,
    ws_path: &Path,
    run_id: i64,
) -> Result<Setup> {
    let mut guard = Guard::new(profile.clone(), ws_path);
    // A task started by an outside event read outside text from the start.
    if task.spec.contains(crate::events::MARK) {
        guard.taint();
    }
    guard.set_rules(crate::allow::CommandRules::load(store));
    // A .forgeignore in your copy of the project counts even before it is
    // committed (the task works in a fresh copy of the branch).
    if let Some(repo) = ws.and_then(|w| w.repo.as_deref()) {
        guard.also_ignore(repo);
    }
    let browser = crate::browser::find_browser(env.config.browser.path.as_deref());
    let mut search = env.config.search.clone();
    search.provider = crate::web_searches::provider(store, &search.provider);
    let mut toolbox = Toolbox::new(
        guard,
        env.secrets.clone(),
        search,
        browser,
        env.data_dir.join("browser-profile"),
    )?;
    if let Ok(url) = std::env::var("FORGE_BRAVE_URL") {
        toolbox.brave_url = url;
    }
    toolbox.task_id = Some(task.id);
    toolbox.searches = crate::web_searches::Ledger::for_task(store, task.id);
    toolbox.epic_id = task.epic_id;
    // What kind of folder it is in, and whether it may ask for a real one.
    let space_kind =
        ws.map(|w| crate::space::kind_of(&env.data_dir, task, &w.path, w.branch.as_deref()));
    toolbox.may_ask_space = space_kind == Some(crate::space::Kind::Scratch)
        && profile.write_files != crate::permissions::Mode::Off
        && !PLANNING_KINDS.contains(&task.kind.as_str());
    toolbox.timezone = crate::everyday::local_zone(env.config.timezone.as_deref());
    toolbox.can_split = crate::steps::model_may_split(store, task);
    toolbox.can_make_epic = crate::steps::model_may_make_epic(store, task);
    toolbox.can_queue = !matches!(task.kind.as_str(), "plan" | "replan" | "verify");
    // A bench task measures the local models as they are: it runs while
    // you are away, so it never splits, files follow-ups or asks for a folder.
    let bench = crate::bench::is_bench(task);
    if bench {
        toolbox.may_ask_space = false;
        toolbox.can_split = false;
        toolbox.can_make_epic = false;
        toolbox.can_queue = false;
    }
    // A research pair's turn hands its words to the other model: it never
    // stops to ask you, asks for a folder, splits or files follow-ups.
    if crate::pair::is_turn(task) {
        toolbox.may_ask_human = false;
        toolbox.may_ask_space = false;
        toolbox.can_split = false;
        toolbox.can_make_epic = false;
        toolbox.can_queue = false;
    }
    toolbox.roles = crate::roles::all_roles(&env.config.roles)
        .into_iter()
        .map(|r| r.name)
        .collect();
    // A folder without git is changed in place: keep copies to undo with.
    if let Some(w) = ws.filter(|w| w.repo.is_none() && !w.path.starts_with(&env.data_dir)) {
        crate::snapshot::prune(&env.data_dir, 30);
        match crate::snapshot::Snapshot::open(&env.data_dir, task.id, &w.path) {
            Ok(s) => toolbox.snapshot = Some(Arc::new(s)),
            Err(e) => crate::log_err!("could not keep a snapshot for task {}: {e:#}", task.id),
        }
    }
    // Python in a container, where the profile allows it and Docker is here.
    let mut no_sandbox: Option<String> = None;
    if profile.python != crate::permissions::Mode::Off {
        let (sb, extra) = crate::sandbox::effective(store, &env.config.sandbox)?;
        let docker = if sb.enabled {
            Some(crate::sandbox::status(&sb.docker).await)
        } else {
            no_sandbox = Some("Python containers are turned off in Settings".into());
            None
        };
        if docker.as_ref().is_some_and(|d| !d.installed) {
            no_sandbox = Some("Docker is not installed on this PC".into());
        }
        if docker.is_some_and(|d| d.installed) {
            // An epic's steps use the container profile set for the epic,
            // unless the step was given its own.
            let epic_python = task
                .epic_id
                .and_then(|e| store.get_epic(e).ok().flatten())
                .map(|e| e.python.trim().to_string())
                .filter(|p| !p.is_empty())
                .map(|p| if p == "off" { p } else { format!("epic:{p}") });
            let choice = task
                .sandbox
                .clone()
                .filter(|c| !c.trim().is_empty())
                .or(epic_python);
            let in_epic = task.epic_id.map(|id| crate::sandbox::InEpic {
                id,
                shared_folder: space_kind == Some(crate::space::Kind::Epic),
            });
            match crate::sandbox::plan(
                &sb,
                &extra,
                &env.data_dir,
                task.id,
                choice.as_deref(),
                in_epic,
                ws.map(|w| w.path.as_path()),
                profile.write_files != crate::permissions::Mode::Off,
            ) {
                Ok(mut plan) => {
                    // Folders the epic may read, mounted read-only.
                    if let (Some(p), Some(e)) = (plan.as_mut(), task.epic_id) {
                        p.reads = crate::epics::read_paths(store, e)?
                            .into_iter()
                            .map(|h| {
                                let t = crate::sandbox::read_target(&h);
                                (std::path::PathBuf::from(h), t)
                            })
                            .collect();
                    }
                    if plan.is_none() {
                        no_sandbox = Some("Python is turned off for this task".into());
                    }
                    // An epic's steps, and a task you gave a container
                    // yourself, run every command there.
                    toolbox.contain_all = plan.is_some()
                        && (task.epic_id.is_some()
                            || task
                                .sandbox
                                .as_deref()
                                .is_some_and(|c| !c.trim().is_empty() && !c.starts_with("shared")));
                    // An epic's commands in its container go ahead by
                    // your rules (Settings, or the epic's own switch).
                    if toolbox.contain_all {
                        toolbox.guard.set_epic(task.epic_id);
                    }
                    if let Some(p) = &plan {
                        toolbox.guard.set_container(&p.data_dir, &p.container);
                        check_container(store, env, task.id, p, toolbox.contain_all).await;
                    }
                    toolbox.sandbox = plan;
                }
                Err(e) => {
                    no_sandbox = Some(format!("its container could not be set up: {e:#}"));
                }
            }
        }
    }
    toolbox.max_download_bytes = env.config.limits.max_web_mb_per_task.max(1) * 1024 * 1024;
    if let Some(n) = &opts.net_bytes {
        toolbox.net_bytes = n.clone();
    }
    if profile.image != crate::permissions::Mode::Off {
        toolbox.images = Some(crate::images::Comfy::new(
            &env.config.images,
            &env.data_dir,
        )?);
        toolbox.free_before_image = env
            .config
            .backends
            .iter()
            .filter(|b| b.kind == crate::backend::BackendKind::Ollama && b.is_local())
            .filter_map(|b| Backend::connect(b).ok())
            .collect();
    }
    // Pictures from the cloud when ComfyUI isn't running: only when you
    // turned it on, the task may use cloud models, and within the caps.
    let ic = &env.config.images;
    if profile.image != crate::permissions::Mode::Off
        && profile.cloud != crate::permissions::Mode::Off
        && ic.cloud_fallback
    {
        let picked = ic
            .cloud_backend
            .as_deref()
            .and_then(|n| env.config.backends.iter().find(|b| b.name == n));
        match picked {
            Some(bc) if bc.kind == crate::backend::BackendKind::OpenAi => {
                let key = bc
                    .api_key_env
                    .as_deref()
                    .and_then(|v| std::env::var(v).ok())
                    .or_else(|| {
                        bc.api_key
                            .as_deref()
                            .and_then(|r| env.secrets.resolve_reference(r).ok())
                    });
                let month = store.spend_since(crate::cloud::month_start(chrono::Utc::now()))?;
                let this_task = store.spend_for_task(task.id)?;
                toolbox.image_budget_usd = (env.config.cloud.monthly_usd - month)
                    .min(env.config.cloud.task_usd - this_task)
                    .max(0.0);
                toolbox.image_cloud =
                    Some(crate::images::CloudImages::new(ic, &bc.name, &bc.url, key)?);
            }
            _ => {
                store.add_event(
                    run_id,
                    "note",
                    &json!({"images": "cloud_fallback is on, but [images] cloud_backend does not name an openai-kind backend"}),
                )?;
            }
        }
    }
    // Specialists from the line-up the task may hand a job to.
    toolbox.specialists = crate::specialist::helpers(store, &env.config, &env.secrets, &opts.model);
    toolbox.look_helper = look_helper(store, env, backend, task, &opts.model);
    toolbox.vision = store
        .list_models(Some(backend.name()))?
        .iter()
        .any(|m| m.name == opts.model && m.has_vision());
    // Reading Word, Excel, PDFs, scans, pictures and recordings. A task that
    // may not open files itself still gets the ones you attached read out.
    match crate::reading::Reader::for_task(
        store,
        &env.config,
        &env.secrets,
        &env.data_dir,
        Some((backend, opts.model.as_str(), toolbox.vision)),
    ) {
        Ok(r) if profile.read_files != crate::permissions::Mode::Off => toolbox.reader = Some(r),
        Ok(r) => toolbox.given_reader = Some(r),
        Err(e) => {
            store.add_event(run_id, "note", &json!({"reading": format!("{e:#}")}))?;
        }
    }
    // Memory is private: it never goes to a cloud model.
    let cloud = backend.config().cloud;
    if profile.memory != crate::permissions::Mode::Off && !cloud {
        // Facts kept to other projects are left out, and all but this
        // project's own when the project keeps to its own memory.
        let only_own = store
            .get_project(&task.project)
            .ok()
            .flatten()
            .is_some_and(|p| p.defaults.memory_only_own);
        match env
            .memory(store)
            .map(|m| m.for_project(&task.project, only_own))
        {
            // A model on your second PC never sees facts kept to this one.
            Ok(m) if backend.config().is_local() => toolbox.memory = Some(m),
            Ok(m) => toolbox.memory = Some(m.reached_by(crate::memory::Reach::OwnPcs)),
            Err(e) => {
                store.add_event(run_id, "note", &json!({"memory": format!("{e:#}")}))?;
            }
        }
    }
    // Your saved commands for the project, then My tools: run_saved runs
    // one by name, through the same checks as any command.
    toolbox.saved_commands = saved_for(store, env, &task.project);
    // Reference docs linked to this task, its role, its project or all work.
    // Your own files are not searched by cloud models.
    match crate::docs::Links::load(store) {
        Ok(links) => {
            let slugs = links.for_task(task.id, &task.project, task.role.as_deref());
            toolbox.docs = crate::docs::Attached::for_task(&env.data_dir, &slugs, cloud);
            // Search by meaning and re-rank on this PC's models, if set up.
            if toolbox.docs.is_some() {
                if let Ok(settings) = crate::docs_meaning::load(store) {
                    let meaning = crate::docs_meaning::Meaning::connect(
                        &settings,
                        &env.config,
                        Some(toolbox.secrets()),
                    )
                    .await;
                    if let Some(d) = toolbox.docs.as_mut() {
                        d.meaning = meaning;
                    }
                }
            }
        }
        Err(e) => {
            store.add_event(run_id, "note", &json!({"docs": format!("{e:#}")}))?;
        }
    }
    // Coding agents to hand work to, for tasks that may run commands.
    if profile.shell != crate::permissions::Mode::Off {
        toolbox.delegates = crate::tools::DelegateConfig::available(&env.config.delegates);
    }
    // Connections you linked and gave this task's project (Connections
    // page). Cloud models see only the ones you allowed them.
    let connections = crate::connections::load(store).unwrap_or_default();
    toolbox.connections = crate::connections::for_task(&connections, &task.project, cloud);
    // Your MCP servers, started for this run when its profile allows them,
    // and when a connection for the server gives it to this project.
    let servers: Vec<_> = env
        .config
        .mcp_servers
        .iter()
        .filter(|m| crate::connections::mcp_allowed(&connections, &m.name, &task.project, cloud))
        .cloned()
        .collect();
    if profile.mcp != crate::permissions::Mode::Off && !servers.is_empty() {
        let set = crate::mcp_client::McpSet::start(&servers, &env.secrets).await;
        if !set.failed.is_empty() {
            store.add_event(run_id, "note", &json!({"mcp": set.failed}))?;
        }
        toolbox.mcp = Some(std::sync::Arc::new(set));
    }
    // The feedback loop: what "done" means, tools it lacked, and one
    // question to a stronger model when it is stuck.
    let fb = crate::feedback::load(store)?;
    let planning = PLANNING_KINDS.contains(&task.kind.as_str());
    toolbox.can_request_tool = fb.tool_gaps && !planning;
    // A run of a schedule says how it went; any task may ask to be picked
    // up again later instead of waiting.
    let schedule_kind = store
        .schedule_run_for_task(task.id)?
        .map(|(s, _)| s.plan.kind);
    toolbox.schedule_run = schedule_kind.is_some() && !planning;
    toolbox.can_check_back = !planning;
    toolbox.can_remind = !planning && !bench && !crate::pair::is_turn(task);
    let stronger: Option<(String, String)> = (fb.ask_claude && !cloud && !planning && !bench)
        .then(|| crate::cloud::escalation(&env.config, store, task).ok())
        .flatten();
    toolbox.stronger_model = stronger.as_ref().map(|(_, m)| m.clone());
    // Say on the task page why Python has no container.
    if let Some(why) = &no_sandbox {
        store.add_event(run_id, "note", &json!({"python": why}))?;
    }
    Ok(Setup {
        toolbox,
        space_kind,
        bench,
        fb,
        planning,
        schedule_kind,
        stronger,
        cloud,
        no_sandbox,
    })
}

/// Check the task's container before its first command, where your
/// rules would let commands there go ahead: they go ahead only once a
/// check has passed. A failed check is put on the Problems page.
async fn check_container(
    store: &mut Store,
    env: &Env,
    task_id: i64,
    p: &crate::sandbox::Plan,
    contain_all: bool,
) {
    let rules = crate::allow::CommandRules::load(store);
    let by_rule =
        rules.in_container || (contain_all && p.epic_id.is_some_and(|e| rules.epic_free(e)));
    if !by_rule || crate::containercheck::trusted(&p.data_dir, &p.container) {
        return;
    }
    // Starting it runs the check; a container that won't start says so
    // at its first command.
    if crate::sandbox::ensure_container(p).await.is_err() {
        return;
    }
    let r = crate::containercheck::record(&p.data_dir, &p.container);
    let failed = [r.quick.as_ref(), r.full.as_ref()]
        .into_iter()
        .flatten()
        .find(|c| !c.passed);
    if let Some(c) = failed {
        let _ = crate::problems::record(
            store,
            &env.secrets,
            crate::problems::NewProblem::new(
                crate::problems::Level::Warning,
                "container",
                format!(
                    "The container check for {} failed, so its commands ask first",
                    p.container
                ),
            )
            .task(task_id, None)
            .detail(c.failures()),
        );
    }
}

/// The project's saved commands (and its tool files), then My tools (and
/// the tools folder): what run_saved can run by name.
fn saved_for(store: &Store, env: &Env, project: &str) -> Vec<crate::commands::Saved> {
    let root = store
        .get_project(project)
        .ok()
        .flatten()
        .and_then(|p| p.root);
    let mut saved =
        crate::commands::project_with_files(store, project, root.as_deref()).unwrap_or_default();
    for t in crate::commands::mine_with_files(store, &env.data_dir).unwrap_or_default() {
        if !saved.iter().any(|s| s.name.eq_ignore_ascii_case(&t.name)) {
            saved.push(t);
        }
    }
    saved
}

/// The helper for look_into: set per kind of work, else the task's own
/// model on its own backend (never a cloud model).
fn look_helper(
    store: &Store,
    env: &Env,
    backend: &Backend,
    task: &Task,
    model: &str,
) -> Option<crate::helpers::Pick> {
    let own = Backend::connect_with(backend.config(), Some(&env.secrets)).ok()?;
    let skill =
        crate::reputation::skill_for(task.role.as_deref(), &task.kind, &task.title, &task.spec);
    crate::helpers::pick(
        store,
        &env.config,
        &env.secrets,
        skill,
        (std::sync::Arc::new(own), model),
    )
}
