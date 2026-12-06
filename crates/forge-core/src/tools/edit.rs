//! Forgiving edits for `replace_in_file`: small models often get the
//! spaces at the ends or starts of lines, or the line endings, slightly
//! wrong. An exact match is tried first, then the same lines ignoring
//! trailing spaces, then ignoring indentation (the new text is then
//! indented like the file). On a miss, the closest lines are shown so the
//! model can copy them exactly.

/// Where the text to replace is, and how it was found.
#[derive(Debug, PartialEq)]
pub(super) struct Found {
    pub start: usize,
    pub end: usize,
    /// The replacement, adjusted to the file (indentation, line endings).
    pub new: String,
    /// How it matched, for the model: empty for an exact match.
    pub how: &'static str,
}

/// Byte ranges of each line, without its line ending.
fn line_spans(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            let end = if i > start && text.as_bytes()[i - 1] == b'\r' {
                i - 1
            } else {
                i
            };
            out.push((start, end));
            start = i + 1;
        }
    }
    if start < text.len() {
        out.push((start, text.len()));
    }
    out
}

fn indent(l: &str) -> &str {
    &l[..l.len() - l.trim_start().len()]
}

/// Find `old` in `text` (see the module notes). `Err` says why not, with
/// the closest lines when nothing matched.
pub(super) fn find(text: &str, old: &str, new: &str) -> Result<Found, String> {
    if old.is_empty() {
        return Err("give the text to replace in 'old'".into());
    }
    match text.matches(old).count() {
        1 => {
            let start = text.find(old).unwrap_or(0);
            return Ok(Found {
                start,
                end: start + old.len(),
                new: new.to_string(),
                how: "",
            });
        }
        0 => {}
        n => {
            return Err(format!(
            "the text to replace appears {n} times; include more lines around it so it is unique"
        ))
        }
    }
    let crlf = text.contains("\r\n");
    let eol = if crlf { "\r\n" } else { "\n" };
    let spans = line_spans(text);
    let lines: Vec<&str> = spans.iter().map(|(a, b)| &text[*a..*b]).collect();
    let want: Vec<&str> = old
        .trim_matches('\n')
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .collect();
    let n = want.len();
    if n == 0 || n > lines.len() {
        return Err(closest(&lines, &want));
    }
    for (pass, how) in [
        (0, "matched ignoring spaces at line ends"),
        (1, "matched ignoring indentation"),
    ] {
        let same = |a: &str, b: &str| {
            if pass == 0 {
                a.trim_end() == b.trim_end()
            } else {
                a.trim() == b.trim()
            }
        };
        let hits: Vec<usize> = (0..=lines.len() - n)
            .filter(|&i| (0..n).all(|k| same(lines[i + k], want[k])))
            .collect();
        match hits.len() {
            0 => continue,
            1 => {}
            m => return Err(format!("the text to replace appears {m} times ({how}); include more lines around it so it is unique")),
        }
        let i = hits[0];
        let start = spans[i].0;
        let end = spans[i + n - 1].1;
        let mut new_lines: Vec<String> = new
            .trim_matches('\n')
            .lines()
            .map(|l| l.trim_end_matches('\r').to_string())
            .collect();
        if pass == 1 {
            // Indent the new text like the file: what the file has more
            // (or less) than what was sent, on the first line.
            let (file_in, sent_in) = (indent(lines[i]), indent(want[0]));
            if let Some(extra) = file_in.strip_prefix(sent_in) {
                for l in new_lines.iter_mut().filter(|l| !l.trim().is_empty()) {
                    l.insert_str(0, extra);
                }
            } else if let Some(less) = sent_in.strip_prefix(file_in) {
                for l in new_lines.iter_mut() {
                    if let Some(rest) = l.strip_prefix(less) {
                        *l = rest.to_string();
                    }
                }
            }
        }
        return Ok(Found {
            start,
            end,
            new: new_lines.join(eol),
            how,
        });
    }
    Err(closest(&lines, &want))
}

/// Pairs of characters, for a rough likeness of two lines.
fn pairs(s: &str) -> Vec<(char, char)> {
    let c: Vec<char> = s.trim().chars().collect();
    c.windows(2).map(|w| (w[0], w[1])).collect()
}

fn likeness(a: &str, b: &str) -> f64 {
    let (pa, mut pb) = (pairs(a), pairs(b));
    if pa.is_empty() && pb.is_empty() {
        return if a.trim() == b.trim() { 1.0 } else { 0.0 };
    }
    let total = (pa.len() + pb.len()) as f64;
    let mut common = 0;
    for p in &pa {
        if let Some(i) = pb.iter().position(|q| q == p) {
            pb.swap_remove(i);
            common += 1;
        }
    }
    2.0 * common as f64 / total
}

/// The lines of the file most like `want`, numbered, to copy exactly.
fn closest(lines: &[&str], want: &[&str]) -> String {
    let n = want.len().max(1).min(lines.len().max(1));
    let mut best: Option<(f64, usize)> = None;
    for i in 0..=lines.len().saturating_sub(n) {
        let score: f64 = (0..n)
            .map(|k| {
                likeness(
                    lines.get(i + k).copied().unwrap_or(""),
                    want.get(k).copied().unwrap_or(""),
                )
            })
            .sum::<f64>()
            / n as f64;
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((score, i));
        }
    }
    let mut out = String::from("the text to replace was not found");
    if let Some((score, i)) = best.filter(|(s, _)| *s >= 0.4) {
        out.push_str(&format!(
            ". The closest lines ({:.0}% alike) are {} to {}; copy them exactly as 'old':\n",
            score * 100.0,
            i + 1,
            i + n
        ));
        for (k, l) in lines.iter().enumerate().skip(i).take(n) {
            out.push_str(&format!("{:>6}  {l}\n", k + 1));
        }
    } else {
        out.push_str(": nothing in the file is close. Read the file again before editing it.");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str, f: &Found) -> String {
        format!("{}{}{}", &text[..f.start], f.new, &text[f.end..])
    }

    #[test]
    fn exact_then_trailing_spaces_then_indentation() {
        let text = "def a():\n    x = 1   \n    return x\n";
        let f = find(text, "x = 1   \n    return x", "y = 2").unwrap();
        assert_eq!(f.how, "");
        let f = find(text, "    x = 1\n    return x", "    x = 2\n    return x").unwrap();
        assert_eq!(f.how, "matched ignoring spaces at line ends");
        assert_eq!(apply(text, &f), "def a():\n    x = 2\n    return x\n");
        // Sent without the indentation: the new lines get the file's.
        let f = find(text, "x = 1\nreturn x", "x = 3\nreturn x * 2").unwrap();
        assert_eq!(f.how, "matched ignoring indentation");
        assert_eq!(apply(text, &f), "def a():\n    x = 3\n    return x * 2\n");
    }

    #[test]
    fn windows_line_endings_are_kept() {
        let text = "one\r\ntwo  \r\nthree\r\n";
        let f = find(text, "two\nthree", "2\n3").unwrap();
        assert_eq!(apply(text, &f), "one\r\n2\r\n3\r\n");
    }

    #[test]
    fn a_miss_shows_the_closest_lines_and_repeats_are_refused() {
        let text = "fn main() {\n    let total = add(1, 2);\n    println!(\"{total}\");\n}\n";
        let e = find(text, "let totl = add(1,2);", "x").unwrap_err();
        assert!(e.contains("closest lines"), "{e}");
        assert!(e.contains("     2      let total = add(1, 2);"), "{e}");
        let e = find("a\nb\na\nb\n", "a\n b", "x").unwrap_err();
        assert!(e.contains("2 times"), "{e}");
        let e = find(text, "completely different words here", "x").unwrap_err();
        assert!(e.contains("nothing in the file is close"), "{e}");
    }
}
