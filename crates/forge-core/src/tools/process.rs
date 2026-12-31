//! Commands and programs: running them, keys passed in by name, and undo.

use super::*;

pub(super) fn command_secret_pattern() -> Regex {
    Regex::new(r"\{\{\s*secret:([A-Za-z0-9_.\-]{1,64})\s*\}\}").expect("valid pattern")
}

/// The secrets a command names as `{{secret:NAME}}`.
pub fn command_secret_refs(command: &str) -> Vec<String> {
    let mut out: Vec<String> = command_secret_pattern()
        .captures_iter(command)
        .map(|c| c[1].to_string())
        .collect();
    out.dedup();
    out
}

/// Swap each `{{secret:NAME}}` for an environment variable holding its
/// value (`%FORGE_KEY_NAME%` in cmd.exe, `${FORGE_KEY_NAME}` in sh), so the
/// value is in neither the command line nor the log.
pub(super) fn place_secrets(
    command: &str,
    secrets: &Secrets,
    windows: bool,
) -> Result<(String, Vec<(String, String)>)> {
    let mut env: Vec<(String, String)> = Vec::new();
    let mut err = None;
    let out = command_secret_pattern().replace_all(command, |c: &regex::Captures| {
        let name = &c[1];
        let var = format!(
            "FORGE_KEY_{}",
            name.chars()
                .map(|ch| if ch.is_ascii_alphanumeric() {
                    ch.to_ascii_uppercase()
                } else {
                    '_'
                })
                .collect::<String>()
        );
        if !env.iter().any(|(k, _)| k == &var) {
            match secrets.get(name) {
                Ok((v, _)) => env.push((var.clone(), v)),
                Err(e) => err = Some(e),
            }
        }
        if windows {
            format!("%{var}%")
        } else {
            format!("${{{var}}}")
        }
    });
    if let Some(e) = err {
        return Err(e);
    }
    Ok((out.into_owned(), env))
}

pub(super) fn secret_refs_in(headers: &Value) -> Vec<String> {
    let re = Regex::new(r"secret:([A-Za-z0-9_.\-]{1,64})").expect("valid pattern");
    let mut out = Vec::new();
    if let Some(obj) = headers.as_object() {
        for v in obj.values() {
            for c in re.captures_iter(v.as_str().unwrap_or("")) {
                out.push(c[1].to_string());
            }
        }
    }
    out
}

pub(super) fn expand_secret_refs(value: &str, secrets: &Secrets) -> Result<String> {
    let re = Regex::new(r"secret:([A-Za-z0-9_.\-]{1,64})").expect("valid pattern");
    let mut out = String::new();
    let mut last = 0;
    for c in re.captures_iter(value) {
        let m = c.get(0).expect("whole match");
        out.push_str(&value[last..m.start()]);
        out.push_str(&secrets.get(&c[1])?.0);
        last = m.end();
    }
    out.push_str(&value[last..]);
    Ok(out)
}

/// Run git in `dir` with the given arguments.
pub async fn run_git(dir: &Path, args: &[String], timeout: Duration) -> Result<String> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.no_window()
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .kill_on_drop(true);
    let out = tokio::time::timeout(timeout, cmd.output())
        .await
        .map_err(|_| anyhow!("git took too long"))?
        .context("running git; is it installed?")?;
    Ok(format_process_output(&out))
}

/// The most of a command's output Forge keeps, per stream.
pub(super) const MAX_COMMAND_OUTPUT: usize = 2_000_000;

/// Read a stream to the end, keeping only the first `MAX_COMMAND_OUTPUT`
/// bytes; the rest is read and dropped so the command does not stall.
pub(crate) async fn read_capped<R: tokio::io::AsyncRead + Unpin>(stream: Option<R>) -> Vec<u8> {
    use tokio::io::AsyncReadExt;
    let Some(mut r) = stream else {
        return Vec::new();
    };
    let mut kept = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    let mut dropped = 0usize;
    // The window's Terminal panel shows it as it comes (see `live.rs`).
    let tee = crate::live::TEE.try_with(|id| *id).ok();
    while let Ok(n) = r.read(&mut buf).await {
        if n == 0 {
            break;
        }
        if let Some(id) = tee {
            crate::live::append(id, &buf[..n]);
        }
        let room = MAX_COMMAND_OUTPUT.saturating_sub(kept.len());
        kept.extend_from_slice(&buf[..n.min(room)]);
        dropped += n.saturating_sub(room);
    }
    if dropped > 0 {
        kept.extend_from_slice(format!("\n[{dropped} more bytes not kept]").as_bytes());
    }
    kept
}

pub(super) fn format_process_output(out: &std::process::Output) -> String {
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    let err = String::from_utf8_lossy(&out.stderr);
    if !err.trim().is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&err);
    }
    let code = out
        .status
        .code()
        .map(|c| format!("{c}{}", exit_meaning(c)))
        .unwrap_or_else(|| "none".into());
    format!(
        "exit code {code}\n{}",
        if text.trim().is_empty() {
            "(no output)"
        } else {
            text.trim_end()
        }
    )
}

/// What a Windows-style exit code means (a crash such as -1073741819, or
/// an installer's 1603), from Forge's own list, after the number. Small
/// codes mean different things to each program, so they get nothing.
pub(crate) fn exit_meaning(code: i32) -> String {
    if (0..=255).contains(&code) {
        return String::new();
    }
    let f = crate::pccare::codes::Found {
        value: code as u32,
        device: false,
        stop: false,
    };
    match crate::pccare::codes::explain_found(f) {
        Some(e) if e.name.is_empty() => format!(" ({}: {})", e.code, e.meaning),
        Some(e) => format!(" ({} {}: {})", e.code, e.name, e.meaning),
        None => String::new(),
    }
}

/// Keep the start and end of long text, which is where errors usually are.
pub fn truncate_middle(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let keep = max / 2;
    let head: String = text.chars().take(keep).collect();
    let tail: String = text.chars().skip(count - keep).collect();
    format!(
        "{head}\n\n[... {} characters cut ...]\n\n{tail}",
        count - 2 * keep
    )
}

impl Toolbox {
    /// In a folder without git, keep the file as it was so it can be undone.
    pub(super) fn keep_copy(&self, path: &Path) -> Result<()> {
        match &self.snapshot {
            Some(s) => s.before_write(path),
            None => Ok(()),
        }
    }

    /// Before a command or Python changes a folder without git: copy it.
    /// How this task's changes to its folder can be undone, for the
    /// approval card.
    pub fn undo(&self) -> crate::explain::Undo {
        if self.snapshot.is_some() {
            crate::explain::Undo::Snapshot
        } else if self.guard.workspace().join(".git").exists() {
            crate::explain::Undo::Branch
        } else {
            crate::explain::Undo::None
        }
    }

    pub(super) fn keep_folder(&self) -> Result<()> {
        match &self.snapshot {
            Some(s) => s.before_command(),
            None => Ok(()),
        }
    }

    /// Refuse to write or send text holding a key, so a model cannot leak one.
    pub(super) fn check_no_secret(&self, text: &str) -> Result<()> {
        if let Some(name) = self.secrets.contains_secret(text) {
            bail!("refused: the content contains the value of secret '{name}'");
        }
        if has_key_shape(text) {
            bail!("refused: the content looks like it contains an API key or private key");
        }
        Ok(())
    }

    /// Whether a command runs in the task's container rather than on the
    /// PC: every command of an epic step or of a task you gave a container,
    /// and Python commands (python, pip, uv) of any task with one.
    pub(crate) fn contained(&self, command: &str) -> bool {
        self.sandbox.is_some() && (self.contain_all || crate::explain::python_only(command))
    }

    /// What a command needs to run, owned, so a background command can
    /// outlive the call that started it.
    pub(super) fn command_runner(&self, command: &str) -> CommandRunner {
        CommandRunner {
            sandbox: self.sandbox.clone().filter(|_| self.contained(command)),
            secrets: self.secrets.clone(),
            workspace: self.guard.workspace().to_path_buf(),
            task_id: self.task_id,
            epic_id: self.epic_id,
        }
    }

    /// The command line a `run_saved` call runs: the saved command by
    /// name, its values filled in, inside its conda environment if it has
    /// one.
    pub(super) fn saved_line(&self, a: &Value) -> Result<String> {
        let name = a
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("run_saved needs the saved command's 'name'"))?
            .trim();
        let saved = self
            .saved_commands
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| {
                let names: Vec<&str> = self
                    .saved_commands
                    .iter()
                    .map(|c| c.name.as_str())
                    .collect();
                anyhow!(
                    "there is no saved command called {name}; the saved ones are: {}",
                    names.join(", ")
                )
            })?;
        let values: std::collections::HashMap<String, String> = a
            .get("values")
            .and_then(Value::as_object)
            .map(|o| {
                o.iter()
                    .map(|(k, v)| {
                        (
                            k.clone(),
                            v.as_str()
                                .map(str::to_string)
                                .unwrap_or_else(|| v.to_string()),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let line = crate::commands::fill(&saved.command, &values)?;
        if saved.conda_env.is_empty() || self.contained(&line) {
            return Ok(line);
        }
        let conda = crate::conda::find().ok_or_else(|| {
            anyhow!(
                "{} runs in the conda environment {}, but conda isn't on this PC",
                saved.name,
                saved.conda_env
            )
        })?;
        // conda's activate takes an environment's name as well as its path.
        Ok(conda.wrap(std::path::Path::new(&saved.conda_env), &line))
    }

    pub(super) async fn run_command(&self, command: &str) -> Result<String> {
        // A key typed out in full is refused; {{secret:NAME}} is the way.
        self.check_no_secret(command)?;
        self.keep_folder()?;
        self.command_runner(command)
            .run(command.to_string(), self.command_timeout, None)
            .await
    }

    /// Start a command in the background and return at once; its output
    /// comes back to the task when it ends (see `background.rs`).
    pub(super) fn run_command_background(&self, command: &str) -> Result<String> {
        self.check_no_secret(command)?;
        let running = crate::background::running_for(self.task_id);
        if running >= crate::background::MAX_PER_TASK {
            bail!(
                "this task already has {running} commands running in the background; \
                 wait for one with check_command or end one with stop_command first"
            );
        }
        self.keep_folder()?;
        let runner = self.command_runner(command);
        let id = crate::background::reserve();
        let contained = runner.sandbox.is_some();
        let on_stop: Option<crate::background::StopHook> = runner.sandbox.clone().map(|p| {
            Box::new(move || crate::sandbox::kill_background(&p, id)) as crate::background::StopHook
        });
        crate::background::start(
            id,
            self.task_id,
            command,
            contained,
            on_stop,
            runner.run(command.to_string(), self.background_timeout, Some(id)),
        );
        Ok(format!(
            "Started in the background as command #{id}{}. Carry on with other work: its output comes back \
             to you here when it ends (at most {} minutes). Use check_command to wait for it or see how it \
             is going, and stop_command to end it.",
            if contained { ", in the task's container" } else { "" },
            self.background_timeout.as_secs() / 60
        ))
    }

    /// The `check_command` tool: wait for a background command, or say
    /// how it is going.
    pub(super) async fn check_background(&self, id: u64, wait_seconds: u64) -> Result<String> {
        let job = crate::background::get(id)
            .filter(|j| j.task_id == self.task_id)
            .ok_or_else(|| anyhow!("this task has no background command #{id}"))?;
        let job = if job.state == crate::background::State::Running && wait_seconds > 0 {
            crate::background::wait(id, Duration::from_secs(wait_seconds.min(120)))
                .await
                .unwrap_or(job)
        } else {
            job
        };
        crate::background::mark_told(id);
        Ok(job.report())
    }

    /// The `stop_command` tool.
    pub(super) fn stop_background(&self, id: u64) -> Result<String> {
        let job = crate::background::get(id)
            .filter(|j| j.task_id == self.task_id)
            .ok_or_else(|| anyhow!("this task has no background command #{id}"))?;
        if crate::background::stop(id, "the model stopped it") {
            crate::background::mark_told(id);
            Ok(format!(
                "Stopped background command #{id} (`{}`).",
                job.command
            ))
        } else {
            crate::background::mark_told(id);
            Ok(format!("Command #{id} had already ended. {}", job.report()))
        }
    }

    /// Hand a job to a coding agent. The instructions are one argument,
    /// never passed through a shell.
    pub(super) async fn delegate(&self, agent: &str, instructions: &str) -> Result<String> {
        let d = self
            .delegates
            .iter()
            .find(|d| d.name == agent)
            .ok_or_else(|| anyhow!("there is no coding agent called '{agent}'"))?;
        if instructions.trim().is_empty() {
            bail!("say what {agent} should do");
        }
        self.check_no_secret(instructions)?;
        self.keep_folder()?;
        let mut cmd = tokio::process::Command::new(&d.command);
        cmd.no_window();
        let mut placed = false;
        for a in &d.args {
            if a.contains("{instructions}") {
                cmd.arg(a.replace("{instructions}", instructions));
                placed = true;
            } else {
                cmd.arg(a);
            }
        }
        if !placed {
            cmd.arg(instructions);
        }
        let minutes = d.timeout_minutes.unwrap_or(30).clamp(1, 240);
        let out = self
            .run_process(cmd, &[], Duration::from_secs(minutes * 60))
            .await?;
        Ok(format!(
            "{agent} finished. What it printed:\n{out}\n\nCheck its changes before you rely on them."
        ))
    }

    /// Run a program in the workspace at low priority, with Forge's own
    /// secrets removed, and return what it printed.
    pub(super) async fn run_process(
        &self,
        cmd: tokio::process::Command,
        env: &[(String, String)],
        timeout: Duration,
    ) -> Result<String> {
        run_process_in(self.guard.workspace(), &self.secrets, cmd, env, timeout).await
    }
}

/// A command's owned setting: where it runs and the keys it may name.
#[derive(Clone)]
pub(super) struct CommandRunner {
    /// The task's container, when this command runs there.
    sandbox: Option<crate::sandbox::Plan>,
    secrets: Arc<Secrets>,
    workspace: PathBuf,
    task_id: Option<i64>,
    epic_id: Option<i64>,
}

/// Ends a live session when the command's future ends or is dropped (a
/// background command you stopped).
struct EndOnDrop(u64);

impl Drop for EndOnDrop {
    fn drop(&mut self) {
        crate::live::end(self.0, None);
    }
}

/// The exit code at the start of a command's result, when there is one.
fn exit_code_of(text: &str) -> Option<i32> {
    let rest = text
        .strip_prefix("exit code ")
        .or_else(|| text.strip_prefix("Exit code "))?;
    rest.split(|c: char| !c.is_ascii_digit() && c != '-')
        .next()?
        .parse()
        .ok()
}

impl CommandRunner {
    /// Run a command and return what it printed, shown live in the window's
    /// Terminal panel as it runs. `job` is the background command's number,
    /// so a container command can be stopped by it.
    pub(super) async fn run(
        self,
        command: String,
        timeout: Duration,
        job: Option<u64>,
    ) -> Result<String> {
        let place = match &self.sandbox {
            Some(p) => p.container.clone(),
            None => self.workspace.display().to_string(),
        };
        let id = crate::live::open(
            crate::live::New {
                kind: if job.is_some() {
                    crate::live::Kind::Background
                } else {
                    crate::live::Kind::Task
                },
                task_id: self.task_id,
                epic_id: self.epic_id,
                background: job,
                title: command.clone(),
                place,
                contained: self.sandbox.is_some(),
            },
            Some(self.secrets.clone()),
        );
        let _end = EndOnDrop(id);
        let r = crate::live::TEE
            .scope(id, self.run_here(command, timeout, job))
            .await;
        let mut text = r?;
        crate::live::end(id, exit_code_of(&text).or(Some(0)));
        // A step only the person can do: say so, so the model hands it on
        // instead of trying ways around it.
        let asked_secret = crate::live::get(id).is_some_and(|i| i.asked_secret);
        let why = if asked_secret {
            Some("it asked for a password or a code")
        } else {
            crate::live::needs_person(&text)
        };
        if let Some(why) = why {
            text.push_str(&crate::live::hand_note(why));
        }
        Ok(text)
    }

    async fn run_here(
        self,
        command: String,
        timeout: Duration,
        job: Option<u64>,
    ) -> Result<String> {
        // A task with a container runs every command inside it, whatever
        // the model asked for: no network, only the task's folder.
        if let Some(plan) = self.sandbox.as_ref() {
            let (placed, mut env) = place_secrets(&command, &self.secrets, false)?;
            let shell = match job {
                Some(id) => {
                    env.push(("FORGE_BG_CMD".into(), placed));
                    crate::sandbox::background_wrapper(id)
                }
                None => placed,
            };
            let r = crate::sandbox::run_shell(plan, &shell, &env, timeout).await?;
            let mut text = match (r.timed_out, r.exit_code) {
                (true, _) => format!("Stopped after {} seconds.\n", timeout.as_secs()),
                (_, Some(0)) => String::new(),
                (_, Some(127)) => {
                    "Exit code 127: not found in the task's container (Linux, no internet). \
                     Programs on the PC can't be used from here, and nothing can be installed.\n"
                        .into()
                }
                (_, Some(c)) => format!("Exit code {c}.\n"),
                (_, None) => "The command ended without an exit code.\n".into(),
            };
            text.push_str(&r.stdout);
            if !r.stderr.trim().is_empty() {
                text.push_str(&format!("\n[stderr]\n{}", r.stderr));
            }
            if text.trim().is_empty() {
                text = "(no output)".into();
            }
            return Ok(self.secrets.redact(&text));
        }
        let (command, env) = place_secrets(&command, &self.secrets, cfg!(windows))?;
        let cmd = if cfg!(windows) {
            let mut c = tokio::process::Command::new("cmd");
            c.no_window().arg("/C").arg(&command);
            c
        } else {
            let mut c = tokio::process::Command::new("sh");
            c.no_window().arg("-c").arg(&command);
            c
        };
        run_process_in(&self.workspace, &self.secrets, cmd, &env, timeout).await
    }
}

/// Ends a program and every program it started, when dropped armed: a
/// command that runs out of time, or a background command you stop.
/// Ending only `cmd.exe` would leave a build or a server it started
/// running on its own.
struct TreeKill(Option<u32>);

impl TreeKill {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TreeKill {
    fn drop(&mut self) {
        if let Some(pid) = self.0.take() {
            std::thread::spawn(move || kill_tree(pid));
        }
    }
}

/// End a process and its children: `taskkill /T` on Windows, the process
/// group elsewhere (commands start in a group of their own).
pub(crate) fn kill_tree(pid: u32) {
    use crate::quiet::NoWindow;
    let mut c = if cfg!(windows) {
        let mut c = std::process::Command::new("taskkill");
        c.args(["/PID", &pid.to_string(), "/T", "/F"]);
        c
    } else {
        let mut c = std::process::Command::new("kill");
        c.args(["-KILL", "--", &format!("-{pid}")]);
        c
    };
    let _ = c
        .no_window()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// Run a program in `workspace` at low priority, with Forge's own secrets
/// removed, and return what it printed.
pub(super) async fn run_process_in(
    workspace: &Path,
    secrets: &Secrets,
    mut cmd: tokio::process::Command,
    env: &[(String, String)],
    timeout: Duration,
) -> Result<String> {
    // Not `kill_on_drop`: on a time-out or a stop, `TreeKill` ends the
    // command with everything it started. Ending `cmd.exe` first, as
    // `kill_on_drop` would the moment this future is dropped, leaves
    // `taskkill /T` nothing to walk the tree from, so the programs it
    // started kept running.
    cmd.current_dir(workspace);
    // Below-normal priority and no window, so your PC stays responsive.
    #[cfg(windows)]
    {
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(BELOW_NORMAL_PRIORITY_CLASS | CREATE_NO_WINDOW);
    }
    // Its own process group, so a stop ends what it started too.
    #[cfg(unix)]
    cmd.process_group(0);
    // Commands do not inherit Forge's secret variables.
    for (k, _) in std::env::vars() {
        if k.starts_with("FORGE_SECRET_") || k == "BW_SESSION" || k == "BWS_ACCESS_TOKEN" {
            cmd.env_remove(k);
        }
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    // Shown live in the window: you can answer it there. Nobody answering
    // closes its input after a quiet spell, as if it had none.
    let live = crate::live::TEE.try_with(|id| *id).ok();
    cmd.stdin(if live.is_some() {
        std::process::Stdio::piped()
    } else {
        std::process::Stdio::null()
    })
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().context("starting the command")?;
    let mut tree = TreeKill(child.id());
    if let (Some(id), Some(stdin)) = (live, child.stdin.take()) {
        feed_input(id, stdin, child.id());
    }
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    // Keep at most MAX_COMMAND_OUTPUT of what the command prints, so a
    // command that prints without end cannot fill Forge's memory.
    let work = async {
        let (o, e, status) = tokio::join!(read_capped(stdout), read_capped(stderr), child.wait());
        Ok::<_, std::io::Error>(std::process::Output {
            status: status?,
            stdout: o,
            stderr: e,
        })
    };
    let out = tokio::time::timeout(timeout, work)
        .await
        .map_err(|_| {
            anyhow!(
                "the command took longer than {}s and was stopped, with the programs it started",
                timeout.as_secs()
            )
        })?
        .context("running the command")?;
    // It ended on its own: leave alone anything it meant to keep running.
    tree.disarm();
    // A command may print the key it was given; it never reaches the model.
    Ok(secrets.redact(&format_process_output(&out)))
}

/// Pass what you type in the window to a command on this PC, and close
/// its input once it sits quiet with nobody typing. Stop in the window
/// ends it with what it started.
fn feed_input(id: u64, mut stdin: tokio::process::ChildStdin, pid: Option<u32>) {
    use tokio::io::AsyncWriteExt;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    crate::live::set_pipe(id, tx);
    if let Some(pid) = pid {
        crate::live::set_stop(id, Box::new(move || kill_tree(pid)));
    }
    tokio::spawn(async move {
        while let Some(bytes) = rx.recv().await {
            if stdin.write_all(&bytes).await.is_err() || stdin.flush().await.is_err() {
                break;
            }
        }
        // Dropping it is the end of its input.
    });
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            match crate::live::watch(id, crate::live::ANSWER_WAIT) {
                crate::live::Watch::Wait => {}
                crate::live::Watch::Close => {
                    crate::live::close_input(id);
                    break;
                }
                crate::live::Watch::Done => break,
            }
        }
    });
}

/// Run the command of a schedule's own check (one you typed on the
/// Schedules page) in `dir`, the way task commands run on this PC: low
/// priority, no window, no Forge secrets, a minute at most.
pub async fn run_probe_command(dir: &Path, command: &str, secrets: &Secrets) -> Result<String> {
    use crate::quiet::NoWindow;
    let cmd = if cfg!(windows) {
        let mut c = tokio::process::Command::new("cmd");
        c.no_window().arg("/C").arg(command);
        c
    } else {
        let mut c = tokio::process::Command::new("sh");
        c.no_window().arg("-c").arg(command);
        c
    };
    run_process_in(
        dir,
        secrets,
        cmd,
        &[],
        Duration::from_secs(crate::schedule_plan::PROBE_SECONDS),
    )
    .await
}
