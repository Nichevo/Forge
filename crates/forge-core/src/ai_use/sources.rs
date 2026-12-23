//! Readers for what other programs leave behind: who is connected to
//! Ollama (`netstat -ano`), Ollama's own log, InvokeAI's queue, Docker's
//! containers and the Windows event log. Each takes the text a program
//! printed and returns plain facts, so they can be tested without the
//! programs.

use chrono::{DateTime, NaiveDateTime, Utc};
use serde_json::Value;

// ---------- netstat ----------

/// One TCP connection that involves the model server's port.
#[derive(Debug, Clone, PartialEq)]
pub struct PortConn {
    /// The client's side: its address and port.
    pub client_ip: String,
    pub client_port: u16,
    /// The program that owns this side of the connection.
    pub pid: u32,
    /// True when this row is the server's side (the model server owns it):
    /// then `client_ip` is the caller's address and `pid` is the server.
    pub server_side: bool,
}

fn split_addr(a: &str) -> Option<(String, u16)> {
    let i = a.rfind(':')?;
    let port = a[i + 1..].parse().ok()?;
    let ip = a[..i]
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    Some((ip, port))
}

/// Established connections to or from `port`, from `netstat -ano` (Windows).
pub fn parse_netstat(text: &str, port: u16) -> Vec<PortConn> {
    let mut out = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 5 || f[0] != "TCP" || f[3] != "ESTABLISHED" {
            continue;
        }
        let (Some((lip, lport)), Some((fip, fport)), Ok(pid)) =
            (split_addr(f[1]), split_addr(f[2]), f[4].parse::<u32>())
        else {
            continue;
        };
        if fport == port && lport != port {
            out.push(PortConn {
                client_ip: lip,
                client_port: lport,
                pid,
                server_side: false,
            });
        } else if lport == port && fport != port {
            out.push(PortConn {
                client_ip: fip,
                client_port: fport,
                pid,
                server_side: true,
            });
        }
    }
    out
}

/// True for loopback addresses.
pub fn is_loopback(ip: &str) -> bool {
    ip.starts_with("127.") || ip == "::1" || ip == "0:0:0:0:0:0:0:1"
}

/// True for the private ranges Docker and WSL hand out (172.16-31.x).
pub fn is_docker_range(ip: &str) -> bool {
    let mut p = ip.split('.');
    p.next() == Some("172")
        && p.next()
            .and_then(|x| x.parse::<u8>().ok())
            .is_some_and(|x| (16..=31).contains(&x))
}

/// Programs that carry a Docker container's (or WSL's) traffic to Windows.
pub fn is_docker_relay(process: &str) -> bool {
    let p = process.to_ascii_lowercase();
    [
        "com.docker.backend",
        "com.docker.proxy",
        "vpnkit",
        "wslrelay",
        "docker-proxy",
        "vmmem",
        "wslhost",
    ]
    .iter()
    .any(|n| p.starts_with(n))
}

/// A short, stable name for a program from its executable name and command
/// line: `newsletter.exe`, or `python main.py` for a script.
pub fn program_key(exe: &str, args: &[String]) -> String {
    let base = exe
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(exe)
        .to_ascii_lowercase();
    let stem = base.trim_end_matches(".exe");
    let interpreters = [
        "python",
        "python3",
        "pythonw",
        "node",
        "deno",
        "bun",
        "java",
        "uv",
        "pwsh",
        "powershell",
    ];
    if interpreters
        .iter()
        .any(|i| stem == *i || stem.starts_with("python3."))
    {
        let script = args
            .iter()
            .skip(1)
            .find(|a| {
                !a.starts_with('-') && (a.contains('.') || a.contains('/') || a.contains('\\'))
            })
            .map(|a| a.rsplit(['\\', '/']).next().unwrap_or(a).to_string());
        if let Some(s) = script {
            return format!("{stem} {s}");
        }
    }
    base
}

// ---------- Ollama's log ----------

/// A line in Ollama's log that says something went wrong with a model.
#[derive(Debug, Clone, PartialEq)]
pub struct LogFinding {
    pub at: Option<DateTime<Utc>>,
    /// `out_of_vram`, `out_of_memory` or `model_crash`.
    pub kind: &'static str,
    pub summary: String,
    pub line: String,
}

pub(crate) fn logfmt<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("{key}=");
    let mut from = 0;
    while let Some(i) = line[from..].find(&pat) {
        let start = from + i;
        if start == 0 || line.as_bytes()[start - 1] == b' ' {
            let rest = &line[start + pat.len()..];
            return Some(if let Some(r) = rest.strip_prefix('"') {
                r.split('"').next().unwrap_or("")
            } else {
                rest.split(' ').next().unwrap_or("")
            });
        }
        from = start + pat.len();
    }
    None
}

/// What went wrong in a stretch of Ollama's `server.log`. Lines its
/// model runner prints (a CUDA error, say) carry no time of their own, so
/// they take the time of the last line before them that has one: from
/// this stretch, or `last` from the stretch before. Without that, the same
/// old line would look new each time Forge starts and reads the log again.
/// Returns the findings and the last time seen.
pub fn ollama_log_findings(
    text: &str,
    mut last: Option<DateTime<Utc>>,
) -> (Vec<LogFinding>, Option<DateTime<Utc>>) {
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(t) = logfmt(line, "time")
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.with_timezone(&Utc))
        {
            last = Some(t);
        }
        if let Some(mut f) = parse_ollama_log_line(line) {
            if f.at.is_none() {
                f.at = last;
            }
            out.push(f);
        }
    }
    (out, last)
}

/// What a line of Ollama's `server.log` says went wrong, if anything.
pub fn parse_ollama_log_line(line: &str) -> Option<LogFinding> {
    let l = line.to_ascii_lowercase();
    let at = logfmt(line, "time")
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&Utc));
    let level = logfmt(line, "level").unwrap_or("");
    let msg = logfmt(line, "msg").unwrap_or(line.trim());
    let err = logfmt(line, "error");
    let text = match err {
        Some(e) if !e.is_empty() => format!("{msg}: {e}"),
        _ => msg.to_string(),
    };
    let kind = if l.contains("out of memory")
        && (l.contains("cuda")
            || l.contains("vram")
            || l.contains("gpu")
            || l.contains("cudamalloc"))
    {
        "out_of_vram"
    } else if l.contains("requires more system memory")
        || (l.contains("out of memory") && level.eq_ignore_ascii_case("error"))
    {
        "out_of_memory"
    } else if l.contains("runner process has terminated")
        || l.contains("llama runner terminated")
        || l.contains("runner process no longer running")
        || (l.contains("cuda error") && !l.contains("out of memory"))
        || (level.eq_ignore_ascii_case("error") && l.contains("exit status"))
    {
        "model_crash"
    } else {
        return None;
    };
    Some(LogFinding {
        at,
        kind,
        summary: text.chars().take(300).collect(),
        line: line.chars().take(1000).collect(),
    })
}

// ---------- InvokeAI ----------

/// One item of InvokeAI's session queue.
#[derive(Debug, Clone, PartialEq)]
pub struct InvokeItem {
    pub item_id: i64,
    /// pending, in_progress, completed, failed or canceled.
    pub status: String,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
    pub model: Option<String>,
}

/// InvokeAI keeps times in SQLite's `YYYY-MM-DD HH:MM:SS(.fff)`, in UTC;
/// newer versions may send RFC 3339.
pub fn parse_loose_time(s: &str) -> Option<DateTime<Utc>> {
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.with_timezone(&Utc));
    }
    for f in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
    ] {
        if let Ok(t) = NaiveDateTime::parse_from_str(s, f) {
            return Some(t.and_utc());
        }
    }
    None
}

/// The main model a graph uses: the first `{"name": .., "type": "main"}`,
/// or else the first model object with a name.
fn find_model(v: &Value) -> Option<String> {
    fn walk<'a>(v: &'a Value, main: &mut Option<&'a str>, any: &mut Option<&'a str>) {
        match v {
            Value::Object(m) => {
                if let Some(name) = m.get("name").and_then(Value::as_str) {
                    let is_model =
                        m.contains_key("base") && (m.contains_key("key") || m.contains_key("type"));
                    if is_model {
                        if m.get("type").and_then(Value::as_str) == Some("main") && main.is_none() {
                            *main = Some(name);
                        } else if any.is_none() {
                            *any = Some(name);
                        }
                    }
                }
                for x in m.values() {
                    walk(x, main, any);
                }
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, main, any)),
            _ => {}
        }
    }
    let (mut main, mut any) = (None, None);
    walk(v, &mut main, &mut any);
    main.or(any).map(str::to_string)
}

/// Queue items from `/api/v1/queue/default/list_all` (an array) or
/// `/list` (`{"items": [...]}`).
pub fn parse_invoke_queue(v: &Value) -> Vec<InvokeItem> {
    let items = v
        .as_array()
        .or_else(|| v.get("items").and_then(Value::as_array));
    items
        .map(|a| a.iter().filter_map(parse_invoke_item).collect())
        .unwrap_or_default()
}

pub fn parse_invoke_item(v: &Value) -> Option<InvokeItem> {
    let t = |k: &str| v.get(k).and_then(Value::as_str).and_then(parse_loose_time);
    let error = [v.get("error_message"), v.get("error_type"), v.get("error")]
        .into_iter()
        .flatten()
        .find_map(|e| e.as_str().filter(|s| !s.is_empty()))
        .map(|s| s.chars().take(300).collect());
    Some(InvokeItem {
        item_id: v.get("item_id")?.as_i64()?,
        status: v.get("status")?.as_str()?.to_ascii_lowercase(),
        started_at: t("started_at"),
        completed_at: t("completed_at"),
        error,
        model: v
            .get("session")
            .and_then(find_model)
            .or_else(|| v.get("field_values").and_then(find_model)),
    })
}

// ---------- Docker ----------

/// One container, from `docker inspect`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Container {
    pub name: String,
    pub image: String,
    /// running, exited, restarting…
    pub status: String,
    pub oom_killed: bool,
    pub exit_code: i64,
    pub restart_count: i64,
    pub finished_at: Option<DateTime<Utc>>,
    pub started_at: Option<DateTime<Utc>>,
    /// Asked for the GPU (`--gpus`).
    pub uses_gpu: bool,
    /// Its settings point at Ollama (OLLAMA_BASE_URL, port 11434…).
    pub calls_ollama: bool,
    /// Host ports it publishes, such as 3000 or 9090.
    pub ports: Vec<u16>,
}

/// Containers from `docker inspect` (a JSON array).
pub fn parse_docker_inspect(v: &Value) -> Vec<Container> {
    let Some(list) = v.as_array() else {
        return Vec::new();
    };
    list.iter()
        .map(|c| {
            let state = &c["State"];
            let env: Vec<&str> = c["Config"]["Env"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let mut ports: Vec<u16> = c["HostConfig"]["PortBindings"]
                .as_object()
                .map(|m| {
                    m.values()
                        .filter_map(Value::as_array)
                        .flatten()
                        .filter_map(|b| b["HostPort"].as_str().and_then(|p| p.parse().ok()))
                        .collect()
                })
                .unwrap_or_default();
            ports.sort_unstable();
            ports.dedup();
            let year_one = |t: Option<DateTime<Utc>>| t.filter(|t| t.timestamp() > 0);
            Container {
                name: c["Name"]
                    .as_str()
                    .unwrap_or("")
                    .trim_start_matches('/')
                    .to_string(),
                image: c["Config"]["Image"].as_str().unwrap_or("").to_string(),
                status: state["Status"].as_str().unwrap_or("").to_string(),
                oom_killed: state["OOMKilled"].as_bool().unwrap_or(false),
                exit_code: state["ExitCode"].as_i64().unwrap_or(0),
                restart_count: c["RestartCount"].as_i64().unwrap_or(0),
                finished_at: year_one(state["FinishedAt"].as_str().and_then(parse_loose_time)),
                started_at: year_one(state["StartedAt"].as_str().and_then(parse_loose_time)),
                uses_gpu: c["HostConfig"]["DeviceRequests"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty())
                    || env
                        .iter()
                        .any(|e| e.starts_with("NVIDIA_VISIBLE_DEVICES=") && !e.ends_with("=void")),
                calls_ollama: env.iter().any(|e| {
                    let e = e.to_ascii_uppercase();
                    e.starts_with("OLLAMA_BASE_URL")
                        || e.starts_with("OLLAMA_API_BASE")
                        || e.starts_with("OLLAMA_HOST")
                        || e.contains(":11434")
                }),
                ports,
            }
        })
        .collect()
}

/// A friendly name for well-known containers and programs.
pub fn friendly_name(key: &str) -> Option<&'static str> {
    let k = key.to_ascii_lowercase();
    let k = k.rsplit(':').next().unwrap_or(&k);
    [
        ("open-webui", "Open WebUI"),
        ("openwebui", "Open WebUI"),
        ("invokeai", "InvokeAI"),
        ("invoke", "InvokeAI"),
        ("comfyui", "ComfyUI"),
        ("sglang", "SGLang"),
        ("vllm", "vLLM"),
        ("anythingllm", "AnythingLLM"),
        ("librechat", "LibreChat"),
        ("lm studio", "LM Studio"),
        ("lmstudio", "LM Studio"),
        ("continue", "Continue"),
        ("code.exe", "VS Code"),
        ("msedgewebview2", "A desktop app"),
    ]
    .iter()
    .find(|(n, _)| k.contains(n))
    .map(|(_, f)| *f)
}

// ---------- Windows event log ----------

/// One event from `wevtutil qe ... /f:RenderedXml`.
#[derive(Debug, Clone, PartialEq)]
pub struct WinEvent {
    pub at: DateTime<Utc>,
    pub provider: String,
    pub id: u32,
    pub record: u64,
    /// 1 critical, 2 error, 3 warning, 4 information (0 also means
    /// information).
    pub level: u8,
    pub message: String,
}

fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = s.find(start)? + start.len();
    let j = s[i..].find(end)? + i;
    Some(&s[i..j])
}

fn attr<'a>(s: &'a str, tag: &str, name: &str) -> Option<&'a str> {
    let i = s.find(&format!("<{tag} "))?;
    let rest = &s[i..];
    let end = rest.find('>')?;
    let head = &rest[..end];
    let k = head.find(&format!("{name}="))? + name.len() + 1;
    let q = head[k..].chars().next()?;
    let v = &head[k + 1..];
    Some(&v[..v.find(q)?])
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#13;", "")
        .replace("&#10;", "\n")
        .replace("&amp;", "&")
}

/// Events from wevtutil's XML. The text is a run of `<Event>` elements.
pub fn parse_events_xml(text: &str) -> Vec<WinEvent> {
    text.split("<Event ")
        .skip(1)
        .filter_map(|e| {
            let e = format!("<Event {e}");
            let id = between(&e, "<EventID", "</EventID>")?
                .rsplit('>')
                .next()?
                .trim()
                .parse()
                .ok()?;
            let at = parse_loose_time(attr(&e, "TimeCreated", "SystemTime")?)?;
            let provider = attr(&e, "Provider", "Name").unwrap_or("").to_string();
            let record = between(&e, "<EventRecordID>", "</EventRecordID>")
                .and_then(|r| r.trim().parse().ok())
                .unwrap_or(0);
            let message = between(&e, "<Message>", "</Message>")
                .map(unescape)
                .or_else(|| {
                    let data: Vec<String> = e
                        .split("<Data")
                        .skip(1)
                        .filter_map(|d| {
                            d.split_once('>')
                                .and_then(|(_, r)| r.split("</Data>").next())
                                .map(unescape)
                        })
                        .filter(|d| !d.trim().is_empty())
                        .collect();
                    (!data.is_empty()).then(|| data.join(" · "))
                })
                .unwrap_or_default();
            let level = between(&e, "<Level>", "</Level>")
                .and_then(|l| l.trim().parse().ok())
                .unwrap_or(4);
            Some(WinEvent {
                at,
                provider,
                id,
                record,
                level,
                message: message.trim().chars().take(1500).collect(),
            })
        })
        .collect()
}

/// Programs whose crashes count as AI crashes.
const AI_PROGRAMS: &[&str] = &[
    "ollama",
    "llama",
    "python",
    "invokeai",
    "docker",
    "forge",
    "comfy",
    "lm studio",
    "lmstudio",
    "vllm",
    "sglang",
    "open-webui",
    "wsl",
    "vmmem",
    "koboldcpp",
    "nvidia",
];

/// What kind of problem an event is, in Forge's words, or `None` when it
/// has nothing to do with running models.
pub fn classify_event(e: &WinEvent) -> Option<(&'static str, String)> {
    let p = e.provider.to_ascii_lowercase();
    let first = e.message.lines().next().unwrap_or("").trim().to_string();
    let m = e.message.to_ascii_lowercase();
    if p == "nvlddmkm" {
        return Some(if e.id == 153 {
            (
                "driver_reset",
                "The NVIDIA driver reset the GPU after it stopped responding.".to_string(),
            )
        } else {
            (
                "gpu_error",
                format!(
                    "NVIDIA driver error (event {}): {}",
                    e.id,
                    first.chars().take(200).collect::<String>()
                ),
            )
        });
    }
    if (p == "display" && e.id == 4101)
        || (p.contains("display") && m.contains("stopped responding"))
    {
        return Some((
            "driver_reset",
            "The display driver stopped responding and Windows restarted it (a TDR).".into(),
        ));
    }
    if p.contains("whea") {
        return Some((
            "hardware_error",
            format!(
                "Windows logged a hardware error: {}",
                first.chars().take(200).collect::<String>()
            ),
        ));
    }
    if p.contains("resource-exhaustion") && e.id == 2004 {
        return Some(("out_of_memory", "Windows ran low on memory.".into()));
    }
    if p.contains("kernel-power") && e.id == 41 {
        return Some((
            "pc_restart",
            "The PC restarted without shutting down cleanly (it froze, lost power or crashed)."
                .into(),
        ));
    }
    if (p == "bugcheck" && e.id == 1001) || (p.contains("wer-systemerrorreporting") && e.id == 1001)
    {
        return Some((
            "blue_screen",
            format!(
                "Windows stopped with a blue screen: {}",
                first.chars().take(200).collect::<String>()
            ),
        ));
    }
    if (p == "application error" && e.id == 1000) || (p == "application hang" && e.id == 1002) {
        let app = e
            .message
            .split([' ', ',', ':'])
            .find(|w| w.to_ascii_lowercase().ends_with(".exe"))
            .unwrap_or("")
            .to_string();
        let al = app.to_ascii_lowercase();
        if AI_PROGRAMS.iter().any(|n| al.contains(n)) {
            let verb = if e.id == 1002 {
                "stopped responding"
            } else {
                "crashed"
            };
            return Some((
                "app_crash",
                format!(
                    "{} {verb}.",
                    if app.is_empty() { "A program" } else { &app }
                ),
            ));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn runner_lines_take_the_time_of_the_line_before() {
        let text = "time=2026-12-08T09:00:00.000Z level=INFO msg=\"loading model\"\n\
                    CUDA error: out of memory\n\
                    cudaMalloc failed: out of memory\n";
        let (found, last) = ollama_log_findings(text, None);
        assert_eq!(found.len(), 2);
        let at: DateTime<Utc> = "2026-12-08T09:00:00Z".parse().unwrap();
        assert!(found.iter().all(|f| f.at == Some(at)));
        assert_eq!(last, Some(at));
        // The next stretch carries on from the last time seen.
        let (found, _) = ollama_log_findings("CUDA error: out of memory\n", last);
        assert_eq!(found[0].at, Some(at));
    }

    #[test]
    fn netstat_finds_both_sides() {
        let t = "Active Connections\n\n  Proto  Local Address          Foreign Address        State           PID\n  TCP    127.0.0.1:50123        127.0.0.1:11434        ESTABLISHED     4242\n  TCP    127.0.0.1:11434        127.0.0.1:50123        ESTABLISHED     900\n  TCP    0.0.0.0:11434          0.0.0.0:0              LISTENING       900\n  TCP    192.168.1.5:11434      192.168.1.9:61000      ESTABLISHED     900\n  TCP    [::1]:50200            [::1]:11434            TIME_WAIT       0\n  UDP    0.0.0.0:11434          *:*                                    900\n";
        let c = parse_netstat(t, 11434);
        assert_eq!(c.len(), 3);
        assert_eq!(
            c[0],
            PortConn {
                client_ip: "127.0.0.1".into(),
                client_port: 50123,
                pid: 4242,
                server_side: false
            }
        );
        assert!(c[1].server_side && c[2].client_ip == "192.168.1.9");
        assert!(
            is_docker_range("172.17.0.3")
                && !is_docker_range("172.32.0.1")
                && !is_docker_range("10.0.0.1")
        );
        assert!(is_loopback("::1"));
    }

    #[test]
    fn programs_get_short_names() {
        assert_eq!(
            program_key("C:\\Apps\\Newsletter.exe", &[]),
            "newsletter.exe"
        );
        let args = vec![
            "python.exe".to_string(),
            "-u".into(),
            "C:\\jobs\\newsletter\\main.py".into(),
        ];
        assert_eq!(
            program_key("C:\\Python312\\python.exe", &args),
            "python main.py"
        );
        assert!(is_docker_relay("com.docker.backend.exe"));
        assert_eq!(friendly_name("docker:open-webui"), Some("Open WebUI"));
    }

    #[test]
    fn ollama_log_problems() {
        let oom = r#"time=2026-12-08T14:46:02.123+13:00 level=ERROR source=sched.go:455 msg="error loading llama server" error="llama runner process has terminated: cudaMalloc failed: out of memory""#;
        let f = parse_ollama_log_line(oom).unwrap();
        assert_eq!(f.kind, "out_of_vram");
        assert_eq!(f.at.unwrap().to_rfc3339(), "2026-12-08T01:46:02.123+00:00");
        let crash = r#"time=2026-12-07T21:12:00.000+13:00 level=ERROR source=server.go:1 msg="llama runner terminated" error="exit status 0xc0000409""#;
        assert_eq!(parse_ollama_log_line(crash).unwrap().kind, "model_crash");
        let mem = r#"time=2026-12-07T21:12:00.000+13:00 level=WARN msg="model requires more system memory (40 GiB) than is available (12 GiB)""#;
        assert_eq!(parse_ollama_log_line(mem).unwrap().kind, "out_of_memory");
        assert!(parse_ollama_log_line(
            "[GIN] 2026/12/08 - 14:00:00 | 200 |  1.2s | 127.0.0.1 | POST \"/api/chat\""
        )
        .is_none());
        assert!(parse_ollama_log_line(
            r#"time=2026-12-07T21:12:00.000+13:00 level=INFO msg="loaded runners" count=1"#
        )
        .is_none());
    }

    #[test]
    fn invoke_queue_items() {
        let v = json!({"items": [
            {"item_id": 7, "status": "completed", "started_at": "2026-12-08 06:09:01.250", "completed_at": "2026-12-08 06:09:31",
             "session": {"graph": {"nodes": {"a": {"type": "main_model_loader", "model": {"key": "k1", "name": "FLUX.1 schnell", "base": "flux", "type": "main"}},
                                              "b": {"vae": {"key": "k2", "name": "ae", "base": "flux", "type": "vae"}}}}}},
            {"item_id": 8, "status": "FAILED", "started_at": null, "error_type": "OutOfMemoryError", "error_message": "CUDA out of memory"},
            {"nope": 1}]});
        let items = parse_invoke_queue(&v);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].model.as_deref(), Some("FLUX.1 schnell"));
        assert_eq!(
            items[0].started_at.unwrap().to_rfc3339(),
            "2026-12-08T06:09:01.250+00:00"
        );
        assert_eq!(items[1].status, "failed");
        assert_eq!(items[1].error.as_deref(), Some("CUDA out of memory"));
    }

    #[test]
    fn docker_containers() {
        let v = json!([{"Name": "/open-webui", "RestartCount": 0,
            "State": {"Status": "running", "OOMKilled": false, "ExitCode": 0, "StartedAt": "2026-12-08T01:00:00.5Z", "FinishedAt": "0001-01-01T00:00:00Z"},
            "Config": {"Image": "ghcr.io/open-webui/open-webui:main", "Env": ["OLLAMA_BASE_URL=http://host.docker.internal:11434"]},
            "HostConfig": {"PortBindings": {"8080/tcp": [{"HostIp": "", "HostPort": "3000"}]}, "DeviceRequests": null}},
            {"Name": "/invokeai", "RestartCount": 2,
            "State": {"Status": "exited", "OOMKilled": true, "ExitCode": 137, "FinishedAt": "2026-12-05T22:02:00Z"},
            "Config": {"Image": "ghcr.io/invoke-ai/invokeai", "Env": []},
            "HostConfig": {"PortBindings": {"9090/tcp": [{"HostPort": "9090"}]}, "DeviceRequests": [{"Driver": "nvidia", "Count": -1}]}}]);
        let c = parse_docker_inspect(&v);
        assert!(
            c[0].calls_ollama
                && !c[0].uses_gpu
                && c[0].ports == vec![3000]
                && c[0].finished_at.is_none()
        );
        assert!(
            c[1].uses_gpu && c[1].oom_killed && c[1].exit_code == 137 && c[1].restart_count == 2
        );
    }

    #[test]
    fn windows_events() {
        let xml = r#"<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System><Provider Name='nvlddmkm'/><EventID Qualifiers='49322'>153</EventID><Level>2</Level><TimeCreated SystemTime='2026-12-08T02:41:10.5531234Z'/><EventRecordID>9912</EventRecordID></System><EventData><Data>\Device\Video3</Data><Data>Error occurred on GPUID: 100</Data></EventData><RenderingInfo Culture='en-US'><Message>The description for Event ID 153 from source nvlddmkm cannot be found.</Message></RenderingInfo></Event>
<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'><System><Provider Name='Display'/><EventID Qualifiers='0'>4101</EventID><TimeCreated SystemTime='2026-12-08T02:41:12.0Z'/><EventRecordID>9913</EventRecordID></System><RenderingInfo><Message>Display driver nvlddmkm stopped responding and has successfully recovered.</Message></RenderingInfo></Event>
<Event xmlns='x'><System><Provider Name='Application Error' Guid='{a}'/><EventID>1000</EventID><TimeCreated SystemTime='2026-12-07T08:12:00.0Z'/><EventRecordID>77</EventRecordID></System><RenderingInfo><Message>Faulting application name: ollama.exe, version: 0.13.0.0, time stamp: 0x0&#13;&#10;Exception code: 0xc0000409</Message></RenderingInfo></Event>
<Event xmlns='x'><System><Provider Name='Application Error'/><EventID>1000</EventID><TimeCreated SystemTime='2026-12-07T08:12:00.0Z'/><EventRecordID>78</EventRecordID></System><RenderingInfo><Message>Faulting application name: notepad.exe, version: 1</Message></RenderingInfo></Event>"#;
        let ev = parse_events_xml(xml);
        assert_eq!(ev.len(), 4);
        assert_eq!(ev[0].id, 153);
        assert_eq!(ev[0].record, 9912);
        assert_eq!(classify_event(&ev[0]).unwrap().0, "driver_reset");
        assert_eq!(classify_event(&ev[1]).unwrap().0, "driver_reset");
        let (k, s) = classify_event(&ev[2]).unwrap();
        assert_eq!(k, "app_crash");
        assert!(s.starts_with("ollama.exe crashed"), "{s}");
        assert!(ev[2].message.contains("\nException code"));
        assert!(classify_event(&ev[3]).is_none());
    }
}
