//! Files in the task folder: listing, reading and searching.

use super::*;

pub(super) fn rel(p: &Path, root: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
        .display()
        .to_string()
        .replace('\\', "/")
}

pub(super) const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".forge",
    "__pycache__",
    ".venv",
    "dist",
    "build",
];

pub(super) fn list_dir(dir: &Path, hidden: &dyn Fn(&Path) -> bool) -> Result<String> {
    let mut entries: Vec<(bool, String, u64)> = std::fs::read_dir(dir)
        .with_context(|| format!("reading folder {}", dir.display()))?
        .filter_map(|e| e.ok())
        .filter(|e| !hidden(&e.path()))
        .map(|e| {
            let md = e.metadata().ok();
            (
                md.as_ref().map(|m| m.is_dir()).unwrap_or(false),
                e.file_name().to_string_lossy().into_owned(),
                md.map(|m| m.len()).unwrap_or(0),
            )
        })
        .collect();
    entries.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    if entries.is_empty() {
        return Ok("(empty folder)".into());
    }
    Ok(entries
        .into_iter()
        .take(500)
        .map(|(is_dir, name, size)| {
            if is_dir {
                format!("{name}/")
            } else {
                format!("{name}  ({size} bytes)")
            }
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

pub(super) fn read_text(p: &Path) -> Result<String> {
    let bytes = std::fs::read(p).with_context(|| format!("reading {}", p.display()))?;
    if bytes.iter().take(8000).any(|b| *b == 0) {
        bail!("{} is a binary file", p.display());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Lines `from` (counting from 1) on, `count` of them (or to the end),
/// each with its number, and how many lines the file has.
pub(super) fn some_lines(text: &str, from: u64, count: Option<u64>) -> String {
    let total = text.lines().count();
    let start = (from.max(1) - 1) as usize;
    let take = count.map_or(usize::MAX, |c| c.max(1) as usize);
    let mut out = String::new();
    for (i, l) in text.lines().enumerate().skip(start).take(take) {
        out.push_str(&format!("{:>6}  {l}\n", i + 1));
    }
    if out.is_empty() {
        return format!("(no lines there: the file has {total} lines)");
    }
    let last = (start + take).min(total);
    out.push_str(&format!("[lines {} to {last} of {total}]", start + 1));
    out
}

pub(super) fn search_files(
    dir: &Path,
    pattern: &str,
    root: &Path,
    hidden: &dyn Fn(&Path) -> bool,
) -> Result<String> {
    let re = Regex::new(pattern)
        .with_context(|| format!("'{pattern}' is not a valid regular expression"))?;
    let mut hits = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    let mut files = 0;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if hidden(&p) {
                continue;
            }
            if p.is_dir() {
                if !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push(p);
                }
                continue;
            }
            files += 1;
            if files > 20_000 || hits.len() >= 200 {
                break;
            }
            let Ok(text) = read_text(&p) else { continue };
            for (i, line) in text.lines().enumerate() {
                if re.is_match(line) {
                    hits.push(format!("{}:{}: {}", rel(&p, root), i + 1, line.trim()));
                    if hits.len() >= 200 {
                        break;
                    }
                }
            }
        }
    }
    if hits.is_empty() {
        Ok(format!("No matches for /{pattern}/."))
    } else {
        Ok(hits.join("\n"))
    }
}
