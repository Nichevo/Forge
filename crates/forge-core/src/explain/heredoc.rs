//! Text fed to a program inside the command: `python - <<EOF ... EOF`.
//!
//! The lines between `<<EOF` and `EOF` are not commands. Fed to Python they
//! are a script, read as Python (see `pyscan`); fed to `cat` they are text.
//! Only fed to a shell (`bash <<EOF`) are they commands, and then they stay
//! in the command to be read like any other line.

/// A block of text given to a program with `<<WORD`.
#[derive(Debug, Clone, PartialEq)]
pub struct Doc {
    /// The lines between the two markers.
    pub body: String,
    /// `<<'EOF'`: the shell leaves the text as it is. Unquoted, `$(…)`
    /// inside it still runs.
    pub quoted: bool,
}

/// Programs whose input is commands.
const SHELLS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "cmd",
    "powershell",
    "pwsh",
];

/// The command with each block taken out: `<<EOF` becomes the word
/// `<<#N`, where N is the block's place in the list. Blocks fed to a
/// shell stay in as lines of the command.
pub fn split_off(cmd: &str) -> (String, Vec<Doc>) {
    if !cmd.contains("<<") {
        return (cmd.to_string(), Vec::new());
    }
    let mut out: Vec<String> = Vec::new();
    let mut docs: Vec<Doc> = Vec::new();
    // Blocks opened on the current line, waiting for their bodies:
    // (marker, strip leading tabs, keep as commands, index).
    let mut pending: std::collections::VecDeque<(String, bool, bool, Option<usize>)> =
        Default::default();
    let mut body: Vec<String> = Vec::new();
    for line in cmd.split('\n') {
        if let Some((marker, tabs, keep, at)) = pending.front().cloned() {
            let check = if tabs {
                line.trim_start_matches('\t')
            } else {
                line
            };
            if check.trim_end() == marker {
                pending.pop_front();
                if let Some(i) = at {
                    docs[i].body = std::mem::take(&mut body).join("\n");
                }
                body.clear();
            } else if keep {
                out.push(line.to_string());
            } else {
                body.push(line.to_string());
            }
            continue;
        }
        let (text, opened) = open_markers(line, docs.len());
        for (marker, tabs, quoted, program) in opened {
            let keep = SHELLS.contains(&program.as_str());
            let at = if keep {
                None
            } else {
                docs.push(Doc {
                    body: String::new(),
                    quoted,
                });
                Some(docs.len() - 1)
            };
            pending.push_back((marker, tabs, keep, at));
        }
        out.push(text);
    }
    // A block with no end marker runs to the end of the command.
    if let Some((_, _, _, Some(i))) = pending.front() {
        docs[*i].body = body.join("\n");
    }
    (out.join("\n"), docs)
}

/// Find `<<WORD` on one line, outside quotes. Returns the line with each
/// marker replaced, and for each: (WORD, `<<-`, quoted, program fed).
fn open_markers(line: &str, first: usize) -> (String, Vec<(String, bool, bool, String)>) {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut found = Vec::new();
    let mut quote: Option<char> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
                out.push(c);
                i += 1;
                continue;
            }
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                out.push(c);
                i += 1;
                continue;
            }
            None => {}
        }
        // `<<<` is a here-string, a single word: leave it.
        if c == '<' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) == Some(&'<') {
            out.push_str("<<<");
            i += 3;
            continue;
        }
        if c == '<' && chars.get(i + 1) == Some(&'<') {
            let mut j = i + 2;
            let tabs = chars.get(j) == Some(&'-');
            if tabs {
                j += 1;
            }
            while chars.get(j).is_some_and(|c| *c == ' ' || *c == '\t') {
                j += 1;
            }
            let mut word = String::new();
            let mut quoted = false;
            while let Some(&w) = chars.get(j) {
                if w == '\'' || w == '"' || w == '\\' {
                    quoted = true;
                    j += 1;
                    continue;
                }
                if w.is_whitespace() || ";&|<>()".contains(w) {
                    break;
                }
                word.push(w);
                j += 1;
            }
            if !word.is_empty() {
                let program = program_before(&out);
                let shell = SHELLS.contains(&program.as_str());
                if !shell {
                    let n = first
                        + found
                            .iter()
                            .filter(|(_, _, _, p): &&(String, bool, bool, String)| {
                                !SHELLS.contains(&p.as_str())
                            })
                            .count();
                    out.push_str(&format!("<<#{n}"));
                }
                found.push((word, tabs, quoted, program));
                i = j;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    (out, found)
}

/// The plain name of the program in the last piece of `text`.
fn program_before(text: &str) -> String {
    let last = text.rsplit(['&', '|', ';']).next().unwrap_or(text);
    let first = last.split_whitespace().next().unwrap_or("");
    let n = first
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(first)
        .to_ascii_lowercase();
    n.strip_suffix(".exe").unwrap_or(&n).to_string()
}

/// The block a piece of the command is fed, from its `<<#N` word.
pub fn doc_of(piece: &str) -> Option<usize> {
    piece
        .split_whitespace()
        .find_map(|w| w.strip_prefix("<<#"))
        .and_then(|n| n.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_block_comes_out() {
        let cmd = "cd /work && python - <<'EOF'\nimport json\ndel x['a']\nprint(1)\nEOF";
        let (shell, docs) = split_off(cmd);
        assert_eq!(shell, "cd /work && python - <<#0");
        assert_eq!(docs.len(), 1);
        assert!(docs[0].quoted);
        assert_eq!(docs[0].body, "import json\ndel x['a']\nprint(1)");
        assert_eq!(doc_of("python - <<#0"), Some(0));
    }

    #[test]
    fn shell_block_stays_as_commands() {
        let (shell, docs) = split_off("bash <<EOF\nrm -rf build\nEOF");
        assert!(docs.is_empty());
        assert_eq!(shell, "bash \nrm -rf build");
    }

    #[test]
    fn text_after_the_block_is_a_command_again() {
        let (shell, docs) = split_off("cat > notes.md <<-END\n\thello\n\tEND\nls");
        assert_eq!(shell, "cat > notes.md <<#0\nls");
        assert_eq!(docs[0].body, "\thello");
        assert!(!docs[0].quoted);
    }

    #[test]
    fn no_marker_no_change() {
        assert_eq!(split_off("echo '<<x'").0, "echo '<<x'");
        assert_eq!(split_off("cat <<< word").0, "cat <<< word");
    }
}
