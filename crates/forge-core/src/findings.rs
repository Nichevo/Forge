//! An answer to every finding. When the reviewer hands work back, each of
//! its points gets a number, and the next try has to answer each one:
//! fixed, rejected with a reason, or left for later. A point it skips, a
//! rejection with no reason, or "fixed" from a step that changed no files
//! counts as still open, and stays on the task for you to see. The reviewer
//! then reads the answers with the new work.

use std::collections::BTreeMap;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::review::Verdict;
use crate::store::Store;

/// The run event for one round of answers.
pub const EVENT: &str = "findings";

/// Each task's points are kept in the setting `findings:<task id>`.
pub fn key(task_id: i64) -> String {
    format!("findings:{task_id}")
}

/// One of the reviewer's points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub n: usize,
    pub text: String,
    /// The reviewer that made it.
    pub by: String,
    /// The try's answer, once it has given one.
    #[serde(default)]
    pub answer: Option<Answer>,
}

/// How a point was answered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    /// What the model said: `fixed`, `rejected`, `later`, or `none` when it
    /// did not answer.
    pub said: String,
    /// Its words after the verdict.
    pub reason: String,
    /// How Forge counts it: `fixed`, `rejected` or `open`.
    pub counts: String,
    /// Why Forge counts it differently from what was said.
    #[serde(default)]
    pub why: Option<String>,
    pub run: i64,
}

impl Point {
    /// Not answered yet, or counted as open.
    pub fn open(&self) -> bool {
        self.answer.as_ref().is_none_or(|a| a.counts == "open")
    }
}

/// A task's points, oldest first.
pub fn load(store: &Store, task_id: i64) -> Result<Vec<Point>> {
    Ok(store
        .get_setting(&key(task_id))?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

fn save(store: &Store, task_id: i64, points: &[Point]) -> Result<()> {
    store.set_setting(&key(task_id), &serde_json::to_value(points)?)
}

/// Number a hand-back's points, after any the task already has, and keep
/// them. Returns the new ones.
pub fn add(store: &Store, task_id: i64, reviewer: &str, v: &Verdict) -> Result<Vec<Point>> {
    let mut points = load(store, task_id)?;
    let first = points.iter().map(|p| p.n).max().unwrap_or(0) + 1;
    let new: Vec<Point> = v
        .reasons
        .iter()
        .map(|r| r.trim().to_string())
        .chain(v.unmet.iter().map(|u| format!("Not met: {}", u.trim())))
        .filter(|t| !t.is_empty() && t != "Not met:")
        .zip(first..)
        .map(|(text, n)| Point {
            n,
            text,
            by: reviewer.to_string(),
            answer: None,
        })
        .collect();
    points.extend(new.iter().cloned());
    save(store, task_id, &points)?;
    Ok(new)
}

/// The hand-back for the next try, with the points by number and how to
/// answer them.
pub fn hand_back(reviewer: &str, points: &[Point]) -> String {
    let mut out = format!("the reviewer ({reviewer}) handed it back. Its points, by number:");
    for p in points {
        out.push_str(&format!("\n{}. {}", p.n, p.text));
    }
    out.push_str(&format!(
        "\n{}",
        how_to_answer(points.first().map_or(1, |p| p.n))
    ));
    out
}

fn how_to_answer(first: usize) -> String {
    format!(
        "Answer every point at the end of your answer, under a heading \"Reviewer's points\", one line each: \
         `{first}. fixed: what you changed`, `{}. rejected: why the point is wrong`, or `{}. later: why it waits`. \
         A point you leave out, or reject without a reason, counts as not done.",
        first + 1,
        first + 2
    )
}

/// Verdict words a model may use, and what they mean.
fn verdict_of(word: &str) -> Option<&'static str> {
    match word.to_lowercase().as_str() {
        "fixed" | "done" | "addressed" | "resolved" => Some("fixed"),
        "rejected" | "reject" | "disagree" | "declined" | "wontfix" | "won't fix" => {
            Some("rejected")
        }
        "later" | "deferred" | "open" | "todo" | "not done" => Some("later"),
        _ => None,
    }
}

/// The answers in a reply, by number: lines such as `2. fixed: added the
/// test`, `- 3) rejected — the spec says otherwise` or `**4. Later**: …`.
pub fn answers(text: &str) -> BTreeMap<usize, (String, String)> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let t = line
            .trim()
            .trim_start_matches(['-', '*', '•', '#', ' '])
            .trim_start_matches("Point ")
            .trim_start_matches("point ")
            .trim_start_matches('#');
        let digits: String = t.chars().take_while(char::is_ascii_digit).collect();
        let Ok(n) = digits.parse::<usize>() else {
            continue;
        };
        let rest = t[digits.len()..]
            .trim_start_matches(['.', ')', ':', '*', ' '])
            .trim_start();
        let word: String = rest
            .chars()
            .take_while(|c| c.is_alphabetic() || *c == ' ' || *c == '\'')
            .collect();
        // The longest verdict phrase at the start.
        let words: Vec<&str> = word.split_whitespace().collect();
        let mut found = None;
        for k in (1..=words.len().min(2)).rev() {
            let phrase = words[..k].join(" ");
            if let Some(v) = verdict_of(&phrase) {
                found = Some((
                    v,
                    rest[rest
                        .to_lowercase()
                        .find(&phrase.to_lowercase())
                        .unwrap_or(0)
                        + phrase.len()..]
                        .to_string(),
                ));
                break;
            }
        }
        let Some((v, after)) = found else { continue };
        let reason = after
            .trim_start_matches(['*', ':', '-', '—', '–', ' ', '.', ','])
            .trim()
            .to_string();
        out.entry(n).or_insert((v.to_string(), reason));
    }
    out
}

/// What a round of answers came to.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Round {
    pub fixed: usize,
    pub rejected: usize,
    pub open: usize,
}

impl Round {
    pub fn words(&self) -> String {
        let mut parts = Vec::new();
        if self.fixed > 0 {
            parts.push(format!("{} fixed", self.fixed));
        }
        if self.rejected > 0 {
            parts.push(format!("{} rejected with a reason", self.rejected));
        }
        if self.open > 0 {
            parts.push(format!("{} still open", self.open));
        }
        format!("Reviewer's points: {}.", parts.join(", "))
    }
}

/// Read the try's answers to the points still waiting for one. `changed`
/// says whether the step changed any files (None for a task without a
/// folder, where "fixed" needs no file change). None when no point waited.
pub fn settle(
    store: &Store,
    task_id: i64,
    run_id: i64,
    reply: &str,
    changed: Option<bool>,
) -> Result<Option<Round>> {
    let mut points = load(store, task_id)?;
    if !points.iter().any(|p| p.answer.is_none()) {
        return Ok(None);
    }
    let said = answers(reply);
    let mut round = Round::default();
    for p in points.iter_mut().filter(|p| p.answer.is_none()) {
        let (word, reason) = said
            .get(&p.n)
            .cloned()
            .unwrap_or_else(|| ("none".to_string(), String::new()));
        let (counts, why) = match word.as_str() {
            "fixed" if changed == Some(false) => (
                "open",
                Some("it says fixed, but this step changed no files".to_string()),
            ),
            "fixed" => ("fixed", None),
            "rejected" if reason.split_whitespace().count() < 3 => {
                ("open", Some("rejected without a reason".to_string()))
            }
            "rejected" => ("rejected", None),
            "later" => ("open", None),
            _ => ("open", Some("not answered".to_string())),
        };
        match counts {
            "fixed" => round.fixed += 1,
            "rejected" => round.rejected += 1,
            _ => round.open += 1,
        }
        p.answer = Some(Answer {
            said: word,
            reason,
            counts: counts.to_string(),
            why,
            run: run_id,
        });
    }
    save(store, task_id, &points)?;
    Ok(Some(round))
}

/// For the reviewer: its earlier points and how each was answered, to check
/// with the new work. Empty when there were none.
pub fn for_reviewer(points: &[Point]) -> String {
    if points.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "\n\n## Your earlier points and the answers\nCheck each point marked fixed against the work, and \
         whether each rejection's reason holds. Hand it back again only for points that still matter.",
    );
    for p in points {
        let a = match &p.answer {
            Some(a) => {
                let mut s = format!(
                    "{}{}",
                    a.said,
                    if a.reason.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", a.reason)
                    }
                );
                if let Some(w) = &a.why {
                    s.push_str(&format!(" (Forge counts it as open: {w})"));
                }
                s
            }
            None => "not answered yet".to_string(),
        };
        out.push_str(&format!("\n{}. {} → {a}", p.n, p.text));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict() -> Verdict {
        Verdict {
            accept: false,
            reasons: vec![
                "The empty list case crashes".into(),
                "No test for it".into(),
            ],
            unmet: vec!["Show totals in NZD".into()],
        }
    }

    #[test]
    fn points_are_numbered_and_answered() {
        let store = Store::open_in_memory().unwrap();
        let new = add(&store, 7, "qwen", &verdict()).unwrap();
        assert_eq!(new.iter().map(|p| p.n).collect::<Vec<_>>(), vec![1, 2, 3]);
        let words = hand_back("qwen", &new);
        assert!(words.contains("1. The empty list case crashes"));
        assert!(words.contains("3. Not met: Show totals in NZD"));
        assert!(words.contains("Reviewer's points"));
        let reply = "Done.\n\n## Reviewer's points\n1. fixed: guard for an empty list\n- 2) Rejected — tests already cover it in test_empty\n";
        let r = settle(&store, 7, 11, reply, Some(true)).unwrap().unwrap();
        assert_eq!(
            r,
            Round {
                fixed: 1,
                rejected: 1,
                open: 1
            }
        );
        let p = load(&store, 7).unwrap();
        assert_eq!(
            p[2].answer.as_ref().unwrap().why.as_deref(),
            Some("not answered")
        );
        assert!(r.words().contains("1 still open"));
        // Nothing waits now; a second hand-back numbers on.
        assert!(settle(&store, 7, 12, "", Some(true)).unwrap().is_none());
        let more = add(&store, 7, "qwen", &verdict()).unwrap();
        assert_eq!(more[0].n, 4);
        let told = for_reviewer(&load(&store, 7).unwrap());
        assert!(
            told.contains("2. No test for it → rejected: tests already cover it"),
            "{told}"
        );
    }

    #[test]
    fn fixed_without_changes_or_bare_rejections_stay_open() {
        let store = Store::open_in_memory().unwrap();
        add(&store, 3, "r", &verdict()).unwrap();
        let reply = "1. Fixed: done it\n2. rejected\n3. later: needs your rate";
        let r = settle(&store, 3, 1, reply, Some(false)).unwrap().unwrap();
        assert_eq!(
            r,
            Round {
                fixed: 0,
                rejected: 0,
                open: 3
            }
        );
        let p = load(&store, 3).unwrap();
        assert!(p[0]
            .answer
            .as_ref()
            .unwrap()
            .why
            .as_ref()
            .unwrap()
            .contains("no files"));
        assert_eq!(
            p[1].answer.as_ref().unwrap().why.as_deref(),
            Some("rejected without a reason")
        );
        assert!(p.iter().all(Point::open));
    }

    #[test]
    fn answers_are_read_in_many_shapes() {
        let a = answers("**1. Fixed**: added it\n#2 later - next step\nPoint 3: done, see test\n4 something else");
        assert_eq!(a[&1], ("fixed".into(), "added it".into()));
        assert_eq!(a[&2], ("later".into(), "next step".into()));
        assert_eq!(a[&3].0, "fixed");
        assert!(!a.contains_key(&4));
    }
}
