//! The Python files a command runs, read before you decide, and Forge's
//! own recommendation for the card.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{heredoc, inline_python, name_of, redirect, split, words, Effect};
use crate::pyscan::{self, Risk, Scan};

/// Forge's recommendation, shown at the top of the card.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Advice {
    /// `ok` (looks safe), `look` (probably fine, worth a glance) or
    /// `careful` (look closer before allowing).
    pub level: String,
    pub text: String,
}

/// A path the model gave, as a path on this PC. In the container the
/// task's folder is `/work`.
fn on_pc(raw: &str, cwd: &Path, workspace: &Path, contained: bool) -> Option<PathBuf> {
    let r = raw.trim();
    if contained {
        if r == "/work" {
            return Some(workspace.to_path_buf());
        }
        if let Some(rest) = r.strip_prefix("/work/") {
            return Some(workspace.join(rest));
        }
        if r.starts_with('/') {
            return None;
        }
    }
    let p = Path::new(r);
    let full = if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    };
    full.starts_with(workspace).then_some(full)
}

/// Test files in a folder: `test_*.py` and `*_test.py`, a level deep.
fn tests_in(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    let n = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    n.ends_with(".py") && (n.starts_with("test_") || n.ends_with("_test.py"))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// The Python files a command runs: scripts it names and the tests a test
/// run would pick up. Files that don't exist are returned by name in the
/// second list.
pub fn files(cmd: &str, workspace: &Path, contained: bool) -> (Vec<PathBuf>, Vec<String>) {
    let mut cwd = workspace.to_path_buf();
    let mut found: Vec<PathBuf> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for (piece, _) in split(cmd) {
        let (body, _) = redirect(&piece);
        let mut ws = words(&body);
        if ws.is_empty() {
            continue;
        }
        // `uv run python x.py`, `uv run pytest`.
        if name_of(&ws[0]) == "uv" && ws.get(1).is_some_and(|w| w == "run") {
            ws.drain(..2);
            while ws.first().is_some_and(|w| w.starts_with('-')) {
                ws.remove(0);
            }
            if ws.is_empty() {
                continue;
            }
        }
        let name = name_of(&ws[0]);
        let args = &ws[1..];
        if name == "cd" {
            if let Some(d) = args
                .first()
                .and_then(|a| on_pc(a, &cwd, workspace, contained))
            {
                cwd = d;
            }
            continue;
        }
        let is_python = matches!(name.as_str(), "python" | "python3" | "py");
        let module = args
            .iter()
            .position(|a| a == "-m")
            .and_then(|i| args.get(i + 1))
            .map(String::as_str);
        let test_run = name == "pytest" || matches!(module, Some("pytest" | "unittest"));
        if test_run {
            let start = if name == "pytest" {
                0
            } else {
                args.iter().position(|a| a == "-m").map_or(0, |i| i + 2)
            };
            let named: Vec<&String> = args[start..]
                .iter()
                .filter(|a| !a.starts_with('-'))
                .collect();
            let mut any = false;
            for a in named {
                let a = a.split("::").next().unwrap_or(a);
                if let Some(p) = on_pc(a, &cwd, workspace, contained) {
                    if p.is_dir() {
                        found.extend(tests_in(&p));
                        any = true;
                    } else if p.is_file() {
                        found.push(p);
                        any = true;
                    } else if a.ends_with(".py") {
                        missing.push(a.to_string());
                        any = true;
                    }
                }
            }
            if !any {
                let mut t = tests_in(&cwd.join("tests"));
                t.extend(tests_in(&cwd));
                found.extend(t);
            }
            continue;
        }
        if is_python && module.is_none() && !args.iter().any(|a| a == "-c") {
            if let Some(script) = args.iter().find(|a| a.ends_with(".py")) {
                match on_pc(script, &cwd, workspace, contained) {
                    Some(p) if p.is_file() => found.push(p),
                    _ => missing.push(script.clone()),
                }
            }
        }
    }
    found.dedup();
    (found, missing)
}

/// Read the Python a command runs, files and code written into it.
/// Returns what to say on the card, and what was found.
pub fn read(cmd: &str, workspace: &Path, contained: bool) -> Option<(String, Scan)> {
    let (files, missing) = files(cmd, workspace, contained);
    let mut said: Vec<String> = Vec::new();
    let mut scan: Option<Scan> = None;
    if !files.is_empty() {
        if let Some(s) = pyscan::scan_files(&files, workspace, contained) {
            let name = if s.files.len() > 1 && s.own.len() + 1 < s.files.len() {
                format!("{} test files", s.files.len() - s.own.len())
            } else {
                s.files.first().cloned().unwrap_or_default()
            };
            said.push(s.summary(&name));
            scan = Some(s);
        }
    }
    // Code written into the command: its risks count as well.
    let (_, docs) = heredoc::split_off(cmd);
    for (piece, _) in split(cmd) {
        let doc = heredoc::doc_of(&piece).and_then(|n| docs.get(n));
        let ws = words(&redirect(&piece).0);
        if ws.is_empty() {
            continue;
        }
        if let Some(code) = inline_python(&ws, &piece, doc) {
            let s = pyscan::scan_code(&code, workspace, contained);
            match scan.as_mut() {
                Some(all) => all.findings.extend(s.findings),
                None => scan = Some(s),
            }
        }
    }
    for m in missing {
        said.push(format!(
            "Forge couldn't find {m} in the task folder, so it couldn't read it first."
        ));
    }
    let scan = scan?;
    Some((said.join(" "), scan))
}

fn risks_words(r: &[Risk]) -> String {
    let w: Vec<&str> = r
        .iter()
        .map(|r| match r {
            Risk::Deletes => "deletes files",
            Risk::Network => "tries to use the internet",
            Risk::RunsPrograms => "starts other programs",
            Risk::Installs => "installs packages",
            Risk::System => "changes the system",
            Risk::BuildsCode => "runs code it builds itself",
            Risk::Outside => "names places outside the task folder",
            Risk::Writes => "writes files",
        })
        .collect();
    match w.len() {
        0 => String::new(),
        1 => w[0].to_string(),
        _ => format!("{} and {}", w[..w.len() - 1].join(", "), w[w.len() - 1]),
    }
}

/// Forge's recommendation from what it found. `effects` are every effect
/// of the action; `scan` what it read in the Python, if any.
pub fn advise(effects: &[Effect], scan: Option<&Scan>, contained: bool, runs: bool) -> Advice {
    let mut serious: Vec<Risk> = scan.map(Scan::serious).unwrap_or_default();
    serious.dedup();
    let shell_bad: Vec<Effect> = effects
        .iter()
        .copied()
        .filter(|e| {
            matches!(
                e,
                Effect::Deletes | Effect::System | Effect::Installs | Effect::Secret
            )
        })
        .filter(|e| {
            // Those the script itself does are said from the script.
            !serious.iter().any(|r| r.effect() == *e)
        })
        .collect();
    let unknown = effects.contains(&Effect::Unknown) && !serious.contains(&Risk::Outside);
    let only_reads = !effects.is_empty() && effects.iter().all(|e| *e == Effect::Reads);
    let box_words =
        "it runs in the task's container, with no internet, and only sees the task folder";
    let read_any = scan.is_some();
    let (level, text) = if only_reads {
        ("ok", "Safe to allow: it only reads.".to_string())
    } else if contained {
        if !shell_bad.is_empty() {
            (
                "look",
                format!(
                    "Probably fine: {box_words}, so the most it can touch is that folder. But it {}, so check it is what the task needs.",
                    shell_bad.iter().map(|e| e.label().to_ascii_lowercase()).collect::<Vec<_>>().join(" and ")
                ),
            )
        } else if !serious.is_empty() {
            let mut t = format!(
                "Probably fine: {box_words}, so the most it can touch is that folder. Worth a glance: the code {}.",
                risks_words(&serious)
            );
            if serious.contains(&Risk::Network) {
                t.push_str(" It has no internet there, so that part will fail.");
            }
            ("look", t)
        } else if unknown && !read_any {
            (
                "look",
                format!("Forge can't read all of it, but {box_words}. Allow if the reason fits the task."),
            )
        } else if read_any {
            (
                "ok",
                format!("Looks safe to allow: {box_words}, and nothing in the code Forge read is risky."),
            )
        } else {
            ("ok", format!("Looks safe to allow: {box_words}."))
        }
    } else if !shell_bad.is_empty() || serious.iter().any(|r| *r != Risk::Writes) {
        let mut why: Vec<String> = shell_bad
            .iter()
            .map(|e| e.label().to_ascii_lowercase())
            .collect();
        if !serious.is_empty() {
            why.push(format!("the code {}", risks_words(&serious)));
        }
        (
            "careful",
            format!(
                "Look closer before allowing: it runs on this PC, not in a container, and {}.",
                why.join("; ")
            ),
        )
    } else if unknown {
        (
            "look",
            "Forge can't tell what all of it does, and it runs on this PC. Allow only if the reason fits the task.".to_string(),
        )
    } else if runs && read_any {
        (
            "ok",
            "Looks safe to allow: nothing in the code Forge read is risky, and it stays in the task folder.".to_string(),
        )
    } else if runs && effects.contains(&Effect::RunsCode) {
        (
            "look",
            "It runs code Forge couldn't read first. Allow if the reason fits the task."
                .to_string(),
        )
    } else {
        return Advice::default();
    };
    Advice {
        level: level.into(),
        text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("forge-scripts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("tests")).unwrap();
        d
    }

    #[test]
    fn finds_the_script_in_the_container_folder() {
        let d = folder("find");
        std::fs::write(
            d.join("tests/test_disk_tool.py"),
            "def test_a():\n    assert 1\n",
        )
        .unwrap();
        let (f, missing) = files(
            "cd /work && python tests/test_disk_tool.py 2>&1 | tail -25",
            &d,
            true,
        );
        assert_eq!(f, vec![d.join("tests/test_disk_tool.py")]);
        assert!(missing.is_empty());
        let (f, _) = files("python -m pytest -q", &d, true);
        assert_eq!(f, vec![d.join("tests/test_disk_tool.py")]);
        let (_, missing) = files("python nothere.py", &d, false);
        assert_eq!(missing, vec!["nothere.py"]);
        let (said, scan) = read("cd /work && python tests/test_disk_tool.py", &d, true).unwrap();
        assert!(said.contains("has 1 test"), "{said}");
        let a = advise(&scan.effects(), Some(&scan), true, true);
        assert_eq!(a.level, "ok", "{a:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn deletes_on_this_pc_say_careful() {
        let d = folder("careful");
        std::fs::write(d.join("clean.py"), "import shutil\nshutil.rmtree('old')\n").unwrap();
        let (_, scan) = read("python clean.py", &d, false).unwrap();
        let a = advise(&scan.effects(), Some(&scan), false, true);
        assert_eq!(a.level, "careful");
        assert!(a.text.contains("deletes files"), "{a:?}");
        let a = advise(&scan.effects(), Some(&scan), true, true);
        assert_eq!(a.level, "look");
        let _ = std::fs::remove_dir_all(&d);
    }
}
