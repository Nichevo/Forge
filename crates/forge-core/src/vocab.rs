//! Sharper words for an ask. A vague ask ("make it look like real life")
//! leaves a model guessing; the words people in that trade use ("global
//! illumination", "reference lighting") pin it down. Two helpers:
//!
//! - **Sharpen my ask**: a local model rewrites the ask with the trade's
//!   own terms, keeps what you meant, and lists each term it brought in
//!   with a one-line meaning, so you learn them and can say no.
//! - **Teach me the terms**: the ten or so words professionals use for a
//!   subject, each with its meaning, kept as a project fact (tag `words`)
//!   so later asks and tasks in that project use them.

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};

/// The memory tag on a saved word list.
pub const WORDS_TAG: &str = "words";

/// The first line of a saved word list, before the subject.
pub const WORDS_INTRO: &str = "Trade words for";

/// Most terms kept from one reply.
const MAX_TERMS: usize = 15;

/// One term with what it means.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Term {
    pub term: String,
    #[serde(default)]
    pub meaning: String,
    /// The plain words in your ask it stands for, if it replaced any.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub replaces: String,
}

/// A sharpened ask.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sharpened {
    pub ask: String,
    #[serde(default)]
    pub terms: Vec<Term>,
    /// What the model thinks the ask is about (game design, data
    /// analysis…), for the "Teach me the terms" button.
    #[serde(default)]
    pub subject: String,
    /// Already sharp: nothing worth changing.
    #[serde(default)]
    pub unchanged: bool,
}

/// The words for a subject.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lesson {
    #[serde(default)]
    pub subject: String,
    pub terms: Vec<Term>,
}

/// What the sharpening model is told.
pub fn sharpen_prompt(ask: &str, known: &[String]) -> String {
    let mut p = String::from(
        "You help someone write a clearer ask for an AI model that will do the work. Rewrite their ask using the \
         precise terms professionals in that field use, so the model can't misread it.\n\
         Rules:\n\
         - Keep their meaning, their goal and every detail they gave. Don't add new requirements, features or \
           opinions; don't make it longer than it needs to be.\n\
         - Swap vague or slang words for the trade's own terms where that makes the ask clearer \
           (for example \"make it look like real life\" in a game becomes \"use realistic global illumination and \
           physically based materials\").\n\
         - Keep their voice: plain sentences, first person if they used it. No headings, no bullet lists unless \
           they used them.\n\
         - If the ask is already clear and precise, return it unchanged and set \"unchanged\" to true.\n\
         - List every term you brought in, with a one-line plain meaning and the words of theirs it replaces.\n",
    );
    if !known.is_empty() {
        p.push_str("\nWords this person has already learned for this project (prefer them):\n");
        for k in known.iter().take(40) {
            p.push_str("- ");
            p.push_str(k.trim());
            p.push('\n');
        }
    }
    p.push_str(
        "\nReply with JSON only, in this shape:\n\
         {\"ask\": \"the rewritten ask\", \"subject\": \"the field it belongs to, in two to four words\", \
         \"unchanged\": false, \"terms\": [{\"term\": \"...\", \"meaning\": \"...\", \"replaces\": \"...\"}]}\n\n\
         Their ask:\n<<<\n",
    );
    p.push_str(ask.trim());
    p.push_str("\n>>>");
    p
}

/// What the teaching model is told.
pub fn terms_prompt(subject: &str, ask: &str) -> String {
    let mut p = format!(
        "Teach someone the words professionals use in this field, so they can ask an AI model for exactly what \
         they want: {}.\n\
         Give the 10 terms that matter most for asking for work in this field (not trivia, not the most basic \
         words everyone knows). Each one gets a one-line plain meaning that says when you'd use it.\n",
        subject.trim()
    );
    if !ask.trim().is_empty() {
        p.push_str("Lean towards terms useful for this ask of theirs:\n<<<\n");
        p.push_str(ask.trim());
        p.push_str("\n>>>\n");
    }
    p.push_str(
        "Reply with JSON only, in this shape:\n\
         {\"subject\": \"the field\", \"terms\": [{\"term\": \"...\", \"meaning\": \"...\"}]}",
    );
    p
}

/// The JSON object in a model's reply, past any thinking.
fn json_in(reply: &str) -> Result<&str> {
    let text = crate::variety::strip_thinking(reply);
    match (text.find('{'), text.rfind('}')) {
        (Some(s), Some(e)) if e > s => Ok(&text[s..=e]),
        _ => Err(anyhow!("the model did not answer with the JSON asked for")),
    }
}

fn tidy_terms(terms: Vec<Term>) -> Vec<Term> {
    let mut seen = std::collections::HashSet::new();
    terms
        .into_iter()
        .map(|t| Term {
            term: t.term.trim().to_string(),
            meaning: t.meaning.trim().to_string(),
            replaces: t.replaces.trim().to_string(),
        })
        .filter(|t| !t.term.is_empty() && seen.insert(t.term.to_lowercase()))
        .take(MAX_TERMS)
        .collect()
}

/// Read a sharpening reply. An empty or missing ask counts as unchanged.
pub fn parse_sharpened(reply: &str, original: &str) -> Result<Sharpened> {
    let mut s: Sharpened = serde_json::from_str(json_in(reply)?)
        .map_err(|e| anyhow!("the model's answer could not be read: {e}"))?;
    s.ask = s.ask.trim().to_string();
    s.subject = s.subject.trim().to_string();
    s.terms = tidy_terms(s.terms);
    if s.ask.is_empty() || same_words(&s.ask, original) {
        s.ask = original.trim().to_string();
        s.unchanged = true;
        s.terms.clear();
    }
    if s.unchanged {
        s.terms.clear();
    }
    Ok(s)
}

/// Read a teaching reply.
pub fn parse_lesson(reply: &str, subject: &str) -> Result<Lesson> {
    let mut l: Lesson = serde_json::from_str(json_in(reply)?)
        .map_err(|e| anyhow!("the model's answer could not be read: {e}"))?;
    if l.subject.trim().is_empty() {
        l.subject = subject.trim().to_string();
    }
    l.subject = l.subject.trim().to_string();
    l.terms = tidy_terms(l.terms);
    if l.terms.is_empty() {
        return Err(anyhow!(
            "the model gave no terms; try naming the subject more exactly"
        ));
    }
    Ok(l)
}

fn same_words(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.split_whitespace()
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
            .join(" ")
    };
    norm(a) == norm(b)
}

/// A word list as the body of a memory fact.
pub fn fact_body(lesson: &Lesson) -> String {
    let mut out = format!(
        "{WORDS_INTRO} {} (use these terms when asking for or doing work on it):",
        lesson.subject
    );
    for t in &lesson.terms {
        out.push_str(&format!("\n- {}: {}", t.term, t.meaning));
    }
    out
}

/// The terms in a saved word list, as `term: meaning` lines.
pub fn known_lines(fact_body: &str) -> Vec<String> {
    fact_body
        .lines()
        .filter_map(|l| l.trim().strip_prefix("- "))
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// A tag for a subject: lowercase words joined by dashes.
pub fn subject_tag(subject: &str) -> String {
    let words: Vec<String> = subject
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .take(6)
        .collect();
    words.join("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_sharpened_ask_past_thinking_and_fences() {
        let reply = "<think>hmm</think>```json\n{\"ask\": \"Use realistic global illumination.\", \"subject\": \"game lighting\", \
                     \"terms\": [{\"term\": \"global illumination\", \"meaning\": \"light bouncing between surfaces\", \"replaces\": \"real life\"},\
                     {\"term\": \"Global Illumination\", \"meaning\": \"dup\"}, {\"term\": \" \", \"meaning\": \"empty\"}]}\n```";
        let s = parse_sharpened(reply, "make it look like real life").unwrap();
        assert_eq!(s.ask, "Use realistic global illumination.");
        assert_eq!(s.subject, "game lighting");
        assert!(!s.unchanged);
        assert_eq!(s.terms.len(), 1, "duplicates and blanks go: {:?}", s.terms);
        assert_eq!(s.terms[0].replaces, "real life");
    }

    #[test]
    fn the_same_ask_back_counts_as_unchanged() {
        let reply = r#"{"ask": "Sort  the CSV by date", "terms": [{"term": "x", "meaning": "y"}]}"#;
        let s = parse_sharpened(reply, "sort the csv by date").unwrap();
        assert!(s.unchanged);
        assert!(s.terms.is_empty());
        assert_eq!(s.ask, "sort the csv by date");
    }

    #[test]
    fn no_json_is_an_error_that_says_so() {
        let e = parse_sharpened("Sure! Here's a better ask.", "x").unwrap_err();
        assert!(e.to_string().contains("JSON"));
    }

    #[test]
    fn a_lesson_round_trips_through_its_fact() {
        let l = parse_lesson(
            r#"{"terms": [{"term": "core gameplay loop", "meaning": "the main thing the player does again and again"}]}"#,
            "Game design",
        )
        .unwrap();
        assert_eq!(l.subject, "Game design");
        let body = fact_body(&l);
        assert!(body.starts_with("Trade words for Game design"));
        assert_eq!(
            known_lines(&body),
            vec!["core gameplay loop: the main thing the player does again and again"]
        );
        assert!(parse_lesson(r#"{"terms": []}"#, "x").is_err());
    }

    #[test]
    fn prompts_carry_the_ask_and_known_words() {
        let p = sharpen_prompt(
            "make it pop",
            &["contrast: difference between light and dark".into()],
        );
        assert!(p.contains("make it pop"));
        assert!(p.contains("contrast: difference"));
        let t = terms_prompt("data charts", "make my chart better");
        assert!(t.contains("data charts") && t.contains("make my chart better"));
        assert_eq!(subject_tag("Game design / UE5!"), "game-design-ue5");
    }
}
