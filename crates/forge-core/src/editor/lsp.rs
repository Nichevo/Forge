//! Language servers for the Code page: ty for Python, rust-analyzer for
//! Rust. Each runs on this PC as a program that speaks the language server
//! protocol on its standard input and output; the window's editor sends it
//! messages and reads its answers through the service (`/api/editor/lsp`),
//! which only passes them along.
//!
//! A server nobody has asked for anything for a few minutes (the window
//! was closed) is stopped. Servers live in the service's memory: a restart
//! ends them and the page starts them again.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::quiet::NoWindow;
use crate::Locked;

/// Messages kept for the window to read, from the newest.
const KEEP_MESSAGES: usize = 2000;
/// A server the window hasn't read from for this long is stopped.
pub const IDLE: Duration = Duration::from_secs(180);
/// At most this many servers at once.
pub const MAX_SERVERS: usize = 6;
/// The largest message a server may send (rust-analyzer's biggest
/// answers are a few megabytes).
const MAX_MESSAGE: usize = 64 * 1024 * 1024;
/// What a server printed on its error output, from the end.
const KEEP_STDERR: usize = 4000;

struct Server {
    id: u64,
    /// What it was started for: program, folder and environment.
    key: String,
    program: String,
    folder: PathBuf,
    input: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
    state: Mutex<State>,
    news: tokio::sync::Notify,
    kill: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

#[derive(Default)]
struct State {
    next: u64,
    messages: VecDeque<(u64, String)>,
    stderr: String,
    ended: Option<String>,
    last_read: Option<Instant>,
}

static SERVERS: LazyLock<Mutex<(u64, Vec<Arc<Server>>)>> = LazyLock::new(Mutex::default);

/// How a server is now, for the window.
#[derive(Debug, Clone, Serialize)]
pub struct Info {
    pub id: u64,
    pub program: String,
    pub folder: String,
    /// Why it stopped, once it has.
    pub ended: Option<String>,
}

/// Take one framed message (`Content-Length: n\r\n\r\n` then n bytes) off
/// the front of `buf`, if a whole one is there.
pub fn take_message(buf: &mut Vec<u8>) -> Result<Option<String>> {
    let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
        if buf.len() > 8192 {
            bail!("the language server sent a header Forge can't read");
        }
        return Ok(None);
    };
    let head = String::from_utf8_lossy(&buf[..end]).to_string();
    let len = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())
                .flatten()
        })
        .context("the language server sent a message without its length")?;
    if len > MAX_MESSAGE {
        bail!("the language server sent a message of {len} bytes, too big to pass on");
    }
    let start = end + 4;
    if buf.len() < start + len {
        return Ok(None);
    }
    let body = String::from_utf8_lossy(&buf[start..start + len]).into_owned();
    buf.drain(..start + len);
    Ok(Some(body))
}

/// A message framed for a server.
pub fn frame(body: &str) -> Vec<u8> {
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body.as_bytes());
    out
}

fn get(id: u64) -> Option<Arc<Server>> {
    SERVERS.locked().1.iter().find(|s| s.id == id).cloned()
}

fn stop_server(s: &Server) {
    if let Some(k) = s.kill.locked().take() {
        let _ = k.send(());
    }
}

/// Stop servers the window stopped reading from, and forget ended ones.
fn reap() {
    let mut g = SERVERS.locked();
    g.1.retain(|s| {
        let st = s.state.locked();
        let idle = st.last_read.is_some_and(|t| t.elapsed() > IDLE);
        let gone = st
            .ended
            .is_some()
            .then_some(())
            .and(st.last_read)
            .is_some_and(|t| t.elapsed() > Duration::from_secs(30));
        drop(st);
        if idle {
            stop_server(s);
        }
        !(idle || gone)
    });
}

/// What to start.
pub struct Start {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub folder: PathBuf,
    /// Extra environment, e.g. `VIRTUAL_ENV`.
    pub env: Vec<(String, String)>,
}

/// Start a server for a folder, or find the one already running for the
/// same program, folder and environment. Returns its number and whether
/// it was running already.
pub fn start(s: Start) -> Result<(u64, bool)> {
    reap();
    let key = format!(
        "{}|{}|{}|{:?}",
        s.program.display(),
        s.args.join(" "),
        s.folder.display(),
        s.env
    );
    {
        let g = SERVERS.locked();
        if let Some(found) =
            g.1.iter()
                .find(|x| x.key == key && x.state.locked().ended.is_none())
        {
            found.state.locked().last_read = Some(Instant::now());
            return Ok((found.id, true));
        }
        if g.1
            .iter()
            .filter(|x| x.state.locked().ended.is_none())
            .count()
            >= MAX_SERVERS
        {
            bail!("{MAX_SERVERS} language servers are running already: close some files' folders, or wait a few minutes");
        }
    }
    if !s.folder.is_dir() {
        bail!("{} is not a folder on this PC", s.folder.display());
    }
    let mut cmd = tokio::process::Command::new(&s.program);
    cmd.no_window();
    cmd.args(&s.args)
        .current_dir(&s.folder)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // Language servers don't get Forge's own keys.
    for (k, _) in std::env::vars() {
        if k.starts_with("FORGE_SECRET_") || k == "BW_SESSION" || k == "BWS_ACCESS_TOKEN" {
            cmd.env_remove(k);
        }
    }
    for (k, v) in &s.env {
        cmd.env(k, v);
    }
    let name = s
        .program
        .file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut child = cmd
        .spawn()
        .with_context(|| format!("starting {}", s.program.display()))?;
    let mut stdin = child.stdin.take().context("no input to the server")?;
    let mut stdout = child.stdout.take().context("no output from the server")?;
    let mut stderr = child.stderr.take().context("no errors from the server")?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (kill_tx, kill_rx) = tokio::sync::oneshot::channel::<()>();
    let id = {
        let mut g = SERVERS.locked();
        g.0 += 1;
        let id = g.0;
        g.1.push(Arc::new(Server {
            id,
            key,
            program: name,
            folder: s.folder.clone(),
            input: tx,
            state: Mutex::new(State {
                last_read: Some(Instant::now()),
                ..State::default()
            }),
            news: tokio::sync::Notify::new(),
            kill: Mutex::new(Some(kill_tx)),
        }));
        id
    };
    tokio::spawn(async move {
        while let Some(bytes) = rx.recv().await {
            if stdin.write_all(&bytes).await.is_err() || stdin.flush().await.is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match stderr.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let Some(s) = get(id) else { break };
                    let mut st = s.state.locked();
                    st.stderr.push_str(&String::from_utf8_lossy(&buf[..n]));
                    if st.stderr.len() > KEEP_STDERR {
                        let cut = st.stderr.len() - KEEP_STDERR;
                        let cut = (cut..st.stderr.len())
                            .find(|i| st.stderr.is_char_boundary(*i))
                            .unwrap_or(0);
                        st.stderr.drain(..cut);
                    }
                }
            }
        }
    });
    tokio::spawn(async move {
        let mut pending: Vec<u8> = Vec::new();
        let mut buf = vec![0u8; 64 * 1024];
        let why = loop {
            match stdout.read(&mut buf).await {
                Ok(0) => break None,
                Err(e) => break Some(format!("reading it failed: {e}")),
                Ok(n) => {
                    pending.extend_from_slice(&buf[..n]);
                    let Some(s) = get(id) else { break None };
                    loop {
                        match take_message(&mut pending) {
                            Ok(Some(m)) => push(&s, m),
                            Ok(None) => break,
                            Err(e) => {
                                pending.clear();
                                push_ended(&s, format!("{e:#}"));
                                break;
                            }
                        }
                    }
                }
            }
        };
        let _ = why;
    });
    tokio::spawn(async move {
        let code = tokio::select! {
            r = child.wait() => r.ok().and_then(|s| s.code()),
            _ = kill_rx => { let _ = child.kill().await; None }
        };
        if let Some(s) = get(id) {
            // Let the last of its error output arrive.
            tokio::time::sleep(Duration::from_millis(200)).await;
            let err = s.state.locked().stderr.trim().to_string();
            let last = err.lines().rev().take(6).collect::<Vec<_>>();
            let tail: String = last.into_iter().rev().collect::<Vec<_>>().join("\n");
            let why = match code {
                Some(0) | None => "it stopped".to_string(),
                Some(c) => format!("it stopped with code {c}"),
            };
            push_ended(
                &s,
                if tail.is_empty() {
                    why
                } else {
                    format!("{why}: {tail}")
                },
            );
        }
    });
    Ok((id, false))
}

fn push(s: &Server, m: String) {
    let mut st = s.state.locked();
    st.next += 1;
    let n = st.next;
    st.messages.push_back((n, m));
    while st.messages.len() > KEEP_MESSAGES {
        st.messages.pop_front();
    }
    drop(st);
    s.news.notify_waiters();
}

fn push_ended(s: &Server, why: String) {
    let mut st = s.state.locked();
    if st.ended.is_none() {
        st.ended = Some(why);
    }
    drop(st);
    s.news.notify_waiters();
}

/// Send the server one message (JSON text).
pub fn send(id: u64, body: &str) -> Result<()> {
    let s = get(id).context("that language server has stopped: reopen the file")?;
    if let Some(why) = s.state.locked().ended.clone() {
        bail!("the language server {why}");
    }
    s.input
        .send(frame(body))
        .map_err(|_| anyhow::anyhow!("the language server has stopped"))
}

/// What the server sent after message `after`, waiting up to `wait` for
/// something new. Also says why it ended, once it has.
pub async fn read(
    id: u64,
    after: u64,
    wait: Duration,
) -> Result<(Vec<(u64, String)>, Option<String>)> {
    let s = get(id).context("that language server has stopped: reopen the file")?;
    let deadline = Instant::now() + wait;
    loop {
        let news = s.news.notified();
        {
            let mut st = s.state.locked();
            st.last_read = Some(Instant::now());
            let out: Vec<(u64, String)> = st
                .messages
                .iter()
                .filter(|(n, _)| *n > after)
                .cloned()
                .collect();
            if !out.is_empty() || st.ended.is_some() || Instant::now() >= deadline {
                return Ok((out, st.ended.clone()));
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let _ = tokio::time::timeout(left, news).await;
    }
}

/// Stop a server.
pub fn stop(id: u64) -> bool {
    let Some(s) = get(id) else { return false };
    stop_server(&s);
    true
}

/// The servers running now.
pub fn list() -> Vec<Info> {
    reap();
    SERVERS
        .locked()
        .1
        .iter()
        .map(|s| Info {
            id: s.id,
            program: s.program.clone(),
            folder: s.folder.display().to_string(),
            ended: s.state.locked().ended.clone(),
        })
        .collect()
}

/// The program and arguments that serve a language, if it is on this PC.
pub fn server_for(language: &str, env: Option<&Path>) -> Option<(PathBuf, Vec<String>)> {
    match language {
        "python" => super::find_program("ty", env).map(|p| (p, vec!["server".into()])),
        "rust" => super::find_program("rust-analyzer", env).map(|p| (p, vec![])),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_split_and_join() {
        let mut buf = frame("{\"a\":1}");
        buf.extend(frame("{\"b\":2}"));
        let whole = buf.clone();
        // Arrives in pieces.
        let mut pending: Vec<u8> = Vec::new();
        let mut got = Vec::new();
        for chunk in whole.chunks(5) {
            pending.extend_from_slice(chunk);
            while let Some(m) = take_message(&mut pending).unwrap() {
                got.push(m);
            }
        }
        assert_eq!(got, ["{\"a\":1}", "{\"b\":2}"]);
        assert!(pending.is_empty());
        // Headers in any case, with a content type too.
        let mut b = b"content-length: 2\r\nContent-Type: x\r\n\r\n{}".to_vec();
        assert_eq!(take_message(&mut b).unwrap().as_deref(), Some("{}"));
        let mut bad = b"Content-Type: x\r\n\r\n{}".to_vec();
        assert!(take_message(&mut bad).is_err());
    }

    /// A pretend server: a shell loop that echoes each framed message.
    #[cfg(unix)]
    #[tokio::test]
    async fn passes_messages_both_ways() {
        let dir = std::env::temp_dir();
        let (id, again) = start(Start {
            program: PathBuf::from("cat"),
            args: vec![],
            folder: dir.clone(),
            env: vec![],
        })
        .unwrap();
        assert!(!again);
        let (id2, again) = start(Start {
            program: PathBuf::from("cat"),
            args: vec![],
            folder: dir,
            env: vec![],
        })
        .unwrap();
        assert!(again);
        assert_eq!(id, id2);
        send(id, "{\"jsonrpc\":\"2.0\",\"id\":1}").unwrap();
        send(id, "{\"x\":\"é\"}").unwrap();
        let mut got = Vec::new();
        let mut after = 0;
        while got.len() < 2 {
            let (m, ended) = read(id, after, Duration::from_secs(5)).await.unwrap();
            assert!(ended.is_none());
            for (n, body) in m {
                after = n;
                got.push(body);
            }
        }
        assert_eq!(got, ["{\"jsonrpc\":\"2.0\",\"id\":1}", "{\"x\":\"é\"}"]);
        assert!(stop(id));
        let (_, ended) = read(id, after, Duration::from_secs(5)).await.unwrap();
        assert!(ended.is_some());
    }
}
