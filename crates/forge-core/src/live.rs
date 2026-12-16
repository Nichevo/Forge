//! Live commands: what a command prints, while it prints it, and a way to
//! answer it.
//!
//! Every command a task runs (on this PC or in its container, in the
//! foreground or the background) gets a session here. The window's
//! Terminal panel reads a session's output as it grows, and you can type
//! into a command on this PC when it waits for an answer. Your own shells
//! (PowerShell, cmd, WSL, or a shell inside an epic's container) are
//! sessions too, run in a real terminal (`portable-pty`: ConPTY on Windows).
//!
//! Nobody has to answer. A task's command on this PC has its input closed
//! once it has printed nothing new for [`ANSWER_WAIT`] and nobody has
//! typed in that time, which is what the command saw before this existed
//! (no input at all): it takes its default answer or stops. A command that
//! asked for a password is told nothing, and the model is told to hand it
//! to you with `hand_to_you`.
//!
//! Sessions live in the service's memory: a restart ends them anyway.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use regex::Regex;
use serde::Serialize;

use crate::secrets::Secrets;
use crate::Locked;

/// How long a task's command may sit quiet, with nobody typing, before
/// its input is closed. Long enough to answer from the window.
pub const ANSWER_WAIT: Duration = Duration::from_secs(20);
/// The most of a session's output kept, from its end.
pub const KEEP_BYTES: usize = 256 * 1024;
/// Ended sessions are listed for this long.
const KEEP_ENDED_MINUTES: i64 = 60;
/// At most this many ended sessions are kept.
const KEEP_ENDED: usize = 40;
/// At most this many of your own shells open at once.
pub const MAX_SHELLS: usize = 8;
/// Quiet this long after a line that looks like a question, and the
/// command counts as waiting for an answer.
const PROMPT_QUIET: Duration = Duration::from_millis(1500);

tokio::task_local! {
    /// The session a running command's output goes to. Set around the
    /// command, so the readers deep inside (on this PC or `docker exec`)
    /// copy what they read into it without being passed it.
    pub static TEE: u64;
}

/// What kind of session it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A command a task runs and waits for.
    Task,
    /// A command a task started in the background.
    Background,
    /// A shell you opened.
    Shell,
}

/// What a waiting command seems to want.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Wants {
    /// Yes or no, or Enter to go on.
    YesNo,
    /// A password, a code or a key: only you can type it.
    Secret,
    /// Some other answer.
    Text,
}

/// A command waiting for an answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Waiting {
    pub wants: Wants,
    /// The line it asked with.
    pub prompt: String,
    pub since: DateTime<Utc>,
}

/// One session, as the window sees it.
#[derive(Debug, Clone, Serialize)]
pub struct Info {
    pub id: u64,
    pub kind: Kind,
    pub task_id: Option<i64>,
    pub epic_id: Option<i64>,
    /// The background command's number, for a background command.
    pub background: Option<u64>,
    /// What runs: the command, or the shell.
    pub title: String,
    /// Where it runs: a folder on this PC, or the container's name.
    pub place: String,
    /// Runs in a container rather than on this PC.
    pub contained: bool,
    /// A real terminal (your shells): keys go straight to it.
    pub terminal: bool,
    /// You can type into it now.
    pub accepts_input: bool,
    pub started: DateTime<Utc>,
    pub ended: Option<DateTime<Utc>>,
    pub exit_code: Option<i32>,
    pub waiting: Option<Waiting>,
    /// It asked for a password or code at some point.
    pub asked_secret: bool,
    /// Bytes printed so far, the end of the output.
    pub size: u64,
    /// The last line it printed, for a card.
    pub last_line: String,
    /// The command line it ran: a task's command, or what a shell ran
    /// first (empty for a plain shell). Kept in the command history.
    pub command: String,
    /// Where it came from, for the history: a library tool's name, a saved
    /// command's, or empty.
    #[serde(default)]
    pub source: String,
    /// The shell's process id on this PC, to measure what the run uses.
    #[serde(default)]
    pub pid: Option<u32>,
}

/// What a new session is for.
#[derive(Debug, Clone)]
pub struct New {
    pub kind: Kind,
    pub task_id: Option<i64>,
    pub epic_id: Option<i64>,
    pub background: Option<u64>,
    pub title: String,
    pub place: String,
    pub contained: bool,
}

type Hook = Box<dyn Fn() + Send + Sync>;
type ResizeHook = Box<dyn Fn(u16, u16) + Send + Sync>;

enum Input {
    /// A pipe to the command's standard input.
    Pipe(tokio::sync::mpsc::UnboundedSender<Vec<u8>>),
    /// A real terminal.
    Pty(Arc<Mutex<Box<dyn Write + Send>>>),
}

struct Entry {
    info: Info,
    /// The kept output; `start` is the offset of its first byte.
    buf: VecDeque<u8>,
    start: u64,
    input: Option<Input>,
    stop: Option<Hook>,
    resize: Option<ResizeHook>,
    secrets: Option<Arc<Secrets>>,
    last_output: Instant,
    last_input: Option<Instant>,
}

#[derive(Default)]
struct Sessions {
    next: u64,
    list: Vec<Entry>,
}

static SESSIONS: LazyLock<Mutex<Sessions>> = LazyLock::new(Mutex::default);

fn prune(s: &mut Sessions) {
    let cutoff = Utc::now() - chrono::Duration::minutes(KEEP_ENDED_MINUTES);
    s.list
        .retain(|e| e.info.ended.is_none() || e.info.ended.is_some_and(|t| t > cutoff));
    while s.list.iter().filter(|e| e.info.ended.is_some()).count() > KEEP_ENDED {
        let Some(i) = s.list.iter().position(|e| e.info.ended.is_some()) else {
            break;
        };
        s.list.remove(i);
    }
}

/// Start a session; its number.
pub fn open(n: New, secrets: Option<Arc<Secrets>>) -> u64 {
    let mut s = SESSIONS.locked();
    prune(&mut s);
    s.next += 1;
    let id = s.next;
    s.list.push(Entry {
        info: Info {
            id,
            kind: n.kind,
            task_id: n.task_id,
            epic_id: n.epic_id,
            background: n.background,
            title: crate::tools::truncate_middle(n.title.trim(), 400),
            place: n.place,
            contained: n.contained,
            terminal: false,
            accepts_input: false,
            started: Utc::now(),
            ended: None,
            exit_code: None,
            waiting: None,
            asked_secret: false,
            size: 0,
            last_line: String::new(),
            pid: None,
            command: if n.kind == Kind::Shell {
                String::new()
            } else {
                crate::tools::truncate_middle(n.title.trim(), 4000)
            },
            source: String::new(),
        },
        buf: VecDeque::new(),
        start: 0,
        input: None,
        stop: None,
        resize: None,
        secrets,
        last_output: Instant::now(),
        last_input: None,
    });
    id
}

fn with<T>(id: u64, f: impl FnOnce(&mut Entry) -> T) -> Option<T> {
    SESSIONS
        .locked()
        .list
        .iter_mut()
        .find(|e| e.info.id == id)
        .map(f)
}

/// Add what a command printed.
pub fn append(id: u64, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    with(id, |e| {
        e.buf.extend(bytes);
        e.info.size += bytes.len() as u64;
        if e.buf.len() > KEEP_BYTES {
            let mut cut = e.buf.len() - KEEP_BYTES;
            // Never start in the middle of a character.
            while cut < e.buf.len() && (e.buf[cut] & 0xC0) == 0x80 {
                cut += 1;
            }
            e.buf.drain(..cut);
            e.start += cut as u64;
        }
        e.last_output = Instant::now();
        // New output answers the question of whether it still waits.
        e.info.waiting = None;
        let tail = tail_text(e, 2_000);
        e.info.last_line = last_line(&tail);
    });
}

fn tail_text(e: &Entry, max: usize) -> String {
    let n = e.buf.len().min(max);
    let bytes: Vec<u8> = e.buf.iter().skip(e.buf.len() - n).copied().collect();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    match &e.secrets {
        Some(s) => s.redact(&text),
        None => text,
    }
}

/// The last line with words on it, without terminal codes.
pub fn last_line(text: &str) -> String {
    let plain = strip_codes(text);
    let line = plain
        .lines()
        .rev()
        .map(|l| l.rsplit('\r').next().unwrap_or(l).trim())
        .find(|l| !l.is_empty())
        .unwrap_or("");
    crate::tools::truncate_middle(line, 200)
}

/// Text without the escape codes terminals use for colour and the cursor.
pub fn strip_codes(text: &str) -> String {
    static CODES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(\x07|\x1b\\)|\x1b[()][A-Za-z0-9]|\x1b[=>78DEHM]")
            .expect("valid pattern")
    });
    CODES.replace_all(text, "").into_owned()
}

/// Output from `from` on (an offset from [`Info::size`]).
#[derive(Debug, Clone, Serialize)]
pub struct Chunk {
    pub data: String,
    /// Where the next read starts.
    pub next: u64,
    /// Output before `from` was no longer kept.
    pub skipped: bool,
    pub info: Info,
}

/// What a session printed from `from` on, with keys hidden.
pub fn read(id: u64, from: u64) -> Option<Chunk> {
    with(id, |e| {
        let skipped = from < e.start;
        let from = from.max(e.start).min(e.info.size);
        let bytes: Vec<u8> = e
            .buf
            .iter()
            .skip((from - e.start) as usize)
            .copied()
            .collect();
        // Stop before a character that is not all here yet.
        let good = match std::str::from_utf8(&bytes) {
            Ok(_) => bytes.len(),
            Err(err) if err.error_len().is_none() => err.valid_up_to(),
            Err(_) => bytes.len(),
        };
        let text = String::from_utf8_lossy(&bytes[..good]).into_owned();
        let data = match &e.secrets {
            Some(s) => s.redact(&text),
            None => text,
        };
        Chunk {
            data,
            next: from + good as u64,
            skipped,
            info: e.info.clone(),
        }
    })
}

/// A session as it is now.
pub fn get(id: u64) -> Option<Info> {
    with(id, |e| e.info.clone())
}

/// Every session still running or ended in the last hour, newest first.
pub fn list() -> Vec<Info> {
    let mut s = SESSIONS.locked();
    prune(&mut s);
    let mut out: Vec<Info> = s.list.iter().map(|e| e.info.clone()).collect();
    out.sort_by_key(|i| (i.ended.is_some(), std::cmp::Reverse(i.id)));
    out
}

/// The last line of a task's running command, for its card.
pub fn line_for_task(task_id: i64) -> Option<(u64, String, Option<Waiting>)> {
    SESSIONS
        .locked()
        .list
        .iter()
        .rev()
        .find(|e| {
            e.info.task_id == Some(task_id) && e.info.ended.is_none() && e.info.kind != Kind::Shell
        })
        .map(|e| {
            (
                e.info.id,
                format!("{} · {}", short(&e.info.title, 60), e.info.last_line),
                e.info.waiting.clone(),
            )
        })
}

fn short(text: &str, max: usize) -> String {
    let one = text.lines().next().unwrap_or("").trim();
    if one.chars().count() <= max {
        one.to_string()
    } else {
        format!("{}…", one.chars().take(max).collect::<String>())
    }
}

/// How many of your shells are open.
pub fn open_shells() -> usize {
    SESSIONS
        .locked()
        .list
        .iter()
        .filter(|e| e.info.kind == Kind::Shell && e.info.ended.is_none())
        .count()
}

/// How many commands wait for an answer now.
pub fn waiting_count() -> usize {
    SESSIONS
        .locked()
        .list
        .iter()
        .filter(|e| e.info.ended.is_none() && e.info.waiting.is_some())
        .count()
}

/// The session has ended.
pub fn end(id: u64, exit_code: Option<i32>) {
    with(id, |e| {
        if e.info.ended.is_none() {
            e.info.ended = Some(Utc::now());
            e.info.exit_code = exit_code;
        }
        e.info.waiting = None;
        e.info.accepts_input = false;
        e.input = None;
        e.stop = None;
        e.resize = None;
    });
}

/// Say where a session came from (a library tool, a saved command), for
/// the command history.
pub fn set_source(id: u64, source: &str) {
    with(id, |e| e.info.source = source.to_string());
}

/// Type into a session. A command on this PC gets the text as it is
/// (the window adds the Enter); a terminal gets the keys.
pub fn input(id: u64, bytes: &[u8]) -> Result<()> {
    let target = with(id, |e| {
        if e.info.ended.is_some() {
            return Err(anyhow!("it has ended"));
        }
        e.last_input = Some(Instant::now());
        e.info.waiting = None;
        match &e.input {
            Some(Input::Pipe(tx)) => Ok(Some(Input::Pipe(tx.clone()))),
            Some(Input::Pty(w)) => Ok(Some(Input::Pty(w.clone()))),
            None => Ok(None),
        }
    })
    .ok_or_else(|| anyhow!("no such command; it may have ended over an hour ago"))??;
    match target {
        Some(Input::Pipe(tx)) => tx
            .send(bytes.to_vec())
            .map_err(|_| anyhow!("it no longer reads what you type")),
        Some(Input::Pty(w)) => {
            let mut w = w.locked();
            w.write_all(bytes)?;
            w.flush()?;
            Ok(())
        }
        None => {
            bail!("this command can't take typing: it runs in a container, or its input was closed")
        }
    }
}

/// Close a command's input, as if you pressed Ctrl+Z (Ctrl+D): it gets
/// no more answers.
pub fn close_input(id: u64) {
    with(id, |e| {
        if matches!(e.input, Some(Input::Pipe(_))) {
            e.input = None;
            e.info.accepts_input = false;
        }
    });
}

/// Stop a session: the command and what it started, or the shell.
pub fn stop(id: u64) -> bool {
    let hook = with(id, |e| {
        if e.info.ended.is_some() {
            None
        } else {
            e.stop.take()
        }
    })
    .flatten();
    match hook {
        Some(h) => {
            h();
            true
        }
        None => false,
    }
}

/// Tell a terminal its new size.
pub fn resize(id: u64, cols: u16, rows: u16) {
    let cols = cols.clamp(20, 400);
    let rows = rows.clamp(5, 200);
    with(id, |e| {
        if let Some(r) = &e.resize {
            r(cols, rows);
        }
    });
}

/// Give a session the way it is stopped.
pub fn set_stop(id: u64, hook: Hook) {
    with(id, |e| e.stop = Some(hook));
}

/// Give a command on this PC a pipe to type into.
pub fn set_pipe(id: u64, tx: tokio::sync::mpsc::UnboundedSender<Vec<u8>>) {
    with(id, |e| {
        e.input = Some(Input::Pipe(tx));
        e.info.accepts_input = true;
    });
}

/// What the watcher of a command on this PC should do now.
#[derive(Debug, PartialEq, Eq)]
pub enum Watch {
    Wait,
    /// Close its input: quiet, nobody typing.
    Close,
    /// It ended, or its input is closed already.
    Done,
}

/// Look at a command on this PC once a second: mark it waiting when it
/// stopped on a question, and say when to close its input.
pub fn watch(id: u64, answer_wait: Duration) -> Watch {
    with(id, |e| {
        if e.info.ended.is_some() || !matches!(e.input, Some(Input::Pipe(_))) {
            return Watch::Done;
        }
        let quiet = e.last_output.elapsed();
        if quiet >= PROMPT_QUIET && e.info.waiting.is_none() && e.info.size > 0 {
            let tail = tail_text(e, 600);
            if let Some((wants, prompt)) = prompt_in(&tail) {
                if wants == Wants::Secret {
                    e.info.asked_secret = true;
                }
                e.info.waiting = Some(Waiting {
                    wants,
                    prompt,
                    since: Utc::now(),
                });
            }
        }
        let typed_lately = e.last_input.is_some_and(|t| t.elapsed() < answer_wait);
        if quiet >= answer_wait && !typed_lately {
            Watch::Close
        } else {
            Watch::Wait
        }
    })
    .unwrap_or(Watch::Done)
}

/// Whether the output's last line is a question, and what it wants.
pub fn prompt_in(tail: &str) -> Option<(Wants, String)> {
    static SECRET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(password|passphrase|\bpin\b|passcode|verification code|one-time|\botp\b|2fa|token|secret)[^\n]{0,80}[:?]\s*$")
            .expect("valid pattern")
    });
    static YES_NO: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(\[y/n\]|\(y/n\)|\[yes/no\]|\(yes/no\)|\by/n\b|continue\?|proceed\?|are you sure|press enter|press any key|\[y\]|\[n\])[^\n]{0,40}$")
            .expect("valid pattern")
    });
    // Only a line still open (no Enter after it) is asking.
    if tail.ends_with('\n') {
        return None;
    }
    let plain = strip_codes(tail);
    let line = plain.rsplit('\n').next().unwrap_or("");
    let line = line.rsplit('\r').next().unwrap_or(line).trim();
    if line.is_empty() || line.chars().count() > 240 {
        return None;
    }
    let wants = if SECRET.is_match(line) {
        Wants::Secret
    } else if YES_NO.is_match(line) {
        Wants::YesNo
    } else if line.ends_with(':') || line.ends_with('?') || line.ends_with('>') {
        Wants::Text
    } else {
        return None;
    };
    Some((wants, line.to_string()))
}

/// Why a command's output says it needs a person at a terminal, if it does.
pub fn needs_person(output: &str) -> Option<&'static str> {
    let low = output.to_lowercase();
    const SIGNS: &[(&str, &str)] = &[
        ("non tty", "it wants a terminal to sign in"),
        ("not a tty", "it wants a terminal"),
        ("no tty present", "it wants a terminal"),
        ("a terminal is required", "it wants a terminal"),
        ("cannot prompt", "it wants to ask a question"),
        (
            "cannot perform an interactive login",
            "it wants you to sign in",
        ),
        ("requires elevation", "it needs admin rights"),
        ("run as administrator", "it needs admin rights"),
        ("administrator privileges", "it needs admin rights"),
        ("must be run as root", "it needs admin rights"),
        ("permission denied (publickey", "it needs your SSH key"),
        ("authentication required", "it wants you to sign in"),
        ("please log in", "it wants you to sign in"),
        ("not logged in", "it wants you to sign in"),
        ("gh auth login", "it wants you to sign in to GitHub"),
        (
            "unauthorized: authentication required",
            "it wants you to sign in",
        ),
    ];
    SIGNS
        .iter()
        .find(|(sign, _)| low.contains(sign))
        .map(|(_, why)| *why)
}

/// The note added to a command's result when it needed you.
pub fn hand_note(why: &str) -> String {
    format!(
        "\n[Forge] This looks like a step only the person can do ({why}): a password, a sign-in, \
         admin rights or something on their screen. Don't try other ways around it. Call \
         hand_to_you with the exact command, why it's needed and how you'll check it worked; \
         the person runs it and tells you when it's done."
    )
}

/// The shells you can open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shell {
    PowerShell,
    Cmd,
    Wsl,
    /// `sh` (or `$SHELL`) where there is no Windows.
    Sh,
    /// A shell inside a running container: (docker program, container).
    Container(String, String),
}

impl Shell {
    /// From the window's word for it.
    pub fn parse(word: &str) -> Result<Shell> {
        Ok(match word {
            "powershell" => Shell::PowerShell,
            "cmd" => Shell::Cmd,
            "wsl" => Shell::Wsl,
            "sh" => Shell::Sh,
            "" => {
                if cfg!(windows) {
                    Shell::PowerShell
                } else {
                    Shell::Sh
                }
            }
            other => bail!("unknown shell {other}: use powershell, cmd, wsl or sh"),
        })
    }

    pub fn name(&self) -> String {
        match self {
            Shell::PowerShell => "PowerShell".into(),
            Shell::Cmd => "Command Prompt".into(),
            Shell::Wsl => "WSL".into(),
            Shell::Sh => "Shell".into(),
            Shell::Container(_, c) => format!("Shell in {c}"),
        }
    }

    /// The program and its arguments, with `first` run first when given
    /// (the shell stays open after it).
    pub fn argv(&self, first: Option<&str>) -> Vec<String> {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        match (self, first) {
            (Shell::PowerShell, None) => s(&["powershell.exe", "-NoLogo"]),
            (Shell::PowerShell, Some(c)) => {
                s(&["powershell.exe", "-NoLogo", "-NoExit", "-Command", c])
            }
            (Shell::Cmd, None) => s(&["cmd.exe"]),
            (Shell::Cmd, Some(c)) => s(&["cmd.exe", "/K", c]),
            (Shell::Wsl, None) => s(&["wsl.exe"]),
            (Shell::Wsl, Some(c)) => {
                let line = format!("{c}; exec bash");
                s(&["wsl.exe", "-e", "bash", "-c", &line])
            }
            (Shell::Sh, first) => {
                let sh = std::env::var("SHELL").unwrap_or_else(|_| "sh".into());
                match first {
                    None => vec![sh],
                    Some(c) => vec![sh.clone(), "-c".into(), format!("{c}; exec {sh}")],
                }
            }
            (Shell::Container(docker, name), first) => {
                let line = match first {
                    Some(c) => format!("{c}; exec $(command -v bash || command -v sh)"),
                    None => "exec $(command -v bash || command -v sh)".into(),
                };
                vec![
                    docker.clone(),
                    "exec".into(),
                    "-it".into(),
                    name.clone(),
                    "sh".into(),
                    "-c".into(),
                    line,
                ]
            }
        }
    }
}

/// What a shell to open is for.
pub struct ShellAsk {
    pub shell: Shell,
    /// The folder it starts in (on this PC).
    pub folder: std::path::PathBuf,
    /// A command it runs first, then stays open.
    pub first: Option<String>,
    pub task_id: Option<i64>,
    pub epic_id: Option<i64>,
    /// What it was opened for, for the history: a tool's or saved
    /// command's name, or empty.
    pub source: String,
}

/// Open one of your shells in a real terminal; its session.
pub fn open_shell(ask: ShellAsk, secrets: Option<Arc<Secrets>>) -> Result<u64> {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    if open_shells() >= MAX_SHELLS {
        bail!("{MAX_SHELLS} shells are open already: close one first");
    }
    if !ask.folder.is_dir() {
        bail!("{} is not a folder on this PC", ask.folder.display());
    }
    let argv = match (&ask.shell, ask.first.as_deref()) {
        // cmd.exe reads `/K` with its own quoting rules, not the ones the
        // terminal quotes arguments with, so a first command with quotes
        // in it (a conda activate line, a quoted file) goes in a batch
        // file instead.
        (Shell::Cmd, Some(c)) if cfg!(windows) && c.contains('"') => {
            let script = cmd_script(c)?;
            vec![
                "cmd.exe".to_string(),
                "/K".to_string(),
                script.display().to_string(),
            ]
        }
        _ => ask.shell.argv(ask.first.as_deref()),
    };
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })
        .context("opening a terminal")?;
    let mut cmd = CommandBuilder::new(&argv[0]);
    cmd.args(&argv[1..]);
    cmd.cwd(&ask.folder);
    // Your shells don't get Forge's own keys either.
    for (k, _) in std::env::vars() {
        if k.starts_with("FORGE_SECRET_") || k == "BW_SESSION" || k == "BWS_ACCESS_TOKEN" {
            cmd.env_remove(k);
        }
    }
    cmd.env("TERM", "xterm-256color");
    let mut child = pair
        .slave
        .spawn_command(cmd)
        .with_context(|| format!("starting {}", argv[0]))?;
    drop(pair.slave);
    let mut reader = pair
        .master
        .try_clone_reader()
        .context("reading the terminal")?;
    let writer = pair
        .master
        .take_writer()
        .context("writing to the terminal")?;
    let killer = Mutex::new(child.clone_killer());
    let pid = child.process_id();
    let master = Mutex::new(pair.master);
    let (place, contained) = match &ask.shell {
        Shell::Container(_, name) => (name.clone(), true),
        _ => (ask.folder.display().to_string(), false),
    };
    let title = match &ask.first {
        Some(c) => format!("{} · {c}", ask.shell.name()),
        None => ask.shell.name(),
    };
    let id = open(
        New {
            kind: Kind::Shell,
            task_id: ask.task_id,
            epic_id: ask.epic_id,
            background: None,
            title,
            place,
            contained,
        },
        secrets,
    );
    with(id, |e| {
        e.info.command = ask.first.clone().unwrap_or_default();
        e.info.source = ask.source.clone();
        e.info.pid = pid;
        e.input = Some(Input::Pty(Arc::new(Mutex::new(writer))));
        e.info.terminal = true;
        e.info.accepts_input = true;
        e.resize = Some(Box::new(move |cols, rows| {
            let _ = master.locked().resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
        }));
        e.stop = Some(Box::new(move || {
            let _ = killer.locked().kill();
            // A shell can ignore the hang-up the line above sends; its
            // process group (and on Windows its children) goes too.
            if let Some(pid) = pid {
                std::thread::spawn(move || crate::tools::kill_tree(pid));
            }
        }));
    });
    // The shell's end is when its process ends: the terminal's output can
    // stay open after that while something else still holds it.
    let (read_done, output_over) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let mut buf = [0u8; 8 * 1024];
        loop {
            match std::io::Read::read(&mut reader, &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => append(id, &buf[..n]),
            }
        }
        let _ = read_done.send(());
    });
    std::thread::spawn(move || {
        let code = child.wait().ok().map(|s| s.exit_code() as i32);
        // Let the last of its output arrive first.
        let _ = output_over.recv_timeout(Duration::from_secs(2));
        end(id, code);
    });
    Ok(id)
}

/// A batch file that runs `line` (echoing it first), for `cmd.exe /K`.
/// Kept in the temp folder; ones over a day old are cleared.
pub fn cmd_script(line: &str) -> Result<std::path::PathBuf> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join("forge-shells");
    std::fs::create_dir_all(&dir).context("making a folder for the command")?;
    if let Ok(read) = std::fs::read_dir(&dir) {
        for e in read.flatten() {
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > Duration::from_secs(24 * 3600));
            if old {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = dir.join(format!("run-{}-{n}.cmd", std::process::id()));
    let shown = line.replace('%', "%%");
    let body = format!(
        "@echo off\r\necho ^> {}\r\n{line}\r\n@echo on\r\n",
        escape_echo(&shown)
    );
    std::fs::write(&path, body).context("writing the command's batch file")?;
    Ok(path)
}

/// Text safe to `echo` in a batch file: cmd's special characters escaped.
fn escape_echo(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if "&|<>^()".contains(c) {
            out.push('^');
        }
        out.push(c);
    }
    out
}

/// Open a command in a Windows Terminal window of its own (or a console
/// window where Windows Terminal is missing), in `folder`, and leave it
/// open. Only on Windows.
pub fn open_outside(folder: &std::path::Path, command: Option<&str>) -> Result<()> {
    if !folder.is_dir() {
        bail!("{} is not a folder on this PC", folder.display());
    }
    if !cfg!(windows) {
        bail!("opening a terminal window works on Windows only; use the Terminal panel");
    }
    let dir = folder.display().to_string();
    let mut wt = std::process::Command::new("wt.exe");
    wt.args(["-d", &dir, "cmd.exe"]);
    if let Some(c) = command {
        wt.args(["/K", c]);
    }
    if wt.spawn().is_ok() {
        return Ok(());
    }
    // `start` gives the new cmd.exe a console of its own; the one that
    // runs `start` needs none.
    let mut c = std::process::Command::new("cmd.exe");
    crate::quiet::NoWindow::no_window(&mut c);
    c.args(["/C", "start", "Forge", "/D", &dir, "cmd.exe"]);
    if let Some(line) = command {
        c.args(["/K", line]);
    }
    c.spawn().context("opening a console window")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_file_runs_the_line_as_typed() {
        let line = r#"python -i -c "print('a & b')" > out.txt"#;
        let path = cmd_script(line).unwrap();
        let body = std::fs::read_to_string(&path).unwrap();
        // The line itself is untouched, quotes and all; the echo of it is
        // escaped so cmd shows it rather than running parts of it.
        assert!(body.contains(&format!("\r\n{line}\r\n")));
        assert!(body.contains("echo ^> python -i -c \"print^('a ^& b'^)\" ^> out.txt\r\n"));
        assert!(body.starts_with("@echo off\r\n"));
        std::fs::remove_file(path).ok();
    }

    fn new(task: i64) -> New {
        New {
            kind: Kind::Task,
            task_id: Some(task),
            epic_id: None,
            background: None,
            title: "cargo test".into(),
            place: "/work".into(),
            contained: false,
        }
    }

    #[test]
    fn output_is_read_from_where_you_left_off() {
        let id = open(new(-7_001), None);
        append(id, b"one\ntwo\n");
        let c = read(id, 0).unwrap();
        assert_eq!(c.data, "one\ntwo\n");
        append(id, b"three");
        let c2 = read(id, c.next).unwrap();
        assert_eq!(c2.data, "three");
        assert_eq!(get(id).unwrap().last_line, "three");
        let (_, line, _) = line_for_task(-7_001).unwrap();
        assert_eq!(line, "cargo test · three");
        end(id, Some(0));
        assert!(line_for_task(-7_001).is_none());
        assert!(input(id, b"x").is_err());
    }

    #[test]
    fn a_split_character_waits_for_its_rest() {
        let id = open(new(-7_002), None);
        let e = "é".as_bytes();
        append(id, &[b'a', e[0]]);
        let c = read(id, 0).unwrap();
        assert_eq!(c.data, "a");
        append(id, &e[1..]);
        assert_eq!(read(id, c.next).unwrap().data, "é");
    }

    #[test]
    fn old_output_is_dropped_past_the_limit() {
        let id = open(new(-7_003), None);
        append(id, &vec![b'x'; KEEP_BYTES]);
        append(id, b"end");
        let c = read(id, 0).unwrap();
        assert!(c.skipped);
        assert!(c.data.ends_with("end"));
        assert_eq!(c.data.len(), KEEP_BYTES);
    }

    #[test]
    fn questions_are_spotted_and_sorted() {
        assert_eq!(
            prompt_in("Snapshot file changed. Update snapshots? [y/N] ")
                .unwrap()
                .0,
            Wants::YesNo
        );
        assert_eq!(prompt_in("Password: ").unwrap().0, Wants::Secret);
        assert_eq!(
            prompt_in("Enter verification code:").unwrap().0,
            Wants::Secret
        );
        assert_eq!(prompt_in("Project name?").unwrap().0, Wants::Text);
        assert!(
            prompt_in("Compiling foo v0.1\n").is_none(),
            "a finished line"
        );
        assert!(prompt_in("Downloading 40%").is_none());
        assert_eq!(
            prompt_in("\x1b[33mContinue? [y/N]\x1b[0m ").unwrap().1,
            "Continue? [y/N]"
        );
    }

    #[test]
    fn signs_of_needing_a_person() {
        assert!(
            needs_person("Error: Cannot perform an interactive login from a non TTY device")
                .is_some()
        );
        assert!(needs_person("The requested operation requires elevation.").is_some());
        assert!(needs_person("all 12 tests passed").is_none());
    }

    #[test]
    fn typed_text_reaches_the_pipe_and_watch_closes_when_quiet() {
        let id = open(new(-7_004), None);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        set_pipe(id, tx);
        append(id, b"Continue? [y/N] ");
        input(id, b"y\n").unwrap();
        assert_eq!(rx.try_recv().unwrap(), b"y\n");
        assert_eq!(watch(id, Duration::from_secs(60)), Watch::Wait);
        assert_eq!(watch(id, Duration::ZERO), Watch::Close);
        close_input(id);
        assert_eq!(watch(id, Duration::ZERO), Watch::Done);
        assert!(input(id, b"n\n").is_err(), "input closed");
    }

    #[test]
    fn keys_in_output_are_hidden() {
        let secrets = Arc::new(Secrets::fixed(&[("brave", "sk-abcdef0123456789")]));
        let id = open(new(-7_005), Some(secrets));
        append(id, b"token is sk-abcdef0123456789\n");
        let c = read(id, 0).unwrap();
        assert!(!c.data.contains("sk-abcdef0123456789"));
    }

    #[test]
    fn codes_are_stripped_for_cards() {
        assert_eq!(last_line("\x1b[32mok\x1b[0m\r\n\r\n"), "ok");
        assert_eq!(last_line("10%\r50%\r90%"), "90%");
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_opens_runs_and_stops() {
        let dir = std::env::temp_dir();
        let id = open_shell(
            ShellAsk {
                shell: Shell::Sh,
                folder: dir,
                first: Some("echo forge-hello".into()),
                task_id: None,
                epic_id: None,
                source: String::new(),
            },
            None,
        )
        .unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while !read(id, 0).unwrap().data.contains("forge-hello") && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(read(id, 0).unwrap().data.contains("forge-hello"));
        input(id, b"echo typed-$((1+2))\n").unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while !read(id, 0).unwrap().data.contains("typed-3") && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(read(id, 0).unwrap().data.contains("typed-3"));
        resize(id, 120, 30);
        assert!(stop(id));
        let until = Instant::now() + Duration::from_secs(10);
        while get(id).unwrap().ended.is_none() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(get(id).unwrap().ended.is_some());
    }
}
