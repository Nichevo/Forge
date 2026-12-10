//! Your conda environments on this PC, outside Docker: where conda is,
//! each environment's Python, size and packages, and running things in
//! one. This PC › Environments shows them; saved commands, tools and
//! shells can run in one.
//!
//! Forge never removes `base`, and keeps an export of an environment
//! (its `.yml`) before it removes one, so you can make it again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::Value;

use crate::quiet::NoWindow;
use crate::Locked;

/// Where conda is.
#[derive(Debug, Clone, Serialize)]
pub struct Conda {
    /// The conda program.
    pub exe: PathBuf,
    /// Its install folder (base).
    pub root: PathBuf,
}

/// One environment.
#[derive(Debug, Clone, Serialize)]
pub struct Env {
    pub name: String,
    pub path: PathBuf,
    pub base: bool,
    /// Its Python version, if it has Python.
    pub python: Option<String>,
    /// Packages installed (files in conda-meta).
    pub packages: usize,
    /// Bytes on disk, once worked out (see [`sizes`]).
    pub size: Option<u64>,
}

/// One installed package.
#[derive(Debug, Clone, Serialize)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub channel: String,
}

/// The usual places conda is installed, under a home or program folder.
const INSTALLS: &[&str] = &[
    "miniconda3",
    "anaconda3",
    "miniforge3",
    "mambaforge",
    "Miniconda3",
    "Anaconda3",
];

fn program_in(root: &Path) -> Option<PathBuf> {
    let p = if cfg!(windows) {
        root.join("Scripts").join("conda.exe")
    } else {
        root.join("bin").join("conda")
    };
    p.is_file().then_some(p)
}

/// The install folder of a conda program: `<root>/Scripts/conda.exe`,
/// `<root>/condabin/conda.bat` or `<root>/bin/conda`.
fn root_of(exe: &Path) -> Option<PathBuf> {
    exe.parent()?.parent().map(Path::to_path_buf)
}

/// The conda install folder you pointed Forge at (This PC ›
/// Environments), if any; it wins over looking.
static CHOSEN: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The last look: what it found and when (a miss is looked for again
/// after a minute, a find while its program is still there).
static LAST: Mutex<Option<(Instant, Option<Conda>)>> = Mutex::new(None);
const MISS_KEPT: Duration = Duration::from_secs(60);

/// The setting that keeps the install folder you chose.
pub const SETTING: &str = "conda_root";

/// Use this install folder (or a `conda.exe` / `conda.bat` in it), or
/// look again with `None`.
pub fn choose(root: Option<PathBuf>) {
    *CHOSEN.locked() = root;
    *LAST.locked() = None;
}

/// Use the install folder kept in the store, if you chose one.
pub fn load_choice(store: &crate::store::Store) {
    let typed = store
        .get_setting(SETTING)
        .ok()
        .flatten()
        .and_then(|v| v.as_str().map(PathBuf::from))
        .filter(|p| !p.as_os_str().is_empty());
    if typed != chosen() {
        choose(typed);
    }
}

/// The install folder you chose, if any.
pub fn chosen() -> Option<PathBuf> {
    CHOSEN.locked().clone()
}

/// The install folder from what you typed: the folder itself, or its
/// `Scripts`, `condabin` or `bin` folder, or a conda program in one.
pub fn root_from(typed: &Path) -> Option<PathBuf> {
    let mut p = typed.to_path_buf();
    if p.is_file() {
        p = p.parent()?.to_path_buf();
    }
    for _ in 0..2 {
        if program_in(&p).is_some() {
            return Some(p);
        }
        p = p.parent()?.to_path_buf();
    }
    None
}

/// Find conda: the folder you chose, `CONDA_EXE`, `PATH`, conda's own
/// list of environments, the Windows registry, then the usual install
/// folders under your user folder, on every drive. Kept between calls.
pub fn find() -> Option<Conda> {
    if let Some((at, last)) = LAST.locked().as_ref() {
        match last {
            Some(c) if c.exe.is_file() => return Some(c.clone()),
            None if at.elapsed() < MISS_KEPT => return None,
            _ => {}
        }
    }
    let found = look();
    *LAST.locked() = Some((Instant::now(), found.clone()));
    found
}

fn look() -> Option<Conda> {
    if let Some(root) = chosen().and_then(|c| root_from(&c)) {
        if let Some(exe) = program_in(&root) {
            return Some(Conda { exe, root });
        }
    }
    let mut tries: Vec<PathBuf> = Vec::new();
    if let Ok(e) = std::env::var("CONDA_EXE") {
        tries.push(PathBuf::from(e));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in ["conda.exe", "conda.bat", "conda"] {
                tries.push(dir.join(name));
            }
        }
    }
    for exe in tries {
        if !exe.is_file() {
            continue;
        }
        let Some(root) = root_of(&exe) else { continue };
        // condabin/conda.bat is a wrapper: use the real program beside it.
        if let Some(real) = program_in(&root) {
            return Some(Conda { exe: real, root });
        }
    }
    let homes = homes();
    let mut roots: Vec<PathBuf> = Vec::new();
    for home in &homes {
        roots.extend(roots_in_list(&home.join(".conda").join("environments.txt")));
    }
    roots.extend(registry_roots());
    for home in &homes {
        roots.extend(INSTALLS.iter().map(|n| home.join(n)));
    }
    roots.extend(other_drives(&homes));
    roots
        .into_iter()
        .find_map(|root| program_in(&root).map(|exe| Conda { exe, root }))
}

/// Your user folder and the other places installers use.
fn homes() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for var in ["USERPROFILE", "HOME", "LOCALAPPDATA", "ProgramData"] {
        if let Some(v) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            out.push(PathBuf::from(v));
        }
    }
    out
}

/// Install folders from conda's own list of environments
/// (`~/.conda/environments.txt`): each line is an environment, either an
/// install folder itself or `<install>/envs/<name>`.
pub fn roots_in_list(file: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(file) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let env = PathBuf::from(line);
        if program_in(&env).is_some() {
            out.push(env.clone());
        }
        if let Some(root) = env
            .parent()
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("envs"))
            })
            .and_then(Path::parent)
        {
            out.push(root.to_path_buf());
        }
    }
    out
}

/// Install folders the Anaconda and Miniconda installers record in the
/// registry (`Software\Python\ContinuumAnalytics\…\InstallPath`).
fn registry_roots() -> Vec<PathBuf> {
    if !cfg!(windows) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for hive in ["HKCU", "HKLM"] {
        let key = format!("{hive}\\Software\\Python\\ContinuumAnalytics");
        let Ok(o) = std::process::Command::new("reg")
            .no_window()
            .args(["query", &key, "/s"])
            .stdin(std::process::Stdio::null())
            .output()
        else {
            continue;
        };
        out.extend(paths_in_reg(&String::from_utf8_lossy(&o.stdout)));
    }
    out
}

/// The folders in `reg query` output's `REG_SZ` values.
pub fn paths_in_reg(text: &str) -> Vec<PathBuf> {
    text.lines()
        .filter_map(|l| l.split_once("REG_SZ"))
        .map(|(_, v)| PathBuf::from(v.trim()))
        .filter(|p| !p.as_os_str().is_empty())
        .collect()
}

/// The usual install folders on the other drives: a user folder like
/// `C:\Users\you` is also tried as `D:\Users\you`, and each drive's
/// top level too (`D:\miniconda3`).
fn other_drives(homes: &[PathBuf]) -> Vec<PathBuf> {
    if !cfg!(windows) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for d in b'C'..=b'Z' {
        let drive = format!("{}:\\", d as char);
        if !Path::new(&drive).is_dir() {
            continue;
        }
        for home in homes {
            let s = home.to_string_lossy();
            if let Some(rest) = s.get(1..).filter(|r| r.starts_with(":\\")) {
                let moved = PathBuf::from(format!("{}{}", d as char, rest));
                out.extend(INSTALLS.iter().map(|n| moved.join(n)));
            }
        }
        out.extend(INSTALLS.iter().map(|n| Path::new(&drive).join(n)));
    }
    out
}

/// The Python version in an environment, from its conda-meta records
/// (`python-3.11.5-h….json`).
pub fn python_in(env: &Path) -> Option<String> {
    let dir = std::fs::read_dir(env.join("conda-meta")).ok()?;
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix("python-") else {
            continue;
        };
        if !rest.starts_with(|c: char| c.is_ascii_digit()) {
            continue;
        }
        let version: String = rest.split('-').next().unwrap_or("").to_string();
        if !version.is_empty() {
            return Some(version);
        }
    }
    None
}

fn packages_in(env: &Path) -> usize {
    std::fs::read_dir(env.join("conda-meta"))
        .map(|d| {
            d.flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
                .count()
        })
        .unwrap_or(0)
}

/// An environment's name: `base` for the install folder, the folder's
/// name for one in an `envs` folder, and its whole path for one made
/// elsewhere with `-p` (conda gives those no name).
pub fn name_of(root: &Path, env: &Path) -> String {
    if env == root {
        return "base".into();
    }
    let in_envs = env
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|n| n.eq_ignore_ascii_case("envs"));
    match env.file_name() {
        Some(n) if in_envs => n.to_string_lossy().into_owned(),
        _ => env.display().to_string(),
    }
}

/// What `conda env list --json` lists, as environments.
pub fn envs_from(root: &Path, listed: &Value) -> Vec<Env> {
    let mut out: Vec<Env> = listed["envs"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .map(|path| Env {
                    name: name_of(root, &path),
                    base: path == root,
                    python: python_in(&path),
                    packages: packages_in(&path),
                    size: cached_size(&path),
                    path,
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| b.base.cmp(&a.base).then(a.name.cmp(&b.name)));
    out
}

impl Conda {
    async fn run(&self, args: &[&str], secs: u64) -> Result<String> {
        let mut c = tokio::process::Command::new(&self.exe);
        c.no_window()
            .args(args)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        let out = tokio::time::timeout(Duration::from_secs(secs), c.output())
            .await
            .with_context(|| format!("conda {} took over {secs} seconds", args.join(" ")))?
            .context("starting conda")?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            bail!(
                "conda {} failed: {}",
                args.join(" "),
                crate::tools::truncate_middle(err.trim(), 600)
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Every environment conda knows.
    pub async fn envs(&self) -> Result<Vec<Env>> {
        let text = self.run(&["env", "list", "--json"], 60).await?;
        let v: Value = serde_json::from_str(&text).context("reading conda's list")?;
        Ok(envs_from(&self.root, &v))
    }

    /// The environment called `name` (or at that path).
    pub async fn env(&self, name: &str) -> Result<Env> {
        self.envs()
            .await?
            .into_iter()
            .find(|e| e.name == name || e.path.to_string_lossy() == name)
            .with_context(|| format!("there is no conda environment called {name}"))
    }

    /// An environment's packages.
    pub async fn packages(&self, env: &Env) -> Result<Vec<Package>> {
        let p = env.path.to_string_lossy();
        let text = self.run(&["list", "-p", &p, "--json"], 120).await?;
        let v: Value = serde_json::from_str(&text).context("reading conda's package list")?;
        Ok(v.as_array()
            .map(|a| {
                a.iter()
                    .map(|p| Package {
                        name: p["name"].as_str().unwrap_or("").into(),
                        version: p["version"].as_str().unwrap_or("").into(),
                        channel: p["channel"].as_str().unwrap_or("").into(),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Write an environment's `.yml` into `dir`; the file.
    pub async fn export(&self, env: &Env, dir: &Path) -> Result<PathBuf> {
        let p = env.path.to_string_lossy();
        let text = self.run(&["env", "export", "-p", &p], 300).await?;
        if text.trim().is_empty() {
            bail!("conda exported nothing for {}", env.name);
        }
        std::fs::create_dir_all(dir)?;
        let file = dir.join(format!(
            "{}-{}.yml",
            env.name,
            chrono::Local::now().format("%Y%m%d-%H%M")
        ));
        std::fs::write(&file, text)?;
        Ok(file)
    }

    /// Remove an environment, after keeping its export in `exports`.
    /// Never `base`. The export's file.
    pub async fn remove(&self, env: &Env, exports: &Path) -> Result<PathBuf> {
        if env.base || env.path == self.root {
            bail!("Forge never removes base: it is conda itself");
        }
        let kept = self.export(env, exports).await?;
        let p = env.path.to_string_lossy();
        self.run(&["env", "remove", "-p", &p, "-y"], 600).await?;
        SIZES.locked().remove(&env.path);
        Ok(kept)
    }

    /// The line that switches a shell into an environment.
    pub fn activate_line(&self, env: &Path) -> String {
        if cfg!(windows) {
            format!(
                "call \"{}\" \"{}\"",
                self.root.join("Scripts").join("activate.bat").display(),
                env.display()
            )
        } else {
            format!(
                ". \"{}\" \"{}\"",
                self.root.join("bin").join("activate").display(),
                env.display()
            )
        }
    }

    /// A command line that runs `line` inside an environment.
    pub fn wrap(&self, env: &Path, line: &str) -> String {
        format!("{} && {line}", self.activate_line(env))
    }
}

/// Sizes worked out lately, by folder; kept ten minutes.
static SIZES: LazyLock<Mutex<HashMap<PathBuf, (Instant, u64)>>> = LazyLock::new(Mutex::default);
const SIZE_KEPT: Duration = Duration::from_secs(600);

fn cached_size(p: &Path) -> Option<u64> {
    SIZES
        .locked()
        .get(p)
        .filter(|(t, _)| t.elapsed() < SIZE_KEPT)
        .map(|(_, n)| *n)
}

/// Bytes in a folder and everything under it (links not followed). The
/// `envs` folder inside base is left out: those are environments of their
/// own, with their own sizes.
pub fn folder_size(p: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![p.to_path_buf()];
    let inner_envs = p.join("envs");
    while let Some(dir) = stack.pop() {
        if dir == inner_envs {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_symlink() {
                continue;
            }
            if t.is_dir() {
                stack.push(e.path());
            } else if let Ok(m) = e.metadata() {
                total += m.len();
            }
        }
    }
    total
}

/// Work out the sizes of these folders that aren't known yet, in the
/// background (a big environment takes a few seconds).
pub fn sizes(paths: Vec<PathBuf>) {
    let todo: Vec<PathBuf> = paths
        .into_iter()
        .filter(|p| cached_size(p).is_none())
        .collect();
    if todo.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        for p in todo {
            let n = folder_size(&p);
            SIZES.locked().insert(p, (Instant::now(), n));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_env(dir: &Path, python: &str) {
        let meta = dir.join("conda-meta");
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(meta.join(format!("python-{python}-h123_0.json")), "{}").unwrap();
        std::fs::write(meta.join("python-dateutil-2.9.0-pyhd8ed1ab_0.json"), "{}").unwrap();
        std::fs::write(meta.join("history"), "").unwrap();
        std::fs::write(dir.join("big.bin"), vec![0u8; 5000]).unwrap();
    }

    #[test]
    fn environments_are_named_and_read() {
        let tmp = std::env::temp_dir().join(format!("forge-conda-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let root = tmp.join("miniconda3");
        let ml = root.join("envs").join("ml");
        fake_env(&root, "3.12.4");
        fake_env(&ml, "3.10.14");
        let listed = serde_json::json!({"envs": [ml.to_string_lossy(), root.to_string_lossy()]});
        let envs = envs_from(&root, &listed);
        assert_eq!(envs[0].name, "base");
        assert!(envs[0].base);
        assert_eq!(envs[0].python.as_deref(), Some("3.12.4"));
        assert_eq!(envs[1].name, "ml");
        assert_eq!(envs[1].python.as_deref(), Some("3.10.14"));
        assert_eq!(envs[1].packages, 2);
        assert!(folder_size(&ml) >= 5000);
        // base doesn't count the environments inside it.
        assert!(folder_size(&root) < 10_000);
        sizes(vec![ml.clone()]);
        let until = Instant::now() + Duration::from_secs(5);
        while cached_size(&ml).is_none() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(cached_size(&ml).unwrap() >= 5000);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn commands_run_inside_an_environment() {
        let c = Conda {
            exe: PathBuf::from("/opt/conda/bin/conda"),
            root: PathBuf::from("/opt/conda"),
        };
        let line = c.wrap(Path::new("/opt/conda/envs/ml"), "python -V");
        if cfg!(windows) {
            assert!(line.starts_with("call \""));
        } else {
            assert_eq!(
                line,
                ". \"/opt/conda/bin/activate\" \"/opt/conda/envs/ml\" && python -V"
            );
        }
    }

    #[test]
    fn conda_is_found_from_its_list_the_registry_or_your_pick() {
        let tmp = std::env::temp_dir().join(format!("forge-conda-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let root = tmp.join("miniconda3");
        let exe = if cfg!(windows) {
            root.join("Scripts").join("conda.exe")
        } else {
            root.join("bin").join("conda")
        };
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "").unwrap();
        // conda's own list: base itself, one in envs, one made elsewhere.
        let list = tmp.join("environments.txt");
        let other = tmp.join("invoice-tool").join("env");
        std::fs::write(
            &list,
            format!(
                "{}\n{}\n{}\n",
                root.join("envs").join("genome").display(),
                other.display(),
                root.display()
            ),
        )
        .unwrap();
        let roots = roots_in_list(&list);
        assert_eq!(roots, vec![root.clone(), root.clone()]);
        // The registry's InstallPath values.
        let reg = "HKEY_CURRENT_USER\\Software\\Python\\ContinuumAnalytics\\Anaconda3x-64\\InstallPath\n    (Default)    REG_SZ    D:\\conda\\miniconda3\n    ExecutablePath    REG_SZ    D:\\conda\\miniconda3\\python.exe\n";
        let found = paths_in_reg(reg);
        assert_eq!(found[0], PathBuf::from("D:\\conda\\miniconda3"));
        // Typing the folder, its Scripts/bin folder or the program all work.
        assert_eq!(root_from(&root), Some(root.clone()));
        assert_eq!(root_from(exe.parent().unwrap()), Some(root.clone()));
        assert_eq!(root_from(&exe), Some(root.clone()));
        assert_eq!(root_from(&tmp.join("nothing")), None);
        // Environments made outside conda's folders go by their path.
        assert_eq!(name_of(&root, &root.join("envs").join("genome")), "genome");
        assert_eq!(name_of(&root, &other), other.display().to_string());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn base_is_never_removed() {
        let c = Conda {
            exe: PathBuf::from("conda-not-here"),
            root: PathBuf::from("/opt/conda"),
        };
        let base = Env {
            name: "base".into(),
            path: PathBuf::from("/opt/conda"),
            base: true,
            python: None,
            packages: 0,
            size: None,
        };
        let e = c.remove(&base, Path::new("/tmp")).await.unwrap_err();
        assert!(e.to_string().contains("never removes base"));
    }
}
