//! Checks a step can't quietly loosen. A small model that can't make a test
//! pass may delete it, skip it or edit the check instead, and the check then
//! passes. So when a step changes its tests or the check itself, Forge also
//! runs the check with those files as they were before the step, on the new
//! code, and counts the tests in the files it changed. Fewer tests, or old
//! tests that fail, hand the work back once; after that you are told to look.
//!
//! "Before the step" comes from the step history (`history.rs`), so this
//! works in folders with and without git. The guardrails kit is not in that
//! history: when a step edited it, Forge's own copy runs instead.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::history::History;
use crate::tools::Toolbox;
use crate::workspace::CheckResult;

/// The run event that holds what Forge found.
pub const EVENT: &str = "kept";

/// In a hand-back's text, so it hands back only once for this.
pub const MARK: &str = " (its tests or check changed)";

/// Where the step's own versions wait while the old files are put back.
const BACKUP: &str = ".forge/kept-backup";

/// Forge's own copy of the guardrails kit, when a step edited the folder's.
const KIT_COPY: &str = ".forge/guardrails-as-forge-wrote-it.py";

/// What a step did to its tests and its check.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    /// Test files the step changed or removed (new ones are not listed).
    pub test_files: Vec<String>,
    /// Settings files that steer the check (pytest.ini, ruff.toml…).
    pub check_files: Vec<String>,
    /// The guardrails kit in the folder was edited during the step.
    pub kit_changed: bool,
    /// Tests in the files the step changed, before and after it. A test
    /// marked skip or ignore does not count.
    pub tests_before: usize,
    pub tests_after: usize,
    /// Tests that are gone or now skipped, by name, when the count fell.
    pub gone: Vec<String>,
    /// The check with the files as they were before the step.
    pub old_check: Option<CheckResult>,
    /// Why the old check could not run.
    pub old_check_error: Option<String>,
}

impl Kept {
    /// Fewer tests, or the old ones fail on the new code.
    pub fn loosened(&self) -> bool {
        self.tests_after < self.tests_before || self.old_check.as_ref().is_some_and(|c| !c.passed)
    }

    /// Anything worth showing.
    pub fn any(&self) -> bool {
        !self.test_files.is_empty() || !self.check_files.is_empty() || self.kit_changed
    }

    /// What it found, in plain words, a line each.
    pub fn findings(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.tests_after < self.tests_before {
            let mut l = format!(
                "There are fewer tests: {} before this step, {} now, in the files it changed.",
                self.tests_before, self.tests_after
            );
            if !self.gone.is_empty() {
                l.push_str(&format!(
                    " Gone or skipped: {}.",
                    crate::tools::truncate_middle(&self.gone.join(", "), 400)
                ));
            }
            out.push(l);
        }
        if let Some(c) = self.old_check.as_ref().filter(|c| !c.passed) {
            let what = match (
                self.test_files.is_empty() && self.check_files.is_empty(),
                self.kit_changed,
            ) {
                (true, true) => "Forge's own copy of the guardrails kit".to_string(),
                (_, kit) => format!(
                    "the {} as they were before this step{}",
                    [
                        (!self.test_files.is_empty()).then_some("tests"),
                        (!self.check_files.is_empty()).then_some("check settings"),
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" and "),
                    if kit {
                        " and Forge's own guardrails kit"
                    } else {
                        ""
                    }
                ),
            };
            out.push(format!(
                "The check fails with {what}:\n{}",
                crate::tools::truncate_middle(c.output.trim(), 3_000)
            ));
        }
        out
    }

    /// The hand-back for the model.
    pub fn hand_back(&self, command: &str) -> String {
        format!(
            "the check `{command}` passes, but this step changed its tests or the check itself{MARK}.\n{}\n\
             Put back what was removed, skipped or loosened, and make the code pass the tests as they were. \
             If the ask really means these tests should change, keep your change and say in your answer \
             which tests you changed and why; Forge then shows it to the person to look at.",
            self.findings().join("\n")
        )
    }
}

/// Whether a path is a test file.
pub fn is_test_file(path: &str) -> bool {
    let p = path.replace('\\', "/").to_lowercase();
    let name = p.rsplit('/').next().unwrap_or(&p);
    let in_test_dir = p
        .split('/')
        .rev()
        .skip(1)
        .any(|d| matches!(d, "tests" | "test" | "__tests__" | "spec" | "specs"));
    in_test_dir
        || name == "conftest.py"
        || (name.starts_with("test_") && name.ends_with(".py"))
        || name.ends_with("_test.py")
        || name.ends_with("_test.go")
        || name.ends_with("_test.rs")
        || name.contains(".test.")
        || name.contains(".spec.")
}

/// Whether a path is a settings file that only steers the check. Manifests
/// such as Cargo.toml or package.json are left out: putting back an old one
/// would drop what the step rightly added.
pub fn is_check_file(path: &str) -> bool {
    let p = path.replace('\\', "/").to_lowercase();
    let name = p.rsplit('/').next().unwrap_or(&p);
    matches!(
        name,
        "pytest.ini"
            | "tox.ini"
            | ".coveragerc"
            | "mypy.ini"
            | ".mypy.ini"
            | "ruff.toml"
            | ".ruff.toml"
            | "clippy.toml"
            | ".clippy.toml"
            | ".eslintrc"
            | ".eslintrc.js"
            | ".eslintrc.cjs"
            | ".eslintrc.json"
            | ".eslintrc.yml"
    ) || [
        "eslint.config.",
        "jest.config.",
        "vitest.config.",
        "playwright.config.",
    ]
    .iter()
    .any(|s| name.starts_with(s))
}

/// The tests in a file, by name: Python `def test_…`, Rust `#[test]`,
/// JavaScript and TypeScript `it("…")` / `test("…")`, Go `func TestX`.
/// Tests marked skip or ignore are left out, so skipping one counts as
/// removing it.
pub fn test_names(path: &str, text: &str) -> Vec<String> {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "py" => python_tests(text),
        "rs" => rust_tests(text),
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" => js_tests(text),
        "go" => text
            .lines()
            .filter_map(|l| l.trim_start().strip_prefix("func Test"))
            .filter_map(|r| r.split('(').next())
            .map(|n| format!("Test{}", n.trim()))
            .collect(),
        _ => Vec::new(),
    }
}

fn python_tests(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut skipped = false;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with('@') {
            skipped |= t.contains("skip") || t.contains("xfail");
            continue;
        }
        let def = t.strip_prefix("async ").unwrap_or(t);
        if let Some(rest) = def.strip_prefix("def ") {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if name.starts_with("test") && !skipped {
                out.push(name);
            }
        }
        if !t.is_empty() && !t.starts_with('#') {
            skipped = false;
        }
    }
    out
}

fn rust_tests(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut test, mut ignored) = (false, false);
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("#[") {
            let attr = t.trim_start_matches("#[");
            test |= attr.starts_with("test")
                || attr
                    .split(['(', ']'])
                    .next()
                    .is_some_and(|a| a.ends_with("::test"));
            ignored |= attr.starts_with("ignore");
            continue;
        }
        if test {
            let f = t
                .trim_start_matches("pub ")
                .trim_start_matches("async ")
                .strip_prefix("fn ");
            if let Some(rest) = f {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if !ignored && !name.is_empty() {
                    out.push(name);
                }
            }
        }
        if !t.is_empty() && !t.starts_with("//") {
            test = false;
            ignored = false;
        }
    }
    out
}

fn js_tests(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for word in ["it", "test"] {
        let mut rest = text;
        while let Some(at) = rest.find(word) {
            let before = rest[..at].chars().next_back();
            let after = &rest[at + word.len()..];
            rest = after;
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.' || c == '$') {
                continue;
            }
            let after = after.trim_start();
            let Some(args) = after.strip_prefix('(') else {
                continue;
            };
            let args = args.trim_start();
            let Some(q) = args
                .chars()
                .next()
                .filter(|c| matches!(c, '\'' | '"' | '`'))
            else {
                continue;
            };
            if let Some(end) = args[1..].find(q) {
                out.push(args[1..=end].to_string());
            }
        }
    }
    out
}

/// What a step did to its tests and check, and the check run with the old
/// files. None when it touched neither. `since` is when the run started,
/// to tell whether the guardrails kit was edited in it.
pub async fn look(
    data_dir: &Path,
    folder: &Path,
    command: &str,
    since: SystemTime,
    toolbox: &Toolbox,
) -> Result<Option<Kept>> {
    recover(folder);
    let mut k = Kept::default();
    // Old files to put back for the old check: (path, old bytes).
    let mut put_back: Vec<(String, Vec<u8>)> = Vec::new();
    let mut before: BTreeMap<String, usize> = BTreeMap::new();
    let mut after: BTreeMap<String, usize> = BTreeMap::new();
    if let Some(h) = History::open(data_dir, folder) {
        if let Some(tip) = h.tip().await {
            let now = h.now().await?;
            for f in h.files(&tip, &now).await? {
                let old_path = f.from.clone().unwrap_or_else(|| f.path.clone());
                let old = if f.status == "added" {
                    None
                } else {
                    h.show(&tip, &old_path).await?
                };
                let new = if f.status == "removed" {
                    None
                } else {
                    std::fs::read(folder.join(&f.path)).ok()
                };
                let text = |b: &Option<Vec<u8>>| {
                    b.as_ref()
                        .map(|b| String::from_utf8_lossy(b).into_owned())
                        .unwrap_or_default()
                };
                for n in test_names(&old_path, &text(&old)) {
                    *before.entry(n).or_default() += 1;
                }
                for n in test_names(&f.path, &text(&new)) {
                    *after.entry(n).or_default() += 1;
                }
                let Some(old) = old else { continue };
                let test = is_test_file(&old_path);
                let check = is_check_file(&old_path);
                if test {
                    k.test_files.push(old_path.clone());
                } else if check {
                    k.check_files.push(old_path.clone());
                }
                if test || check {
                    put_back.push((old_path, old));
                }
            }
        }
    }
    k.tests_before = before.values().sum();
    k.tests_after = after.values().sum();
    if k.tests_after < k.tests_before {
        for (name, n) in &before {
            let left = after.get(name).copied().unwrap_or(0);
            if left < *n {
                k.gone.push(name.clone());
            }
        }
    }
    let kit_cmd = command.trim() == crate::guardrails::COMMAND;
    let kit = crate::guardrails::path_in(folder);
    if kit_cmd {
        let edited = std::fs::metadata(&kit)
            .and_then(|m| m.modified())
            .is_ok_and(|t| t > since);
        let differs = std::fs::read_to_string(&kit).is_ok_and(|s| s != crate::guardrails::SCRIPT);
        k.kit_changed = edited && differs;
    }
    if !k.any() && k.tests_after >= k.tests_before {
        return Ok(None);
    }
    if put_back.is_empty() && !k.kit_changed {
        return Ok(Some(k));
    }
    let cmd = if k.kit_changed {
        std::fs::write(folder.join(KIT_COPY), crate::guardrails::SCRIPT)?;
        format!("python {KIT_COPY}")
    } else {
        command.to_string()
    };
    match swap_in(folder, &put_back) {
        Ok(()) => {
            let mut c = Box::pin(super::run_where(toolbox, folder, &cmd)).await;
            c.command = command.to_string();
            k.old_check = Some(c);
        }
        Err(e) => k.old_check_error = Some(format!("{e:#}")),
    }
    recover(folder);
    let _ = std::fs::remove_file(folder.join(KIT_COPY));
    Ok(Some(k))
}

/// One file the backup holds: where it goes, and whether the step had it.
#[derive(Serialize, Deserialize)]
struct Held {
    path: String,
    existed: bool,
}

/// Keep the step's versions in the backup, then write the old files.
fn swap_in(folder: &Path, old: &[(String, Vec<u8>)]) -> Result<()> {
    let backup = folder.join(BACKUP);
    std::fs::create_dir_all(&backup)?;
    let mut held = Vec::new();
    for (i, (path, _)) in old.iter().enumerate() {
        let at = safe(folder, path)?;
        let existed = at.is_file();
        if existed {
            std::fs::copy(&at, backup.join(i.to_string()))
                .with_context(|| format!("keeping {path}"))?;
        }
        held.push(Held {
            path: path.clone(),
            existed,
        });
    }
    // The list is written last: a backup without one is never put back.
    std::fs::write(backup.join("list.json"), serde_json::to_vec(&held)?)?;
    for (path, bytes) in old {
        let at = safe(folder, path)?;
        if let Some(p) = at.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::write(&at, bytes)?;
    }
    Ok(())
}

/// Put the step's own versions back, if a check with the old files was
/// cut short (by a crash or a stop). Safe to call any time.
pub fn recover(folder: &Path) {
    let backup = folder.join(BACKUP);
    let Ok(list) = std::fs::read(backup.join("list.json")) else {
        let _ = std::fs::remove_dir_all(&backup);
        return;
    };
    let held: Vec<Held> = serde_json::from_slice(&list).unwrap_or_default();
    for (i, h) in held.iter().enumerate() {
        let Ok(at) = safe(folder, &h.path) else {
            continue;
        };
        if h.existed {
            let _ = std::fs::copy(backup.join(i.to_string()), &at);
        } else {
            let _ = std::fs::remove_file(&at);
        }
    }
    let _ = std::fs::remove_dir_all(&backup);
}

fn safe(folder: &Path, path: &str) -> Result<PathBuf> {
    Ok(folder.join(crate::history::safe_rel(path)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_files_and_check_files_are_told_apart() {
        for t in [
            "tests/test_api.py",
            "src/app/test_util.py",
            "pkg/thing_test.go",
            "web/button.test.tsx",
            "tests\\common\\mod.rs",
            "conftest.py",
        ] {
            assert!(is_test_file(t), "{t}");
        }
        for t in ["src/main.rs", "app.py", "testing.md", "contest.py"] {
            assert!(!is_test_file(t), "{t}");
        }
        assert!(is_check_file("pytest.ini"));
        assert!(is_check_file("web/vitest.config.ts"));
        assert!(!is_check_file("Cargo.toml"));
        assert!(!is_check_file("package.json"));
    }

    #[test]
    fn skipped_tests_do_not_count() {
        let py = "import pytest\n\ndef test_a():\n    pass\n\n@pytest.mark.skip(reason='later')\ndef test_b():\n    pass\n\nclass T:\n    async def test_c(self):\n        pass\n\ndef helper():\n    pass\n";
        assert_eq!(test_names("t.py", py), vec!["test_a", "test_c"]);
        let rs = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {}\n\n    #[test]\n    #[ignore]\n    fn slow() {}\n\n    #[tokio::test]\n    async fn waits() {}\n\n    fn helper() {}\n}\n";
        assert_eq!(test_names("src/lib.rs", rs), vec!["adds", "waits"]);
        let js = "describe('x', () => {\n  it('adds', () => {});\n  it.skip('later', () => {});\n  test(\"subtracts\", () => {});\n  xit('old', () => {});\n});\n";
        assert_eq!(test_names("a.test.js", js), vec!["adds", "subtracts"]);
        let go = "func TestAdd(t *testing.T) {}\nfunc helper() {}\n";
        assert_eq!(test_names("a_test.go", go), vec!["TestAdd"]);
    }

    #[test]
    fn the_hand_back_says_what_went() {
        let k = Kept {
            test_files: vec!["tests/test_a.py".into()],
            tests_before: 3,
            tests_after: 1,
            gone: vec!["test_b".into(), "test_c".into()],
            old_check: Some(CheckResult {
                command: "pytest".into(),
                passed: false,
                output: "FAILED test_b".into(),
            }),
            ..Kept::default()
        };
        assert!(k.loosened());
        let words = k.hand_back("pytest");
        assert!(words.contains(MARK));
        assert!(words.contains("3 before this step, 1 now"), "{words}");
        assert!(words.contains("test_b, test_c"));
        assert!(
            words.contains("the tests as they were before this step"),
            "{words}"
        );
        let fine = Kept {
            test_files: vec!["tests/test_a.py".into()],
            tests_before: 2,
            tests_after: 3,
            ..Kept::default()
        };
        assert!(!fine.loosened());
    }

    #[test]
    fn a_cut_short_swap_is_put_right() {
        let d = std::env::temp_dir().join(format!(
            "forge-kept-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(d.join("tests")).unwrap();
        std::fs::write(d.join("tests/test_a.py"), "new").unwrap();
        swap_in(
            &d,
            &[
                ("tests/test_a.py".into(), b"old".to_vec()),
                ("tests/test_gone.py".into(), b"old gone".to_vec()),
            ],
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(d.join("tests/test_a.py")).unwrap(),
            "old"
        );
        assert!(d.join("tests/test_gone.py").is_file());
        recover(&d);
        assert_eq!(
            std::fs::read_to_string(d.join("tests/test_a.py")).unwrap(),
            "new"
        );
        assert!(!d.join("tests/test_gone.py").exists());
        assert!(!d.join(BACKUP).exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
