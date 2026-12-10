//! The tools library (Library › Tools): ready-made commands for the
//! programs on this PC (Docker, Git, Ollama, uv, WSL, the GPU, conda), so
//! you don't have to remember them. Each says what it does in plain
//! words, how careful to be (Safe, Asks first, Changes things), and the
//! values it needs: typed (`{ask:Name}`) or picked from a list Forge
//! fills (`{pick:Container=containers}`), with an optional default
//! (`{ask:Lines|200}`). Your saved commands and My tools show beside them.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::Serialize;

use crate::quiet::NoWindow;

/// How careful to be with a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    /// Only looks: lists, logs, versions.
    Safe,
    /// Starts or opens something, or could take a while.
    AsksFirst,
    /// Changes or removes something: you see the exact command and say
    /// yes first.
    Changes,
}

/// One ready-made tool.
#[derive(Debug, Clone, Serialize)]
pub struct Tool {
    pub id: &'static str,
    pub group: &'static str,
    pub name: &'static str,
    /// What it does, in plain words.
    pub what: &'static str,
    pub command: &'static str,
    pub risk: Risk,
    /// The program it needs.
    pub needs: &'static str,
    /// Other words people search for it by.
    #[serde(skip)]
    pub also: &'static str,
}

/// The lists a `{pick:…}` can fill from, and what each holds.
pub const PICK_KINDS: &[(&str, &str)] = &[
    ("containers", "every Docker container"),
    ("running_containers", "running Docker containers"),
    ("images", "Docker images"),
    ("conda_envs", "conda environments"),
    ("ollama_models", "Ollama models"),
    ("wsl_distros", "WSL distributions"),
];

#[allow(clippy::too_many_arguments)]
const fn t(
    id: &'static str,
    group: &'static str,
    name: &'static str,
    what: &'static str,
    command: &'static str,
    risk: Risk,
    needs: &'static str,
    also: &'static str,
) -> Tool {
    Tool {
        id,
        group,
        name,
        what,
        command,
        risk,
        needs,
        also,
    }
}

use Risk::{AsksFirst, Changes, Safe};

/// Every built-in tool, in the order they show.
pub const BUILT_IN: &[Tool] = &[
    // Docker
    t("docker-list", "Docker", "See every container", "Every container on this PC, running or stopped, with its image, state and ports.", "docker ps -a --format \"table {{.Names}}\\t{{.Image}}\\t{{.Status}}\\t{{.Ports}}\"", Safe, "docker", "containers list running stopped ps"),
    t("docker-logs", "Docker", "A container's last lines", "The last lines a container printed: where most problems show.", "docker logs --tail {ask:Lines|200} {pick:Container=containers}", Safe, "docker", "logs output errors"),
    t("docker-follow", "Docker", "Watch a container's output", "Its output as it prints, until you stop it.", "docker logs -f --tail 50 {pick:Container=containers}", Safe, "docker", "logs live tail follow"),
    t("docker-why", "Docker", "Why did a container stop?", "Its state, exit code, whether it ran out of memory, and when it stopped.", "docker inspect --format \"{{.State.Status}}  exit {{.State.ExitCode}}  out of memory: {{.State.OOMKilled}}  {{.State.Error}}  stopped {{.State.FinishedAt}}\" {pick:Container=containers}", Safe, "docker", "crash crashed exit stopped died oom memory why"),
    t("docker-stats", "Docker", "CPU and memory of each container", "What each running container uses right now.", "docker stats --no-stream", Safe, "docker", "memory cpu ram usage"),
    t("docker-shell", "Docker", "Open a shell inside a container", "A shell inside a running container, in the Terminal panel.", "docker exec -it {pick:Container=running_containers} sh", AsksFirst, "docker", "terminal bash exec inside"),
    t("docker-restart", "Docker", "Restart a container", "Stops a container and starts it again.", "docker restart {pick:Container=containers}", Changes, "docker", "reboot restart fix"),
    t("docker-start", "Docker", "Start a container", "Starts a stopped container.", "docker start {pick:Container=containers}", Changes, "docker", "run up"),
    t("docker-stop", "Docker", "Stop a container", "Stops a running container; it keeps its data.", "docker stop {pick:Container=running_containers}", Changes, "docker", "halt down"),
    t("docker-images", "Docker", "See images", "The images on this PC and their sizes.", "docker images", Safe, "docker", "images size"),
    t("docker-pull", "Docker", "Update an image", "Downloads the newest version of an image. Restart its container to use it.", "docker pull {pick:Image=images}", Changes, "docker", "update upgrade newer latest download"),
    t("docker-space", "Docker", "What Docker uses on disk", "Space used by images, containers, volumes and the build cache, and how much could be freed.", "docker system df", Safe, "docker", "disk space size storage free"),
    t("docker-prune", "Docker", "Free up space", "Removes stopped containers, unused networks, dangling images and the build cache. Running containers and volumes stay.", "docker system prune -f", Changes, "docker", "disk space clean cleanup free remove"),
    t("compose-up", "Docker", "Start the compose project here", "Starts the services in the folder's docker-compose file, in the background.", "docker compose up -d", Changes, "docker", "compose up start services"),
    t("compose-down", "Docker", "Stop the compose project here", "Stops and removes the folder's compose services; volumes stay.", "docker compose down", Changes, "docker", "compose down stop services"),
    // Git
    t("git-status", "Git", "What changed here", "Changed, new and staged files in this folder's repository.", "git status", Safe, "git", "changes modified diff"),
    t("git-log", "Git", "Recent commits", "The last 20 commits, one line each.", "git log --oneline --decorate -20", Safe, "git", "history commits"),
    t("git-diff", "Git", "Changes by file", "How many lines changed in each file, not yet committed.", "git diff --stat", Safe, "git", "diff changes"),
    t("git-branches", "Git", "See branches", "Every branch here and on the remote.", "git branch -a", Safe, "git", "branch branches"),
    t("git-pull", "Git", "Get the latest", "Pulls the latest commits for this branch.", "git pull", Changes, "git", "update pull fetch latest"),
    t("git-switch", "Git", "Switch branch", "Switches to another branch.", "git switch {ask:Branch}", Changes, "git", "checkout branch change"),
    t("git-stash", "Git", "Put changes aside", "Keeps your uncommitted changes aside (git stash pop brings them back).", "git stash", Changes, "git", "stash save aside"),
    // Ollama
    t("ollama-list", "Ollama", "Installed models", "The models Ollama has, with their sizes.", "ollama list", Safe, "ollama", "models installed"),
    t("ollama-ps", "Ollama", "Models loaded now", "Which models are in memory right now, and on the GPU or CPU.", "ollama ps", Safe, "ollama", "loaded running memory vram"),
    t("ollama-show", "Ollama", "About a model", "A model's size, context length and settings.", "ollama show {pick:Model=ollama_models}", Safe, "ollama", "info details context"),
    t("ollama-stop", "Ollama", "Unload a model", "Takes a model out of memory to free the GPU.", "ollama stop {pick:Model=ollama_models}", AsksFirst, "ollama", "unload free vram gpu memory"),
    t("ollama-pull", "Ollama", "Download a model", "Downloads a model from Ollama's library.", "ollama pull {ask:Model}", Changes, "ollama", "download install get"),
    t("ollama-rm", "Ollama", "Remove a model", "Deletes a model to free disk space.", "ollama rm {pick:Model=ollama_models}", Changes, "ollama", "delete remove space"),
    // uv
    t("uv-python", "uv", "Pythons uv knows", "Python versions installed or available to uv.", "uv python list", Safe, "uv", "python versions"),
    t("uv-venv", "uv", "Make a virtual environment here", "Creates .venv in this folder.", "uv venv", Changes, "uv", "venv virtualenv environment"),
    t("uv-install", "uv", "Install a package", "Installs a package into this folder's .venv.", "uv pip install {ask:Package}", Changes, "uv", "pip install package"),
    t("uv-list", "uv", "Packages in this folder's .venv", "The packages installed in .venv here.", "uv pip list", Safe, "uv", "pip list packages"),
    t("uv-run", "uv", "Run a Python script", "Runs a script with this folder's environment.", "uv run {ask:Script}", AsksFirst, "uv", "python run script"),
    t("uv-clean", "uv", "Clean uv's cache", "Removes uv's download cache to free disk space.", "uv cache clean", Changes, "uv", "cache space clean"),
    // WSL
    t("wsl-list", "WSL", "WSL distributions", "Each Linux distribution, running or stopped, and its WSL version.", "wsl -l -v", Safe, "wsl", "linux distros ubuntu"),
    t("wsl-open", "WSL", "Open a Linux shell", "A shell in a WSL distribution, in the Terminal panel.", "wsl -d {pick:Distribution=wsl_distros}", AsksFirst, "wsl", "linux shell bash ubuntu"),
    t("wsl-shutdown", "WSL", "Free WSL's memory", "Stops every WSL distribution (and Docker Desktop's engine with them) to give back their memory.", "wsl --shutdown", Changes, "wsl", "memory ram free stop vmmem"),
    t("wsl-update", "WSL", "Update WSL", "Updates WSL itself.", "wsl --update", Changes, "wsl", "update upgrade"),
    // GPU
    t("gpu-now", "GPU", "GPU right now", "The GPU's use, memory, temperature and power, and what runs on it.", "nvidia-smi", Safe, "nvidia-smi", "gpu vram nvidia temperature"),
    t("gpu-apps", "GPU", "What uses the GPU's memory", "Each program on the GPU and the memory it holds.", "nvidia-smi --query-compute-apps=pid,process_name,used_memory --format=csv", Safe, "nvidia-smi", "vram processes who"),
    t("gpu-short", "GPU", "GPU in one line", "Name, memory used of total, temperature and power draw.", "nvidia-smi --query-gpu=name,memory.used,memory.total,temperature.gpu,power.draw --format=csv", Safe, "nvidia-smi", "vram temperature power watts"),
    // Conda
    t("conda-envs", "Conda", "List environments", "Every conda environment and where it is.", "conda env list", Safe, "conda", "environments envs list"),
    t("conda-packages", "Conda", "Packages in an environment", "Everything installed in an environment, with versions.", "conda list -n {pick:Environment=conda_envs}", Safe, "conda", "packages list installed"),
    t("conda-python", "Conda", "Run Python in an environment", "Runs a Python command inside an environment.", "conda run -n {pick:Environment=conda_envs} python -c \"import sys; print(sys.version)\"", Safe, "conda", "python run version"),
    t("conda-export", "Conda", "Export an environment", "Prints an environment's .yml, to make it again on another PC.", "conda env export -n {pick:Environment=conda_envs}", Safe, "conda", "export yml yaml backup share"),
    t("conda-create", "Conda", "Make an environment", "Creates a new environment with the Python you name.", "conda create -y -n {ask:Name} python={ask:Python|3.12}", Changes, "conda", "create new make environment"),
    t("conda-clone", "Conda", "Copy an environment", "Makes a copy of an environment under a new name, to try changes safely.", "conda create -y -n {ask:New name} --clone {pick:From=conda_envs}", Changes, "conda", "clone copy duplicate"),
    t("conda-install", "Conda", "Install a package", "Installs a package into an environment.", "conda install -y -n {pick:Environment=conda_envs} {ask:Package}", Changes, "conda", "install add package"),
    t("conda-update", "Conda", "Update an environment's packages", "Updates every package in an environment.", "conda update -y -n {pick:Environment=conda_envs} --all", Changes, "conda", "update upgrade"),
    t("conda-remove", "Conda", "Remove an environment", "Deletes an environment. This PC › Environments keeps its .yml first; this doesn't.", "conda env remove -y -n {pick:Environment=conda_envs}", Changes, "conda", "delete remove space"),
    t("conda-clean", "Conda", "Clean conda's cache", "Removes downloaded packages and caches no environment needs, to free disk space.", "conda clean --all -y", Changes, "conda", "cache space clean free"),
];

/// A built-in tool by its id.
pub fn built_in(id: &str) -> Option<&'static Tool> {
    BUILT_IN.iter().find(|t| t.id == id)
}

/// How well a tool matches what you typed: 0 for no match. Every word
/// must match somewhere; the name counts most.
pub fn score(query: &str, name: &str, what: &str, group: &str, command: &str, also: &str) -> u32 {
    const SKIP: &[&str] = &[
        "my", "the", "an", "to", "of", "in", "how", "do", "is", "it", "did", "does",
    ];
    let words: Vec<String> = query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 1 && !SKIP.contains(w))
        .map(str::to_string)
        .collect();
    if words.is_empty() {
        return 1;
    }
    let (name, what, group, command, also) = (
        name.to_lowercase(),
        what.to_lowercase(),
        group.to_lowercase(),
        command.to_lowercase(),
        also.to_lowercase(),
    );
    let mut total = 0;
    for w in &words {
        // "containers" finds "container".
        let stem = w.trim_end_matches('s');
        let stem = if stem.len() >= 3 { stem } else { w.as_str() };
        let s = if name.contains(stem) {
            5
        } else if also.contains(stem) || group.contains(stem) {
            3
        } else if what.contains(stem) {
            2
        } else if command.contains(stem) {
            1
        } else {
            return 0;
        };
        total += s;
    }
    total
}

/// The built-in tools that match, best first; all of them for an empty
/// search.
pub fn search(query: &str) -> Vec<&'static Tool> {
    let mut hits: Vec<(u32, usize, &'static Tool)> = BUILT_IN
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let s = score(query, t.name, t.what, t.group, t.command, t.also);
            (s > 0).then_some((s, i, t))
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    hits.into_iter().map(|(_, _, t)| t).collect()
}

/// Find a program on PATH (with Windows' program endings).
pub fn which(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let ends: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat", ""]
    } else {
        &[""]
    };
    for dir in std::env::split_paths(&path) {
        for end in ends {
            let p = dir.join(format!("{program}{end}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Whether this PC has the program a tool needs.
pub fn have(program: &str) -> bool {
    match program {
        "conda" => crate::conda::find().is_some(),
        p => which(p).is_some(),
    }
}

/// The lines a program printed.
async fn lines_of(program: &str, args: &[&str]) -> Result<Vec<String>> {
    let mut c = tokio::process::Command::new(program);
    c.no_window()
        .args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(20), c.output())
        .await
        .with_context(|| format!("{program} took too long to answer"))?
        .with_context(|| format!("{program} isn't on this PC"))?;
    if !out.status.success() {
        bail!(
            "{program} {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(text_of(&out.stdout)
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect())
}

/// Program output as text; `wsl -l` prints UTF-16.
pub fn text_of(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes.iter().skip(1).step_by(2).take(8).all(|b| *b == 0) {
        let wide: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&wide).replace('\u{feff}', "");
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// The first word of each line, after a header line if there is one
/// (`ollama list`).
pub fn first_words(lines: &[String], header: bool) -> Vec<String> {
    lines
        .iter()
        .skip(usize::from(header))
        .filter_map(|l| l.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

/// The values to pick from for a `{pick:…}`.
pub async fn pick_list(kind: &str, docker: &str) -> Result<Vec<String>> {
    let mut v = match kind {
        "containers" => lines_of(docker, &["ps", "-a", "--format", "{{.Names}}"]).await?,
        "running_containers" => lines_of(docker, &["ps", "--format", "{{.Names}}"]).await?,
        "images" => lines_of(docker, &["images", "--format", "{{.Repository}}:{{.Tag}}"])
            .await?
            .into_iter()
            .filter(|i| !i.contains("<none>"))
            .collect(),
        "conda_envs" => {
            let c = crate::conda::find().context("conda isn't on this PC")?;
            c.envs().await?.into_iter().map(|e| e.name).collect()
        }
        "ollama_models" => first_words(&lines_of("ollama", &["list"]).await?, true),
        "wsl_distros" => lines_of("wsl", &["-l", "-q"]).await?,
        other => bail!("there is no list called {other}"),
    };
    v.dedup();
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_is_well_formed() {
        let mut ids = std::collections::HashSet::new();
        for t in BUILT_IN {
            assert!(ids.insert(t.id), "two tools are {}", t.id);
            for s in crate::commands::slots(t.command) {
                if let Some(k) = &s.pick {
                    assert!(
                        PICK_KINDS.iter().any(|(n, _)| n == k),
                        "{} picks from {k}",
                        t.id
                    );
                }
            }
        }
        assert!(BUILT_IN.iter().filter(|t| t.group == "Conda").count() >= 8);
    }

    #[test]
    fn search_finds_by_plain_words() {
        let first = |q: &str| search(q)[0].id;
        assert_eq!(first("why did my container stop"), "docker-why");
        assert_eq!(first("unload a model"), "ollama-stop");
        assert_eq!(first("container logs"), "docker-logs");
        assert_eq!(first("clone conda environment"), "conda-clone");
        assert!(search("nothing like this zzz").is_empty());
        assert_eq!(search("").len(), BUILT_IN.len());
    }

    #[test]
    fn wsl_lists_are_read_as_utf16() {
        let wide: Vec<u8> = "Ubuntu\r\ndocker-desktop\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(text_of(&wide).contains("docker-desktop"));
        let lines: Vec<String> = vec!["NAME ID SIZE".into(), "qwen3:8b abc 5 GB".into()];
        assert_eq!(first_words(&lines, true), vec!["qwen3:8b"]);
    }
}
