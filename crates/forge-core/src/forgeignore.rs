//! `.forgeignore`: files and folders that tasks leave alone. It sits at the
//! top of a project and uses the same patterns as `.gitignore`:
//!
//! ```text
//! # comments, blank lines
//! secrets/          a folder, wherever it is
//! /private.md       only at the top of the project
//! *.pem             any file ending .pem
//! data/**/raw       raw folders anywhere under data/
//! !public.pem       but not this one
//! ```
//!
//! Tasks cannot read, list, search or write what it covers, the repo map
//! leaves it out, and a command that names one of its paths asks first.

use std::path::Path;

use regex::Regex;

/// The file's name.
pub const FILE: &str = ".forgeignore";

#[derive(Debug, Clone)]
struct Rule {
    re: Regex,
    negate: bool,
    dir_only: bool,
    /// The pattern as written, when it has no wildcards: commands that
    /// mention it ask first.
    literal: Option<String>,
    pattern: String,
}

/// The patterns from one or more `.forgeignore` files.
#[derive(Debug, Clone, Default)]
pub struct Ignore {
    rules: Vec<Rule>,
}

impl Ignore {
    /// Parse the text of a `.forgeignore` file. Lines that are not valid
    /// patterns are skipped.
    pub fn parse(text: &str) -> Self {
        let mut out = Self::default();
        out.add(text);
        out
    }

    /// Read `.forgeignore` from each folder that has one.
    pub fn load(dirs: &[&Path]) -> Self {
        let mut out = Self::default();
        for d in dirs {
            if let Ok(text) = std::fs::read_to_string(d.join(FILE)) {
                out.add(&text);
            }
        }
        out
    }

    fn add(&mut self, text: &str) {
        for line in text.lines() {
            let line = line.trim_end();
            let t = line.trim_start();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            let (negate, p) = match t.strip_prefix('!') {
                Some(rest) => (true, rest),
                None => (false, t.strip_prefix('\\').unwrap_or(t)),
            };
            let p = p.replace('\\', "/");
            let dir_only = p.ends_with('/');
            let body = p.trim_end_matches('/');
            if body.is_empty() || self.rules.iter().any(|r| r.pattern == t) {
                continue;
            }
            let anchored = body.contains('/');
            let body = body.trim_start_matches('/');
            if body.is_empty() {
                continue;
            }
            let glob = glob_to_regex(body);
            let re = if anchored {
                format!("^{glob}$")
            } else {
                format!("^(?:.*/)?{glob}$")
            };
            let Ok(re) = Regex::new(&re) else { continue };
            let literal = (!negate && !body.contains(['*', '?', '[']))
                .then(|| body.to_string())
                .filter(|l| l.len() >= 3);
            self.rules.push(Rule {
                re,
                negate,
                dir_only,
                literal,
                pattern: t.to_string(),
            });
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// The patterns, as written.
    pub fn patterns(&self) -> Vec<String> {
        self.rules.iter().map(|r| r.pattern.clone()).collect()
    }

    /// Whether a path, relative to the project's top folder and written
    /// with `/`, is covered. Everything inside a covered folder is covered
    /// too, as in git.
    pub fn matches(&self, rel: &str, is_dir: bool) -> bool {
        if self.rules.is_empty() {
            return false;
        }
        let rel = rel.replace('\\', "/");
        let parts: Vec<&str> = rel
            .split('/')
            .filter(|p| !p.is_empty() && *p != ".")
            .collect();
        for i in 0..parts.len() {
            let prefix = parts[..=i].join("/");
            let dir = i + 1 < parts.len() || is_dir;
            let mut hit = false;
            for r in &self.rules {
                if r.dir_only && !dir {
                    continue;
                }
                if r.re.is_match(&prefix) {
                    hit = !r.negate;
                }
            }
            if hit {
                return true;
            }
        }
        false
    }

    /// Whether `p` (absolute) is covered, for a project whose top folder
    /// is `root`. Paths outside `root` are not.
    pub fn covers(&self, root: &Path, p: &Path) -> bool {
        if self.rules.is_empty() {
            return false;
        }
        let rel = if cfg!(windows) {
            let a = p.to_string_lossy().to_lowercase().replace('\\', "/");
            let b = root.to_string_lossy().to_lowercase().replace('\\', "/");
            match a.strip_prefix(b.trim_end_matches('/')) {
                Some(r) => r.trim_start_matches('/').to_string(),
                None => return false,
            }
        } else {
            match p.strip_prefix(root) {
                Ok(r) => r.to_string_lossy().into_owned(),
                Err(_) => return false,
            }
        };
        !rel.is_empty() && self.matches(&rel, p.is_dir())
    }

    /// The first plain path from the file that a command names, if any.
    pub fn named_in(&self, command: &str) -> Option<String> {
        let c = command.replace('\\', "/");
        self.rules
            .iter()
            .filter_map(|r| r.literal.as_ref())
            .find(|l| c.contains(l.as_str()))
            .cloned()
    }
}

fn glob_to_regex(glob: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = glob.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '*' if chars.get(i + 1) == Some(&'*') => {
                let slash_after = chars.get(i + 2) == Some(&'/');
                let at_start = i == 0 || chars[i - 1] == '/';
                if at_start && slash_after {
                    // "**/" matches zero or more folders.
                    out.push_str("(?:.*/)?");
                    i += 3;
                } else {
                    out.push_str(".*");
                    i += 2;
                }
                continue;
            }
            '*' => out.push_str("[^/]*"),
            '?' => out.push_str("[^/]"),
            '[' => {
                // A character class: copy it as it is, up to its end.
                match chars[i..].iter().position(|&x| x == ']') {
                    Some(end) if end > 1 => {
                        let class: String = chars[i + 1..i + end].iter().collect();
                        let class = class.replacen('!', "^", usize::from(class.starts_with('!')));
                        out.push('[');
                        out.push_str(&class.replace('\\', "\\\\"));
                        out.push(']');
                        i += end + 1;
                        continue;
                    }
                    _ => out.push_str("\\["),
                }
            }
            _ => out.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_work_like_gitignore() {
        let ig = Ignore::parse(
            "# private things\n\nsecrets/\n/private.md\n*.pem\n!public.pem\ndata/**/raw\nnotes/draft?.txt\n",
        );
        assert!(ig.matches("secrets", true));
        assert!(ig.matches("secrets/key.txt", false));
        assert!(ig.matches("app/secrets/key.txt", false));
        assert!(
            !ig.matches("secrets", false),
            "a file named secrets is not the folder"
        );
        assert!(ig.matches("private.md", false));
        assert!(!ig.matches("docs/private.md", false), "anchored to the top");
        assert!(ig.matches("certs/server.pem", false));
        assert!(!ig.matches("public.pem", false));
        assert!(ig.matches("data/raw/a.csv", false));
        assert!(ig.matches("data/2024/jan/raw/a.csv", false));
        assert!(!ig.matches("data/clean/a.csv", false));
        assert!(ig.matches("notes/draft1.txt", false));
        assert!(!ig.matches("notes/draft12.txt", false));
        assert!(!ig.matches("src/main.rs", false));
        assert!(Ignore::parse("").is_empty());
    }

    #[test]
    fn commands_that_name_a_path_are_noticed() {
        let ig = Ignore::parse("secrets/\n*.pem\n/private.md\n");
        assert_eq!(ig.named_in("cat secrets/key.txt"), Some("secrets".into()));
        assert_eq!(ig.named_in("type private.md"), Some("private.md".into()));
        assert_eq!(ig.named_in("cargo test"), None);
    }

    #[test]
    fn covers_uses_the_project_folder() {
        let root = std::env::temp_dir().join("forge-ignore-test");
        let ig = Ignore::parse("secrets/\n");
        assert!(ig.covers(&root, &root.join("secrets").join("a.txt")));
        assert!(!ig.covers(&root, &root.join("src").join("a.txt")));
        assert!(!ig.covers(&root, Path::new("/elsewhere/secrets/a.txt")));
        assert!(!ig.covers(&root, &root));
    }
}
