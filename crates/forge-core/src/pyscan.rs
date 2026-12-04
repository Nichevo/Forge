//! Reading a Python script before it runs, for the approval card.
//!
//! When a task asks to run Python (a script in its folder, a test run, a
//! script typed into the command with `python - <<EOF` or `python -c`),
//! Forge reads the code and says in plain words what it does: what it
//! imports, how many tests it has, and every line that deletes files,
//! uses the internet, starts other programs, installs software, writes
//! files or names a place outside the task's folder. The code is read,
//! never run, so this is a careful guess, not a proof: code built at run
//! time (`eval`, `exec`) is said so.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

use crate::explain::Effect;

/// Largest file read, in bytes.
const MAX_BYTES: u64 = 512 * 1024;
/// Most risky lines quoted for one kind of finding.
const MAX_QUOTES: usize = 3;
/// Most files read for one command (the script and the task's own
/// modules it imports).
pub const MAX_FILES: usize = 8;

/// One kind of thing a script does that matters for the decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    Deletes,
    Network,
    RunsPrograms,
    Installs,
    System,
    BuildsCode,
    Outside,
    Writes,
}

impl Risk {
    fn words(self) -> &'static str {
        match self {
            Self::Deletes => "deletes files",
            Self::Network => "uses the internet",
            Self::RunsPrograms => "starts other programs",
            Self::Installs => "installs packages",
            Self::System => "changes the system (permissions, processes, the registry)",
            Self::BuildsCode => "runs code it builds while running (eval/exec)",
            Self::Outside => "names places outside the task folder",
            Self::Writes => "writes files",
        }
    }

    pub fn effect(self) -> Effect {
        match self {
            Self::Deletes => Effect::Deletes,
            Self::Network => Effect::Network,
            Self::RunsPrograms | Self::BuildsCode => Effect::RunsCode,
            Self::Installs => Effect::Installs,
            Self::System => Effect::System,
            Self::Outside => Effect::Unknown,
            Self::Writes => Effect::Changes,
        }
    }

    /// Worth a careful look before allowing.
    pub fn serious(self) -> bool {
        !matches!(self, Self::Writes)
    }
}

/// A line that does something risky.
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub risk: Risk,
    /// Which file, as named on the card (`tests/test_tool.py`).
    pub file: String,
    pub line: usize,
    pub text: String,
}

/// What Forge read in one script and the modules of the task's own it
/// imports.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scan {
    /// Files read, as named on the card.
    pub files: Vec<String>,
    /// Lines of code in the main script.
    pub lines: usize,
    /// Modules it imports from outside the task (`json`, `pathlib`).
    pub imports: Vec<String>,
    /// The task's own modules it uses.
    pub own: Vec<String>,
    pub tests: usize,
    pub functions: usize,
    pub reads_files: bool,
    pub prints: bool,
    pub temp: bool,
    pub findings: Vec<Finding>,
}

impl Scan {
    pub fn risks(&self) -> BTreeSet<Risk> {
        self.findings.iter().map(|f| f.risk).collect()
    }

    pub fn effects(&self) -> Vec<Effect> {
        let mut fx: Vec<Effect> = vec![Effect::RunsCode];
        fx.extend(self.risks().into_iter().map(Risk::effect));
        if self.reads_files {
            fx.push(Effect::Reads);
        }
        fx.sort();
        fx.dedup();
        fx
    }

    /// Anything worth a careful look.
    pub fn serious(&self) -> Vec<Risk> {
        self.risks().into_iter().filter(|r| r.serious()).collect()
    }

    /// What it does, in a few plain sentences.
    pub fn summary(&self, name: &str) -> String {
        let head = format!(
            "Forge read {name} ({} line{})",
            self.lines,
            if self.lines == 1 { "" } else { "s" }
        );
        self.describe(head, name)
    }

    /// As `summary`, for code written into the command itself.
    pub fn inline(&self) -> String {
        self.describe(String::new(), "the script")
    }

    fn describe(&self, head: String, name: &str) -> String {
        let mut s = head;
        let mut uses: Vec<String> = Vec::new();
        if !self.imports.is_empty() {
            uses.push(format!("imports {}", list(&self.imports, 6)));
        }
        if !self.own.is_empty() {
            uses.push(format!("uses the task's own {}", list(&self.own, 4)));
        }
        if self.tests > 0 {
            uses.push(format!(
                "has {} test{}",
                self.tests,
                if self.tests == 1 { "" } else { "s" }
            ));
        } else if self.functions > 0 {
            uses.push(format!(
                "defines {} function{}",
                self.functions,
                if self.functions == 1 { "" } else { "s" }
            ));
        }
        if !uses.is_empty() {
            s.push_str(if s.is_empty() { "It " } else { ": it " });
            s.push_str(&join(&uses));
        }
        if !s.is_empty() {
            s.push('.');
        }
        let mut does: Vec<&str> = Vec::new();
        if self.reads_files {
            does.push("reads files");
        }
        if self.risks().contains(&Risk::Writes) {
            does.push(if self.temp {
                "writes files (some in a temporary folder)"
            } else {
                "writes files"
            });
        } else if self.temp {
            does.push("works in a temporary folder");
        }
        if self.prints {
            does.push("prints what it finds");
        }
        if !does.is_empty() {
            s.push_str(" It ");
            s.push_str(&join(
                &does.iter().map(|d| d.to_string()).collect::<Vec<_>>(),
            ));
            s.push('.');
        }
        let serious = self.serious();
        let none: Vec<Risk> = [
            Risk::Deletes,
            Risk::Network,
            Risk::RunsPrograms,
            Risk::Installs,
        ]
        .into_iter()
        .filter(|r| !serious.contains(r))
        .collect();
        for r in &serious {
            let quotes: Vec<String> = self
                .findings
                .iter()
                .filter(|f| f.risk == *r)
                .take(MAX_QUOTES)
                .map(|f| {
                    let at = if self.files.len() > 1 || f.file != name {
                        format!("{} line {}", f.file, f.line)
                    } else {
                        format!("line {}", f.line)
                    };
                    format!("{at}: {}", f.text)
                })
                .collect();
            s.push_str(&format!(" It {} ({}).", r.words(), quotes.join("; ")));
        }
        if !none.is_empty() {
            s.push_str(&format!(
                " Nothing in it {}.",
                join(
                    &none
                        .iter()
                        .map(|r| r.words().to_string())
                        .collect::<Vec<_>>()
                )
                .replace(" and ", " or ")
            ));
        }
        s.trim().to_string()
    }
}

fn join(xs: &[String]) -> String {
    match xs.len() {
        0 => String::new(),
        1 => xs[0].clone(),
        _ => format!("{} and {}", xs[..xs.len() - 1].join(", "), xs[xs.len() - 1]),
    }
}

fn list(xs: &[String], n: usize) -> String {
    if xs.len() <= n {
        join(xs)
    } else {
        format!("{} and {} more", xs[..n].join(", "), xs.len() - n)
    }
}

/// Modules that reach the internet.
const NET_MODULES: &[&str] = &[
    "requests",
    "urllib",
    "urllib3",
    "httpx",
    "aiohttp",
    "http",
    "socket",
    "ftplib",
    "smtplib",
    "paramiko",
    "websockets",
    "websocket",
    "boto3",
    "telnetlib",
];

fn rules() -> &'static [(Regex, Risk)] {
    static R: OnceLock<Vec<(Regex, Risk)>> = OnceLock::new();
    R.get_or_init(|| {
        [
            (
                r"\b(os\.(remove|unlink|rmdir|removedirs)|shutil\.rmtree|send2trash)\s*\(|\.(unlink|rmdir)\s*\(",
                Risk::Deletes,
            ),
            (
                r"\b(urlopen|urlretrieve)\s*\(|\b(requests|httpx)\.(get|post|put|delete|patch|head|request|Client|Session)\b|\bsocket\.(socket|create_connection)\b",
                Risk::Network,
            ),
            (
                r"\bsubprocess\.|\bos\.(system|popen|exec\w*|spawn\w*|startfile)\s*\(|\bPopen\s*\(",
                Risk::RunsPrograms,
            ),
            (r"(?i)\bpip\s+install\b|\bensurepip\b", Risk::Installs),
            (
                r"\b(os\.(chmod|chown|kill|setuid)|ctypes\.|winreg\b|signal\.)|\bshutdown\b",
                Risk::System,
            ),
            (r"(^|[^\w.])(eval|exec|__import__)\s*\(", Risk::BuildsCode),
            (
                r#"\bopen\s*\([^)]*,\s*(mode\s*=\s*)?f?['"][^'"]*[wax+]|\.(write_text|write_bytes|touch|mkdir|to_csv|to_excel|to_json|to_parquet|savefig)\s*\(|\bshutil\.(copy\w*|move)\s*\(|\bos\.(rename|replace|makedirs|mkdir)\s*\(|\bjson\.dump\s*\("#,
                Risk::Writes,
            ),
        ]
        .into_iter()
        .map(|(p, r)| (Regex::new(p).expect("valid pattern"), r))
        .collect()
    })
}

fn re(p: &'static str, cell: &'static OnceLock<Regex>) -> &'static Regex {
    cell.get_or_init(|| Regex::new(p).expect("valid pattern"))
}

/// The code of a line without its comment, and with string contents
/// blanked out (`"rm -rf"` reads as `""`), so words inside strings and
/// comments don't count as code. Triple-quoted strings across lines are
/// tracked by the caller.
fn code_only(line: &str) -> String {
    strip(line, true)
}

/// The line without its comment, strings kept.
fn no_comment(line: &str) -> String {
    strip(line, false)
}

fn strip(line: &str, blank_strings: bool) -> String {
    let mut out = String::new();
    let mut quote: Option<char> = None;
    let mut prev = '\0';
    for c in line.chars() {
        match quote {
            Some(q) => {
                if c == q && prev != '\\' {
                    quote = None;
                    out.push(c);
                } else if !blank_strings {
                    out.push(c);
                }
            }
            None => {
                if c == '#' {
                    break;
                }
                if c == '"' || c == '\'' {
                    quote = Some(c);
                }
                out.push(c);
            }
        }
        prev = if prev == '\\' && c == '\\' { '\0' } else { c };
    }
    out
}

/// Absolute paths in a line's strings: `"/etc/passwd"`, `r"C:\Users"`.
fn paths_in(line: &str) -> Vec<String> {
    static P: OnceLock<Regex> = OnceLock::new();
    re(
        r#"[rRbBfF]?['"]((?:/|[A-Za-z]:[\\/]|\\\\|~[/\\])[^'"]*)['"]"#,
        &P,
    )
    .captures_iter(line)
    .map(|c| c[1].to_string())
    .collect()
}

/// Is this path inside what the task may use? In the container: `/work`,
/// `/tmp` and the read-only `/read` mounts. On this PC: the task folder.
fn path_ok(p: &str, workspace: &Path, contained: bool) -> bool {
    let low = p.replace('\\', "/").to_ascii_lowercase();
    if contained {
        return ["/work", "/tmp", "/read", "/dev/null"]
            .iter()
            .any(|ok| low == *ok || low.starts_with(&format!("{ok}/")));
    }
    if low == "/dev/null" {
        return true;
    }
    let ws = workspace
        .display()
        .to_string()
        .replace('\\', "/")
        .to_ascii_lowercase();
    !ws.is_empty() && low.starts_with(&ws)
}

/// Read one file's code into `scan`. `name` is how the card names it.
fn read_code(scan: &mut Scan, code: &str, name: &str, ctx: &Ctx, main: bool) -> Vec<String> {
    static IMPORT: OnceLock<Regex> = OnceLock::new();
    static FROM: OnceLock<Regex> = OnceLock::new();
    static TEST: OnceLock<Regex> = OnceLock::new();
    static DEF: OnceLock<Regex> = OnceLock::new();
    static READ: OnceLock<Regex> = OnceLock::new();
    let import = re(r"^\s*import\s+(.+)$", &IMPORT);
    let from = re(r"^\s*from\s+([\w.]+)\s+import\b", &FROM);
    let test = re(r"^\s*(async\s+)?def\s+test\w*\s*\(", &TEST);
    let def = re(r"^\s*(async\s+)?def\s+\w+\s*\(", &DEF);
    let read = re(
        r"\bopen\s*\(|\.(read_text|read_bytes|iterdir|glob|rglob|stat)\s*\(|\bos\.(listdir|walk|scandir|stat|path\.getsize)\b|\bshutil\.disk_usage\b|\bjson\.load\s*\(|\bpsutil\.|\bglob\.glob\s*\(",
        &READ,
    );
    let mut modules: Vec<String> = Vec::new();
    let mut in_triple: Option<&str> = None;
    let mut count = 0;
    for (i, raw) in code.lines().enumerate() {
        let n = i + 1;
        // Skip docstrings and other triple-quoted text.
        if let Some(q) = in_triple {
            if raw.contains(q) {
                in_triple = None;
            }
            continue;
        }
        let trimmed = raw.trim();
        for q in ["\"\"\"", "'''"] {
            if trimmed.matches(q).count() == 1 {
                in_triple = Some(q);
            }
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        count += 1;
        let code = code_only(raw);
        let kept = no_comment(raw);
        if let Some(c) = import.captures(&code) {
            for m in c[1].split(',') {
                let m = m.split_whitespace().next().unwrap_or("").to_string();
                if !m.is_empty() {
                    modules.push(m);
                }
            }
        } else if let Some(c) = from.captures(&code) {
            modules.push(c[1].to_string());
        }
        if test.is_match(&code) {
            scan.tests += 1;
        } else if def.is_match(&code) {
            scan.functions += 1;
        }
        if code.contains("print(") || code.contains("logging.") {
            scan.prints = true;
        }
        if code.contains("tempfile")
            || code.contains("tmp_path")
            || code.contains("TemporaryDirectory")
        {
            scan.temp = true;
        }
        if read.is_match(&code) {
            scan.reads_files = true;
        }
        let shown = crate::tools::truncate_middle(trimmed, 90);
        let mut seen: BTreeSet<Risk> = BTreeSet::new();
        for (rx, risk) in rules() {
            // A pip install and a file mode sit inside strings.
            let hay = if matches!(risk, Risk::Installs | Risk::Writes) {
                kept.as_str()
            } else {
                code.as_str()
            };
            if rx.is_match(hay) && seen.insert(*risk) {
                scan.findings.push(Finding {
                    risk: *risk,
                    file: name.to_string(),
                    line: n,
                    text: shown.clone(),
                });
            }
        }
        if paths_in(&kept)
            .iter()
            .any(|p| !path_ok(p, &ctx.workspace, ctx.contained))
        {
            scan.findings.push(Finding {
                risk: Risk::Outside,
                file: name.to_string(),
                line: n,
                text: shown,
            });
        }
    }
    if main {
        scan.lines = count;
    }
    // Imports that reach the internet count as using it, even before a
    // call Forge recognises.
    for m in &modules {
        let top = m.split('.').next().unwrap_or(m);
        if NET_MODULES.contains(&top)
            && !(top == "http" && m.contains("HTTPStatus"))
            && !scan.findings.iter().any(|f| f.risk == Risk::Network)
        {
            scan.findings.push(Finding {
                risk: Risk::Network,
                file: name.to_string(),
                line: 0,
                text: format!("imports {m}"),
            });
        }
    }
    modules
}

/// Folders the code adds to `sys.path`, as folders on this PC.
fn path_dirs(code: &str, ctx: &Ctx, base: &Path) -> Vec<PathBuf> {
    static P: OnceLock<Regex> = OnceLock::new();
    re(
        r#"sys\.path\.(?:insert\s*\(\s*\d+\s*,|append\s*\()\s*[rR]?['"]([^'"]+)['"]"#,
        &P,
    )
    .captures_iter(code)
    .filter_map(|c| {
        let raw = c[1].replace('\\', "/");
        let p = if ctx.contained && (raw == "/work" || raw.starts_with("/work/")) {
            ctx.workspace
                .join(raw.trim_start_matches("/work").trim_start_matches('/'))
        } else if Path::new(&raw).is_absolute() {
            PathBuf::from(&raw)
        } else {
            base.join(&raw)
        };
        p.starts_with(&ctx.workspace).then_some(p)
    })
    .collect()
}

struct Ctx {
    /// The task's folder on this PC.
    workspace: PathBuf,
    /// Runs in the task's container (where the folder is `/work`).
    contained: bool,
}

/// Read code typed into the command (`python - <<EOF`, `python -c`).
pub fn scan_code(code: &str, workspace: &Path, contained: bool) -> Scan {
    let ctx = Ctx {
        workspace: workspace.to_path_buf(),
        contained,
    };
    let mut scan = Scan {
        files: vec!["the script".into()],
        ..Default::default()
    };
    let modules = read_code(&mut scan, code, "the script", &ctx, true);
    if workspace.as_os_str().is_empty() {
        scan.imports = modules
            .iter()
            .map(|m| m.split('.').next().unwrap_or(m).to_string())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
    } else {
        let mut dirs = vec![workspace.to_path_buf()];
        dirs.extend(path_dirs(code, &ctx, workspace));
        follow_own(&mut scan, &modules, &dirs, &ctx, code);
    }
    tidy(&mut scan);
    scan
}

/// Read script files in the task folder: the first is the main one.
pub fn scan_files(files: &[PathBuf], workspace: &Path, contained: bool) -> Option<Scan> {
    let ctx = Ctx {
        workspace: workspace.to_path_buf(),
        contained,
    };
    let mut scan = Scan::default();
    let mut modules = Vec::new();
    let mut dirs = vec![workspace.to_path_buf()];
    let mut code_all = String::new();
    for (i, f) in files.iter().take(MAX_FILES).enumerate() {
        let Some(code) = read_file(f) else { continue };
        let name = card_name(f, workspace);
        scan.files.push(name.clone());
        let before = scan.lines;
        modules.extend(read_code(&mut scan, &code, &name, &ctx, true));
        if i > 0 {
            scan.lines += before;
        }
        if let Some(d) = f.parent() {
            dirs.extend(path_dirs(&code, &ctx, d));
            dirs.push(d.to_path_buf());
            if let Some(up) = d.parent().filter(|u| u.starts_with(workspace)) {
                dirs.push(up.to_path_buf());
            }
        }
        code_all.push_str(&code);
    }
    if scan.files.is_empty() {
        return None;
    }
    follow_own(&mut scan, &modules, &dirs, &ctx, &code_all);
    tidy(&mut scan);
    Some(scan)
}

fn read_file(f: &Path) -> Option<String> {
    let meta = std::fs::metadata(f).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    std::fs::read_to_string(f).ok()
}

fn card_name(f: &Path, workspace: &Path) -> String {
    f.strip_prefix(workspace)
        .map(|r| r.display().to_string().replace('\\', "/"))
        .unwrap_or_else(|_| f.display().to_string())
}

/// Also read the task's own modules the script imports (one level), and
/// when it loads modules by path (`importlib`), the task's top-level
/// Python files: what they do is what the script does.
fn follow_own(scan: &mut Scan, modules: &[String], dirs: &[PathBuf], ctx: &Ctx, code: &str) {
    let mut own: Vec<PathBuf> = Vec::new();
    for m in modules {
        let rel = m.replace('.', "/");
        for d in dirs {
            for cand in [
                d.join(format!("{rel}.py")),
                d.join(&rel).join("__init__.py"),
            ] {
                if cand.is_file() && !own.contains(&cand) {
                    own.push(cand);
                }
            }
        }
    }
    let by_path = code.contains("spec_from_file_location")
        || code.contains("importlib.import_module")
        || code.contains("runpy.");
    if by_path {
        for d in [ctx.workspace.clone(), ctx.workspace.join("src")] {
            if let Ok(rd) = std::fs::read_dir(&d) {
                let mut found: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.extension().is_some_and(|x| x == "py")
                            && !p
                                .file_name()
                                .is_some_and(|n| n.to_string_lossy().starts_with("test"))
                    })
                    .collect();
                found.sort();
                for p in found {
                    if !own.contains(&p) {
                        own.push(p);
                    }
                }
            }
        }
    }
    let names_own: Vec<String> = modules
        .iter()
        .filter(|m| {
            let rel = m.replace('.', "/");
            dirs.iter().any(|d| {
                d.join(format!("{rel}.py")).is_file() || d.join(&rel).join("__init__.py").is_file()
            })
        })
        .cloned()
        .collect();
    scan.imports = modules
        .iter()
        .filter(|m| !names_own.contains(m))
        .map(|m| m.split('.').next().unwrap_or(m).to_string())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let room = MAX_FILES.saturating_sub(scan.files.len());
    for p in own.into_iter().take(room) {
        let name = card_name(&p, &ctx.workspace);
        if scan.files.contains(&name) {
            continue;
        }
        let Some(code) = read_file(&p) else { continue };
        // What the task's own module does counts; its imports are its own.
        let mut sub = Scan::default();
        read_code(&mut sub, &code, &name, ctx, false);
        scan.findings.extend(sub.findings);
        scan.reads_files |= sub.reads_files;
        scan.temp |= sub.temp;
        scan.files.push(name.clone());
        scan.own.push(name);
    }
}

fn tidy(scan: &mut Scan) {
    scan.findings
        .sort_by(|a, b| (a.risk, a.file.as_str(), a.line).cmp(&(b.risk, b.file.as_str(), b.line)));
    scan.findings.dedup();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_del_is_not_a_file_delete() {
        let s = scan_code(
            "import json\nprev = {'drives': {'G:': 1}}\ndel prev['drives']['G:']\nprint(prev)\n",
            Path::new("/nowhere"),
            true,
        );
        assert!(!s.risks().contains(&Risk::Deletes), "{s:?}");
        assert!(s.prints);
        assert_eq!(s.imports, vec!["json"]);
        let text = s.summary("the script");
        assert!(text.contains("Nothing in it deletes files"), "{text}");
    }

    #[test]
    fn finds_risky_lines_with_numbers() {
        let code = "import shutil, subprocess\n\
                    # shutil.rmtree('/comment') does not count\n\
                    shutil.rmtree('build')\n\
                    subprocess.run(['ls'])\n\
                    open('/etc/hosts').read()\n\
                    with open('out.txt', 'w') as f: f.write('x')\n";
        let s = scan_code(code, Path::new("/nowhere"), true);
        let risks = s.risks();
        assert!(risks.contains(&Risk::Deletes));
        assert!(risks.contains(&Risk::RunsPrograms));
        assert!(risks.contains(&Risk::Outside));
        assert!(risks.contains(&Risk::Writes));
        let del = s.findings.iter().find(|f| f.risk == Risk::Deletes).unwrap();
        assert_eq!(del.line, 3);
        let text = s.summary("the script");
        assert!(
            text.contains("deletes files (line 3: shutil.rmtree('build'))"),
            "{text}"
        );
    }

    #[test]
    fn strings_and_container_paths_are_fine() {
        let s = scan_code(
            "p = '/work/out/report.md'\nq = '/tmp/x.json'\nprint('rm -rf / is just text')\n",
            Path::new("/nowhere"),
            true,
        );
        assert!(s.serious().is_empty(), "{s:?}");
        // On this PC, a Linux path is outside the folder.
        let s = scan_code("p = '/tmp/x.json'\n", Path::new("/nowhere"), false);
        assert!(s.risks().contains(&Risk::Outside));
    }

    #[test]
    fn network_imports_count() {
        let s = scan_code(
            "import requests\nr = requests.get(u)\n",
            Path::new("/x"),
            true,
        );
        assert!(s.risks().contains(&Risk::Network));
        let s = scan_code(
            "from urllib.request import urlopen\n",
            Path::new("/x"),
            true,
        );
        assert!(s.risks().contains(&Risk::Network));
    }

    #[test]
    fn reads_the_tasks_own_modules() {
        let root = std::env::temp_dir().join(format!("forge-pyscan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("tests")).unwrap();
        let dir = Dir(root);
        std::fs::write(
            dir.path().join("disk_tool.py"),
            "import os\ndef clean(p):\n    os.remove(p)\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("tests/test_disk_tool.py"),
            "import sys\nimport disk_tool\n\ndef test_a():\n    assert disk_tool\n\ndef test_b():\n    pass\n",
        )
        .unwrap();
        let s = scan_files(
            &[dir.path().join("tests/test_disk_tool.py")],
            dir.path(),
            true,
        )
        .unwrap();
        assert_eq!(s.tests, 2);
        assert_eq!(s.own, vec!["disk_tool.py"]);
        let del = s.findings.iter().find(|f| f.risk == Risk::Deletes).unwrap();
        assert_eq!(del.file, "disk_tool.py");
        assert_eq!(del.line, 3);
        let text = s.summary("tests/test_disk_tool.py");
        assert!(text.contains("has 2 tests"), "{text}");
        assert!(text.contains("disk_tool.py line 3"), "{text}");
        let _ = std::fs::remove_dir_all(dir.path());
    }

    struct Dir(PathBuf);
    impl Dir {
        fn path(&self) -> &Path {
            &self.0
        }
    }
}
