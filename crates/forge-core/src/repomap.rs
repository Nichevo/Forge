//! A repo map: a short outline of a code folder (its files, and the
//! functions, types and classes in each) put in a code task's
//! instructions. Small models find their way much better when they can see
//! where things are before they start opening files.

use std::path::Path;

/// Longest map, in characters (about 2,000 tokens).
pub const MAX_CHARS: usize = 8000;
/// Files larger than this are listed without their outline.
const MAX_FILE: u64 = 400 * 1024;

const SKIP: [&str; 10] = [
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    "vendor",
];

const CODE: [&str; 14] = [
    "rs", "py", "js", "jsx", "ts", "tsx", "go", "java", "kt", "cs", "rb", "php", "c", "cpp",
];

/// The names a line declares, for the languages Forge knows.
fn declared(ext: &str, line: &str) -> Option<String> {
    let l = line.trim_start();
    let indent = line.len() - l.len();
    let word = |rest: &str| -> Option<String> {
        let name: String = rest
            .trim_start()
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        (!name.is_empty()).then_some(name)
    };
    let after = |prefixes: &[&str]| -> Option<String> {
        prefixes
            .iter()
            .find_map(|p| l.strip_prefix(p))
            .and_then(word)
    };
    match ext {
        "rs" => {
            let l = l
                .trim_start_matches("pub(crate) ")
                .trim_start_matches("pub ")
                .trim_start_matches("async ");
            ["fn ", "struct ", "enum ", "trait ", "mod ", "type "]
                .iter()
                .find_map(|p| l.strip_prefix(p).and_then(word))
                .filter(|_| indent <= 4)
        }
        "py" if indent <= 4 => after(&["def ", "async def ", "class "]),
        "js" | "jsx" | "ts" | "tsx" if indent == 0 => after(&[
            "function ",
            "async function ",
            "export function ",
            "export async function ",
            "export default function ",
            "class ",
            "export class ",
            "export default class ",
            "export const ",
            "export interface ",
            "export type ",
            "interface ",
        ]),
        "go" if indent == 0 => {
            let l = l.strip_prefix("func ")?;
            // A method: func (r *T) Name(
            let l = if l.starts_with('(') {
                l.split_once(')')?.1
            } else {
                l
            };
            word(l)
        }
        "go" => None,
        "java" | "kt" | "cs" => {
            let has = |w: &str| l.split_whitespace().any(|x| x == w);
            if has("class") || has("interface") || has("enum") || has("record") {
                let mut it = l.split_whitespace();
                it.find(|w| ["class", "interface", "enum", "record"].contains(w))?;
                it.next().and_then(word)
            } else {
                None
            }
        }
        "rb" => after(&["def ", "class ", "module "]),
        "php" => after(&[
            "function ",
            "class ",
            "public function ",
            "private function ",
        ]),
        _ => None,
    }
}

/// The files to map: what git tracks, or a walk of the folder.
fn files(root: &Path) -> Vec<String> {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C").arg(root).args(["ls-files"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    if let Ok(out) = cmd.output() {
        if out.status.success() {
            let list: Vec<String> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::to_string)
                .collect();
            if !list.is_empty() {
                return list;
            }
        }
    }
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let p = e.path();
            if p.is_dir() {
                if depth < 6 && !SKIP.contains(&name.as_str()) && !name.starts_with('.') {
                    stack.push((p, depth + 1));
                }
            } else if let Ok(rel) = p.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
            if out.len() > 5000 {
                return out;
            }
        }
    }
    out.sort();
    out
}

/// The map of `root`, at most `max` characters, or `None` when the folder
/// holds no code.
pub fn map(root: &Path, max: usize) -> Option<String> {
    let mut lines = Vec::new();
    let mut others = 0;
    let ignore = crate::forgeignore::Ignore::load(&[root]);
    for rel in files(root) {
        if rel.split('/').any(|p| SKIP.contains(&p)) || ignore.matches(&rel, false) {
            continue;
        }
        let ext = rel.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
        let Some(ext) = ext.filter(|e| CODE.contains(&e.as_str())) else {
            others += 1;
            continue;
        };
        let path = root.join(&rel);
        let small = path
            .metadata()
            .map(|m| m.len() <= MAX_FILE)
            .unwrap_or(false);
        let names: Vec<String> = if small {
            std::fs::read_to_string(&path)
                .map(|t| t.lines().filter_map(|l| declared(&ext, l)).collect())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut names_dedup: Vec<String> = Vec::new();
        for n in names {
            if !names_dedup.contains(&n) {
                names_dedup.push(n);
            }
        }
        if names_dedup.len() > 25 {
            let more = names_dedup.len() - 25;
            names_dedup.truncate(25);
            names_dedup.push(format!("+{more} more"));
        }
        lines.push(if names_dedup.is_empty() {
            rel
        } else {
            format!("{rel}: {}", names_dedup.join(", "))
        });
    }
    if lines.is_empty() {
        return None;
    }
    let mut out = String::new();
    let total = lines.len();
    for (i, l) in lines.iter().enumerate() {
        if out.len() + l.len() + 1 > max {
            out.push_str(&format!("… and {} more code files", total - i));
            break;
        }
        out.push_str(l);
        out.push('\n');
    }
    if others > 0 {
        out.push_str(&format!("({others} other files: docs, settings, assets)\n"));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_lists_files_and_what_they_declare() {
        let d = std::env::temp_dir().join(format!("forge-repomap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::create_dir_all(d.join("node_modules/x")).unwrap();
        std::fs::write(d.join("node_modules/x/i.js"), "function skipped() {}").unwrap();
        std::fs::write(
            d.join("src/lib.rs"),
            "pub struct Recipe {}\nimpl Recipe {\n    pub fn search(&self) {}\n}\nfn helper() {}\n",
        )
        .unwrap();
        std::fs::write(
            d.join("app.py"),
            "class Shop:\n    def add(self):\n        def inner(): pass\n",
        )
        .unwrap();
        std::fs::write(
            d.join("ui.ts"),
            "export function render() {}\nconst x = 1;\n",
        )
        .unwrap();
        std::fs::write(
            d.join("main.go"),
            "func (s *Server) Start() {}\nfunc main() {}\n",
        )
        .unwrap();
        std::fs::write(d.join("README.md"), "# Hi").unwrap();
        let m = map(&d, MAX_CHARS).unwrap();
        assert!(m.contains("src/lib.rs: Recipe, search, helper"), "{m}");
        assert!(m.contains("app.py: Shop, add"), "{m}");
        assert!(!m.contains("inner"), "{m}");
        assert!(m.contains("ui.ts: render"), "{m}");
        assert!(m.contains("main.go: Start, main"), "{m}");
        assert!(!m.contains("skipped"), "{m}");
        assert!(m.contains("1 other files"), "{m}");
        let short = map(&d, 30).unwrap();
        assert!(short.contains("more code files"), "{short}");
        let empty = d.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(map(&empty, MAX_CHARS).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
