//! Lean tools: show a model only the tools a step needs.
//!
//! Small models pick the wrong tool more often the more they are shown,
//! and every tool's definition takes room in the context window on every
//! turn. So a step sees the tools that do the work (files, commands, git,
//! asking you, handing back), plus the ones its task, role or profile
//! calls for. The rest stay one call away: `more_tools` lists them and
//! turns them on, and calling a hidden tool by name simply turns it on.
//! Nothing is taken away; it is only out of sight until it is needed.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::chat::ToolSpec;
use crate::store::{Note, Store, Task};

const KEY: &str = "lean_tools";
pub const MORE_TOOLS: &str = "more_tools";
/// Model turns during which split_task and make_epic stay offered.
pub const SPLIT_TURNS: usize = 3;

/// Lean tools settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub on: bool,
    /// Your say per tool: Always offer it from the start, or Never offer
    /// it. A tool not named here is Auto (the step's words decide).
    pub offer: BTreeMap<String, Offer>,
    /// Tools always offered in one place: `project:<name>` or
    /// `schedule:<id>`, e.g. web_search for a morning news schedule.
    pub pins: BTreeMap<String, Vec<String>>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            on: true,
            offer: BTreeMap::new(),
            pins: BTreeMap::new(),
        }
    }
}

/// Whether a tool is offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Offer {
    Auto,
    Always,
    Never,
}

/// Tools a task can't do without: Never doesn't apply to them.
pub const ALWAYS_THERE: &[&str] = &[
    "ask_human",
    "hand_back",
    "update_checklist",
    "report_outcome",
    "more_tools",
];

/// The places a task's tool pins come from: its project, and the schedule
/// that started it.
pub fn places(store: &Store, task: &Task) -> Vec<String> {
    let mut out = vec![format!("project:{}", task.project)];
    if let Ok(Some((s, _))) = store.schedule_run_for_task(task.id) {
        out.push(format!("schedule:{}", s.id));
    }
    out
}

impl Settings {
    /// Take out the tools set to Never (unless pinned in one of `places`).
    pub fn remove_never(&self, all: &mut Vec<ToolSpec>, places: &[String]) {
        let pinned = self.pinned(places);
        all.retain(|s| {
            self.offer.get(&s.name) != Some(&Offer::Never)
                || pinned.contains(&s.name)
                || ALWAYS_THERE.contains(&s.name.as_str())
        });
    }

    /// The tools pinned to any of `places`.
    pub fn pinned(&self, places: &[String]) -> BTreeSet<String> {
        places
            .iter()
            .filter_map(|p| self.pins.get(p))
            .flatten()
            .cloned()
            .collect()
    }

    /// Add Always tools and pinned ones to a starting set, with why.
    pub fn add_chosen(
        &self,
        why: &mut BTreeMap<String, String>,
        all: &[ToolSpec],
        places: &[String],
    ) {
        let exists = |n: &str| all.iter().any(|s| s.name == n);
        for (name, o) in &self.offer {
            if *o == Offer::Always && exists(name) {
                why.insert(name.clone(), "you set it to Always offer".into());
            }
        }
        for place in places {
            for name in self.pins.get(place).into_iter().flatten() {
                if exists(name) {
                    let (kind, what) = place.split_once(':').unwrap_or(("", place));
                    why.insert(
                        name.clone(),
                        match kind {
                            "schedule" => format!("pinned to schedule #{what}"),
                            _ => format!("pinned to project {what}"),
                        },
                    );
                }
            }
        }
    }
}

pub fn load(store: &Store) -> Result<Settings> {
    Ok(store
        .get_setting(KEY)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save(store: &Store, s: &Settings) -> Result<()> {
    store.set_setting(KEY, &serde_json::to_value(s)?)
}

/// Tools that do the work: always shown when the profile allows them.
const CORE: &[&str] = &[
    "list_dir",
    "read_file",
    "search_files",
    "write_file",
    "replace_in_file",
    "run_command",
    // Your saved commands: set up on purpose, so always to hand.
    "run_saved",
    "git",
    "run_python",
    // A helper with a fresh window: keeps look-ups out of the step's own.
    "look_into",
    "run_check",
    "ask_human",
    "hand_back",
    "update_checklist",
    "report_outcome",
    // Things you set up on purpose for this task.
    "search_docs",
    "read_doc",
    "read_connection",
];

/// Groups of tools shown when the step's words call for them.
const GROUPS: &[(&[&str], &[&str])] = &[
    (
        &["current_time", "calculate", "date_math"],
        &[
            "time", "date", "day", "week", "month", "year", "today", "tomorrow", "hour",
            "calculat", "sum", "total", "percent", "%", "how much", "how many", "cost", "price",
            "convert", "average",
        ],
    ),
    (
        &["system_info"],
        &[
            "this pc",
            "my pc",
            "computer",
            "gpu",
            "ram",
            "disk",
            "cpu",
            "windows version",
        ],
    ),
    (
        &["pc_check", "explain_code"],
        &[
            "troubleshoot",
            "not working",
            "doesn't work",
            "won't work",
            "stopped working",
            "no sound",
            "printer",
            "wifi",
            "wi-fi",
            "internet",
            "bluetooth",
            "microphone",
            "webcam",
            "driver",
            "device manager",
            "blue screen",
            "crash",
            "windows update",
            "error code",
            "0x",
            "code 43",
            "disk full",
            "slow pc",
            "pc is slow",
            "usb",
        ],
    ),
    (
        &["forge_activity"],
        &[
            "this week",
            "last week",
            "what i asked",
            "my tasks",
            "power",
            "electricity",
            "cost",
            "spend",
            "wrap-up",
            "wrap up",
            "recap",
        ],
    ),
    (
        &["list_schedules", "create_schedule", "update_schedule"],
        &[
            "schedule",
            "every day",
            "every morning",
            "every week",
            "each day",
            "each morning",
            "daily",
            "weekly",
            "monthly",
            "hourly",
            "remind",
            "cron",
            "timetable",
            "recurring",
            "check back",
            "keep checking",
            "watch for",
        ],
    ),
    // Waiting on something outside Forge, not just any "until" or "every
    // day" (those brought it to debates and wrap-ups that waited on nothing).
    (
        &["check_back_later"],
        &[
            "check back",
            "keep checking",
            "wait for",
            "waiting for",
            "waiting on",
            "once it finishes",
            "when it finishes",
            "when it's done",
            "ci run",
            "pipeline",
            "the build",
            "download finishes",
            "come back later",
            "try again later",
            "later today",
            "deploy",
        ],
    ),
    (
        &["remind_me"],
        &[
            "remind",
            "don't let me forget",
            "dont let me forget",
            "bring it up",
        ],
    ),
    (
        &["recall", "remember"],
        &[
            "remember",
            "recall",
            "forget",
            "preference",
            "prefer",
            "last time",
            "as before",
            "as usual",
            "my setup",
            "about me",
        ],
    ),
    (
        &["web_search", "web_fetch", "get_repo"],
        &[
            "repo",
            "github",
            "gitlab",
            "search",
            "web",
            "online",
            "internet",
            "latest",
            "news",
            "look up",
            "lookup",
            "http",
            "www.",
            ".com",
            "website",
            "url",
            "link",
            "documentation",
            "release",
            "price",
            "compare",
            "research",
            "find out",
            "source",
        ],
    ),
    (
        &["screenshot_page", "use_browser", "use_specialist"],
        &[
            "html",
            "web page",
            "webpage",
            "mockup",
            "mock-up",
            "website",
            "browser",
            "form",
            "screenshot",
            "layout",
            "css",
            "click",
            "ui",
        ],
    ),
    (
        &["generate_image"],
        &[
            "image",
            "picture",
            "icon",
            "illustration",
            "logo",
            "artwork",
            "concept art",
            "draw",
        ],
    ),
    // A picture to look at: a file or a screenshot, not a question that
    // happens to say "picture" (those brought it to research debates).
    (
        &["look_at"],
        &[
            ".png",
            ".jpg",
            ".jpeg",
            ".webp",
            ".gif",
            "screenshot",
            "this photo",
            "the photo",
            "scan",
        ],
    ),
    (
        &["read_document"],
        &[
            "pdf",
            "docx",
            "word document",
            "excel",
            "xlsx",
            "pptx",
            "powerpoint",
            "scan",
            "audio",
            "video",
            "recording",
            "transcri",
            "email",
            ".eml",
            ".msg",
            "zip",
            "epub",
            "rtf",
            "odt",
            "csv",
        ],
    ),
    (
        &["http_request"],
        &[
            "webhook",
            "post to",
            "api",
            "send a request",
            "http request",
        ],
    ),
    (
        &["delegate"],
        &["aider", "opencode", "delegate", "hand off"],
    ),
    (
        &["run_script"],
        &[
            "every file",
            "all files",
            "all the files",
            "many files",
            "each file",
            "bulk",
            "batch",
        ],
    ),
    (
        &["hand_to_you"],
        &[
            "sign in",
            "log in",
            "login",
            "password",
            "admin",
            "sudo",
            "install driver",
            "2fa",
            "auth",
        ],
    ),
    (
        &["ask_for_space"],
        &["save it somewhere", "keep the files", "folder for"],
    ),
];

/// Tools a role or profile always needs.
fn for_role(role: &str) -> &'static [&'static str] {
    match role {
        "researcher" => &["web_search", "web_fetch", "get_repo", "read_document"],
        "designer" => &[
            "screenshot_page",
            "use_browser",
            "generate_image",
            "look_at",
        ],
        "tester" => &["screenshot_page", "use_browser"],
        _ => &[],
    }
}

fn for_profile(profile: &str) -> &'static [&'static str] {
    match profile {
        "research" => &["web_search", "web_fetch", "get_repo", "read_document"],
        "designer" => &[
            "screenshot_page",
            "use_browser",
            "generate_image",
            "look_at",
        ],
        // A chat task has no files to work on: the everyday tools are its tools.
        "chat" => &[
            "current_time",
            "calculate",
            "date_math",
            "system_info",
            "pc_check",
            "explain_code",
            "recall",
            "remember",
        ],
        _ => &[],
    }
}

/// The words a step is judged by: its title, ask and your notes.
fn words(task: &Task, notes: &[Note]) -> String {
    let mut w = format!("{} {}", task.title, task.spec);
    for n in notes {
        if n.author == "you" || n.kind == "attachment" {
            w.push(' ');
            w.push_str(&n.body);
        }
    }
    w.to_lowercase()
}

fn mentions(text: &str, word: &str) -> bool {
    // Short words must stand alone ("ui" in "build" is not a UI).
    if word.len() <= 3 && word.chars().all(|c| c.is_ascii_alphabetic()) {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == word)
    } else {
        text.contains(word)
    }
}

/// The tools a step starts with: the core, plus what its words, role and
/// profile call for, plus split_task and make_epic for the first turns.
/// Tools not offered at all (by the profile) are never added.
pub fn starting_set(
    task: &Task,
    notes: &[Note],
    all: &[ToolSpec],
    own: &[String],
) -> BTreeSet<String> {
    starting_why(task, notes, all, own).into_keys().collect()
}

/// `starting_set` with why each tool is there, in plain words: "always
/// there", "the words 'news'", "role researcher", "an attached file".
pub fn starting_why(
    task: &Task,
    notes: &[Note],
    all: &[ToolSpec],
    own: &[String],
) -> BTreeMap<String, String> {
    let text = words(task, notes);
    let mut why: BTreeMap<String, String> = BTreeMap::new();
    let mut add = |names: &[&str], reason: &str| {
        for n in names {
            why.entry((*n).to_string())
                .or_insert_with(|| reason.to_string());
        }
    };
    add(CORE, "always there");
    for (tools, triggers) in GROUPS {
        if let Some(t) = triggers.iter().find(|t| mentions(&text, t)) {
            add(tools, &format!("the word '{t}' in the task"));
        }
    }
    if let Some(r) = task.role.as_deref() {
        add(for_role(r), &format!("role {r}"));
    }
    if let Some(p) = task.profile.as_deref() {
        add(for_profile(p), &format!("profile {p}"));
    }
    // An attached file or page needs its reader.
    if notes.iter().any(|n| n.kind == "attachment") {
        add(
            &["read_document", "look_at", "web_fetch"],
            "an attached file",
        );
    }
    add(&["split_task", "make_epic"], "first turns of a step");
    // Your own MCP tools are there because you added them.
    for t in own {
        why.entry(t.clone())
            .or_insert_with(|| "your own MCP tool".into());
    }
    why.retain(|n, _| all.iter().any(|s| &s.name == n));
    why
}

/// The `more_tools` tool, naming what is hidden so the model knows it is
/// there without paying for every definition.
pub fn more_tools_spec(hidden: &[&ToolSpec]) -> ToolSpec {
    let names: Vec<&str> = hidden.iter().map(|s| s.name.as_str()).collect();
    crate::tools::spec(
        MORE_TOOLS,
        &format!(
            "More tools are available than are shown. Call this with no arguments to see what each \
             does, or with `enable` to turn some on for the rest of this task. Calling one by its name \
             also turns it on. Hidden now: {}.",
            names.join(", ")
        ),
        json!({"type":"object","properties":{
            "enable":{"type":"array","items":{"type":"string"},"description":"Names of the tools to turn on."}}}),
    )
}

/// What the step is shown: the tools in `on`, then `more_tools` when any
/// are hidden.
pub fn shown(all: &[ToolSpec], on: &BTreeSet<String>) -> Vec<ToolSpec> {
    let mut out: Vec<ToolSpec> = all
        .iter()
        .filter(|s| on.contains(&s.name))
        .cloned()
        .collect();
    let hidden: Vec<&ToolSpec> = all.iter().filter(|s| !on.contains(&s.name)).collect();
    if !hidden.is_empty() {
        out.push(more_tools_spec(&hidden));
    }
    out
}

/// Answer a `more_tools` call: turn on what it asks for (that exists) and
/// say what each does; with nothing asked, list what is hidden. Returns
/// the reply and the names turned on.
pub fn answer(
    all: &[ToolSpec],
    on: &mut BTreeSet<String>,
    args: &serde_json::Value,
) -> (String, Vec<String>) {
    let asked: Vec<String> = args
        .get("enable")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str())
                .map(|s| s.trim().to_string())
                .collect()
        })
        .unwrap_or_default();
    let line = |s: &ToolSpec| {
        let first = s.description.split(". ").next().unwrap_or(&s.description);
        format!("- {}: {}", s.name, first.trim_end_matches('.'))
    };
    if asked.is_empty() {
        let hidden: Vec<String> = all
            .iter()
            .filter(|s| !on.contains(&s.name))
            .map(line)
            .collect();
        if hidden.is_empty() {
            return ("Every tool is already on.".into(), Vec::new());
        }
        return (
            format!(
                "Tools you can turn on (call more_tools with enable, or just call one by name):\n{}",
                hidden.join("\n")
            ),
            Vec::new(),
        );
    }
    let mut turned = Vec::new();
    let mut unknown = Vec::new();
    let mut lines = Vec::new();
    for name in &asked {
        match all.iter().find(|s| &s.name == name) {
            Some(s) => {
                if on.insert(name.clone()) {
                    turned.push(name.clone());
                }
                lines.push(line(s));
            }
            None => unknown.push(name.clone()),
        }
    }
    let mut text = if lines.is_empty() {
        String::new()
    } else {
        format!("On now:\n{}", lines.join("\n"))
    };
    if !unknown.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&format!(
            "There is no tool called {} in this task. Call more_tools with no arguments to see what there is.",
            unknown.join(", ")
        ));
    }
    (text, turned)
}

/// Rough tokens the tool definitions take on every turn.
pub fn spec_tokens(specs: &[ToolSpec]) -> u64 {
    specs
        .iter()
        .map(|s| {
            (s.name.len() + s.description.len() + s.parameters.to_string().len()) as u64 / 3 + 10
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::TaskStatus;

    fn task(title: &str, spec: &str, profile: Option<&str>) -> Task {
        let now = chrono::Utc::now();
        Task {
            id: 1,
            project: "p".into(),
            title: title.into(),
            spec: spec.into(),
            kind: "general".into(),
            model: None,
            backend: None,
            profile: profile.map(String::from),
            reviewer: None,
            handbacks: 0,
            workspace: None,
            branch: None,
            resume_run: None,
            role: None,
            after_task: None,
            batch: None,
            epic_id: None,
            covers: vec![],
            sandbox: None,
            not_before: None,
            away: false,
            parent_id: None,
            bump: false,
            wait_for: vec![],
            milestone: None,
            retries: 0,
            minds: 0,
            status: TaskStatus::Ready,
            created_at: now,
            updated_at: now,
        }
    }

    fn all() -> Vec<ToolSpec> {
        let names = [
            "list_dir",
            "read_file",
            "search_files",
            "write_file",
            "replace_in_file",
            "run_command",
            "git",
            "web_search",
            "web_fetch",
            "screenshot_page",
            "use_browser",
            "current_time",
            "calculate",
            "date_math",
            "system_info",
            "list_schedules",
            "create_schedule",
            "update_schedule",
            "check_back_later",
            "look_at",
            "read_document",
            "ask_human",
            "ask_for_space",
            "update_checklist",
            "request_tool",
            "ask_stronger_model",
            "queue_task",
            "split_task",
            "make_epic",
            "hand_back",
            "my_mcp_tool",
        ];
        names
            .iter()
            .map(|n| {
                crate::tools::spec(
                    n,
                    &format!("Does {n}. More words."),
                    json!({"type":"object","properties":{}}),
                )
            })
            .collect()
    }

    fn own() -> Vec<String> {
        vec!["my_mcp_tool".into()]
    }

    #[test]
    fn a_coding_step_sees_the_core_and_its_own_tools() {
        let t = task("Fix the bug in stats.py", "mean() is wrong", Some("coder"));
        let on = starting_set(&t, &[], &all(), &own());
        for n in [
            "read_file",
            "write_file",
            "run_command",
            "git",
            "ask_human",
            "hand_back",
            "split_task",
            "my_mcp_tool",
        ] {
            assert!(on.contains(n), "{n}");
        }
        for n in [
            "create_schedule",
            "web_search",
            "current_time",
            "queue_task",
            "ask_stronger_model",
            "use_browser",
        ] {
            assert!(!on.contains(n), "{n}");
        }
        let shown = shown(&all(), &on);
        assert!(shown.len() < 16, "{}", shown.len());
        let more = shown.last().unwrap();
        assert_eq!(more.name, MORE_TOOLS);
        assert!(more.description.contains("create_schedule"));
    }

    #[test]
    fn words_bring_their_tools() {
        let t = task(
            "Check the news every morning",
            "Search for local AI news daily",
            None,
        );
        let on = starting_set(&t, &[], &all(), &own());
        assert!(on.contains("create_schedule"));
        assert!(on.contains("web_search"));
        // "ui" is a word of its own, not part of "build".
        let t = task("Build the parser", "", None);
        assert!(!starting_set(&t, &[], &all(), &own()).contains("use_browser"));
        let t = task("What day is it in Tokyo?", "", Some("chat"));
        assert!(starting_set(&t, &[], &all(), &own()).contains("current_time"));
    }

    #[test]
    fn waiting_and_pictures_need_their_own_words() {
        // A debate that says "until" or "picture" waits on nothing and has
        // nothing to look at.
        let t = task(
            "[pair A1] What is the best country?",
            "Argue until you agree. Paint a picture of daily life.",
            None,
        );
        let on = starting_set(&t, &[], &all(), &own());
        assert!(!on.contains("check_back_later"));
        assert!(!on.contains("look_at"));
        let t = task(
            "Merge when the CI run passes",
            "wait for the pipeline",
            None,
        );
        assert!(starting_set(&t, &[], &all(), &own()).contains("check_back_later"));
        let t = task("What does this screenshot show?", "see shot.png", None);
        let why = starting_why(&t, &[], &all(), &own());
        assert!(why["look_at"].starts_with("the word"), "{why:?}");
        assert_eq!(why["read_file"], "always there");
    }

    #[test]
    fn your_say_per_tool_and_pins() {
        let mut s = Settings::default();
        s.offer.insert("git".into(), Offer::Never);
        s.offer.insert("hand_back".into(), Offer::Never);
        s.offer.insert("calculate".into(), Offer::Always);
        s.pins.insert(
            "schedule:7".into(),
            vec!["web_search".into(), "web_fetch".into()],
        );
        let places = vec!["project:Home".to_string(), "schedule:7".to_string()];
        let mut a = all();
        s.remove_never(&mut a, &places);
        assert!(!a.iter().any(|t| t.name == "git"));
        // Never doesn't take away what every task needs.
        assert!(a.iter().any(|t| t.name == "hand_back"));
        let t = task("Morning brief", "", None);
        let mut why = starting_why(&t, &[], &a, &own());
        s.add_chosen(&mut why, &a, &places);
        assert_eq!(why["web_search"], "pinned to schedule #7");
        assert_eq!(why["calculate"], "you set it to Always offer");
        // A pin keeps a Never tool for that place.
        s.pins.insert("project:Home".into(), vec!["git".into()]);
        let mut a = all();
        s.remove_never(&mut a, &places);
        assert!(a.iter().any(|t| t.name == "git"));
        // Old settings without the new keys still load.
        let old: Settings = serde_json::from_value(json!({"on": false})).unwrap();
        assert!(!old.on && old.offer.is_empty());
    }

    #[test]
    fn more_tools_lists_and_turns_on() {
        let a = all();
        let mut on: BTreeSet<String> = ["read_file".to_string()].into_iter().collect();
        let (list, turned) = answer(&a, &mut on, &json!({}));
        assert!(turned.is_empty());
        assert!(list.contains("- web_search: Does web_search"));
        let (text, turned) = answer(&a, &mut on, &json!({"enable": ["web_search", "nope"]}));
        assert_eq!(turned, vec!["web_search"]);
        assert!(on.contains("web_search"));
        assert!(text.contains("no tool called nope"));
    }
}
