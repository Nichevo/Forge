//! Keepers: your shells, the Code page's runs and its Python prompt keep
//! going when Forge restarts (an update, a crash, Quit and start again).
//!
//! Each shell runs under a small keeper process of its own (`forged
//! --keep <folder>`, or `forge --keep <folder>`) that holds its terminal.
//! The service talks to the keeper over a socket on 127.0.0.1 that only
//! opens with the key written in the keeper's folder, which sits in
//! Forge's data folder. When the service stops, the keeper and its shell
//! carry on; when it starts again it finds the keepers' folders, connects
//! and gets what was printed meanwhile (the last [`KEEP_BYTES`]).
//!
//! A keeper's folder holds `spec.json` (what to run and how the window
//! shows it, written by the service), `port` (written by the keeper once
//! it listens) and, after the shell ends, `end.json` and `tail.log` (its
//! exit code and its last output) for a service that wasn't there to see
//! it. A keeper nobody has connected to for [`ALONE_HOURS`] stops its
//! shell and goes.
//!
//! Frames both ways are one byte for the kind, four for the length
//! (little-endian) and the payload. From the keeper: `H` (JSON: `start`,
//! `size`, `pid`) once per connection, `O` (output bytes) and `E` (JSON:
//! `exit_code`). From the service: `I` (bytes to type), `R` (columns and
//! rows, two bytes each), `K` (stop it).

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::Locked;

/// The most output a keeper holds, from its end.
pub const KEEP_BYTES: usize = 256 * 1024;
/// A keeper nobody connects to for this long stops its shell.
pub const ALONE_HOURS: u64 = 24;
/// After its shell ends, a keeper waits this long for the service.
const WAIT_AFTER_END: Duration = Duration::from_secs(2 * 3600);
/// The first argument that makes `forged` or `forge` a keeper.
pub const ARG: &str = "--keep";

/// What a keeper runs, and what the window shows for it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Spec {
    /// The program and its arguments.
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    /// Environment variables taken away (Forge's own keys).
    #[serde(default)]
    pub env_remove: Vec<String>,
    /// The key the service connects with.
    pub key: String,
    pub title: String,
    pub place: String,
    #[serde(default)]
    pub contained: bool,
    #[serde(default)]
    pub task_id: Option<i64>,
    #[serde(default)]
    pub epic_id: Option<i64>,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub source: String,
    /// The window's own note on what it is for (the Code page's file and
    /// prompt), kept as given.
    #[serde(default)]
    pub tag: String,
    pub started: DateTime<Utc>,
}

/// How a shell ended, as the keeper wrote it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Ended {
    pub exit_code: Option<i32>,
    pub ended: DateTime<Utc>,
}

/// A new keeper's folder under `root`, with a fresh key.
pub fn new_folder(root: &Path) -> Result<(PathBuf, String)> {
    std::fs::create_dir_all(root).context("making the folder for kept shells")?;
    let hex = |n: usize| -> Result<String> {
        let mut bytes = vec![0u8; n];
        getrandom::getrandom(&mut bytes).map_err(|e| anyhow!("random bytes: {e}"))?;
        Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
    };
    let dir = root.join(hex(8)?);
    std::fs::create_dir_all(&dir).context("making a kept shell's folder")?;
    Ok((dir, hex(24)?))
}

pub fn write_spec(dir: &Path, spec: &Spec) -> Result<()> {
    let text = serde_json::to_string_pretty(spec)?;
    std::fs::write(dir.join("spec.json"), text).context("writing what the shell runs")
}

pub fn read_spec(dir: &Path) -> Result<Spec> {
    let text = std::fs::read_to_string(dir.join("spec.json"))?;
    Ok(serde_json::from_str(&text)?)
}

/// How it ended, when the keeper wrote it down.
pub fn read_end(dir: &Path) -> Option<(Ended, Vec<u8>)> {
    let text = std::fs::read_to_string(dir.join("end.json")).ok()?;
    let end = serde_json::from_str(&text).ok()?;
    let tail = std::fs::read(dir.join("tail.log")).unwrap_or_default();
    Some((end, tail))
}

/// The port a keeper listens on, once it does.
pub fn read_port(dir: &Path) -> Option<u16> {
    std::fs::read_to_string(dir.join("port"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Wait up to `wait` for a new keeper to say where it listens.
pub fn wait_for_port(dir: &Path, wait: Duration) -> Result<u16> {
    let until = Instant::now() + wait;
    loop {
        if let Some(p) = read_port(dir) {
            return Ok(p);
        }
        if let Ok(e) = std::fs::read_to_string(dir.join("failed")) {
            bail!("{}", e.trim());
        }
        if Instant::now() > until {
            bail!("the shell's keeper didn't start in time");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

// ---------- frames ----------

pub fn send(w: &mut impl Write, kind: u8, payload: &[u8]) -> std::io::Result<()> {
    let len = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    let mut head = [0u8; 5];
    head[0] = kind;
    head[1..].copy_from_slice(&len.to_le_bytes());
    w.write_all(&head)?;
    w.write_all(&payload[..len as usize])?;
    w.flush()
}

pub fn recv(r: &mut impl Read) -> std::io::Result<(u8, Vec<u8>)> {
    let mut head = [0u8; 5];
    r.read_exact(&mut head)?;
    let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > 16 * 1024 * 1024 {
        return Err(std::io::Error::other("frame too big"));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    Ok((head[0], body))
}

// ---------- the keeper ----------

#[derive(Default)]
struct Held {
    buf: VecDeque<u8>,
    /// Offset of the first byte in `buf`.
    start: u64,
    size: u64,
    ended: Option<Option<i32>>,
    /// The connected service, if any.
    client: Option<TcpStream>,
    /// Count of connections, so an old reader knows it was replaced.
    generation: u64,
    last_client: Option<Instant>,
}

impl Held {
    fn push(&mut self, bytes: &[u8]) {
        self.buf.extend(bytes);
        self.size += bytes.len() as u64;
        if self.buf.len() > KEEP_BYTES {
            let mut cut = self.buf.len() - KEEP_BYTES;
            while cut < self.buf.len() && (self.buf[cut] & 0xC0) == 0x80 {
                cut += 1;
            }
            self.buf.drain(..cut);
            self.start += cut as u64;
        }
    }

    fn from(&self, from: u64) -> (u64, Vec<u8>) {
        let from = from.max(self.start).min(self.size);
        let skip = (from - self.start) as usize;
        (from, self.buf.iter().skip(skip).copied().collect())
    }
}

/// Run as a keeper for the folder `dir`: start what its `spec.json` says
/// in a terminal and hold it until it ends and the service has heard.
/// Returns when the keeper is done.
pub fn run(dir: &Path) -> Result<()> {
    let result = serve(dir);
    if let Err(e) = &result {
        let _ = std::fs::write(dir.join("failed"), format!("{e:#}"));
    }
    result
}

fn serve(dir: &Path) -> Result<()> {
    use portable_pty::{native_pty_system, CommandBuilder, PtySize};
    let spec = read_spec(dir).context("reading what to run")?;
    let Some(program) = spec.argv.first() else {
        bail!("nothing to run");
    };
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })
        .context("opening a terminal")?;
    let mut cmd = CommandBuilder::new(program);
    cmd.args(&spec.argv[1..]);
    cmd.cwd(&spec.cwd);
    for k in &spec.env_remove {
        cmd.env_remove(k);
    }
    cmd.env("TERM", "xterm-256color");
    let mut child = pair
        .slave
        .spawn_command(cmd)
        .with_context(|| format!("starting {program}"))?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader()?;
    let writer = Arc::new(Mutex::new(pair.master.take_writer()?));
    let master = Arc::new(Mutex::new(pair.master));
    let killer = Arc::new(Mutex::new(child.clone_killer()));
    let pid = child.process_id();

    let listener = TcpListener::bind(("127.0.0.1", 0)).context("listening for Forge")?;
    let port = listener.local_addr()?.port();
    let held = Arc::new((Mutex::new(Held::default()), Condvar::new()));

    // What the shell prints goes into the buffer and to the service.
    let (read_done, output_over) = std::sync::mpsc::channel::<()>();
    {
        let held = held.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut h = held.0.locked();
                        h.push(&buf[..n]);
                        if let Some(c) = h.client.as_mut() {
                            if send(c, b'O', &buf[..n]).is_err() {
                                h.client = None;
                            }
                        }
                    }
                }
            }
            let _ = read_done.send(());
        });
    }
    // The end: write it down, tell the service if it is there.
    {
        let held = held.clone();
        let dir = dir.to_path_buf();
        std::thread::spawn(move || {
            let code = child.wait().ok().map(|s| s.exit_code() as i32);
            let _ = output_over.recv_timeout(Duration::from_secs(2));
            let (lock, cv) = &*held;
            let mut h = lock.locked();
            h.ended = Some(code);
            let tail: Vec<u8> = h.buf.iter().copied().collect();
            let _ = std::fs::write(dir.join("tail.log"), tail);
            let end = Ended {
                exit_code: code,
                ended: Utc::now(),
            };
            if let Ok(text) = serde_json::to_string(&end) {
                let _ = std::fs::write(dir.join("end.json"), text);
            }
            if let Some(c) = h.client.as_mut() {
                let body = serde_json::json!({ "exit_code": code }).to_string();
                let _ = send(c, b'E', body.as_bytes());
            }
            cv.notify_all();
        });
    }
    std::fs::write(dir.join("port"), port.to_string()).context("writing the port")?;

    listener.set_nonblocking(true)?;
    let started = Instant::now();
    let mut ended_at: Option<Instant> = None;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let ctx = Conn {
                    held: held.clone(),
                    writer: writer.clone(),
                    master: master.clone(),
                    killer: killer.clone(),
                    pid,
                    key: spec.key.clone(),
                };
                std::thread::spawn(move || ctx.handle(stream));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
        let (lock, _) = &*held;
        let (ended, has_client, last) = {
            let h = lock.locked();
            (h.ended.is_some(), h.client.is_some(), h.last_client)
        };
        if ended {
            let at = *ended_at.get_or_insert_with(Instant::now);
            // Told the service (it hangs up after the end), or waited
            // long enough for one.
            let told = !has_client && last.is_some_and(|l| l > at);
            if told || at.elapsed() > WAIT_AFTER_END {
                break;
            }
            if has_client && at.elapsed() > Duration::from_secs(10) {
                break;
            }
        } else {
            let since = last.map_or(started.elapsed(), |l| l.elapsed());
            if !has_client && since > Duration::from_secs(ALONE_HOURS * 3600) {
                let _ = killer.locked().kill();
                if let Some(pid) = pid {
                    crate::tools::kill_tree(pid);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

struct Conn {
    held: Arc<(Mutex<Held>, Condvar)>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    master: Arc<Mutex<Box<dyn portable_pty::MasterPty + Send>>>,
    killer: Arc<Mutex<Box<dyn portable_pty::ChildKiller + Send + Sync>>>,
    pid: Option<u32>,
    key: String,
}

#[derive(Deserialize)]
struct Hello {
    key: String,
    #[serde(default)]
    from: u64,
}

impl Conn {
    fn handle(self, mut stream: TcpStream) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let hello = match recv(&mut stream) {
            Ok((b'A', body)) => serde_json::from_slice::<Hello>(&body).ok(),
            _ => None,
        };
        let Some(hello) = hello.filter(|h| same(&h.key, &self.key)) else {
            return;
        };
        let _ = stream.set_read_timeout(None);
        let Ok(out) = stream.try_clone() else {
            return;
        };
        let generation = {
            let mut h = self.held.0.locked();
            let (from, bytes) = h.from(hello.from);
            let head = serde_json::json!({
                "start": h.start, "size": h.size, "from": from, "pid": self.pid,
            });
            let mut out = out;
            let ok = send(&mut out, b'H', head.to_string().as_bytes()).is_ok()
                && (bytes.is_empty() || send(&mut out, b'O', &bytes).is_ok());
            if !ok {
                return;
            }
            if let Some(code) = h.ended {
                let body = serde_json::json!({ "exit_code": code }).to_string();
                let _ = send(&mut out, b'E', body.as_bytes());
            }
            h.generation += 1;
            h.client = Some(out);
            h.last_client = Some(Instant::now());
            h.generation
        };
        while let Ok((kind, body)) = recv(&mut stream) {
            match kind {
                b'I' => {
                    let mut w = self.writer.locked();
                    let _ = w.write_all(&body);
                    let _ = w.flush();
                }
                b'R' if body.len() == 4 => {
                    let cols = u16::from_le_bytes([body[0], body[1]]);
                    let rows = u16::from_le_bytes([body[2], body[3]]);
                    let _ = self.master.locked().resize(portable_pty::PtySize {
                        rows,
                        cols,
                        pixel_width: 0,
                        pixel_height: 0,
                    });
                }
                b'K' => {
                    let _ = self.killer.locked().kill();
                    if let Some(pid) = self.pid {
                        std::thread::spawn(move || crate::tools::kill_tree(pid));
                    }
                }
                _ => {}
            }
        }
        let mut h = self.held.0.locked();
        if h.generation == generation {
            h.client = None;
            h.last_client = Some(Instant::now());
        }
    }
}

/// Compare keys without stopping at the first difference.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

// ---------- the service's side ----------

/// A connection to a keeper.
pub struct Link {
    write: Arc<Mutex<TcpStream>>,
    read: TcpStream,
    /// Where the output we get starts, and the shell's process id.
    pub from: u64,
    pub pid: Option<u32>,
}

impl Link {
    /// Connect to the keeper in `dir`, asking for output from `from` on.
    pub fn connect(dir: &Path, key: &str, from: u64) -> Result<Link> {
        let port = read_port(dir).ok_or_else(|| anyhow!("the keeper hasn't said its port"))?;
        let mut s = TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_secs(2),
        )
        .context("reaching the shell's keeper")?;
        let hello = serde_json::json!({ "key": key, "from": from });
        send(&mut s, b'A', hello.to_string().as_bytes())?;
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        let (kind, body) = recv(&mut s).context("hearing from the shell's keeper")?;
        if kind != b'H' {
            bail!("the shell's keeper answered oddly");
        }
        s.set_read_timeout(None)?;
        let head: serde_json::Value = serde_json::from_slice(&body)?;
        let write = Arc::new(Mutex::new(s.try_clone()?));
        Ok(Link {
            write,
            read: s,
            from: head["from"].as_u64().unwrap_or(0),
            pid: head["pid"].as_u64().and_then(|p| u32::try_from(p).ok()),
        })
    }

    /// Something to send frames with, from other threads.
    pub fn sender(&self) -> Sender {
        Sender(self.write.clone())
    }

    /// Read until the shell ends or the keeper goes: `on_output` gets what
    /// it prints; returns its exit code when it ended (`Err` when the
    /// keeper went without saying).
    pub fn pump(mut self, mut on_output: impl FnMut(&[u8])) -> Result<Option<i32>> {
        loop {
            let (kind, body) = recv(&mut self.read).context("the shell's keeper went away")?;
            match kind {
                b'O' => on_output(&body),
                b'E' => {
                    let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
                    let code = v["exit_code"].as_i64().and_then(|c| i32::try_from(c).ok());
                    // Hang up so the keeper knows it was heard.
                    let _ = self.read.shutdown(std::net::Shutdown::Both);
                    return Ok(code);
                }
                _ => {}
            }
        }
    }
}

/// Sends frames to a keeper.
#[derive(Clone)]
pub struct Sender(Arc<Mutex<TcpStream>>);

impl Sender {
    pub fn input(&self, bytes: &[u8]) -> Result<()> {
        send(&mut *self.0.locked(), b'I', bytes).context("the shell's keeper went away")
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let mut b = [0u8; 4];
        b[..2].copy_from_slice(&cols.to_le_bytes());
        b[2..].copy_from_slice(&rows.to_le_bytes());
        let _ = send(&mut *self.0.locked(), b'R', &b);
    }

    pub fn kill(&self) {
        let _ = send(&mut *self.0.locked(), b'K', &[]);
    }
}

/// How the service starts a keeper.
#[derive(Clone, Debug)]
pub enum Launcher {
    /// This program (or another) with `--keep <folder>`.
    Program(PathBuf),
    /// A thread in this process (tests: the shell ends with the process).
    Thread,
}

/// Start a keeper for `dir` (its `spec.json` written already).
pub fn launch(how: &Launcher, dir: &Path) -> Result<()> {
    match how {
        Launcher::Thread => {
            let dir = dir.to_path_buf();
            std::thread::spawn(move || {
                let _ = run(&dir);
            });
            Ok(())
        }
        Launcher::Program(exe) => {
            let mut cmd = std::process::Command::new(exe);
            cmd.arg(ARG)
                .arg(dir)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const DETACHED_PROCESS: u32 = 0x0000_0008;
                const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
            }
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                // Its own process group: a stop of the service's group
                // (Ctrl+C in a console) leaves it be.
                cmd.process_group(0);
            }
            let mut child = cmd.spawn().context("starting the shell's keeper")?;
            // Reap it when it ends, so it leaves no zombie behind on Unix.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        }
    }
}

/// Keeper folders under `root`, oldest first.
pub fn folders(root: &Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut all: Vec<(DateTime<Utc>, PathBuf)> = read
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .map(|p| {
            let at = read_spec(&p).map_or(DateTime::<Utc>::MIN_UTC, |s| s.started);
            (at, p)
        })
        .collect();
    all.sort();
    all.into_iter().map(|(_, p)| p).collect()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn spec(argv: &[&str], cwd: &Path) -> Spec {
        Spec {
            argv: argv.iter().map(|s| s.to_string()).collect(),
            cwd: cwd.to_path_buf(),
            env_remove: vec![],
            key: String::new(),
            title: "test".into(),
            place: cwd.display().to_string(),
            contained: false,
            task_id: None,
            epic_id: None,
            command: String::new(),
            source: String::new(),
            tag: String::new(),
            started: Utc::now(),
        }
    }

    fn start(argv: &[&str]) -> (PathBuf, String) {
        let root = std::env::temp_dir().join(format!("forge-keep-test-{}", std::process::id()));
        let (dir, key) = new_folder(&root).unwrap();
        let mut s = spec(argv, &std::env::temp_dir());
        s.key = key.clone();
        write_spec(&dir, &s).unwrap();
        launch(&Launcher::Thread, &dir).unwrap();
        wait_for_port(&dir, Duration::from_secs(10)).unwrap();
        (dir, key)
    }

    #[test]
    fn output_waits_for_whoever_connects_next() {
        let (dir, key) = start(&["sh", "-c", "echo first; read x; echo got $x"]);
        std::thread::sleep(Duration::from_millis(400));
        // The first connection goes away without hearing the end.
        let link = Link::connect(&dir, &key, 0).unwrap();
        drop(link);
        // A later one gets everything from the start, types, and hears the end.
        let link = Link::connect(&dir, &key, 0).unwrap();
        let tx = link.sender();
        tx.input(b"apple\n").unwrap();
        let mut seen = Vec::new();
        let code = link.pump(|b| seen.extend_from_slice(b)).unwrap();
        let text = String::from_utf8_lossy(&seen);
        assert!(text.contains("first"), "{text}");
        assert!(text.contains("got apple"), "{text}");
        assert_eq!(code, Some(0));
        let (end, tail) = read_end(&dir).unwrap();
        assert_eq!(end.exit_code, Some(0));
        assert!(String::from_utf8_lossy(&tail).contains("got apple"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_wrong_key_gets_nothing() {
        let (dir, key) = start(&["sh", "-c", "sleep 5"]);
        assert!(Link::connect(&dir, "nope", 0).is_err());
        let link = Link::connect(&dir, &key, 0).unwrap();
        link.sender().kill();
        assert!(link.pump(|_| {}).is_ok());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn output_from_an_offset_skips_what_was_read() {
        let (dir, key) = start(&["sh", "-c", "printf abcdef; sleep 1"]);
        std::thread::sleep(Duration::from_millis(400));
        let link = Link::connect(&dir, &key, 3).unwrap();
        assert_eq!(link.from, 3);
        let mut seen = Vec::new();
        link.pump(|b| seen.extend_from_slice(b)).unwrap();
        assert_eq!(String::from_utf8_lossy(&seen), "def");
        std::fs::remove_dir_all(&dir).ok();
    }
}
