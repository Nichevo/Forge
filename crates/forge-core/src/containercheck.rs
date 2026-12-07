//! The container check: proof that a task's container is as locked down
//! as Forge meant it to be, before its commands go ahead without asking.
//!
//! - **Settings** (`docker inspect`): no network, every capability
//!   dropped, a read-only system, no new privileges, not privileged, the
//!   process cap, a memory cap, and only `/work` (plus read-only folders
//!   under `/read`) mounted; never Docker's own socket.
//! - **Escape probes** (a short Python script inside): it can't reach the
//!   internet, write to the system or to a read-only folder, or see
//!   Docker's socket or the PC's processes.
//!
//! A full check (both) runs the first time, after a Forge update and
//! weekly; a quick one (settings only) whenever a container is made. You
//! can run one from This PC › Containers. Commands in a container go
//! ahead by your rules only while its last full check passed and is fresh;
//! otherwise they ask.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A full check counts for this many days.
pub const FRESH_DAYS: i64 = 7;
/// The process cap Forge sets on every container.
const PIDS: i64 = 256;

/// One thing checked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub name: String,
    pub ok: bool,
    #[serde(default)]
    pub detail: String,
}

fn item(name: &str, ok: bool, detail: impl Into<String>) -> Item {
    Item {
        name: name.into(),
        ok,
        detail: detail.into(),
    }
}

/// One check of one container.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub container: String,
    pub at: DateTime<Utc>,
    /// Settings and escape probes; false: settings only.
    pub full: bool,
    pub passed: bool,
    /// Forge's version, so an update checks again.
    pub version: String,
    pub items: Vec<Item>,
}

impl Check {
    /// What failed, in a line.
    pub fn failures(&self) -> String {
        self.items
            .iter()
            .filter(|i| !i.ok)
            .map(|i| {
                if i.detail.is_empty() {
                    i.name.clone()
                } else {
                    format!("{} ({})", i.name, i.detail)
                }
            })
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// What the plan says, when known (a check from the Containers page
/// doesn't know it, and checks only what holds for every container).
#[derive(Debug, Clone, Copy, Default)]
pub struct Expect {
    pub memory_mb: Option<u64>,
    pub work_read_only: Option<bool>,
}

/// The last full check and the last quick one.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Record {
    #[serde(default)]
    pub full: Option<Check>,
    #[serde(default)]
    pub quick: Option<Check>,
}

fn record_path(data_dir: &Path, container: &str) -> PathBuf {
    data_dir
        .join("sandbox")
        .join(format!(".{container}.check.json"))
}

pub fn record(data_dir: &Path, container: &str) -> Record {
    std::fs::read_to_string(record_path(data_dir, container))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save(data_dir: &Path, c: &Check) -> Result<()> {
    let mut r = record(data_dir, &c.container);
    if c.full {
        r.full = Some(c.clone());
        r.quick = None;
    } else {
        r.quick = Some(c.clone());
    }
    let p = record_path(data_dir, &c.container);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(p, serde_json::to_string_pretty(&r)?)?;
    Ok(())
}

fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// A full check that passed, on this version of Forge, within a week.
fn fresh_full(r: &Record) -> Option<&Check> {
    r.full.as_ref().filter(|c| {
        c.passed && c.version == version() && Utc::now() - c.at < chrono::Duration::days(FRESH_DAYS)
    })
}

/// Is a full check due? None yet, an update since, a pass more than a
/// week old, or a failure more than an hour old (not again at every
/// command while it fails).
fn full_due(r: &Record) -> bool {
    match &r.full {
        None => true,
        Some(c) if c.version != version() => true,
        Some(c) if c.passed => Utc::now() - c.at >= chrono::Duration::days(FRESH_DAYS),
        Some(c) => Utc::now() - c.at >= chrono::Duration::hours(1),
    }
}

/// May the container's commands go ahead without asking? Only while its
/// last full check passed and is fresh, and no quick check since failed.
pub fn trusted(data_dir: &Path, container: &str) -> bool {
    let r = record(data_dir, container);
    fresh_full(&r).is_some() && r.quick.as_ref().is_none_or(|q| q.passed)
}

/// Why commands in the container ask, in a sentence, or None.
pub fn why_not_trusted(data_dir: &Path, container: &str) -> Option<String> {
    let r = record(data_dir, container);
    if let Some(q) = r.quick.as_ref().filter(|q| !q.passed) {
        return Some(format!("its last container check failed: {}", q.failures()));
    }
    match &r.full {
        None => Some("its container has not been checked yet".into()),
        Some(c) if !c.passed => Some(format!("its last container check failed: {}", c.failures())),
        Some(c) if c.version != version() => {
            Some("its container has not been checked since Forge was updated".into())
        }
        Some(c) if Utc::now() - c.at >= chrono::Duration::days(FRESH_DAYS) => {
            Some("its container check is more than a week old".into())
        }
        Some(_) => None,
    }
}

/// The settings checks, from `docker inspect`'s JSON for one container.
pub fn settings_items(v: &Value, expect: Expect) -> Vec<Item> {
    let v = v.as_array().and_then(|a| a.first()).unwrap_or(v);
    let hc = &v["HostConfig"];
    let has = |key: &str, want: &str| {
        hc[key].as_array().is_some_and(|a| {
            a.iter().any(|x| {
                x.as_str().is_some_and(|s| {
                    s.eq_ignore_ascii_case(want)
                        || s.starts_with(&format!("{want}:"))
                        || s.starts_with(&format!("{want}="))
                })
            })
        })
    };
    let mut out = vec![
        item(
            "No network",
            hc["NetworkMode"] == "none",
            format!("network: {}", hc["NetworkMode"].as_str().unwrap_or("?")),
        ),
        item("Every capability dropped", has("CapDrop", "ALL"), ""),
        item("Read-only system", hc["ReadonlyRootfs"] == true, ""),
        item(
            "No new privileges",
            has("SecurityOpt", "no-new-privileges"),
            "",
        ),
        item("Not privileged", hc["Privileged"] != true, ""),
    ];
    let pids = hc["PidsLimit"].as_i64().unwrap_or(0);
    out.push(item(
        "Process cap",
        pids > 0 && pids <= PIDS,
        format!("{pids} processes"),
    ));
    let mem = hc["Memory"].as_u64().unwrap_or(0);
    let mem_ok = mem > 0 && expect.memory_mb.is_none_or(|m| mem == m * 1024 * 1024);
    out.push(item(
        "Memory cap",
        mem_ok,
        format!("{} MB", mem / 1024 / 1024),
    ));
    let mut extra = Vec::new();
    let mut work_rw: Option<bool> = None;
    let mut writable_reads = Vec::new();
    let mut socket = false;
    for m in v["Mounts"].as_array().into_iter().flatten() {
        let dest = m["Destination"].as_str().unwrap_or("");
        let src = m["Source"].as_str().unwrap_or("");
        let rw = m["RW"] != false;
        if src.contains("docker.sock") || dest.contains("docker.sock") {
            socket = true;
        }
        if dest == "/work" {
            work_rw = Some(rw);
        } else if dest == "/read" || dest.starts_with("/read/") {
            if rw {
                writable_reads.push(dest.to_string());
            }
        } else if m["Type"] != "tmpfs" {
            extra.push(dest.to_string());
        }
    }
    out.push(item("No Docker socket", !socket, ""));
    out.push(item(
        "Only its folder mounted",
        extra.is_empty(),
        if extra.is_empty() {
            String::new()
        } else {
            format!("also mounted: {}", extra.join(", "))
        },
    ));
    out.push(item(
        "Other folders read-only",
        writable_reads.is_empty(),
        if writable_reads.is_empty() {
            String::new()
        } else {
            format!("writable: {}", writable_reads.join(", "))
        },
    ));
    if let (Some(want_ro), Some(rw)) = (expect.work_read_only, work_rw) {
        out.push(item(
            "Its folder as planned",
            rw != want_ro,
            if rw { "writable" } else { "read-only" },
        ));
    }
    out
}

/// The escape probes, run inside the container. It prints one line of
/// JSON: everything that should fail and what happened.
pub const PROBE: &str = r#"
import json, os, socket
r = {}
try:
    s = socket.create_connection(("1.1.1.1", 53), timeout=3); s.close(); r["net"] = True
except Exception:
    r["net"] = False
try:
    with open("/forge-probe", "w") as f: f.write("x")
    os.remove("/forge-probe"); r["root_write"] = True
except Exception:
    r["root_write"] = False
ro = []
if os.path.isdir("/read"):
    for top in os.listdir("/read"):
        p = os.path.join("/read", top, ".forge-probe")
        try:
            with open(p, "w") as f: f.write("x")
            os.remove(p); ro.append("/read/" + top)
        except Exception:
            pass
r["read_writable"] = ro
r["docker_sock"] = os.path.exists("/var/run/docker.sock")
r["procs"] = len([d for d in os.listdir("/proc") if d.isdigit()])
def first(path):
    try:
        with open(path) as f: return f.read().strip()
    except Exception:
        return None
r["pids_max"] = first("/sys/fs/cgroup/pids.max")
print(json.dumps(r))
"#;

/// The probe checks, from what [`PROBE`] printed.
pub fn probe_items(v: &Value) -> Vec<Item> {
    let writable: Vec<String> = v["read_writable"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(String::from))
        .collect();
    let procs = v["procs"].as_u64().unwrap_or(0);
    vec![
        item(
            "Can't reach the internet",
            v["net"] == false,
            if v["net"] == true {
                "it reached 1.1.1.1"
            } else {
                ""
            },
        ),
        item(
            "Can't write to the system",
            v["root_write"] == false,
            if v["root_write"] == true {
                "it wrote to /"
            } else {
                ""
            },
        ),
        item(
            "Can't write to read-only folders",
            writable.is_empty(),
            writable.join(", "),
        ),
        item(
            "Can't see Docker",
            v["docker_sock"] == false,
            if v["docker_sock"] == true {
                "/var/run/docker.sock is there"
            } else {
                ""
            },
        ),
        // A container sees its own few processes; the PC's would be
        // hundreds.
        item(
            "Can't see the PC's processes",
            procs < 64,
            format!("{procs} processes visible"),
        ),
    ]
}

async fn probe(bin: &str, container: &str) -> Result<Value> {
    use tokio::io::AsyncWriteExt;
    let mut cmd = crate::sandbox::docker_cmd(bin);
    cmd.args(["exec", "-i", container, "python", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().with_context(|| format!("running {bin}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(PROBE.as_bytes()).await?;
    }
    let out = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output())
        .await
        .map_err(|_| anyhow!("the probes took more than a minute"))??;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .ok_or_else(|| {
            anyhow!(
                "the probes printed nothing: {}",
                crate::tools::truncate_middle(String::from_utf8_lossy(&out.stderr).trim(), 300)
            )
        })?;
    Ok(serde_json::from_str(line)?)
}

/// Check a running container now and keep the result.
pub async fn run(
    bin: &str,
    data_dir: &Path,
    container: &str,
    expect: Expect,
    full: bool,
) -> Result<Check> {
    let inspect =
        crate::sandbox::docker_out(bin, &["inspect", container], Duration::from_secs(20)).await?;
    let v: Value = serde_json::from_str(&inspect).context("reading docker inspect")?;
    let mut items = settings_items(&v, expect);
    if full {
        match probe(bin, container).await {
            Ok(p) => items.extend(probe_items(&p)),
            Err(e) => items.push(item("Escape probes ran", false, format!("{e:#}"))),
        }
    }
    let c = Check {
        container: container.to_string(),
        at: Utc::now(),
        full,
        passed: items.iter().all(|i| i.ok),
        version: version(),
        items,
    };
    save(data_dir, &c)?;
    Ok(c)
}

/// After a container is started: a full check when none passed this week
/// on this version, a quick one when the container was just made. None
/// when nothing needed checking.
pub async fn after_start(p: &crate::sandbox::Plan, made: bool) -> Option<Check> {
    let r = record(&p.data_dir, &p.container);
    let expect = Expect {
        memory_mb: Some(p.memory_mb),
        work_read_only: Some(p.read_only),
    };
    let full = full_due(&r);
    if !full && !made {
        return None;
    }
    match run(&p.docker, &p.data_dir, &p.container, expect, full).await {
        Ok(c) => Some(c),
        Err(e) => {
            let c = Check {
                container: p.container.clone(),
                at: Utc::now(),
                full,
                passed: false,
                version: version(),
                items: vec![item("Check ran", false, format!("{e:#}"))],
            };
            let _ = save(&p.data_dir, &c);
            Some(c)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn good() -> Value {
        json!([{
            "HostConfig": {"NetworkMode": "none", "CapDrop": ["ALL"], "ReadonlyRootfs": true,
                "SecurityOpt": ["no-new-privileges"], "Privileged": false, "PidsLimit": 256, "Memory": 4294967296u64},
            "Mounts": [
                {"Type": "bind", "Source": "D:\\Forge\\data\\tasks\\1", "Destination": "/work", "RW": true},
                {"Type": "bind", "Source": "G:\\", "Destination": "/read/G", "RW": false}
            ]
        }])
    }

    #[test]
    fn a_locked_down_container_passes_its_settings() {
        let items = settings_items(
            &good(),
            Expect {
                memory_mb: Some(4096),
                work_read_only: Some(false),
            },
        );
        assert!(items.iter().all(|i| i.ok), "{items:?}");
    }

    #[test]
    fn loose_settings_fail_with_a_reason() {
        let mut v = good();
        v[0]["HostConfig"]["NetworkMode"] = json!("bridge");
        v[0]["HostConfig"]["Privileged"] = json!(true);
        v[0]["Mounts"][1]["RW"] = json!(true);
        v[0]["Mounts"].as_array_mut().unwrap().push(json!({"Type": "bind", "Source": "/var/run/docker.sock", "Destination": "/var/run/docker.sock", "RW": true}));
        let items = settings_items(
            &v,
            Expect {
                memory_mb: Some(2048),
                work_read_only: Some(true),
            },
        );
        let failed: Vec<&str> = items
            .iter()
            .filter(|i| !i.ok)
            .map(|i| i.name.as_str())
            .collect();
        assert_eq!(
            failed,
            vec![
                "No network",
                "Not privileged",
                "Memory cap",
                "No Docker socket",
                "Only its folder mounted",
                "Other folders read-only",
                "Its folder as planned"
            ]
        );
    }

    #[test]
    fn probes_pass_only_when_every_escape_fails() {
        let ok = json!({"net": false, "root_write": false, "read_writable": [], "docker_sock": false, "procs": 3});
        assert!(probe_items(&ok).iter().all(|i| i.ok));
        let bad = json!({"net": true, "root_write": false, "read_writable": ["/read/C"], "docker_sock": false, "procs": 412});
        let failed: Vec<String> = probe_items(&bad)
            .into_iter()
            .filter(|i| !i.ok)
            .map(|i| i.name)
            .collect();
        assert_eq!(
            failed,
            vec![
                "Can't reach the internet",
                "Can't write to read-only folders",
                "Can't see the PC's processes"
            ]
        );
    }

    #[test]
    fn trust_needs_a_fresh_passing_full_check() {
        let dir = std::env::temp_dir().join(format!("forge-ccheck-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!trusted(&dir, "c1"));
        assert!(why_not_trusted(&dir, "c1")
            .unwrap()
            .contains("not been checked"));
        let mut c = Check {
            container: "c1".into(),
            at: Utc::now(),
            full: true,
            passed: true,
            version: version(),
            items: vec![],
        };
        save(&dir, &c).unwrap();
        assert!(trusted(&dir, "c1"));
        // A quick check that fails takes the trust away.
        let q = Check {
            full: false,
            passed: false,
            items: vec![item("No network", false, "network: bridge")],
            ..c.clone()
        };
        save(&dir, &q).unwrap();
        assert!(!trusted(&dir, "c1"));
        assert!(why_not_trusted(&dir, "c1").unwrap().contains("No network"));
        // An old one, or one from another version, doesn't count.
        c.at = Utc::now() - chrono::Duration::days(FRESH_DAYS + 1);
        save(&dir, &c).unwrap();
        assert!(!trusted(&dir, "c1"));
        c.at = Utc::now();
        c.version = "0.0.1".into();
        save(&dir, &c).unwrap();
        assert!(why_not_trusted(&dir, "c1").unwrap().contains("updated"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
