//! Marks you drew on a picture before sending it: spots circled by hand,
//! each with a number and a note. The numbers and circles are part of the
//! picture itself, for models that see; the notes, and where each mark is,
//! go along as text, which also serves models that don't.
//!
//! They are kept in a file next to the picture, in Forge's own `snips`
//! folder only: a file found beside any other picture is not your words.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

/// Most marks on one picture.
pub const MAX_MARKS: usize = 20;
/// The longest note on one mark, in characters.
const MAX_NOTE: usize = 600;

/// One mark: the box round it, as parts of the picture's width and height
/// (0 to 1), and what you wrote. Its number is its place in the list.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    #[serde(default)]
    pub note: String,
}

/// A snip's name: `snip-` and digits and dashes, nothing that could leave
/// the folder.
pub fn is_snip(name: &str) -> bool {
    name.len() <= 60
        && name
            .strip_prefix("snip-")
            .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit() || c == '-'))
}

/// The file of a snip in the folder they are kept in, whatever kind of
/// picture it is.
pub fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    if !is_snip(name) {
        return None;
    }
    ["png", "jpg", "bmp", "webp"]
        .iter()
        .map(|ext| dir.join(format!("{name}.{ext}")))
        .find(|p| p.is_file())
}

/// What is kept beside a marked picture.
#[derive(Default, Serialize, Deserialize)]
struct Kept {
    /// The name of the same picture without marks.
    #[serde(default)]
    of: String,
    marks: Vec<Mark>,
}

/// The file with a picture's marks, if it is a picture Forge keeps.
fn beside(picture: &Path) -> Option<PathBuf> {
    let name = picture.file_stem()?.to_str()?;
    let ours = picture.parent()?.file_name()? == "snips" && is_snip(name);
    ours.then(|| picture.with_file_name(format!("{name}.marks.json")))
}

fn part(v: f64) -> f64 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Keep the marks drawn on a picture. `of` names the same picture as it was
/// before them.
pub fn keep(picture: &Path, of: &str, marks: Vec<Mark>) -> Result<Vec<Mark>> {
    let Some(file) = beside(picture) else {
        bail!("only a picture Forge keeps can have marks");
    };
    if marks.is_empty() || marks.len() > MAX_MARKS {
        bail!("a picture takes 1 to {MAX_MARKS} marks");
    }
    let marks: Vec<Mark> = marks
        .into_iter()
        .map(|m| {
            let (x, y) = (part(m.x), part(m.y));
            Mark {
                x,
                y,
                w: part(m.w).min(1.0 - x),
                h: part(m.h).min(1.0 - y),
                note: m.note.trim().chars().take(MAX_NOTE).collect(),
            }
        })
        .collect();
    let kept = Kept {
        of: of.to_string(),
        marks,
    };
    std::fs::write(&file, serde_json::to_vec(&kept)?)
        .with_context(|| format!("could not save {}", file.display()))?;
    Ok(kept.marks)
}

fn kept(picture: &Path) -> Kept {
    beside(picture)
        .and_then(|f| std::fs::read(f).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// The marks on a picture; none for one without.
pub fn of(picture: &Path) -> Vec<Mark> {
    kept(picture).marks
}

/// The same picture without its marks, where the text under them can still
/// be read.
pub fn without(picture: &Path) -> Option<PathBuf> {
    find(picture.parent()?, &kept(picture).of)
}

/// Where a mark is, in words and roughly in numbers.
fn place(m: &Mark) -> String {
    if m.w * m.h > 0.5 {
        return "most of the picture".into();
    }
    let (across, down) = (m.x + m.w / 2.0, m.y + m.h / 2.0);
    let third = |v: f64| ((v * 3.0) as usize).min(2);
    let side = ["left", "centre", "right"][third(across)];
    let row = ["top", "middle", "bottom"][third(down)];
    let words = if (side, row) == ("centre", "middle") {
        "the middle".to_string()
    } else {
        format!("{row} {side}")
    };
    format!(
        "{words}, around {:.0}% across and {:.0}% down",
        across * 100.0,
        down * 100.0
    )
}

/// The marks as a model reads them, next to the picture's name.
pub fn words(marks: &[Mark]) -> String {
    let lines: Vec<String> = marks
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let note = m.note.split_whitespace().collect::<Vec<_>>().join(" ");
            let note = if note.is_empty() {
                "(circled, with no note)"
            } else {
                &note
            };
            format!("  {} ({}): {note}", i + 1, place(m))
        })
        .collect();
    format!(
        "The person drew on it by hand: red circles with numbers. They are not part of what it shows. What they wrote \
         for each:\n{}",
        lines.join("\n")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(x: f64, y: f64, w: f64, h: f64, note: &str) -> Mark {
        Mark {
            x,
            y,
            w,
            h,
            note: note.into(),
        }
    }

    #[test]
    fn marks_are_kept_beside_a_snip_and_nowhere_else() {
        let root = std::env::temp_dir().join(format!("forge-marks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let snips = root.join("snips");
        std::fs::create_dir_all(&snips).unwrap();
        let pic = snips.join("snip-20261224-090000.png");
        assert!(of(&pic).is_empty());
        let plain = snips.join("snip-20261224-085900.jpg");
        std::fs::write(&plain, b"x").unwrap();
        let kept = keep(
            &pic,
            "snip-20261224-085900",
            vec![mark(0.9, -1.0, 0.5, f64::NAN, "  Why is this red?  ")],
        )
        .unwrap();
        assert_eq!(kept[0].note, "Why is this red?");
        assert!((kept[0].x + kept[0].w - 1.0).abs() < 1e-9 && kept[0].y == 0.0);
        assert_eq!(of(&pic), kept);
        assert_eq!(without(&pic), Some(plain.clone()));
        assert!(without(&plain).is_none());

        assert!(keep(&pic, "", Vec::new()).is_err());
        assert!(keep(&pic, "", vec![Mark::default(); MAX_MARKS + 1]).is_err());
        // Someone else's file beside a picture is not read as your words.
        let theirs = root.join("snip-1.png");
        let json = std::fs::read_to_string(snips.join("snip-20261224-090000.marks.json")).unwrap();
        std::fs::write(root.join("snip-1.marks.json"), json.as_bytes()).unwrap();
        assert!(of(&theirs).is_empty() && keep(&theirs, "", kept).is_err());
        assert!(!is_snip("snip-../x") && !is_snip("photo") && is_snip("snip-20261216-093000-2"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_words_say_which_mark_is_where() {
        let said = words(&[
            mark(0.05, 0.1, 0.2, 0.1, "This total\nis wrong"),
            mark(0.45, 0.45, 0.1, 0.1, ""),
            mark(0.0, 0.0, 0.9, 0.9, "All of it"),
            mark(0.9, 0.9, 0.1, 0.1, "Cut off"),
        ]);
        assert!(
            said.contains("  1 (top left, around 15% across and 15% down): This total is wrong\n")
        );
        assert!(said.contains(
            "  2 (the middle, around 50% across and 50% down): (circled, with no note)\n"
        ));
        assert!(said.contains("  3 (most of the picture): All of it\n"));
        assert!(said.ends_with("  4 (bottom right, around 95% across and 95% down): Cut off"));
    }
}
