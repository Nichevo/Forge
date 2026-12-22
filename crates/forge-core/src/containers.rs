//! Every Docker container on this PC, not only Forge's: their state and
//! use, logs, start / stop / restart, updating an image (and a compose
//! service with it), "why did it stop?" in plain words, freeing up disk
//! space, Docker Desktop's share of the PC, and watching containers you
//! care about (Code › Containers).

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::sandbox::docker_cmd;
use crate::store::Store;

/// One container.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    /// running, exited, paused, restarting, created, dead.
    pub state: String,
    /// Docker's words: "Up 3 hours", "Exited (137) 2 minutes ago".
    pub status: String,
    pub ports: String,
    pub created: String,
    /// The compose project and service it belongs to, if any.
    pub project: String,
    pub service: String,
    /// The compose files and folder, to update it the compose way.
    pub compose_files: String,
    pub compose_dir: String,
    /// One of Forge's own containers.
    pub forge: bool,
    /// Use right now (running containers).
    pub cpu: Option<String>,
    pub memory: Option<String>,
    /// It asks Docker for the GPU (`--gpus`, or the nvidia runtime).
    #[serde(default)]
    pub gpu: bool,
}

/// A name Docker would take as a container's: no flags, no shell.
pub fn check_name(name: &str) -> Result<&str> {
    let ok = !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c));
    if !ok {
        bail!("{name:?} isn't a container name");
    }
    Ok(name)
}

async fn run(bin: &str, args: &[&str], secs: u64) -> Result<String> {
    let out = tokio::time::timeout(
        Duration::from_secs(secs),
        docker_cmd(bin).args(args).output(),
    )
    .await
    .map_err(|_| anyhow!("docker {} took over {secs} seconds", args.join(" ")))?
    .context("Docker isn't answering: start Docker Desktop")?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("docker {} failed: {}", args.join(" "), err.trim());
    }
    Ok(text)
}

/// Docker's `Labels` text (`a=b,c=d`) as pairs.
pub fn labels(text: &str) -> HashMap<String, String> {
    text.split(',')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}

/// One line of `docker ps --format '{{json .}}'`.
pub fn from_ps(v: &Value) -> Container {
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let l = labels(v["Labels"].as_str().unwrap_or(""));
    let label = |k: &str| l.get(k).cloned().unwrap_or_default();
    Container {
        id: s("ID"),
        name: s("Names"),
        image: s("Image"),
        state: s("State"),
        status: s("Status"),
        ports: s("Ports"),
        created: s("CreatedAt"),
        project: label("com.docker.compose.project"),
        service: label("com.docker.compose.service"),
        compose_files: label("com.docker.compose.project.config_files"),
        compose_dir: label("com.docker.compose.project.working_dir"),
        forge: label("forge.sandbox") == "container",
        cpu: None,
        memory: None,
        gpu: false,
    }
}

/// Every container, running ones first, with their use right now.
pub async fn list(bin: &str) -> Result<Vec<Container>> {
    let text = run(
        bin,
        &["ps", "-a", "--no-trunc", "--format", "{{json .}}"],
        20,
    )
    .await?;
    let mut list: Vec<Container> = text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|v| from_ps(&v))
        .collect();
    // Which ask for the GPU, in one look.
    if !list.is_empty() {
        let mut args: Vec<&str> = vec!["inspect"];
        args.extend(list.iter().map(|c| c.id.as_str()));
        if let Ok(text) = run(bin, &args, 20).await {
            if let Ok(Value::Array(all)) = serde_json::from_str::<Value>(&text) {
                for v in &all {
                    let id = v["Id"].as_str().unwrap_or("");
                    if let Some(c) = list
                        .iter_mut()
                        .find(|c| !c.id.is_empty() && id.starts_with(&c.id))
                    {
                        c.gpu = uses_gpu(v);
                    }
                }
            }
        }
    }
    if list.iter().any(|c| c.state == "running") {
        if let Ok(stats) = run(bin, &["stats", "--no-stream", "--format", "{{json .}}"], 20).await {
            for v in stats
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            {
                let name = v["Name"].as_str().unwrap_or("");
                if let Some(c) = list.iter_mut().find(|c| c.name == name) {
                    c.cpu = v["CPUPerc"].as_str().map(str::to_string);
                    c.memory = v["MemUsage"].as_str().map(str::to_string);
                }
            }
        }
    }
    list.sort_by(|a, b| {
        (b.state == "running")
            .cmp(&(a.state == "running"))
            .then(a.name.cmp(&b.name))
    });
    Ok(list)
}

/// Whether `docker inspect` of a container shows it asking for the GPU.
pub fn uses_gpu(v: &Value) -> bool {
    let hc = &v["HostConfig"];
    if hc["Runtime"].as_str() == Some("nvidia") {
        return true;
    }
    hc["DeviceRequests"].as_array().is_some_and(|reqs| {
        reqs.iter().any(|r| {
            r["Driver"].as_str() == Some("nvidia")
                || r["Capabilities"].as_array().is_some_and(|caps| {
                    caps.iter()
                        .flat_map(|c| c.as_array().into_iter().flatten())
                        .any(|c| c == "gpu")
                })
        })
    })
}

/// Whether a container asks for the GPU.
pub async fn wants_gpu(bin: &str, name: &str) -> Result<bool> {
    let name = known(bin, name).await?;
    let text = run(bin, &["inspect", &name], 20).await?;
    let v: Value = serde_json::from_str(&text).context("reading docker inspect")?;
    Ok(uses_gpu(&v[0]))
}

/// The GPU memory a container needs, by name: measured after Forge
/// started it, or typed by you.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VramNeed {
    pub mb: u64,
    /// You typed it (Forge doesn't measure over it).
    #[serde(default)]
    pub typed: bool,
}

const VRAM_KEY: &str = "container_vram";

pub fn vram_needs(store: &Store) -> Result<HashMap<String, VramNeed>> {
    Ok(store
        .get_setting(VRAM_KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Note what a container needs; a measure doesn't replace what you typed.
/// `mb` 0 forgets it.
pub fn set_vram_need(store: &Store, name: &str, mb: u64, typed: bool) -> Result<()> {
    check_name(name)?;
    let mut all = vram_needs(store)?;
    if !typed && all.get(name).is_some_and(|n| n.typed) {
        return Ok(());
    }
    if mb == 0 {
        all.remove(name);
    } else {
        all.insert(name.to_string(), VramNeed { mb, typed });
    }
    store.set_setting(VRAM_KEY, &serde_json::json!(all))?;
    Ok(())
}

/// Start, stop or restart a container.
pub async fn act(bin: &str, name: &str, what: &str) -> Result<()> {
    let what = match what {
        "start" => "start",
        "stop" => "stop",
        "restart" => "restart",
        "pause" => "pause",
        "unpause" => "unpause",
        _ => bail!("{what} isn't something Forge does to a container"),
    };
    let name = known(bin, name).await?;
    run(bin, &[what, &name], 120).await?;
    Ok(())
}

/// A container's name as Docker lists it: what the window sent is only
/// used to pick one of Docker's own names, never passed on itself.
pub async fn known(bin: &str, name: &str) -> Result<String> {
    check_name(name)?;
    let names = run(bin, &["ps", "-a", "--format", "{{.Names}}"], 20).await?;
    names
        .lines()
        .map(str::trim)
        .find(|n| *n == name)
        .map(str::to_string)
        .ok_or_else(|| anyhow!("there is no container called {name}"))
}

/// Copy one file out of a container (`docker cp`), e.g. Open WebUI's
/// database to read its chats.
pub async fn copy_out(bin: &str, name: &str, inside: &str, to: &std::path::Path) -> Result<()> {
    let name = known(bin, name).await?;
    let from = format!("{name}:{inside}");
    let to = to.to_string_lossy().into_owned();
    run(bin, &["cp", &from, &to], 300).await?;
    Ok(())
}

/// Why a container stopped (or keeps restarting), in plain words.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Why {
    pub state: String,
    pub exit_code: Option<i64>,
    pub out_of_memory: bool,
    pub error: String,
    pub started: String,
    pub finished: String,
    pub restarts: i64,
    pub restart_policy: String,
    pub health: String,
    /// What it means, in plain words.
    pub said: String,
    /// What to try.
    pub next: String,
    /// The last lines it printed.
    pub last_lines: String,
}

/// What an exit means, and what to try.
pub fn explain(state: &str, code: Option<i64>, oom: bool, error: &str) -> (String, String) {
    if state == "running" {
        return (
            "It's running.".into(),
            "If it misbehaves, its last lines below usually say why.".into(),
        );
    }
    if state == "restarting" {
        return (
            "It keeps stopping and Docker keeps starting it again.".into(),
            "Read its last lines for the error; stop it while you fix that.".into(),
        );
    }
    if oom {
        return (
            "It ran out of memory and was killed.".into(),
            "Give Docker Desktop more memory (Settings › Resources, or memory in .wslconfig), give the container a higher memory limit, or run a smaller model or batch.".into(),
        );
    }
    if !error.trim().is_empty() {
        return (
            format!("Docker couldn't run it: {}", error.trim()),
            "Often a port already in use, a missing folder or a missing GPU driver: the error says which.".into(),
        );
    }
    match code {
        Some(0) => (
            "It finished on its own, without an error.".into(),
            "Nothing went wrong. Start it again if it should keep running.".into(),
        ),
        Some(137) => (
            "It was killed (exit 137): stopped by force, by Docker, by you, by a restart of Docker or Windows, or because the PC ran out of memory.".into(),
            "If nobody stopped it, look at memory: Docker Desktop's limit and what else was running.".into(),
        ),
        Some(143) => (
            "It was asked to stop and stopped politely (exit 143): docker stop, Docker Desktop closing, or Windows shutting down.".into(),
            "Start it again. Set a restart policy (unless-stopped) if it should come back by itself.".into(),
        ),
        Some(139) => (
            "It crashed (exit 139, a segmentation fault).".into(),
            "Often a bad image version or driver: update the image, or go back to the version that worked.".into(),
        ),
        Some(125) => (
            "Docker couldn't start it (exit 125).".into(),
            "Its settings are wrong: the error above or its last lines say which.".into(),
        ),
        Some(126) | Some(127) => (
            format!("Its start command couldn't run (exit {}).", code.unwrap_or(0)),
            "The program it starts is missing or can't run: the image may be broken; update or rebuild it.".into(),
        ),
        Some(c) => (
            format!("The program inside it stopped with an error (exit {c})."),
            "Its last lines below usually say what went wrong.".into(),
        ),
        None => (
            "It isn't running.".into(),
            "Start it, and look at its last lines if it stops again.".into(),
        ),
    }
}

/// `docker inspect` of one container, read for [`Why`].
pub fn why_from(v: &Value) -> Why {
    let st = &v["State"];
    let s = |x: &Value| x.as_str().unwrap_or("").to_string();
    let state = s(&st["Status"]);
    let code = st["ExitCode"].as_i64();
    let oom = st["OOMKilled"].as_bool().unwrap_or(false);
    let error = s(&st["Error"]);
    let code = if state == "running" { None } else { code };
    let (said, next) = explain(&state, code, oom, &error);
    Why {
        exit_code: code,
        out_of_memory: oom,
        started: s(&st["StartedAt"]),
        finished: s(&st["FinishedAt"]),
        restarts: v["RestartCount"].as_i64().unwrap_or(0),
        restart_policy: s(&v["HostConfig"]["RestartPolicy"]["Name"]),
        health: s(&st["Health"]["Status"]),
        error,
        state,
        said,
        next,
        last_lines: String::new(),
    }
}

/// Why a container stopped, with its last lines.
pub async fn why(bin: &str, name: &str) -> Result<Why> {
    let name = known(bin, name).await?;
    let name = name.as_str();
    let text = run(bin, &["inspect", name], 20).await?;
    let v: Value = serde_json::from_str(&text).context("reading docker inspect")?;
    let mut w = why_from(&v[0]);
    let out = tokio::time::timeout(
        Duration::from_secs(20),
        docker_cmd(bin)
            .args(["logs", "--tail", "40", name])
            .output(),
    )
    .await;
    if let Ok(Ok(out)) = out {
        let mut t = String::from_utf8_lossy(&out.stdout).into_owned();
        t.push_str(&String::from_utf8_lossy(&out.stderr));
        w.last_lines = crate::live::strip_codes(&t);
    }
    Ok(w)
}

/// Download the newest version of a container's image; a compose service
/// is pulled and brought up again the compose way, so it uses it. What
/// happened, in plain words.
pub async fn update(bin: &str, c: &Container) -> Result<String> {
    check_name(&c.name)?;
    if !c.project.is_empty() && !c.service.is_empty() && !c.compose_files.is_empty() {
        let mut args: Vec<String> = vec!["compose".into()];
        for f in c.compose_files.split(',').filter(|f| !f.trim().is_empty()) {
            args.push("-f".into());
            args.push(f.trim().into());
        }
        args.extend(["-p".into(), c.project.clone()]);
        let mut pull = args.clone();
        pull.extend(["pull".into(), c.service.clone()]);
        let pull: Vec<&str> = pull.iter().map(String::as_str).collect();
        run(bin, &pull, 1800).await?;
        let mut up = args.clone();
        up.extend(["up".into(), "-d".into(), c.service.clone()]);
        let up: Vec<&str> = up.iter().map(String::as_str).collect();
        run(bin, &up, 600).await?;
        return Ok(format!(
            "Pulled the newest {} and started {} again with it (compose project {}).",
            c.image, c.service, c.project
        ));
    }
    let before = image_id(bin, &c.image).await.unwrap_or_default();
    run(bin, &["pull", &c.image], 1800).await?;
    let after = image_id(bin, &c.image).await.unwrap_or_default();
    if before == after {
        return Ok(format!("{} is already the newest version.", c.image));
    }
    Ok(format!(
        "Downloaded a newer {}. {} still runs the old one: it was started with docker run, so make it again with the same command to use the new image (restarting it isn't enough).",
        c.image, c.name
    ))
}

async fn image_id(bin: &str, image: &str) -> Result<String> {
    Ok(
        run(bin, &["image", "inspect", "--format", "{{.Id}}", image], 20)
            .await?
            .trim()
            .to_string(),
    )
}

/// One kind of thing Docker keeps on disk.
#[derive(Debug, Clone, Serialize)]
pub struct Space {
    pub kind: String,
    pub count: String,
    pub active: String,
    pub size: String,
    pub reclaimable: String,
}

/// What Docker uses on disk, and how much could go.
pub async fn space(bin: &str) -> Result<Vec<Space>> {
    let text = run(bin, &["system", "df", "--format", "{{json .}}"], 60).await?;
    Ok(text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .map(|v| {
            let s = |k: &str| {
                v[k].as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| v[k].to_string())
            };
            Space {
                kind: s("Type"),
                count: s("TotalCount"),
                active: s("Active"),
                size: s("Size"),
                reclaimable: s("Reclaimable"),
            }
        })
        .collect())
}

/// Free some space: "build_cache", "images" (dangling only) or
/// "containers" (stopped ones). What Docker said it freed.
pub async fn free(bin: &str, what: &str) -> Result<String> {
    let args: &[&str] = match what {
        "build_cache" => &["builder", "prune", "-f"],
        "images" => &["image", "prune", "-f"],
        "containers" => &["container", "prune", "-f"],
        other => bail!("Forge doesn't free {other}"),
    };
    let out = run(bin, args, 600).await?;
    Ok(out
        .lines()
        .rev()
        .find(|l| l.to_lowercase().contains("reclaimed"))
        .unwrap_or("Done.")
        .trim()
        .to_string())
}

/// Docker's engine: its version and the memory and CPUs it may use (on
/// Windows, Docker Desktop's share of the PC).
pub async fn engine(bin: &str) -> Result<Value> {
    let text = run(bin, &["info", "--format", "{{json .}}"], 30).await?;
    let v: Value = serde_json::from_str(&text).context("reading docker info")?;
    Ok(serde_json::json!({
        "version": v["ServerVersion"],
        "os": v["OperatingSystem"],
        "memory_bytes": v["MemTotal"],
        "cpus": v["NCPU"],
        "running": v["ContainersRunning"],
        "stopped": v["ContainersStopped"],
        "images": v["Images"],
    }))
}

/// Containers you asked Forge to watch: a notification when one stops
/// without you, or restarts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Watched {
    pub names: Vec<String>,
}

const WATCH_KEY: &str = "docker_watch";

pub fn watched(store: &Store) -> Result<Watched> {
    Ok(store
        .get_setting(WATCH_KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn set_watched(store: &Store, name: &str, on: bool) -> Result<Watched> {
    check_name(name)?;
    let mut w = watched(store)?;
    w.names.retain(|n| n != name);
    if on {
        w.names.push(name.to_string());
        w.names.sort();
    }
    store.set_setting(WATCH_KEY, &serde_json::to_value(&w)?)?;
    Ok(w)
}

/// What changed in a watched container between two looks, worth telling
/// you: (title, body).
pub fn change(before: &Container, now: &Container) -> Option<(String, String)> {
    if before.state == "running" && now.state != "running" && now.state != "restarting" {
        return Some((
            format!("{} stopped", now.name),
            format!(
                "It was running and is now {}: {}. See why on Code › Containers.",
                now.state, now.status
            ),
        ));
    }
    if before.state == "running" && now.state == "restarting" {
        return Some((
            format!("{} is restarting", now.name),
            "It stopped and Docker is starting it again. If it keeps doing that, see why on Code › Containers.".into(),
        ));
    }
    if before.state != "running" && now.state == "running" && before.state != "created" {
        return Some((format!("{} is running again", now.name), now.status.clone()));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_containers_are_spotted() {
        let gpus = serde_json::json!({"HostConfig": {"DeviceRequests": [{"Driver": "", "Count": -1, "Capabilities": [["gpu"]]}]}});
        assert!(uses_gpu(&gpus));
        assert!(uses_gpu(
            &serde_json::json!({"HostConfig": {"Runtime": "nvidia"}})
        ));
        assert!(!uses_gpu(
            &serde_json::json!({"HostConfig": {"DeviceRequests": null}})
        ));
    }

    #[test]
    fn docker_ps_lines_are_read() {
        let v = serde_json::json!({
            "ID": "ab12", "Names": "open-webui", "Image": "ghcr.io/open-webui/open-webui:main",
            "State": "running", "Status": "Up 3 hours", "Ports": "0.0.0.0:3000->8080/tcp",
            "CreatedAt": "2026-12-01 10:00:00 +1300 NZDT",
            "Labels": "com.docker.compose.project=owui,com.docker.compose.service=webui,com.docker.compose.project.config_files=D:\\AI\\owui\\compose.yml,com.docker.compose.project.working_dir=D:\\AI\\owui"
        });
        let c = from_ps(&v);
        assert_eq!(c.name, "open-webui");
        assert_eq!(c.project, "owui");
        assert_eq!(c.service, "webui");
        assert!(c.compose_files.ends_with("compose.yml"));
        assert!(!c.forge);
        let f = from_ps(
            &serde_json::json!({"Names": "forge-shared", "Labels": "forge.sandbox=container"}),
        );
        assert!(f.forge);
    }

    #[test]
    fn stops_are_explained_in_plain_words() {
        let v = serde_json::json!({"State": {"Status": "exited", "ExitCode": 137, "OOMKilled": true, "Error": "", "FinishedAt": "x"}, "RestartCount": 2, "HostConfig": {"RestartPolicy": {"Name": "unless-stopped"}}});
        let w = why_from(&v);
        assert!(w.said.contains("ran out of memory"));
        assert!(w.next.contains("memory"));
        assert_eq!(w.restarts, 2);
        assert_eq!(w.restart_policy, "unless-stopped");
        assert!(explain("exited", Some(143), false, "")
            .0
            .contains("politely"));
        assert!(explain("exited", Some(0), false, "").0.contains("finished"));
        assert!(explain("exited", Some(1), false, "").0.contains("exit 1"));
        assert!(explain("created", None, false, "port is already allocated")
            .0
            .contains("port"));
    }

    #[test]
    fn only_container_names_are_taken() {
        assert!(check_name("open-webui").is_ok());
        assert!(check_name("--privileged").is_err());
        assert!(check_name("a b").is_err());
        assert!(check_name("x;rm").is_err());
    }

    #[test]
    fn watched_containers_tell_you_when_they_stop() {
        let store = Store::open_in_memory().unwrap();
        set_watched(&store, "invokeai", true).unwrap();
        set_watched(&store, "open-webui", true).unwrap();
        set_watched(&store, "invokeai", false).unwrap();
        assert_eq!(watched(&store).unwrap().names, vec!["open-webui"]);
        let c = |state: &str| Container {
            name: "open-webui".into(),
            state: state.into(),
            status: "Exited (137) 1 minute ago".into(),
            ..Default::default()
        };
        assert!(change(&c("running"), &c("exited"))
            .unwrap()
            .0
            .contains("stopped"));
        assert!(change(&c("running"), &c("restarting"))
            .unwrap()
            .0
            .contains("restarting"));
        assert!(change(&c("exited"), &c("running"))
            .unwrap()
            .0
            .contains("running again"));
        assert!(change(&c("running"), &c("running")).is_none());
    }
}
