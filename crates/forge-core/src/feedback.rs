//! The feedback loop inside a task: what "done" means and the evidence for
//! each line, a check worked out from the folder, a short note on what the
//! last try did, tools models reached for and did not have, and when to
//! suggest asking Claude. The weekly look back across tasks is in
//! `lookback.rs`.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::backend::{Backend, ForgeConfig};
use crate::chat::{ChatMessage, ChatOptions, ChatStats};
use crate::secrets::Secrets;
use crate::store::{Store, Task};

/// Where the settings are kept.
pub const SETTINGS_KEY: &str = "feedback";

/// Settings › Feedback loop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FeedbackSettings {
    /// Ask models to write what "done" means first, and to give evidence
    /// for each line before they finish.
    pub proof: bool,
    /// When a project has no check command, run the usual one for its
    /// folder (`cargo test`, `npm test`, `python -m pytest`, `go test`)
    /// where the task may run it.
    pub guess_check: bool,
    /// When a check passes in a git task's folder, run it again on a fresh
    /// copy of the branch (the changes plus new files, nothing left over),
    /// so work that only passes thanks to leftovers is caught.
    pub fresh_check: bool,
    /// When a step changed its tests or the check, run the check with those
    /// files as they were too, and count the tests (`checks/kept.rs`).
    pub kept_checks: bool,
    /// Run a failed check again on its own up to three times, to tell a
    /// busy PC or a flaky test from a real failure (`checks/rerun.rs`).
    pub rerun_red: bool,
    /// Number the reviewer's points and have the next try answer each one
    /// (`findings.rs`).
    pub answer_points: bool,
    /// Look for an answer's quotations and links in what the run read.
    pub check_sources: bool,
    /// Open a web page the task built or changed, on a phone's and a
    /// desktop's width, before it counts as done.
    pub check_pages: bool,
    /// Read a document the task wrote back from its file and compare it
    /// with the request.
    pub read_back: bool,
    /// After a task you asked for, have a model on this PC suggest facts
    /// worth keeping.
    pub keep_facts: bool,
    /// After an answer, have a model on this PC suggest what to ask next,
    /// in grey in the empty reply box.
    pub next_ask: bool,
    /// After a hand-back, tell the next try what the last one did.
    pub last_try: bool,
    /// Note tools models reach for and do not have.
    pub tool_gaps: bool,
    /// The weekly look back over past tasks.
    pub lookback: bool,
    /// In the look back, let a local model read low-scoring tasks for what
    /// went wrong.
    pub lessons: bool,
    /// Suggest asking Claude when work looks hard for the local models.
    pub ask_claude: bool,
    /// An answer scoring below this (out of 10) suggests Claude.
    pub low_score: f64,
    /// Kinds of work (skills) that go to Claude without asking, within the
    /// cloud caps.
    pub always: Vec<String>,
}

impl Default for FeedbackSettings {
    fn default() -> Self {
        Self {
            proof: true,
            guess_check: true,
            fresh_check: true,
            kept_checks: true,
            rerun_red: true,
            answer_points: true,
            check_sources: true,
            check_pages: true,
            read_back: true,
            keep_facts: true,
            next_ask: true,
            last_try: true,
            tool_gaps: true,
            lookback: true,
            lessons: true,
            ask_claude: true,
            low_score: 6.0,
            always: Vec::new(),
        }
    }
}

pub fn load(store: &Store) -> Result<FeedbackSettings> {
    Ok(store
        .get_setting(SETTINGS_KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save(store: &Store, s: &FeedbackSettings) -> Result<FeedbackSettings> {
    let mut s = s.clone();
    s.low_score = s.low_score.clamp(0.0, 10.0);
    s.always = s
        .always
        .iter()
        .map(|a| a.trim().to_lowercase())
        .filter(|a| crate::reputation::SKILLS.contains(&a.as_str()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    store.set_setting(SETTINGS_KEY, &serde_json::to_value(&s)?)?;
    Ok(s)
}

// ---- Proof before done ------------------------------------------------

/// Added to the instructions of work steps that have tools.
pub const PROOF_NOTE: &str = "Before work that takes more than a step or two, call update_checklist with what \
\"done\" means for this task: a few short lines that can be checked. As you finish each line, mark it done and give \
its evidence: the command you ran and what it printed, or the file you read and what it showed. Never mark a line \
done without evidence. A line you could not check stays not done; say so in your answer.";

/// One line of what "done" means, with its evidence.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProofLine {
    pub text: String,
    pub state: String,
    #[serde(default)]
    pub evidence: String,
    /// The evidence matches something a tool actually returned or ran in
    /// this run, rather than only being claimed.
    #[serde(default)]
    pub backed: bool,
}

/// What "done" meant for a run and how much of it was shown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Proof {
    pub lines: Vec<ProofLine>,
}

impl Proof {
    /// Lines done with evidence from this run's tools.
    pub fn shown(&self) -> usize {
        self.lines
            .iter()
            .filter(|l| l.state == "done" && l.backed)
            .count()
    }

    /// Lines not shown: not done, or done with no evidence a tool backs.
    pub fn not_checked(&self) -> Vec<&ProofLine> {
        self.lines
            .iter()
            .filter(|l| !(l.state == "done" && l.backed))
            .collect()
    }

    /// "3 of 4 shown", for the task page and walkthrough.
    pub fn summary(&self) -> String {
        format!("{} of {} shown", self.shown(), self.lines.len())
    }
}

const STOP_WORDS: &[&str] = &[
    "that", "this", "with", "from", "have", "were", "then", "than", "when", "which", "there",
    "their", "what", "will", "into", "they", "them", "some", "each", "also", "only", "just",
    "file", "files", "shows", "showed", "show", "output", "printed", "prints", "result", "results",
    "read", "checked", "check", "done", "works", "work", "line", "lines", "evidence", "said",
    "says",
];

fn words(text: &str) -> HashSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| w.chars().count() >= 4 && !STOP_WORDS.contains(w))
        .map(str::to_string)
        .collect()
}

/// Everything this run's tools were asked and answered, as words.
fn tool_words(messages: &[ChatMessage]) -> HashSet<String> {
    let mut out = HashSet::new();
    for m in messages {
        if m.role == "tool" {
            out.extend(words(&m.content));
        }
        for c in &m.tool_calls {
            if c.name == "update_checklist" {
                continue;
            }
            out.extend(words(&c.arguments.to_string()));
        }
    }
    out
}

/// Is `evidence` backed by what the tools did? Most of its key words must
/// appear in a tool call or result (at least two, or all when it has fewer).
fn backed(evidence: &str, seen: &HashSet<String>) -> bool {
    let ev = words(evidence);
    if ev.is_empty() || seen.is_empty() {
        return false;
    }
    let shared = ev.iter().filter(|w| seen.contains(*w)).count();
    shared >= ev.len().min(2)
}

/// The proof for a run from its last checklist and its conversation.
pub fn proof(checklist: &Value, messages: &[ChatMessage]) -> Proof {
    let seen = tool_words(messages);
    let lines = checklist
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|i| {
                    let s = |k: &str| i.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                    let evidence = s("evidence");
                    ProofLine {
                        text: s("text"),
                        state: s("state"),
                        backed: backed(&evidence, &seen),
                        evidence,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    Proof { lines }
}

/// Lines of a checklist that are not done yet.
pub fn open_lines(checklist: &Value) -> Vec<String> {
    checklist
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|i| i.get("state").and_then(Value::as_str) != Some("done"))
                .filter_map(|i| i.get("text").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Said to a model that finishes with checklist lines still open.
pub fn open_lines_nudge(open: &[String]) -> String {
    format!(
        "Your checklist still has lines that are not done: {}. Finish them and mark them done with evidence, \
         or, if you cannot check them, say so in your answer. Then give your final answer.",
        open.iter()
            .map(|l| format!("\"{l}\""))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// The usual check for a folder when its project has none set.
pub fn guess_check(dir: &Path) -> Option<String> {
    if dir.join("Cargo.toml").is_file() {
        return Some("cargo test".into());
    }
    if let Ok(text) = std::fs::read_to_string(dir.join("package.json")) {
        let test = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v["scripts"]["test"].as_str().map(str::to_string));
        if let Some(t) = test {
            if !t.contains("no test specified") {
                return Some("npm test".into());
            }
        }
    }
    let python = ["pytest.ini", "pyproject.toml", "setup.cfg", "tox.ini"]
        .iter()
        .any(|f| dir.join(f).is_file());
    if python && (dir.join("tests").is_dir() || dir.join("test").is_dir()) {
        return Some("python -m pytest".into());
    }
    // Plain Python tests with no config: pytest where it is installed,
    // else the standard library's unittest.
    let has_tests = |d: &Path| {
        std::fs::read_dir(d).is_ok_and(|rd| {
            rd.flatten().any(|e| {
                let n = e.file_name().to_string_lossy().to_lowercase();
                n.starts_with("test_") && n.ends_with(".py")
            })
        })
    };
    if has_tests(&dir.join("tests")) {
        return Some("python -m pytest -q tests || python -m unittest discover -s tests".into());
    }
    if has_tests(dir) {
        return Some("python -m pytest -q || python -m unittest discover".into());
    }
    if dir.join("go.mod").is_file() {
        return Some("go test ./...".into());
    }
    None
}

// ---- The last try -------------------------------------------------------

/// The note kind for what the last try did.
pub const LAST_TRY_NOTE: &str = "last-try";

fn short_args(args: &Value) -> String {
    for key in [
        "command", "path", "query", "url", "name", "question", "title",
    ] {
        if let Some(v) = args.get(key).and_then(Value::as_str) {
            return crate::tools::truncate_middle(v.trim(), 80);
        }
    }
    String::new()
}

/// What a run did, as short lines: each tool step (repeats folded), at most
/// `max` of the last ones.
pub fn steps_taken(messages: &[ChatMessage], max: usize) -> Vec<String> {
    let mut steps: Vec<(String, usize)> = Vec::new();
    let mut results: std::collections::HashMap<&str, bool> = std::collections::HashMap::new();
    for m in messages {
        if m.role == "tool" {
            if let Some(id) = m.tool_call_id.as_deref() {
                results.insert(id, m.content.trim_start().starts_with("Error"));
            }
        }
    }
    for m in messages {
        for c in &m.tool_calls {
            if c.name == "update_checklist" {
                continue;
            }
            let a = short_args(&c.arguments);
            let mut line = if a.is_empty() {
                c.name.clone()
            } else {
                format!("{} {a}", c.name)
            };
            if results.get(c.id.as_str()) == Some(&true) {
                line.push_str(" (error)");
            }
            match steps.last_mut() {
                Some((l, n)) if *l == line => *n += 1,
                _ => steps.push((line, 1)),
            }
        }
    }
    let skip = steps.len().saturating_sub(max);
    let mut out: Vec<String> = Vec::new();
    if skip > 0 {
        out.push(format!("({skip} earlier steps)"));
    }
    out.extend(steps.into_iter().skip(skip).map(
        |(l, n)| {
            if n > 1 {
                format!("{l} ×{n}")
            } else {
                l
            }
        },
    ));
    out
}

/// The note for the next try: why the last one was handed back, what it
/// did, and to take a different approach.
pub fn last_try(
    model: &str,
    why: &str,
    messages: &[ChatMessage],
    checklist: Option<&Value>,
) -> String {
    let first = why.trim().lines().next().unwrap_or("");
    let mut out = format!(
        "The last try ({model}) was handed back: {}",
        crate::tools::truncate_middle(first, 200)
    );
    let steps = steps_taken(messages, 12);
    if !steps.is_empty() {
        out.push_str("\nWhat it did:");
        for s in steps {
            out.push_str(&format!("\n- {s}"));
        }
    }
    if let Some(open) = checklist.map(open_lines).filter(|o| !o.is_empty()) {
        out.push_str(&format!("\nNot done then: {}", open.join("; ")));
    }
    out.push_str(
        "\nThis time, take a different approach where that went wrong: do not repeat the same steps and expect a different result.",
    );
    out
}

// ---- Tools models wished for -------------------------------------------

/// Forge's own tools, and what turns each one on.
pub const KNOWN_TOOLS: &[(&str, &str)] = &[
    ("list_dir", "reading files"),
    ("read_file", "reading files"),
    ("read_document", "reading files"),
    ("look_at", "reading files"),
    ("search_files", "reading files"),
    ("write_file", "writing files"),
    ("replace_in_file", "writing files"),
    ("run_command", "commands"),
    ("delegate", "commands"),
    ("git", "git"),
    ("web_search", "web search"),
    ("web_fetch", "opening web pages"),
    ("screenshot_page", "opening web pages"),
    ("http_request", "actions on the web"),
    ("use_browser", "actions on the web"),
    ("generate_image", "pictures"),
    ("run_python", "Python"),
    ("run_script", "Python"),
    ("recall", "memory"),
    ("remember", "memory"),
    ("search_docs", "a docs pack"),
    ("read_doc", "a docs pack"),
    ("split_task", "splitting (Settings › Tasks)"),
    ("make_epic", "splitting (Settings › Tasks)"),
    ("queue_task", "follow-up tasks"),
    (
        "ask_stronger_model",
        "Ask Claude (Settings › Feedback loop and [cloud])",
    ),
];

/// The tool a model calls to say it needed one it does not have.
pub fn request_tool_spec() -> crate::chat::ToolSpec {
    crate::tools::spec(
        "request_tool",
        "Say you needed a tool you do not have (for example to query a database, take a screenshot, or list something \
         Forge keeps). Forge shows these to the person so the tool can be added. It does not give you the tool now: \
         carry on with the tools you have, or call hand_back if you cannot.",
        json!({"type":"object","properties":{
            "name":{"type":"string","description":"A short name for the tool, like query_sqlite."},
            "what":{"type":"string","description":"What it would do, in one sentence."},
            "why":{"type":"string","description":"What you needed it for in this task."}},
            "required":["name","what"]}),
    )
}

/// The reply to a request_tool call.
pub const REQUEST_TOOL_REPLY: &str = "Noted for the person. You do not have this tool now: carry on with the tools you have, or call hand_back if you cannot do the task without it.";

/// A tool name as it is grouped: lower case, words joined by `_`.
pub fn tool_key(name: &str) -> String {
    let mut out = String::new();
    for w in name
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        if !out.is_empty() {
            out.push('_');
        }
        out.push_str(w);
    }
    out
}

/// Forge's own data a model dug through instead of using a tool: "schedules",
/// "memory", or "data", when a tool call names Forge's data folder or files.
pub fn workaround(args: &Value, data_dir: &Path) -> Option<&'static str> {
    let text = args
        .to_string()
        .to_lowercase()
        .replace("\\\\", "/")
        .replace('\\', "/");
    let dir = data_dir.to_string_lossy().to_lowercase().replace('\\', "/");
    let touches = (!dir.is_empty() && dir.len() > 3 && text.contains(&dir))
        || text.contains("forge.db")
        || text.contains("forge.toml");
    if !touches {
        return None;
    }
    Some(if text.contains("schedule") {
        "schedules"
    } else if text.contains("memory") {
        "memory"
    } else {
        "data"
    })
}

/// MCP servers that often fill a gap, by words in the wish.
const MCP_HINTS: &[(&[&str], &str, &str)] = &[
    (
        &["sqlite", "sql", "database", "query"],
        "sqlite",
        "uvx mcp-server-sqlite --db-path <file>",
    ),
    (
        &["postgres", "postgresql"],
        "postgres",
        "npx -y @modelcontextprotocol/server-postgres <url>",
    ),
    (
        &["github", "issue", "pull"],
        "github",
        "npx -y @modelcontextprotocol/server-github",
    ),
    (
        &["screenshot", "playwright", "puppeteer"],
        "playwright",
        "npx -y @playwright/mcp",
    ),
    (
        &["fetch", "http", "download"],
        "fetch",
        "uvx mcp-server-fetch",
    ),
    (
        &["time", "timezone", "clock"],
        "time",
        "uvx mcp-server-time",
    ),
];

/// A tool wish: one name, how often, and the cheapest fix.
#[derive(Debug, Clone, Serialize)]
pub struct Wish {
    pub name: String,
    pub count: usize,
    pub kinds: Vec<String>,
    pub tasks: Vec<i64>,
    pub models: Vec<String>,
    /// Up to three of the reasons or details given.
    pub details: Vec<String>,
    /// `turn_on`, `exists`, `mcp` or `build`.
    pub fix: String,
    /// What the fix is, in words.
    pub fix_text: String,
    /// For `mcp`: the server's name and a command to start it.
    pub mcp: Option<(String, String)>,
    /// For `build`: a request to paste into Claude Code.
    pub request: Option<String>,
}

/// Where the names of wishes you said no to are kept.
pub const DISMISSED_WISHES: &str = "tool_wishes_dismissed";

/// Group tool gaps into wishes, most asked for first, each with its fix.
pub fn wishes(gaps: &[crate::store::ToolGap], dismissed: &[String]) -> Vec<Wish> {
    let mut by: std::collections::BTreeMap<String, Wish> = Default::default();
    for g in gaps {
        // A tool that keeps failing is a pattern for the look back, not a
        // missing tool.
        if dismissed.contains(&g.name) || g.kind == "error" {
            continue;
        }
        let w = by.entry(g.name.clone()).or_insert_with(|| Wish {
            name: g.name.clone(),
            count: 0,
            kinds: Vec::new(),
            tasks: Vec::new(),
            models: Vec::new(),
            details: Vec::new(),
            fix: String::new(),
            fix_text: String::new(),
            mcp: None,
            request: None,
        });
        w.count += 1;
        if !w.kinds.contains(&g.kind) {
            w.kinds.push(g.kind.clone());
        }
        if let Some(t) = g.task_id.filter(|t| !w.tasks.contains(t)) {
            w.tasks.push(t);
        }
        if !g.model.is_empty() && !w.models.contains(&g.model) {
            w.models.push(g.model.clone());
        }
        if !g.detail.is_empty() && w.details.len() < 3 && !w.details.contains(&g.detail) {
            w.details.push(g.detail.clone());
        }
    }
    let mut out: Vec<Wish> = by
        .into_values()
        .map(|mut w| {
            fill_fix(&mut w);
            w
        })
        .collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then(a.name.cmp(&b.name)));
    out
}

fn fill_fix(w: &mut Wish) {
    if let Some(what) = w.name.strip_prefix("forge_") {
        w.fix = "exists".into();
        w.fix_text = format!(
            "Models dug through Forge's own {what} files. Forge has tools for this (list_schedules, recall, …); \
             the tasks' instructions already point to them, so this is worth a look only if it keeps happening."
        );
        return;
    }
    if let Some((_, switch)) = KNOWN_TOOLS.iter().find(|(n, _)| *n == w.name) {
        w.fix = "turn_on".into();
        w.fix_text = format!(
            "{} is a Forge tool that was off for these tasks. Turn on {switch} in the profile of the role or project that needs it.",
            w.name
        );
        return;
    }
    let text = format!("{} {}", w.name, w.details.join(" ")).to_lowercase();
    if let Some((_, server, cmd)) = MCP_HINTS
        .iter()
        .find(|(keys, _, _)| keys.iter().any(|k| text.contains(k)))
    {
        w.fix = "mcp".into();
        w.fix_text = format!(
            "The {server} MCP server does this. Add it under Settings › Tools inside tasks, then turn on MCP tools for the tasks that need it."
        );
        w.mcp = Some((server.to_string(), cmd.to_string()));
        return;
    }
    w.fix = "build".into();
    w.fix_text = "No Forge tool or common MCP server does this yet. Copy the request below into Claude Code to add it to Forge.".into();
    w.request = Some(format!(
        "Add a tool named `{}` to Forge's task tools (crates/forge-core/src/tools/). Local models asked for it {} time(s){}.\n\
         What they wanted it for:\n{}\n\
         Follow AGENTS.md: the tool goes through permissions::Guard, gets a plain description for approval cards (explain.rs), \
         a test, and a line in the README.",
        w.name,
        w.count,
        if w.tasks.is_empty() {
            String::new()
        } else {
            format!(
                " (tasks {})",
                w.tasks.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(", ")
            )
        },
        if w.details.is_empty() {
            "- (no reason given)".to_string()
        } else {
            w.details.iter().map(|d| format!("- {d}")).collect::<Vec<_>>().join("\n")
        }
    ));
}

// ---- Ask Claude when it is worth it --------------------------------------

/// The note kind for a suggestion to ask Claude, and for its answer.
pub const ASK_CLAUDE_NOTE: &str = "ask-claude";
pub const ASK_CLAUDE_DONE_NOTE: &str = "ask-claude-done";
/// The note kind for Claude's advice to the local model.
pub const ADVICE_NOTE: &str = "advice";

/// A suggestion to ask Claude, with what it would cost.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AskClaude {
    /// `before` (hard for the local models), `low-score` or `stuck`.
    pub trigger: String,
    /// Why, in a sentence or two.
    pub why: String,
    pub skill: String,
    pub backend: String,
    pub model: String,
    /// Your currency, and the rough cost of one question and of handing
    /// over the whole task.
    pub currency: String,
    pub ask_cost: f64,
    pub hand_cost: f64,
    /// This month's cloud spend and its cap, in your currency.
    pub month_spent: f64,
    pub month_cap: f64,
}

/// How local models have done on a kind of work: the best one's name,
/// share of runs finished and average score, if it has had enough runs.
pub struct LocalRecord {
    pub model: String,
    pub runs: i64,
    pub finished: f64,
    pub score: Option<f64>,
}

/// The best local record for a skill, from the scorecards (cloud backends
/// left out).
pub fn best_local(store: &Store, cfg: &ForgeConfig, skill: &str) -> Result<Option<LocalRecord>> {
    let all = store.scorecards(None)?;
    let scores = crate::reputation::scores_for_skill(&all, skill);
    let local = scores
        .into_iter()
        .filter(|s| cfg.find(&s.backend).is_none_or(|b| !b.cloud))
        .filter(|s| s.runs > 0)
        .max_by(|a, b| a.value().total_cmp(&b.value()));
    Ok(local.map(|s| LocalRecord {
        model: s.model.clone(),
        runs: s.runs,
        finished: s.done as f64 / s.runs.max(1) as f64,
        score: s.average_grade(),
    }))
}

/// Why a kind of work looks hard for the local models, if it does: the
/// best of them has had at least three runs and finishes under half of
/// them, or scores under `low_score`.
pub fn hard_for_local(
    store: &Store,
    cfg: &ForgeConfig,
    skill: &str,
    low_score: f64,
) -> Result<Option<String>> {
    let Some(best) = best_local(store, cfg, skill)? else {
        return Ok(None);
    };
    if best.runs < 3 {
        return Ok(None);
    }
    if let Some(score) = best.score.filter(|s| *s < low_score) {
        return Ok(Some(format!(
            "{} scores {score:.1}/10 on average on {skill} work like this, the best of your local models",
            best.model
        )));
    }
    if best.finished < 0.5 {
        return Ok(Some(format!(
            "{} finishes {:.0}% of {skill} tasks without being handed back, the best of your local models",
            best.model,
            best.finished * 100.0
        )));
    }
    Ok(None)
}

/// Rough tokens for a text: about three characters each.
fn tokens(text: &str) -> u64 {
    (text.chars().count() / 3) as u64 + 1
}

/// A suggestion to ask Claude for this task, with costs, or `None` when
/// no cloud model can take it (none set up, it is already there, or the
/// caps are reached) or the feature is off.
pub fn suggest(
    store: &Store,
    cfg: &ForgeConfig,
    task: &Task,
    trigger: &str,
    why: &str,
) -> Result<Option<AskClaude>> {
    let s = load(store)?;
    if !s.ask_claude {
        return Ok(None);
    }
    let Ok((backend, model)) = crate::cloud::escalation(cfg, store, task) else {
        return Ok(None);
    };
    let Some(price) = cfg.cloud.price(&model) else {
        return Ok(None);
    };
    let costs = crate::costs::effective(store, &cfg.costs)?;
    let usd = |input: u64, output: u64| {
        (input as f64 * price.input_per_mtok + output as f64 * price.output_per_mtok) / 1e6
    };
    let context: u64 = store
        .list_notes(task.id)?
        .iter()
        .map(|n| tokens(&n.body))
        .sum::<u64>()
        .min(20_000);
    let ask = usd(
        2_000 + tokens(&task.title) + tokens(&task.spec) + context,
        1_000,
    );
    let skill =
        crate::reputation::skill_for(task.role.as_deref(), &task.kind, &task.title, &task.spec);
    // A whole task: what cloud runs of this kind took, else a typical one.
    let past: Vec<(u64, u64)> = store
        .list_runs(None)?
        .into_iter()
        .filter(|r| r.backend.as_deref() == Some(backend.as_str()))
        .filter_map(|r| Some((r.prompt_tokens?, r.completion_tokens?)))
        .collect();
    let (pin, pout) = if past.is_empty() {
        (60_000, 6_000)
    } else {
        let n = past.len() as u64;
        (
            past.iter().map(|p| p.0).sum::<u64>() / n,
            past.iter().map(|p| p.1).sum::<u64>() / n,
        )
    };
    let month = store.spend_since(crate::cloud::month_start(chrono::Utc::now()))?;
    Ok(Some(AskClaude {
        trigger: trigger.into(),
        why: why.into(),
        skill: skill.into(),
        backend,
        model,
        currency: costs.currency.clone(),
        ask_cost: ask * costs.per_usd,
        hand_cost: usd(pin, pout).max(ask) * costs.per_usd,
        month_spent: month * costs.per_usd,
        month_cap: cfg.cloud.monthly_usd * costs.per_usd,
    }))
}

/// Add a suggestion to the task, unless one is already open.
pub fn offer(
    store: &Store,
    cfg: &ForgeConfig,
    task: &Task,
    trigger: &str,
    why: &str,
) -> Result<bool> {
    if open_offer(store, task.id)?.is_some() {
        return Ok(false);
    }
    let Some(a) = suggest(store, cfg, task, trigger, why)? else {
        return Ok(false);
    };
    store.add_note(
        task.id,
        "forge",
        ASK_CLAUDE_NOTE,
        &serde_json::to_string(&a)?,
    )?;
    Ok(true)
}

/// The open suggestion on a task: the newest one with no answer after it.
pub fn open_offer(store: &Store, task_id: i64) -> Result<Option<AskClaude>> {
    let notes = store.list_notes(task_id)?;
    let last = notes
        .iter()
        .rposition(|n| n.kind == ASK_CLAUDE_NOTE || n.kind == ASK_CLAUDE_DONE_NOTE);
    Ok(last
        .map(|i| &notes[i])
        .filter(|n| n.kind == ASK_CLAUDE_NOTE)
        .and_then(|n| serde_json::from_str(&n.body).ok()))
}

/// Close the open suggestion with what you chose.
pub fn close_offer(store: &Store, task_id: i64, choice: &str) -> Result<()> {
    store.add_note(task_id, "forge", ASK_CLAUDE_DONE_NOTE, choice)?;
    Ok(())
}

/// Before a task starts: the suggestion to show when its kind of work is
/// hard for the local models. Nothing is saved.
pub fn before_start(store: &Store, cfg: &ForgeConfig, task: &Task) -> Result<Option<AskClaude>> {
    let s = load(store)?;
    if !s.ask_claude
        || task
            .backend
            .as_deref()
            .and_then(|b| cfg.find(b))
            .is_some_and(|b| b.cloud)
    {
        return Ok(None);
    }
    if !store.list_runs(Some(task.id))?.is_empty() {
        return Ok(None);
    }
    let skill =
        crate::reputation::skill_for(task.role.as_deref(), &task.kind, &task.title, &task.spec);
    let Some(why) = hard_for_local(store, cfg, skill, s.low_score)? else {
        return Ok(None);
    };
    suggest(store, cfg, task, "before", &why)
}

/// A task whose kind of work you said always goes to Claude: send it there
/// before its first run, within the caps. Returns the task as routed.
pub fn route_always(store: &Store, cfg: &ForgeConfig, task: &Task) -> Result<Option<Task>> {
    let s = load(store)?;
    if !s.ask_claude || s.always.is_empty() || task.backend.is_some() || task.model.is_some() {
        return Ok(None);
    }
    let skill =
        crate::reputation::skill_for(task.role.as_deref(), &task.kind, &task.title, &task.spec);
    if !s.always.iter().any(|a| a == skill) || !store.list_runs(Some(task.id))?.is_empty() {
        return Ok(None);
    }
    let Ok((backend, model)) = crate::cloud::escalation(cfg, store, task) else {
        return Ok(None);
    };
    store.route_task(task.id, &backend, &model)?;
    store.add_note(
        task.id,
        "forge",
        "message",
        &format!("You asked for {skill} work to go to {model}, so it runs there, within the cloud spend caps."),
    )?;
    store.get_task(task.id)
}

/// After the review model scored an answer: a low score on a local model
/// suggests asking Claude.
pub fn after_score(
    store: &Store,
    cfg: &ForgeConfig,
    task: &Task,
    run: &crate::store::Run,
    score: f64,
) -> Result<()> {
    let s = load(store)?;
    if !s.ask_claude || score >= s.low_score {
        return Ok(());
    }
    if run
        .backend
        .as_deref()
        .and_then(|b| cfg.find(b))
        .is_some_and(|b| b.cloud)
    {
        return Ok(());
    }
    offer(
        store,
        cfg,
        task,
        "low-score",
        &format!(
            "The review model scored {}'s answer {score:.1}/10.",
            run.model
        ),
    )?;
    Ok(())
}

/// What a cloud model is asked when a local one wants help.
pub const CONSULT_SYSTEM: &str = "You are helping a smaller local model that is working on a task for a person. \
Answer its question directly and concretely: what to do, in what order, and what to watch out for. If you need to \
assume something, say so. Keep it under 400 words; it will carry on the work itself.";

/// Ask the cloud model one question about a task. Returns the answer and
/// the token counts (the caller records the spend).
pub async fn consult(
    cfg: &ForgeConfig,
    secrets: &Secrets,
    backend: &str,
    model: &str,
    task: &Task,
    context: &str,
    question: &str,
) -> Result<(String, ChatStats)> {
    let bc = cfg
        .find(backend)
        .ok_or_else(|| anyhow!("there is no backend called '{backend}'"))?;
    let b = Backend::connect_with(bc, Some(secrets))?;
    let mut user = format!("Task: {}\n\n{}", task.title.trim(), task.spec.trim());
    if !context.trim().is_empty() {
        user.push_str("\n\nSo far:\n");
        user.push_str(&crate::tools::truncate_middle(context.trim(), 30_000));
    }
    user.push_str("\n\nQuestion from the local model:\n");
    user.push_str(question.trim());
    let messages = vec![ChatMessage::system(CONSULT_SYSTEM), ChatMessage::user(user)];
    let opts = ChatOptions {
        num_ctx: None,
        temperature: Some(0.2),
        ..Default::default()
    };
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(300),
        b.chat(model, &messages, &[], &opts, |_| {}),
    )
    .await
    .map_err(|_| anyhow!("{model} took more than 5 minutes to answer"))??;
    Ok((reply.content, reply.stats))
}

/// The tool a local model calls to ask a stronger model one question.
pub fn ask_stronger_spec(model: &str) -> crate::chat::ToolSpec {
    crate::tools::spec(
        "ask_stronger_model",
        &format!(
            "Ask {model}, a stronger cloud model, one hard question when you are stuck or unsure how to go on \
             (a design choice, a tricky bug, an approach). It costs money, so ask once, with what you tried, \
             and carry on the work yourself with its answer. The person may be asked first."
        ),
        json!({"type":"object","properties":{
            "question":{"type":"string","description":"The question, with what you tried and what happened."}},
            "required":["question"]}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ToolCall;

    fn call(name: &str, args: Value) -> ToolCall {
        ToolCall {
            id: format!("c-{name}"),
            name: name.into(),
            arguments: args,
        }
    }

    #[test]
    fn evidence_counts_only_when_tools_back_it() {
        let mut a = ChatMessage::assistant(
            String::new(),
            vec![call(
                "run_command",
                json!({"command": "cargo test costs::export"}),
            )],
        );
        a.content.clear();
        let mut r = ChatMessage::user("test result: ok. 3 passed; 0 failed");
        r.role = "tool".into();
        r.tool_call_id = Some("c-run_command".into());
        let checklist = json!([
            {"text": "Export downloads a csv", "state": "done", "evidence": "ran cargo test costs::export: 3 passed"},
            {"text": "Dates in NZ format", "state": "done", "evidence": "dates look right to me"},
            {"text": "Docs updated", "state": "todo"}
        ]);
        let p = proof(&checklist, &[a, r]);
        assert!(p.lines[0].backed);
        assert!(!p.lines[1].backed);
        assert_eq!(p.shown(), 1);
        assert_eq!(p.not_checked().len(), 2);
        assert_eq!(p.summary(), "1 of 3 shown");
        assert_eq!(open_lines(&checklist), vec!["Docs updated".to_string()]);
    }

    #[test]
    fn guesses_the_usual_check() {
        let dir = std::env::temp_dir().join(format!("forge-guess-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(guess_check(&dir), None);
        std::fs::write(
            dir.join("package.json"),
            r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#,
        )
        .unwrap();
        assert_eq!(guess_check(&dir), None);
        std::fs::write(dir.join("package.json"), r#"{"scripts":{"test":"vitest"}}"#).unwrap();
        assert_eq!(guess_check(&dir).as_deref(), Some("npm test"));
        std::fs::write(dir.join("Cargo.toml"), "[package]").unwrap();
        assert_eq!(guess_check(&dir).as_deref(), Some("cargo test"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn last_try_folds_repeats_and_marks_errors() {
        let a = ChatMessage::assistant(
            String::new(),
            vec![call("read_file", json!({"path": "src/main.rs"}))],
        );
        let mut r = ChatMessage::user("Error: no such file");
        r.role = "tool".into();
        r.tool_call_id = Some("c-read_file".into());
        let b = ChatMessage::assistant(
            String::new(),
            vec![call("read_file", json!({"path": "src/main.rs"}))],
        );
        let text = last_try(
            "qwen3:14b",
            "the check `cargo test` failed",
            &[a, r, b],
            Some(&json!([{"text":"tests pass","state":"todo"}])),
        );
        assert!(text.contains("read_file src/main.rs (error)"), "{text}");
        assert!(text.contains("Not done then: tests pass"));
        assert!(text.contains("different approach"));
    }

    #[test]
    fn wishes_get_the_cheapest_fix() {
        let gap = |name: &str, kind: &str, detail: &str| crate::store::ToolGap {
            id: 0,
            at: chrono::Utc::now(),
            task_id: Some(7),
            run_id: None,
            model: "qwen3".into(),
            kind: kind.into(),
            name: name.into(),
            detail: detail.into(),
        };
        let w = wishes(
            &[
                gap("web_search", "unknown", ""),
                gap("query_costs", "request", "query the sqlite costs table"),
                gap("query_costs", "request", "same"),
                gap("take_photo", "request", "photo of the desk"),
                gap(
                    "forge_schedules",
                    "workaround",
                    "read D:/Forge/data/forge.db",
                ),
            ],
            &["take_photo".to_string()],
        );
        assert_eq!(w[0].name, "query_costs");
        assert_eq!(w[0].count, 2);
        assert_eq!(w[0].fix, "mcp");
        assert_eq!(
            w.iter().find(|x| x.name == "web_search").unwrap().fix,
            "turn_on"
        );
        assert_eq!(
            w.iter().find(|x| x.name == "forge_schedules").unwrap().fix,
            "exists"
        );
        assert!(w.iter().all(|x| x.name != "take_photo"));
        assert_eq!(tool_key("Query Costs!"), "query_costs");
    }

    #[test]
    fn workarounds_are_spotted() {
        let dir = Path::new("D:\\Forge\\data");
        assert_eq!(
            workaround(
                &json!({"command": "type D:\\Forge\\data\\schedules.json"}),
                dir
            ),
            Some("schedules")
        );
        assert_eq!(workaround(&json!({"path": "src/lib.rs"}), dir), None);
        assert_eq!(
            workaround(&json!({"command": "sqlite3 forge.db .tables"}), dir),
            Some("data")
        );
    }
}
