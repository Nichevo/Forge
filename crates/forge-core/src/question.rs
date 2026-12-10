//! A model's questions for the person, with answers to pick from.
//!
//! A model asks with `ask_human`. A good question says why it matters and
//! offers a few likely answers, each with what it leads to. When the model
//! has a real reason to prefer one (a safer choice, what the project already
//! does, what the person said before), it marks it recommended and says why.
//! A question of taste or preference has no recommended answer. The window shows those as options to click;
//! everywhere else (the conversation's text, notifications, the CLI) reads
//! the plain text from [`Asked::text`]. A model that only sends a plain
//! `question` string still works: it has no options to show.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// At most this many questions in one call, and this many answers each.
pub const MAX_QUESTIONS: usize = 3;
pub const MAX_OPTIONS: usize = 4;

/// One answer the person can pick.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub answer: String,
    /// What picking it leads to.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub leads_to: String,
}

/// One question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub question: String,
    /// Why the answer matters.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<Choice>,
    /// Which option (from 0) the model recommends, and goes with if the
    /// person carries on without answering. Only set with a reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<usize>,
    /// Why that option is recommended.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub recommended_why: String,
}

impl Item {
    /// The recommended answer, if there is one.
    pub fn default_answer(&self) -> Option<&str> {
        self.recommended
            .and_then(|i| self.options.get(i))
            .map(|c| c.answer.as_str())
    }
}

/// Everything asked in one `ask_human` call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    /// A line before the questions: what they decide.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub intro: String,
    pub questions: Vec<Item>,
    /// A step only the person can do at a terminal (`hand_to_you`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<crate::handoff::Handoff>,
}

impl Asked {
    /// A plain question with no options.
    pub fn plain(text: &str) -> Asked {
        Asked {
            intro: String::new(),
            questions: vec![Item {
                question: text.trim().to_string(),
                why: String::new(),
                options: Vec::new(),
                recommended: None,
                recommended_why: String::new(),
            }],
            handoff: None,
        }
    }

    /// Read the arguments of an `ask_human` call. Takes `questions` (with
    /// options) when the model sent them, else the plain `question` text.
    pub fn from_args(a: &Value) -> Result<Asked> {
        let intro = a
            .get("intro")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let mut questions: Vec<Item> = match a.get("questions") {
            Some(Value::Array(list)) => list.iter().filter_map(item).collect(),
            // Some models send the list as a JSON string.
            Some(Value::String(s)) => serde_json::from_str::<Vec<Value>>(s)
                .map(|l| l.iter().filter_map(item).collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        if questions.is_empty() {
            let text = a
                .get("question")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if text.is_empty() {
                bail!("ask_human needs \"questions\" (or a \"question\")");
            }
            let mut plain = Asked::plain(text);
            plain.intro = intro;
            return Ok(plain);
        }
        questions.truncate(MAX_QUESTIONS);
        Ok(Asked {
            intro,
            questions,
            handoff: None,
        })
    }

    /// True if any question has answers to pick from.
    pub fn has_options(&self) -> bool {
        self.questions.iter().any(|q| !q.options.is_empty())
    }

    /// The questions as plain text: numbered, each answer lettered with what
    /// it leads to, the recommended one marked. Also the key that matches a
    /// question to its answer, so it must not change for the same call.
    pub fn text(&self) -> String {
        if self.intro.is_empty() && self.questions.len() == 1 && !self.has_options() {
            return self.questions[0].question.clone();
        }
        let mut out = String::new();
        if !self.intro.is_empty() {
            out.push_str(&self.intro);
            out.push_str("\n\n");
        }
        let numbered = self.questions.len() > 1;
        for (i, q) in self.questions.iter().enumerate() {
            if i > 0 {
                out.push_str("\n\n");
            }
            if numbered {
                out.push_str(&format!("{}. ", i + 1));
            }
            out.push_str(&q.question);
            if !q.why.is_empty() {
                out.push_str(&format!("\n   Why it matters: {}", q.why));
            }
            for (j, c) in q.options.iter().enumerate() {
                let letter = (b'a' + j as u8) as char;
                out.push_str(&format!("\n   {letter}) {}", c.answer));
                if q.recommended == Some(j) {
                    if q.recommended_why.is_empty() {
                        out.push_str(" (recommended)");
                    } else {
                        out.push_str(&format!(" (recommended, {})", q.recommended_why));
                    }
                }
                if !c.leads_to.is_empty() {
                    out.push_str(&format!(": {}", c.leads_to));
                }
            }
        }
        out
    }

    /// True if any question has a recommended answer.
    pub fn has_recommended(&self) -> bool {
        self.questions.iter().any(|q| q.default_answer().is_some())
    }

    /// The recommended answers as one reply, if any question has one. A
    /// question with none is left to the model's own stated assumption.
    pub fn recommended_reply(&self) -> Option<String> {
        if !self.has_recommended() {
            return None;
        }
        let answers: Vec<&str> = self
            .questions
            .iter()
            .map(|q| q.default_answer().unwrap_or(NO_RECOMMENDATION))
            .collect();
        Some(reply(self, &answers))
    }
}

/// What stands in for the answer to a question with no recommended answer
/// when the person carries on without answering.
pub const NO_RECOMMENDATION: &str =
    "(no answer; make a sensible assumption and say what you assumed)";

/// An answer for each question, as the text the model reads.
pub fn reply(asked: &Asked, answers: &[&str]) -> String {
    if asked.questions.len() == 1 {
        return answers.first().copied().unwrap_or("").trim().to_string();
    }
    asked
        .questions
        .iter()
        .zip(answers)
        .enumerate()
        .map(|(i, (q, a))| format!("{}. {} -> {}", i + 1, q.question, a.trim()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn item(v: &Value) -> Option<Item> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").trim();
    let question = match v {
        Value::String(t) => t.trim(),
        _ => s("question"),
    };
    if question.is_empty() {
        return None;
    }
    let mut options: Vec<Choice> = v
        .get("options")
        .and_then(Value::as_array)
        .map(|l| {
            l.iter()
                .filter_map(|o| {
                    let (answer, leads_to) = match o {
                        Value::String(t) => (t.trim(), ""),
                        _ => (
                            o.get("answer")
                                .or_else(|| o.get("label"))
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim(),
                            o.get("leads_to")
                                .or_else(|| o.get("effect"))
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim(),
                        ),
                    };
                    (!answer.is_empty()).then(|| Choice {
                        answer: answer.into(),
                        leads_to: leads_to.into(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    options.truncate(MAX_OPTIONS);
    // The recommended answer by number (from 0) or by its text. It counts
    // only with a reason: a question of taste has no right answer, and an
    // unexplained pick is a guess the person can't weigh.
    let because = v
        .get("recommended_why")
        .or_else(|| v.get("because"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let recommended = match v.get("recommended") {
        Some(Value::Number(n)) => n.as_u64().map(|n| n as usize),
        Some(Value::String(t)) => options
            .iter()
            .position(|c| c.answer.eq_ignore_ascii_case(t.trim()))
            .or_else(|| t.trim().parse().ok()),
        _ => None,
    }
    .filter(|&i| i < options.len() && !because.is_empty());
    Some(Item {
        question: question.into(),
        why: s("why").into(),
        options,
        recommended,
        recommended_why: if recommended.is_some() {
            because.into()
        } else {
            String::new()
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plain_question_stays_plain() {
        let a = Asked::from_args(&json!({"question": "Which colour?"})).unwrap();
        assert_eq!(a.text(), "Which colour?");
        assert!(!a.has_options());
        assert_eq!(a.recommended_reply(), None);
    }

    #[test]
    fn options_are_read_and_written_out() {
        let a = Asked::from_args(&json!({
        "intro": "Two things decide how it works.",
        "questions": [
            {"question": "Delete from the NAS too?", "why": "Mirror or safety net.",
             "options": [{"answer": "Keep 30 days", "leads_to": "Mistakes can be undone"},
                         {"answer": "Remove", "leads_to": "Exact mirror"}],
             "recommended": 0, "recommended_why": "the safer choice"},
            {"question": "When?", "options": ["2am", "When idle"], "recommended": "When idle",
             "because": "you asked it not to slow the PC"}
        ]}))
        .unwrap();
        assert_eq!(a.questions.len(), 2);
        assert_eq!(a.questions[1].recommended, Some(1));
        let t = a.text();
        assert!(t.starts_with("Two things decide how it works.\n\n1. Delete from the NAS too?"));
        assert!(
            t.contains("a) Keep 30 days (recommended, the safer choice): Mistakes can be undone")
        );
        assert!(t.contains(
            "2. When?\n   a) 2am\n   b) When idle (recommended, you asked it not to slow the PC)"
        ));
        assert_eq!(
            a.recommended_reply().unwrap(),
            "1. Delete from the NAS too? -> Keep 30 days\n2. When? -> When idle"
        );
    }

    #[test]
    fn no_recommendation_unless_the_model_gives_one_with_a_reason() {
        // A question of taste: nothing is recommended.
        let a = Asked::from_args(&json!({"questions": [
            {"question": "Tea or coffee?", "options": ["Tea", "Coffee"]}]}))
        .unwrap();
        assert_eq!(a.questions[0].recommended, None);
        assert!(!a.text().contains("recommended"));
        assert_eq!(a.recommended_reply(), None);
        // A pick with no reason, or out of range, is dropped.
        for bad in [
            json!({"question": "Which?", "options": ["A", "B"], "recommended": 0}),
            json!({"question": "Which?", "options": ["A", "B"], "recommended": 7, "because": "x"}),
        ] {
            let a = Asked::from_args(&json!({ "questions": [bad] })).unwrap();
            assert_eq!(a.questions[0].recommended, None);
        }
    }

    #[test]
    fn carrying_on_uses_the_recommendations_there_are() {
        let a = Asked::from_args(&json!({"questions": [
            {"question": "Keep backups?", "options": ["Yes", "No"], "recommended": 0, "because": "safer"},
            {"question": "Favourite colour?", "options": ["Red", "Blue"]}]}))
        .unwrap();
        let r = a.recommended_reply().unwrap();
        assert!(r.contains("1. Keep backups? -> Yes"), "{r}");
        assert!(
            r.contains(&format!("2. Favourite colour? -> {NO_RECOMMENDATION}")),
            "{r}"
        );
    }

    #[test]
    fn questions_as_a_string_are_read() {
        let a = Asked::from_args(&json!({
            "questions": "[{\"question\": \"Which?\", \"options\": [\"A\"]}]"}))
        .unwrap();
        assert_eq!(a.questions[0].options[0].answer, "A");
    }

    #[test]
    fn nothing_asked_is_an_error() {
        assert!(Asked::from_args(&json!({})).is_err());
        assert!(Asked::from_args(&json!({"questions": []})).is_err());
    }

    #[test]
    fn too_many_are_cut() {
        let a = Asked::from_args(&json!({"questions": [
            {"question": "1", "options": ["a","b","c","d","e"]}, "2", "3", "4"]}))
        .unwrap();
        assert_eq!(a.questions.len(), MAX_QUESTIONS);
        assert_eq!(a.questions[0].options.len(), MAX_OPTIONS);
    }
}

/// Files a question refers to, for its card: the ones the model named in
/// `show`, then any file in the task's folder named in what it wrote with
/// the question. Each with the start of its text, at most three. Only
/// files inside the task's folder are shown.
pub fn shown_files(ws: &std::path::Path, named: &[String], texts: &[&str]) -> Vec<Value> {
    const MOST: usize = 3;
    const PREVIEW: usize = 4_000;
    let Ok(root) = ws.canonicalize() else {
        return Vec::new();
    };
    let mut candidates: Vec<String> = named.to_vec();
    for text in texts {
        for word in text.split(|c: char| c.is_whitespace() || "`'\"()[]<>,;".contains(c)) {
            let w = word.trim_end_matches(['.', ':', '!', '?']);
            let ext = std::path::Path::new(w)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("");
            if (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) {
                candidates.push(w.to_string());
            }
        }
    }
    let mut out: Vec<Value> = Vec::new();
    let mut seen: Vec<std::path::PathBuf> = Vec::new();
    for c in candidates {
        if out.len() >= MOST {
            break;
        }
        let c = c.trim();
        // The container's name for the task's folder.
        let c = c
            .strip_prefix("/work/")
            .or_else(|| c.strip_prefix("./"))
            .unwrap_or(c);
        if c.is_empty() {
            continue;
        }
        let p = std::path::Path::new(c);
        let full = if p.is_absolute() {
            p.to_path_buf()
        } else {
            root.join(p)
        };
        let Ok(full) = full.canonicalize() else {
            continue;
        };
        if !full.starts_with(&root) || !full.is_file() || seen.contains(&full) {
            continue;
        }
        let size = full.metadata().map(|m| m.len()).unwrap_or(0);
        let bytes = std::fs::read(&full).unwrap_or_default();
        let head = &bytes[..bytes.len().min(PREVIEW * 4)];
        let text = String::from_utf8_lossy(head);
        let binary = head.contains(&0);
        let preview: String = if binary {
            String::new()
        } else {
            text.chars().take(PREVIEW).collect()
        };
        let rel = full
            .strip_prefix(&root)
            .unwrap_or(&full)
            .to_string_lossy()
            .replace('\\', "/");
        out.push(serde_json::json!({
            "path": rel,
            "size": size,
            "preview": preview,
            "more": !binary && (bytes.len() > head.len() || text.chars().count() > PREVIEW),
        }));
        seen.push(full);
    }
    out
}

#[cfg(test)]
mod shown_tests {
    use super::*;

    #[test]
    fn a_report_named_with_the_question_is_shown() {
        let dir = std::env::temp_dir().join(format!("forge-shown-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("disk_check")).unwrap();
        std::fs::write(
            dir.join("disk_check/example_report.md"),
            "# Report\nC: 40 GB free",
        )
        .unwrap();
        std::fs::write(dir.join("notes.txt"), "hello").unwrap();
        let said =
            "I wrote the report to `/work/disk_check/example_report.md`. Does it look right?";
        let got = shown_files(&dir, &[], &[said]);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0]["path"], "disk_check/example_report.md");
        assert!(got[0]["preview"].as_str().unwrap().contains("40 GB free"));
        // Named in show, and not twice.
        let got = shown_files(&dir, &["notes.txt".into()], &[said, "see notes.txt"]);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0]["path"], "notes.txt");
        // Nothing outside the task's folder.
        let got = shown_files(
            &dir,
            &["../../etc/passwd".into(), "/etc/hostname".into()],
            &[],
        );
        assert!(got.is_empty(), "{got:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
