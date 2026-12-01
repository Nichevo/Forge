//! A model's questions for the person, with answers to pick from.
//!
//! A model asks with `ask_human`. A good question says why it matters and
//! offers a few likely answers, each with what it leads to, and marks the
//! one the model would go with. The window shows those as options to click;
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
    /// person carries on without answering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<usize>,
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
            }],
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
        Ok(Asked { intro, questions })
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
                    out.push_str(" (recommended)");
                }
                if !c.leads_to.is_empty() {
                    out.push_str(&format!(": {}", c.leads_to));
                }
            }
        }
        out
    }

    /// The recommended answers as one reply, if every question has one.
    pub fn recommended_reply(&self) -> Option<String> {
        let answers: Option<Vec<&str>> = self.questions.iter().map(Item::default_answer).collect();
        let answers = answers?;
        Some(reply(self, &answers))
    }
}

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
    // The recommended answer by number (from 0 or 1) or by its text.
    let recommended = match v.get("recommended") {
        Some(Value::Number(n)) => n.as_u64().map(|n| n as usize),
        Some(Value::String(t)) => options
            .iter()
            .position(|c| c.answer.eq_ignore_ascii_case(t.trim()))
            .or_else(|| t.trim().parse().ok()),
        _ => None,
    }
    .filter(|&i| i < options.len())
    .or_else(|| (!options.is_empty()).then_some(0));
    Some(Item {
        question: question.into(),
        why: s("why").into(),
        options,
        recommended,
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
             "recommended": 0},
            {"question": "When?", "options": ["2am", "When idle"], "recommended": "When idle"}
        ]}))
        .unwrap();
        assert_eq!(a.questions.len(), 2);
        assert_eq!(a.questions[1].recommended, Some(1));
        let t = a.text();
        assert!(t.starts_with("Two things decide how it works.\n\n1. Delete from the NAS too?"));
        assert!(t.contains("a) Keep 30 days (recommended): Mistakes can be undone"));
        assert!(t.contains("2. When?\n   a) 2am\n   b) When idle (recommended)"));
        assert_eq!(
            a.recommended_reply().unwrap(),
            "1. Delete from the NAS too? -> Keep 30 days\n2. When? -> When idle"
        );
    }

    #[test]
    fn bad_recommended_falls_back_to_the_first() {
        let a = Asked::from_args(&json!({"questions": [
            {"question": "Which?", "options": ["A", "B"], "recommended": 7}]}))
        .unwrap();
        assert_eq!(a.questions[0].recommended, Some(0));
        assert_eq!(a.recommended_reply().as_deref(), Some("A"));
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
