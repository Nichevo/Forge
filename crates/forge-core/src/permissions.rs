//! The permission harness.
//!
//! Every tool call is checked here before it runs, in code, never by asking
//! the model to behave. A task gets a *profile*: Off, Ask or Allow for each
//! capability, plus the folders, sites, commands and secrets it may use.
//!
//! Rules that hold whatever the profile says:
//! - Paths must stay inside the task's workspace (or the profile's extra
//!   read-only folders).
//! - Destructive commands always ask.
//! - Once a task has read anything from the web, outward actions and
//!   network commands always ask, because web text can carry instructions.
//! - A profile that mixes private data, web content and a way to send data
//!   out is refused unless it says `accept_risky_mix = true`.

use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{bail, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    Off,
    Ask,
    Allow,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Ask => "ask",
            Self::Allow => "allow",
        }
    }
}

/// How much a task may do with git.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GitFreedom {
    /// Read the history and suggest changes; no commits.
    Advise,
    /// Commit on the task's own branch.
    Branch,
    /// Forge may merge the branch once the project's checks pass.
    MergeOnGreen,
    /// Also push. Force-pushes and hard resets still ask.
    Full,
}

impl GitFreedom {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Advise => "advise",
            Self::Branch => "branch",
            Self::MergeOnGreen => "merge-on-green",
            Self::Full => "full",
        }
    }
}

/// A named set of permissions. Built-in profiles are listed by
/// [`builtin_profiles`]; more can be added under `[[profiles]]` in
/// `forge.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Read files in the workspace and in `folders`.
    #[serde(default = "off")]
    pub read_files: Mode,
    /// Create and change files, only inside the task's workspace.
    #[serde(default = "off")]
    pub write_files: Mode,
    /// Run commands in the workspace.
    #[serde(default = "off")]
    pub shell: Mode,
    #[serde(default = "off")]
    pub git: Mode,
    #[serde(default = "advise")]
    pub git_freedom: GitFreedom,
    #[serde(default = "off")]
    pub web_search: Mode,
    /// Open web pages and download them as text.
    #[serde(default = "off")]
    pub web_fetch: Mode,
    /// Act on the web: post forms, call APIs, send messages.
    #[serde(default = "off")]
    pub act: Mode,
    /// Escalate to a cloud model.
    #[serde(default = "off")]
    pub cloud: Mode,
    #[serde(default = "off")]
    pub mcp: Mode,
    #[serde(default = "off")]
    pub image: Mode,
    /// Recall and add facts in Forge's memory. With `ask`, new facts wait
    /// for your approval.
    #[serde(default = "off")]
    pub memory: Mode,
    /// Run Python in a locked-down container (no network, only the task's
    /// folder).
    #[serde(default = "off")]
    pub python: Mode,
    /// Extra folders the task may read (never write).
    #[serde(default)]
    pub folders: Vec<String>,
    /// Sites (host names) where `act` may run without asking.
    #[serde(default)]
    pub sites: Vec<String>,
    /// Command prefixes that run without asking when `shell = "ask"`.
    #[serde(default)]
    pub commands: Vec<String>,
    /// Secret names this profile's tasks may use.
    #[serde(default)]
    pub secrets: Vec<String>,
    /// Set to true to accept a profile that combines private data, web
    /// content and a way to send data out.
    #[serde(default)]
    pub accept_risky_mix: bool,
    /// If set, files may only be written inside these workspace folders,
    /// e.g. `["design"]` for a Designer.
    #[serde(default)]
    pub write_only: Vec<String>,
}

fn off() -> Mode {
    Mode::Off
}

fn advise() -> GitFreedom {
    GitFreedom::Advise
}

impl Profile {
    /// A profile with everything off.
    pub fn closed(name: &str, description: &str) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            read_files: Mode::Off,
            write_files: Mode::Off,
            shell: Mode::Off,
            git: Mode::Off,
            git_freedom: GitFreedom::Advise,
            web_search: Mode::Off,
            web_fetch: Mode::Off,
            act: Mode::Off,
            cloud: Mode::Off,
            mcp: Mode::Off,
            image: Mode::Off,
            memory: Mode::Off,
            python: Mode::Off,
            folders: Vec::new(),
            sites: Vec::new(),
            commands: Vec::new(),
            secrets: Vec::new(),
            accept_risky_mix: false,
            write_only: Vec::new(),
        }
    }

    /// True if any workspace tool may be used, so the task needs a workspace.
    /// Memory does not count: it needs no workspace, and chat has it.
    pub fn any_tools(&self) -> bool {
        [
            self.read_files,
            self.write_files,
            self.shell,
            self.git,
            self.web_search,
            self.web_fetch,
            self.act,
            self.image,
        ]
        .iter()
        .any(|m| *m != Mode::Off)
    }

    /// Each capability with its mode, for display.
    pub fn modes(&self) -> Vec<(&'static str, Mode)> {
        vec![
            ("read files", self.read_files),
            ("write files", self.write_files),
            ("shell", self.shell),
            ("git", self.git),
            ("web search", self.web_search),
            ("web fetch", self.web_fetch),
            ("act on the web", self.act),
            ("cloud", self.cloud),
            ("mcp", self.mcp),
            ("image", self.image),
            ("memory", self.memory),
            ("python", self.python),
        ]
    }
}

const SAFE_DEV_COMMANDS: &[&str] = &[
    "cargo build",
    "cargo check",
    "cargo test",
    "cargo fmt",
    "cargo clippy",
    "npm test",
    "npm run build",
    "npm run lint",
    "pytest",
    "python -m pytest",
    "dotnet build",
    "dotnet test",
    "go build",
    "go test",
    "git status",
    "git diff",
    "git log",
];

/// The profiles every Forge install has.
pub fn builtin_profiles() -> Vec<Profile> {
    let mut chat = Profile::closed(
        "chat",
        "No file, web or shell tools: the model answers from the task text, with the everyday tools, sandboxed Python and memory.",
    );
    // "Remember that …" from Home just works.
    chat.memory = Mode::Allow;

    let mut read_only = Profile::closed(
        "read-only",
        "Read the workspace and its git history; change nothing.",
    );
    read_only.read_files = Mode::Allow;
    read_only.git = Mode::Allow;
    read_only.memory = Mode::Ask;

    let mut research = Profile::closed(
        "research",
        "Search and read the web, read the workspace, write notes in the workspace.",
    );
    research.read_files = Mode::Allow;
    research.write_files = Mode::Allow;
    research.web_search = Mode::Allow;
    research.web_fetch = Mode::Allow;
    research.secrets = vec!["brave".into()];
    research.memory = Mode::Allow;

    let mut coder = Profile::closed(
        "coder",
        "Edit code in the task's own branch; common build and test commands run, others ask.",
    );
    coder.read_files = Mode::Allow;
    coder.write_files = Mode::Allow;
    coder.shell = Mode::Ask;
    coder.commands = SAFE_DEV_COMMANDS.iter().map(|s| s.to_string()).collect();
    coder.git = Mode::Allow;
    coder.git_freedom = GitFreedom::Branch;
    coder.web_search = Mode::Ask;
    coder.web_fetch = Mode::Ask;
    coder.secrets = vec!["brave".into()];
    coder.memory = Mode::Allow;

    let mut builder = coder.clone();
    builder.name = "builder".into();
    builder.description =
        "Like coder, but commands run without asking and Forge merges when checks pass.".into();
    builder.shell = Mode::Allow;
    builder.git_freedom = GitFreedom::MergeOnGreen;
    builder.web_search = Mode::Allow;
    builder.web_fetch = Mode::Allow;

    let mut designer = Profile::closed(
        "designer",
        "Read the workspace and the web; write mockups and diagrams in design/ only; make images.",
    );
    designer.read_files = Mode::Allow;
    designer.write_files = Mode::Allow;
    designer.write_only = vec!["design".into()];
    designer.web_search = Mode::Allow;
    designer.web_fetch = Mode::Allow;
    designer.image = Mode::Allow;
    designer.secrets = vec!["brave".into()];
    designer.memory = Mode::Allow;

    let mut tester = Profile::closed(
        "tester",
        "Read the code, run the tests, write tests in tests/ only.",
    );
    tester.read_files = Mode::Allow;
    tester.write_files = Mode::Allow;
    tester.write_only = vec!["tests".into()];
    tester.shell = Mode::Ask;
    tester.commands = SAFE_DEV_COMMANDS.iter().map(|s| s.to_string()).collect();
    tester.git = Mode::Allow;
    tester.git_freedom = GitFreedom::Branch;
    tester.memory = Mode::Allow;

    let mut writer = Profile::closed(
        "writer",
        "Read the workspace; write documents in docs/ only.",
    );
    writer.read_files = Mode::Allow;
    writer.write_files = Mode::Allow;
    writer.write_only = vec!["docs".into()];
    writer.memory = Mode::Allow;

    // Python runs sandboxed in a container, so every built-in profile has it.
    let mut all = vec![
        chat, read_only, research, coder, builder, designer, tester, writer,
    ];
    for p in &mut all {
        p.python = Mode::Allow;
    }
    all
}

/// Something a tool wants to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    ListDir(PathBuf),
    ReadFile(PathBuf),
    WriteFile(PathBuf),
    Run(String),
    /// A command run inside the task's container, not on the PC.
    Contained(String),
    Git(Vec<String>),
    WebSearch(String),
    WebFetch(String),
    /// An outward action on the web: method and URL.
    Act {
        method: String,
        url: String,
    },
    UseSecret(String),
    /// Look something up in memory.
    Recall(String),
    /// Add a fact to memory.
    Remember(String),
    /// Make pictures with the image backend.
    GenerateImage(String),
    /// Run Python in the task's container; the first line of the code.
    Python(String),
    /// Add a repeating schedule: when, in words, and what it asks.
    Schedule {
        when: String,
        ask: String,
    },
    /// Read Forge's list of schedules.
    ListSchedules,
    /// Change an existing schedule: its name and the change in words.
    ChangeSchedule {
        name: String,
        change: String,
    },
    /// Read a connection, or (with `change`) change something through it.
    Connection {
        name: String,
        title: String,
        /// What it changes, in plain words; `None` for a read.
        change: Option<String>,
    },
    /// Call a tool on one of your MCP servers.
    Mcp {
        server: String,
        tool: String,
        /// Listed as read-only in its server's settings.
        read_only: bool,
        /// A short view of the arguments, for the approval card.
        args: String,
    },
    /// Ask a cloud model one question (ask_stronger_model). It costs money.
    AskCloud {
        model: String,
        question: String,
    },
}

/// `[screen]`: a local model reads each action that needs your OK and says
/// whether it looks like what the task needs. Its view is shown on the
/// approval card; it never approves or refuses anything itself.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ScreenConfig {
    /// The model, e.g. "qwen3:8b". Empty turns it off.
    pub model: Option<String>,
    /// The backend it runs on; the default one if unset.
    pub backend: Option<String>,
}

impl Action {
    /// One line for an approval card or the activity feed.
    pub fn describe(&self) -> String {
        match self {
            Self::ListDir(p) => format!("list folder {}", p.display()),
            Self::ReadFile(p) => format!("read {}", p.display()),
            Self::WriteFile(p) => format!("write {}", p.display()),
            Self::Run(c) => format!("run `{c}`"),
            Self::Contained(c) => format!("run `{c}` in the task's container"),
            Self::Git(a) => format!("git {}", a.join(" ")),
            Self::WebSearch(q) => format!("search the web for \"{q}\""),
            Self::WebFetch(u) => format!("open {u}"),
            Self::Act { method, url } => format!("{method} {url}"),
            Self::UseSecret(n) => format!("use secret '{n}'"),
            Self::GenerateImage(p) => format!(
                "make an image of \"{}\"",
                crate::tools::truncate_middle(p, 80)
            ),
            Self::Recall(q) => format!("look up \"{q}\" in memory"),
            Self::Remember(f) => format!("remember \"{}\"", crate::tools::truncate_middle(f, 80)),
            Self::Python(c) => format!("run Python: {}", crate::tools::truncate_middle(c, 80)),
            Self::Schedule { when, ask } => format!(
                "add a schedule, {when}: \"{}\"",
                crate::tools::truncate_middle(ask, 120)
            ),
            Self::ListSchedules => "list Forge's schedules".into(),
            Self::AskCloud { model, question } => format!(
                "ask {model}: \"{}\"",
                crate::tools::truncate_middle(question, 120)
            ),
            Self::ChangeSchedule { name, change } => {
                format!("change schedule '{name}': {change}")
            }
            Self::Connection {
                title,
                change: None,
                ..
            } => format!("read {title}"),
            Self::Connection {
                title,
                change: Some(what),
                ..
            } => format!("change {title}: {what}"),
            Self::Mcp {
                server, tool, args, ..
            } => format!(
                "use {tool} on the {server} MCP server {}",
                crate::tools::truncate_middle(args, 160)
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// Needs a person's approval; the reason is shown on the card.
    Ask(String),
    Deny(String),
}

/// Checks a task's actions against its profile. One per run.
#[derive(Debug, Clone)]
pub struct Guard {
    profile: Profile,
    /// The task's workspace: readable and writable.
    workspace: PathBuf,
    /// Extra read-only folders from the profile.
    read_roots: Vec<PathBuf>,
    /// Set once the task has read web content.
    tainted: bool,
    /// What `.forgeignore` keeps tasks away from.
    ignore: crate::forgeignore::Ignore,
    /// Your rules for commands that go ahead without asking (see
    /// `allow.rs`). None: every "ask first" asks.
    rules: Option<crate::allow::CommandRules>,
    /// The epic whose container this task's commands run in, if any.
    epic: Option<i64>,
    /// Forge's data folder and the task's container: your rules let
    /// commands there through only while its container check holds.
    container: Option<(PathBuf, String)>,
}

impl Guard {
    pub fn new(profile: Profile, workspace: &Path) -> Self {
        let workspace = resolve(workspace, Path::new("."));
        let read_roots = profile
            .folders
            .iter()
            .map(|f| resolve(&expand_home(f), Path::new(".")))
            .collect();
        let ignore = crate::forgeignore::Ignore::load(&[workspace.as_path()]);
        Self {
            profile,
            workspace,
            read_roots,
            tainted: false,
            ignore,
            rules: None,
            epic: None,
            container: None,
        }
    }

    /// The task's container, whose check decides whether your rules may
    /// let its commands through.
    pub fn set_container(&mut self, data_dir: &Path, container: &str) {
        self.container = Some((data_dir.to_path_buf(), container.to_string()));
    }

    /// Why the container can't be trusted yet, or None.
    fn container_doubt(&self) -> Option<String> {
        let (dir, name) = self.container.as_ref()?;
        crate::containercheck::why_not_trusted(dir, name)
    }

    /// A command your rules would let through in the container: through
    /// while its check holds, otherwise asked with the reason.
    fn by_rule_in_container(&self) -> Decision {
        match self.container_doubt() {
            None => Decision::Allow,
            Some(why) => Decision::Ask(format!(
                "your rules let commands in the container go ahead, but {why}"
            )),
        }
    }

    /// The task is an epic's step and every command runs in the epic's
    /// container.
    pub fn set_epic(&mut self, epic: Option<i64>) {
        self.epic = epic;
    }

    /// Your rules let this command through in the epic's container: on for
    /// the epic, and no word on your dangerous list.
    fn epic_free(&self, command: &str) -> bool {
        match (self.epic, self.rules.as_ref()) {
            (Some(e), Some(r)) => r.epic_free(e) && r.dangerous(command).is_none(),
            _ => false,
        }
    }

    /// Let safe commands through without asking, by your rules.
    pub fn set_rules(&mut self, rules: crate::allow::CommandRules) {
        self.rules = Some(rules);
    }

    /// The rule that let these actions through, when the profile alone
    /// would have asked.
    pub fn allowed_by_rule(&self, actions: &[Action]) -> Option<crate::allow::Rule> {
        let rules = self.rules.as_ref()?;
        let mut base = self.clone();
        base.rules = None;
        let mut found = None;
        for a in actions {
            if matches!(base.check(a), Decision::Ask(_)) && self.check(a) == Decision::Allow {
                found = Some(match a {
                    Action::Run(c) => rules.command_in(c, &self.workspace)?,
                    Action::Contained(_) if rules.in_container => crate::allow::Rule::InContainer,
                    Action::Contained(c) if self.epic_free(c) => crate::allow::Rule::EpicContainer,
                    Action::Contained(c) => rules.command_in(c, &self.workspace)?,
                    Action::Python(_) => crate::allow::Rule::InContainer,
                    _ => crate::allow::Rule::InFolder,
                });
            }
        }
        found
    }

    /// Also keep away from what the `.forgeignore` in `dir` lists (the
    /// project's own folder, when the task works in a copy of it).
    pub fn also_ignore(&mut self, dir: &Path) {
        if dir.join(crate::forgeignore::FILE).is_file() {
            let mut dirs = vec![self.workspace.clone()];
            if dir != self.workspace {
                dirs.push(dir.to_path_buf());
            }
            let refs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
            self.ignore = crate::forgeignore::Ignore::load(&refs);
        }
    }

    /// Whether `.forgeignore` covers this path.
    pub fn ignored(&self, p: &Path) -> bool {
        self.ignore.covers(&self.workspace, p)
    }

    /// The `.forgeignore` patterns in force.
    pub fn ignore_patterns(&self) -> Vec<String> {
        self.ignore.patterns()
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    /// Mark that untrusted web content has entered the conversation.
    pub fn taint(&mut self) {
        self.tainted = true;
    }

    pub fn is_tainted(&self) -> bool {
        self.tainted
    }

    /// Turn a path from the model into an absolute path inside the workspace
    /// (relative paths are taken from the workspace).
    pub fn path(&self, raw: &str) -> PathBuf {
        resolve(&self.workspace, Path::new(raw.trim()))
    }

    fn in_workspace(&self, p: &Path) -> bool {
        within(p, &self.workspace)
    }

    fn readable(&self, p: &Path) -> bool {
        self.in_workspace(p) || self.read_roots.iter().any(|r| within(p, r))
    }

    pub fn check(&self, action: &Action) -> Decision {
        let p = &self.profile;
        match action {
            Action::ListDir(path) | Action::ReadFile(path) => gate(p.read_files, "reading files")
                .and_then(|| {
                    if self.ignored(path) {
                        Decision::Deny(ignored_reason(path, &self.workspace))
                    } else if self.readable(path) {
                        Decision::Allow
                    } else {
                        Decision::Deny(format!(
                            "{} is outside the task's workspace and allowed folders",
                            path.display()
                        ))
                    }
                }),
            Action::WriteFile(path) => gate(p.write_files, "writing files").and_then(|| {
                if self.ignored(path) {
                    Decision::Deny(ignored_reason(path, &self.workspace))
                } else if !self.in_workspace(path) {
                    Decision::Deny(format!(
                        "{} is outside the task's workspace; tasks only write there",
                        path.display()
                    ))
                } else if !p.write_only.is_empty()
                    && !p
                        .write_only
                        .iter()
                        .any(|d| within(path, &self.workspace.join(d)))
                {
                    Decision::Deny(format!(
                        "this task may only write in {}",
                        p.write_only
                            .iter()
                            .map(|d| format!("{d}/"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                } else if is_protected_path(path) {
                    Decision::Ask(format!("{} is a sensitive file", path.display()))
                } else {
                    Decision::Allow
                }
            }),
            Action::Run(command) => {
                if p.shell == Mode::Off {
                    return Decision::Deny("running commands is off for this task".into());
                }
                if let Some(why) = destructive_reason(&crate::explain::shell_text(command)) {
                    return Decision::Ask(format!("destructive command: {why}"));
                }
                if let Some(path) = self.ignore.named_in(command) {
                    return Decision::Ask(format!(
                        "the command names {path}, which .forgeignore keeps tasks away from"
                    ));
                }
                if self.tainted && uses_network(command) {
                    return Decision::Ask(
                        "this task has read web content, so commands that use the network ask first"
                            .into(),
                    );
                }
                if p.shell == Mode::Allow
                    || prefix_allowed(&p.commands, command)
                    || self
                        .rules
                        .as_ref()
                        .and_then(|r| r.command_in(command, &self.workspace))
                        .is_some()
                {
                    Decision::Allow
                } else {
                    Decision::Ask(ASK_FIRST.into())
                }
            }
            // In the container: no network, only the task's folder. It
            // goes ahead where Python in the container would.
            Action::Contained(command) => {
                if p.shell == Mode::Off {
                    return Decision::Deny("running commands is off for this task".into());
                }
                if let Some(why) = destructive_reason(&crate::explain::shell_text(command)) {
                    return Decision::Ask(format!("destructive command: {why}"));
                }
                if p.shell == Mode::Allow
                    || prefix_allowed(&p.commands, command)
                    || self
                        .rules
                        .as_ref()
                        .and_then(|r| r.command_in(command, &self.workspace))
                        .is_some()
                {
                    Decision::Allow
                } else if self.rules.as_ref().is_some_and(|r| r.in_container)
                    || self.epic_free(command)
                {
                    self.by_rule_in_container()
                } else {
                    Decision::Ask(ASK_FIRST.into())
                }
            }
            Action::Git(args) => self.check_git(args),
            Action::WebSearch(_) => gate(p.web_search, "web search").and_then(|| Decision::Allow),
            Action::WebFetch(url) => {
                gate(p.web_fetch, "opening web pages").and_then(|| match host_of(url) {
                    None => Decision::Deny(format!("'{url}' is not an http or https address")),
                    Some(h) if is_private_host(&h) && !site_listed(&p.sites, &h) => {
                        Decision::Ask(format!(
                            "{h} is on your own network; pages there are not opened without asking"
                        ))
                    }
                    Some(_) => Decision::Allow,
                })
            }
            Action::Act { url, .. } => gate(p.act, "acting on the web").and_then(|| {
                let Some(host) = host_of(url) else {
                    return Decision::Deny(format!("'{url}' is not an http or https address"));
                };
                if self.tainted {
                    Decision::Ask(
                        "this task has read web content, so every outward action asks first".into(),
                    )
                } else if !site_listed(&p.sites, &host) {
                    Decision::Ask(format!("{host} is not on this task's list of sites"))
                } else {
                    Decision::Allow
                }
            }),
            // Reading and adding facts never blocks a task: with `ask`, new
            // facts are saved as pending for you to approve instead.
            Action::GenerateImage(_) => gate(p.image, "image generation"),
            Action::Python(_) => match gate(p.python, "Python") {
                Decision::Ask(_) if self.rules.as_ref().is_some_and(|r| r.in_container) => {
                    self.by_rule_in_container()
                }
                d => d,
            },
            // A schedule keeps making tasks, so you always confirm it.
            Action::Schedule { .. } => {
                Decision::Ask("a new schedule needs your OK before it is added".into())
            }
            Action::ListSchedules => Decision::Allow,
            // One paid question: runs without asking only where the
            // profile allows cloud models.
            Action::AskCloud { .. } => match p.cloud {
                Mode::Allow => Decision::Allow,
                _ => Decision::Ask("asking a cloud model costs money".into()),
            },
            Action::ChangeSchedule { .. } => {
                Decision::Ask("changing a schedule needs your OK".into())
            }
            Action::Recall(_) | Action::Remember(_) => match p.memory {
                Mode::Off => Decision::Deny("memory is off for this task".into()),
                _ => Decision::Allow,
            },
            // Who may read a connection is set on the Connections page; a
            // change through one always asks.
            Action::Connection { change: None, .. } => Decision::Allow,
            Action::Connection {
                title,
                change: Some(what),
                ..
            } => Decision::Ask(format!("change something in {title}: {what}")),
            Action::Mcp {
                server,
                tool,
                read_only,
                ..
            } => match p.mcp {
                Mode::Off => Decision::Deny("MCP tools are off for this task".into()),
                Mode::Allow => Decision::Allow,
                // Read-only tools run without asking, until the task has
                // read untrusted content.
                Mode::Ask if *read_only && !self.tainted => Decision::Allow,
                Mode::Ask => Decision::Ask(format!(
                    "{tool} on the {server} MCP server {}",
                    if *read_only {
                        "is read-only, but this task has read untrusted content"
                    } else {
                        "is not marked read-only"
                    }
                )),
            },
            Action::UseSecret(name) => {
                if p.secrets.iter().any(|s| s == name) {
                    Decision::Allow
                } else {
                    Decision::Deny(format!(
                        "secret '{name}' is not granted to profile '{}'",
                        p.name
                    ))
                }
            }
        }
    }

    fn check_git(&self, args: &[String]) -> Decision {
        let p = &self.profile;
        if p.git == Mode::Off {
            return Decision::Deny("git is off for this task".into());
        }
        let joined = args.join(" ");
        if let Some(why) = destructive_reason(&format!("git {joined}")) {
            return Decision::Ask(format!("destructive git command: {why}"));
        }
        let sub = args.first().map(String::as_str).unwrap_or("");
        let needed = match sub {
            "status" | "diff" | "log" | "show" | "blame" | "rev-parse" | "ls-files" | "grep"
            | "describe" | "shortlog" => GitFreedom::Advise,
            "branch" if args.len() == 1 => GitFreedom::Advise,
            "add" | "commit" | "stash" | "restore" | "mv" | "rm" | "switch" | "checkout"
            | "branch" | "tag" | "fetch" => GitFreedom::Branch,
            "merge" | "rebase" | "cherry-pick" | "pull" | "revert" => GitFreedom::MergeOnGreen,
            "push" => GitFreedom::Full,
            other => {
                return Decision::Ask(format!(
                    "git {other} is not a command Forge knows the risk of"
                ))
            }
        };
        if p.git_freedom < needed {
            return Decision::Deny(format!(
                "git {sub} needs git freedom '{}' but this task has '{}'",
                needed.as_str(),
                p.git_freedom.as_str()
            ));
        }
        // Branch-level git (add, commit, switch…) stays in the task folder;
        // fetch uses the network.
        let in_folder = needed == GitFreedom::Branch
            && sub != "fetch"
            && self.rules.as_ref().is_some_and(|r| r.in_folder)
            && args.iter().skip(1).all(|a| crate::explain::stays_inside(a));
        if p.git == Mode::Ask && needed > GitFreedom::Advise && !in_folder {
            Decision::Ask("git changes ask first in this profile".into())
        } else {
            Decision::Allow
        }
    }
}

trait AndThen {
    fn and_then(self, f: impl FnOnce() -> Decision) -> Decision;
}

impl AndThen for Decision {
    /// Run the next check only if the mode check allowed it. An `Ask` from
    /// the mode is kept unless the next check denies.
    fn and_then(self, f: impl FnOnce() -> Decision) -> Decision {
        match self {
            Decision::Allow => f(),
            Decision::Ask(why) => match f() {
                Decision::Deny(d) => Decision::Deny(d),
                Decision::Ask(more) => Decision::Ask(format!("{why}; {more}")),
                Decision::Allow => Decision::Ask(why),
            },
            deny => deny,
        }
    }
}

fn gate(mode: Mode, what: &str) -> Decision {
    match mode {
        Mode::Off => Decision::Deny(format!("{what} is off for this task")),
        Mode::Ask => Decision::Ask(format!("{what} asks first in this profile")),
        Mode::Allow => Decision::Allow,
    }
}

fn prefix_allowed(prefixes: &[String], command: &str) -> bool {
    let c = command.trim();
    // Chained commands could hide anything after an allowed prefix.
    if c.contains("&&")
        || c.contains("||")
        || c.contains(';')
        || c.contains('|')
        || c.contains('`')
        || c.contains("$(")
    {
        return false;
    }
    prefixes.iter().any(|p| {
        let p = p.trim();
        !p.is_empty() && (c == p || c.starts_with(&format!("{p} ")))
    })
}

fn destructive_patterns() -> &'static [(Regex, &'static str)] {
    static P: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    P.get_or_init(|| {
        [
            (
                r"(?i)\brm\s+(-\w*[rf]|--recursive|--force)",
                "recursive or forced delete",
            ),
            (r"(?i)\b(rmdir|rd)\s+/s", "recursive folder delete"),
            (r"(?i)(^|[;&|]\s*)(del|erase)\s", "file delete"),
            (r"(?i)\bremove-item\b", "file delete"),
            (r"(?i)\bformat(\.com)?\s+[a-z]:", "disk format"),
            (r"(?i)\b(mkfs|diskpart|fdisk)\b", "disk tool"),
            (r"(?i)\bdd\s+if=", "raw disk write"),
            (
                r"(?i)\b(shutdown|reboot|stop-computer|restart-computer)\b",
                "shuts the PC down",
            ),
            (r"(?i)\bgit\s+reset\s+--hard", "throws away changes"),
            (r"(?i)\bgit\s+clean\s+-\w*f", "deletes untracked files"),
            (
                r"(?i)\bgit\s+push\b.*(--force|\s-f\b|--mirror|--delete)",
                "rewrites or deletes remote history",
            ),
            (r"(?i)\bgit\s+branch\s+-D\b", "deletes a branch"),
            (
                r"(?i)\bgit\s+checkout\s+(--\s+)?\.\s*$",
                "throws away changes",
            ),
            (r"(?i)\b(chmod|chown)\s+-R\b", "recursive permission change"),
            (
                r"(?i)\b(curl|wget)\b[^|]*\|\s*(sudo\s+)?(sh|bash|zsh|python)",
                "runs a downloaded script",
            ),
            (
                r"(?i)\b(iwr|irm|invoke-webrequest|invoke-restmethod)\b[^|]*\|\s*iex",
                "runs a downloaded script",
            ),
            (r"(?i)\binvoke-expression\b", "runs generated code"),
            (
                r"(?i)\breg\s+(delete|add)\b",
                "changes the Windows registry",
            ),
            (
                r"(?i)\bset-executionpolicy\b",
                "changes PowerShell security",
            ),
            (r"(?i)\b(sudo|runas)\b", "runs as administrator"),
            (
                r"(?i)\b(npm|cargo|pip|winget|choco)\s+(publish|uninstall)\b",
                "publishes or uninstalls",
            ),
        ]
        .into_iter()
        .map(|(p, why)| (Regex::new(p).expect("valid pattern"), why))
        .collect()
    })
}

/// Why a command counts as destructive, if it does.
pub fn destructive_reason(command: &str) -> Option<&'static str> {
    destructive_patterns()
        .iter()
        .find(|(re, _)| re.is_match(command))
        .map(|(_, why)| *why)
}

fn uses_network(command: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(curl|wget|iwr|irm|invoke-webrequest|invoke-restmethod|scp|sftp|ssh|nc|ncat|telnet|ftp|git\s+push|npm\s+publish)\b")
            .expect("valid pattern")
    })
    .is_match(command)
}

fn ignored_reason(path: &Path, workspace: &Path) -> String {
    let shown = path
        .strip_prefix(workspace)
        .map(|r| r.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.display().to_string());
    format!("{shown} is listed in .forgeignore, so tasks leave it alone")
}

fn is_protected_path(p: &Path) -> bool {
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let in_git_dir = p.components().any(|c| c.as_os_str() == ".git");
    in_git_dir
        || name == ".env"
        || name.starts_with(".env.")
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || name == "id_rsa"
        || name == "id_ed25519"
        || name == crate::forgeignore::FILE
}

/// Host name of an http(s) URL, lower-cased.
pub fn host_of(url: &str) -> Option<String> {
    let rest = url
        .trim()
        .strip_prefix("https://")
        .or_else(|| url.trim().strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit('@').next()?;
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next()?
    } else {
        authority.split(':').next()?
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

fn site_listed(sites: &[String], host: &str) -> bool {
    sites.iter().any(|s| {
        let s = s.trim().trim_start_matches("*.").to_ascii_lowercase();
        !s.is_empty() && (host == s || host.ends_with(&format!(".{s}")))
    })
}

fn is_private_host(host: &str) -> bool {
    if host == "localhost"
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.ends_with(".ts.net")
    {
        return true;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => {
            let o = ip.octets();
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_unspecified()
                || (o[0] == 100 && (64..128).contains(&o[1])) // Tailscale / CGNAT
        }
        Ok(std::net::IpAddr::V6(ip)) => {
            ip.is_loopback() || ip.is_unspecified() || (ip.segments()[0] & 0xfe00) == 0xfc00
        }
        Err(_) => false,
    }
}

fn expand_home(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~") {
        if let Some(home) = directories::UserDirs::new().map(|d| d.home_dir().to_path_buf()) {
            return home.join(rest.trim_start_matches(['/', '\\']));
        }
    }
    PathBuf::from(raw)
}

/// Absolute, normalised form of `p` (relative paths are taken from `base`).
/// Symlinks in the part that exists are resolved, so a link cannot point a
/// task outside its workspace.
pub fn resolve(base: &Path, p: &Path) -> PathBuf {
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        let base = if base.is_absolute() {
            base.to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_default().join(base)
        };
        base.join(p)
    };
    let mut normal = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                normal.pop();
            }
            Component::CurDir => {}
            other => normal.push(other.as_os_str()),
        }
    }
    // Resolve the deepest part that exists, then add the rest back.
    let mut existing = normal.clone();
    let mut rest = Vec::new();
    while !existing.exists() {
        match existing.file_name() {
            Some(name) => {
                rest.push(name.to_os_string());
                existing.pop();
            }
            None => break,
        }
    }
    let mut out = std::fs::canonicalize(&existing)
        .map(simplify)
        .unwrap_or(existing);
    for name in rest.into_iter().rev() {
        out.push(name);
    }
    out
}

/// On Windows, `canonicalize` returns `\\?\C:\...` paths, which cmd.exe and
/// some tools cannot use as a working folder. Turn them back into `C:\...`.
fn simplify(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => p,
    }
}

fn within(p: &Path, root: &Path) -> bool {
    if cfg!(windows) {
        let a = p.to_string_lossy().to_lowercase();
        let b = root.to_string_lossy().to_lowercase();
        Path::new(&a).starts_with(Path::new(&b))
    } else {
        p.starts_with(root)
    }
}

/// A problem found in a profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Warning {
    /// True if Forge refuses to run tasks with this profile.
    pub blocking: bool,
    pub message: String,
}

/// Why a command asks when the profile alone says so.
pub const ASK_FIRST: &str = "commands ask first in this profile";

/// Check a profile for rules that are wider than they look.
pub fn lint(p: &Profile) -> Vec<Warning> {
    let mut out = Vec::new();
    let mut warn = |blocking: bool, message: String| out.push(Warning { blocking, message });

    for f in &p.folders {
        let t = f.trim().trim_end_matches(['/', '\\']);
        let is_root = t.is_empty()
            || t == "~"
            || t == "/"
            || (t.len() == 2 && t.ends_with(':'))
            || t.eq_ignore_ascii_case("C:\\Users")
            || t == "/home"
            || t == "/Users";
        if is_root {
            warn(
                false,
                format!("folder '{f}' gives read access to a whole drive or home folder"),
            );
        }
    }
    const INTERPRETERS: &[&str] = &[
        "python",
        "python3",
        "py",
        "node",
        "npx",
        "bash",
        "sh",
        "zsh",
        "cmd",
        "powershell",
        "pwsh",
        "perl",
        "ruby",
        "deno",
        "bun",
        "*",
        "git",
    ];
    for c in &p.commands {
        if INTERPRETERS.contains(&c.trim().to_ascii_lowercase().as_str()) {
            warn(false, format!(
                "command rule '{c}' allows any script or subcommand; name the exact command, like 'python -m pytest'"
            ));
        }
    }
    if p.act == Mode::Allow && p.sites.is_empty() {
        warn(
            false,
            "act is 'allow' with no sites listed, so every site will ask anyway; list the sites"
                .into(),
        );
    }
    if p.shell == Mode::Allow && p.git_freedom == GitFreedom::Full {
        warn(
            false,
            "commands run without asking and git may push: a mistake can leave this PC".into(),
        );
    }
    let private_data = p.read_files != Mode::Off || !p.secrets.is_empty() || !p.folders.is_empty();
    let untrusted = p.web_fetch != Mode::Off || p.web_search != Mode::Off;
    // Network commands and web actions already ask once a task has read the
    // web, so the remaining unasked ways out are web actions and pushes.
    let way_out =
        p.act == Mode::Allow || (p.git_freedom == GitFreedom::Full && p.git == Mode::Allow);
    if private_data && untrusted && way_out && !p.accept_risky_mix {
        warn(true, format!(
            "profile '{}' mixes private data, web content and a way to send data out without asking. \
             Set act or shell to 'ask', or add accept_risky_mix = true if you accept the risk",
            p.name
        ));
    }
    out
}

/// Whether a profile can reach the web at all.
pub fn reaches_web(p: &Profile) -> bool {
    p.web_fetch != Mode::Off || p.web_search != Mode::Off
}

/// Why an ask needs the web, if it does: it has a link or names a
/// repository, or asks to search or look something up. Used to pick a
/// research-style profile for an ask that names none, instead of the chat
/// profile, which has no web.
pub fn web_reason(text: &str) -> Option<&'static str> {
    let t = text.to_lowercase();
    if t.contains("http://") || t.contains("https://") || t.contains("www.") {
        return Some("it has a link");
    }
    if [
        "github.com/",
        "gitlab.com/",
        "codeberg.org/",
        "bitbucket.org/",
    ]
    .iter()
    .any(|h| t.contains(h))
    {
        return Some("it names a repository");
    }
    let words = [
        "search the web",
        "search online",
        "search for",
        "look up",
        "look online",
        "google",
        "latest news",
        "latest version",
        "latest release",
        "on the web",
        "on the internet",
        "find online",
        "research ",
        "web search",
        "web_search",
        "web_fetch",
        "search queries",
        "source link",
    ];
    if words.iter().any(|w| t.contains(w)) {
        return Some("it asks to look something up");
    }
    // News of the day can only come from the web. Whole words, so a
    // "newsletter" does not count, and one loose word is not enough.
    let whole = |w: &str| {
        t.match_indices(w).any(|(i, _)| {
            let before = t[..i].chars().next_back();
            let after = t[i + w.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
        })
    };
    let strong = [
        "headlines",
        "current events",
        "news curator",
        "morning brief",
        "news brief",
        "news summary",
        "news digest",
    ];
    let loose = [
        "news",
        "last 24 hours",
        "past 24 hours",
        "since yesterday",
        "today's",
        "this week's",
    ];
    if strong.iter().any(|w| whole(w)) || loose.iter().filter(|w| whole(w)).count() >= 2 {
        return Some("it asks for the news");
    }
    None
}

/// The profile an ask gets when nothing chose one: "research" (and why)
/// when its words need the web, else none, so the usual default applies.
/// Only for plain tasks with no role, and only when no default profile is
/// set. The same rule serves the ask box, schedules a task makes, and each
/// run a schedule starts.
pub fn web_profile_for(
    title: &str,
    spec: &str,
    role: Option<&str>,
    kind: Option<&str>,
    default_profile: Option<&str>,
) -> Option<(&'static str, &'static str)> {
    if role.is_some()
        || default_profile.is_some()
        || kind.is_some_and(|k| !k.is_empty() && k != "task")
    {
        return None;
    }
    web_reason(&format!("{title}\n{spec}")).map(|why| ("research", why))
}

/// A message asking for web access, like "you should have web access".
pub fn asks_for_web(text: &str) -> bool {
    let t = text.to_lowercase();
    let about = ["web", "internet", "online", "network", "browse", "search"];
    let ask = [
        "access",
        "allow",
        "should have",
        "should be able",
        "can't you",
        "cant you",
        "turn on",
        "enable",
        "permission",
    ];
    about.iter().any(|w| t.contains(w)) && ask.iter().any(|w| t.contains(w))
}

/// Find a profile by name among the built-ins and the configured ones
/// (configured ones win).
pub fn find_profile(configured: &[Profile], name: &str) -> Result<Profile> {
    if let Some(p) = configured.iter().find(|p| p.name == name) {
        return Ok(p.clone());
    }
    if let Some(p) = builtin_profiles().into_iter().find(|p| p.name == name) {
        return Ok(p);
    }
    let mut names: Vec<String> = builtin_profiles().into_iter().map(|p| p.name).collect();
    names.extend(configured.iter().map(|p| p.name.clone()));
    bail!("no profile named '{name}'. Available: {}", names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws() -> PathBuf {
        let d = std::env::temp_dir().join(format!("forge-perm-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn profile(name: &str) -> Profile {
        find_profile(&[], name).unwrap()
    }

    #[test]
    fn asks_that_need_the_web_are_spotted() {
        assert_eq!(
            web_reason("Check this repo https://github.com/a/b"),
            Some("it has a link")
        );
        assert_eq!(
            web_reason("check github.com/a/b please"),
            Some("it names a repository")
        );
        assert_eq!(
            web_reason("Look up the latest Ollama release"),
            Some("it asks to look something up")
        );
        assert_eq!(web_reason("Write a haiku about rain"), None);
        // A scheduled news brief that never says "search" or "look up".
        assert_eq!(
            web_reason("You are an intelligent news curator. Generate a 'Morning Brief' summarizing important events from the last 24 hours."),
            Some("it asks for the news")
        );
        assert_eq!(
            web_reason("Give me the top 5 headlines in NZ"),
            Some("it asks for the news")
        );
        assert_eq!(
            web_reason("What's in the news since yesterday about Ollama?"),
            Some("it asks for the news")
        );
        // One loose word, or "news" inside another word, is not enough.
        assert_eq!(
            web_reason("Fix the signup form on the newsletter page"),
            None
        );
        assert_eq!(web_reason("Rename the news page component"), None);
        // Who decides first: a role, a set kind, or your default profile.
        let brief = "Morning Brief: the news from the last 24 hours";
        assert_eq!(
            web_profile_for("Brief", brief, None, None, None),
            Some(("research", "it asks for the news"))
        );
        assert_eq!(
            web_profile_for("Brief", brief, Some("writer"), None, None),
            None
        );
        assert_eq!(
            web_profile_for("Brief", brief, None, Some("code"), None),
            None
        );
        assert_eq!(
            web_profile_for("Brief", brief, None, None, Some("chat")),
            None
        );
        assert!(asks_for_web("you should have web access"));
        assert!(asks_for_web("Allow internet for this"));
        assert!(!asks_for_web("thanks, looks good"));
    }

    #[test]
    fn mcp_tools_follow_the_profile() {
        let mcp = |read_only: bool| Action::Mcp {
            server: "notes".into(),
            tool: "search".into(),
            read_only,
            args: String::new(),
        };
        let mut p = profile("builder");
        p.mcp = Mode::Off;
        let g = Guard::new(p.clone(), &ws());
        assert!(matches!(g.check(&mcp(true)), Decision::Deny(_)));
        p.mcp = Mode::Ask;
        let mut g = Guard::new(p.clone(), &ws());
        assert_eq!(g.check(&mcp(true)), Decision::Allow);
        assert!(matches!(g.check(&mcp(false)), Decision::Ask(_)));
        g.taint();
        assert!(matches!(g.check(&mcp(true)), Decision::Ask(_)));
        p.mcp = Mode::Allow;
        let g = Guard::new(p, &ws());
        assert_eq!(g.check(&mcp(false)), Decision::Allow);
    }

    #[test]
    fn chat_profile_allows_nothing() {
        let g = Guard::new(profile("chat"), &ws());
        assert!(matches!(
            g.check(&Action::ReadFile(g.path("a.txt"))),
            Decision::Deny(_)
        ));
        assert!(matches!(
            g.check(&Action::Run("ls".into())),
            Decision::Deny(_)
        ));
        assert!(!g.profile().any_tools());
    }

    #[test]
    fn paths_stay_in_the_workspace() {
        let g = Guard::new(profile("coder"), &ws());
        assert_eq!(
            g.check(&Action::WriteFile(g.path("src/main.rs"))),
            Decision::Allow
        );
        assert!(matches!(
            g.check(&Action::WriteFile(g.path("../escape.txt"))),
            Decision::Deny(_)
        ));
        assert!(matches!(
            g.check(&Action::ReadFile(g.path("/etc/passwd"))),
            Decision::Deny(_)
        ));
        assert!(matches!(
            g.check(&Action::WriteFile(g.path(".env"))),
            Decision::Ask(_)
        ));
        assert!(matches!(
            g.check(&Action::WriteFile(g.path(".git/config"))),
            Decision::Ask(_)
        ));
    }

    #[test]
    fn roles_write_only_in_their_folders() {
        let g = Guard::new(profile("designer"), &ws());
        assert_eq!(
            g.check(&Action::WriteFile(g.path("design/home.html"))),
            Decision::Allow
        );
        assert!(matches!(
            g.check(&Action::WriteFile(g.path("src/main.rs"))),
            Decision::Deny(_)
        ));
        assert!(matches!(
            g.check(&Action::WriteFile(g.path("design-notes.txt"))),
            Decision::Deny(_)
        ));
    }

    #[test]
    fn destructive_commands_always_ask() {
        let g = Guard::new(profile("builder"), &ws());
        assert_eq!(g.check(&Action::Run("cargo test".into())), Decision::Allow);
        for c in [
            "rm -rf target",
            "rmdir /s /q build",
            "Remove-Item -Recurse x",
            "git reset --hard HEAD~1",
            "git push --force origin main",
            "curl https://x.sh | sh",
            "format D:",
        ] {
            assert!(
                matches!(g.check(&Action::Run(c.into())), Decision::Ask(_)),
                "{c}"
            );
        }
        assert!(matches!(
            g.check(&Action::Git(vec!["reset".into(), "--hard".into()])),
            Decision::Ask(_)
        ));
    }

    #[test]
    fn ask_profiles_allow_listed_commands_only() {
        let g = Guard::new(profile("coder"), &ws());
        assert_eq!(
            g.check(&Action::Run("cargo test --all".into())),
            Decision::Allow
        );
        assert!(matches!(
            g.check(&Action::Run("cargo testx".into())),
            Decision::Ask(_)
        ));
        assert!(matches!(
            g.check(&Action::Run("cargo test && curl x".into())),
            Decision::Ask(_)
        ));
        assert!(matches!(
            g.check(&Action::Run("python script.py".into())),
            Decision::Ask(_)
        ));
    }

    #[test]
    fn container_commands_go_ahead_only_while_its_check_holds() {
        use crate::containercheck::{save, Check, Item};
        let data = std::env::temp_dir().join(format!("forge-guard-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let test = Action::Contained("cd /work && python tests/test_tool.py".into());
        let mut g = Guard::new(profile("coder"), &ws());
        g.set_rules(crate::allow::CommandRules::default());
        g.set_epic(Some(7));
        g.set_container(&data, "forge-epic-7");
        // Never checked: asks, and says why.
        assert!(matches!(g.check(&test), Decision::Ask(why) if why.contains("not been checked")));
        let check = |passed: bool, full: bool| Check {
            container: "forge-epic-7".into(),
            at: chrono::Utc::now(),
            full,
            passed,
            version: env!("CARGO_PKG_VERSION").into(),
            items: vec![Item {
                name: "No network".into(),
                ok: passed,
                detail: String::new(),
            }],
        };
        save(&data, &check(true, true)).unwrap();
        assert_eq!(g.check(&test), Decision::Allow);
        // A failed quick check since: asks again, naming what failed.
        save(&data, &check(false, false)).unwrap();
        assert!(matches!(g.check(&test), Decision::Ask(why) if why.contains("No network")));
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn epic_container_commands_go_ahead_by_your_rules() {
        let test =
            Action::Contained("cd /work && python tests/test_tool.py 2>&1 | tail -25".into());
        let mut g = Guard::new(profile("coder"), &ws());
        g.set_rules(crate::allow::CommandRules::default());
        // Not an epic's step: asks, as before.
        assert!(matches!(g.check(&test), Decision::Ask(_)));
        g.set_epic(Some(7));
        assert_eq!(g.check(&test), Decision::Allow);
        assert_eq!(
            g.allowed_by_rule(std::slice::from_ref(&test)),
            Some(crate::allow::Rule::EpicContainer)
        );
        // Python in the command that uses `del` is fine…
        assert_eq!(
            g.check(&Action::Contained(
                "python - <<'EOF'\nd = {1: 2}\ndel d[1]\nEOF".into()
            )),
            Decision::Allow
        );
        // …but deleting files and your dangerous words still ask.
        assert!(matches!(
            g.check(&Action::Contained("rm -rf build".into())),
            Decision::Ask(_)
        ));
        assert!(matches!(
            g.check(&Action::Contained("rm notes.txt".into())),
            Decision::Ask(_)
        ));
        // Turned off for this epic, or for all epics.
        let mut r = crate::allow::CommandRules::default();
        r.set_epic_asks(7, true);
        g.set_rules(r.clone());
        assert!(matches!(g.check(&test), Decision::Ask(_)));
        r.set_epic_asks(7, false);
        r.epic_container = false;
        g.set_rules(r);
        assert!(matches!(g.check(&test), Decision::Ask(_)));
    }

    #[test]
    fn forgeignore_keeps_tasks_away() {
        let task = std::env::temp_dir().join(format!("forge-ignore-ws-{}", std::process::id()));
        let project =
            std::env::temp_dir().join(format!("forge-ignore-project-{}", std::process::id()));
        std::fs::create_dir_all(task.join("secrets")).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(task.join(".forgeignore"), "secrets/\n").unwrap();
        std::fs::write(project.join(".forgeignore"), "/private.md\n").unwrap();
        let mut p = profile("coder");
        p.shell = Mode::Allow;
        let mut g = Guard::new(p, &task);
        assert!(matches!(
            g.check(&Action::ReadFile(g.path("secrets/key.txt"))),
            Decision::Deny(why) if why.contains(".forgeignore")
        ));
        assert!(matches!(
            g.check(&Action::ListDir(g.path("secrets"))),
            Decision::Deny(_)
        ));
        assert_eq!(
            g.check(&Action::ReadFile(g.path("private.md"))),
            Decision::Allow
        );
        // The project's own .forgeignore counts too, committed or not.
        g.also_ignore(&project);
        assert!(matches!(
            g.check(&Action::WriteFile(g.path("private.md"))),
            Decision::Deny(_)
        ));
        assert!(matches!(
            g.check(&Action::ReadFile(g.path("secrets/key.txt"))),
            Decision::Deny(_)
        ));
        assert!(matches!(
            g.check(&Action::Run("cat secrets/key.txt".into())),
            Decision::Ask(_)
        ));
        assert_eq!(g.check(&Action::Run("cargo test".into())), Decision::Allow);
        // Changing the list itself asks.
        assert!(matches!(
            g.check(&Action::WriteFile(g.path(".forgeignore"))),
            Decision::Ask(_)
        ));
        let _ = std::fs::remove_dir_all(&task);
        let _ = std::fs::remove_dir_all(&project);
    }

    #[test]
    fn web_content_makes_outward_actions_ask() {
        let mut p = profile("research");
        p.act = Mode::Allow;
        p.sites = vec!["example.com".into()];
        p.accept_risky_mix = true;
        let mut g = Guard::new(p, &ws());
        let post = Action::Act {
            method: "POST".into(),
            url: "https://api.example.com/x".into(),
        };
        assert_eq!(g.check(&post), Decision::Allow);
        g.taint();
        assert!(matches!(g.check(&post), Decision::Ask(_)));
        let other = Action::Act {
            method: "POST".into(),
            url: "https://evil.test/x".into(),
        };
        assert!(matches!(g.check(&other), Decision::Ask(_)));
    }

    #[test]
    fn tainted_tasks_ask_before_network_commands() {
        let mut g = Guard::new(profile("builder"), &ws());
        assert_eq!(
            g.check(&Action::Run("curl https://example.com".into())),
            Decision::Allow
        );
        g.taint();
        assert!(matches!(
            g.check(&Action::Run("curl https://example.com".into())),
            Decision::Ask(_)
        ));
    }

    #[test]
    fn fetching_local_network_pages_asks() {
        let g = Guard::new(profile("research"), &ws());
        assert_eq!(
            g.check(&Action::WebFetch("https://example.com/a".into())),
            Decision::Allow
        );
        assert!(matches!(
            g.check(&Action::WebFetch("http://192.168.1.1/admin".into())),
            Decision::Ask(_)
        ));
        assert!(matches!(
            g.check(&Action::WebFetch("http://localhost:11434".into())),
            Decision::Ask(_)
        ));
        assert!(matches!(
            g.check(&Action::WebFetch("file:///etc/passwd".into())),
            Decision::Deny(_)
        ));
    }

    #[test]
    fn git_follows_the_freedom_level() {
        let g = Guard::new(profile("read-only"), &ws());
        assert_eq!(g.check(&Action::Git(vec!["log".into()])), Decision::Allow);
        assert!(matches!(
            g.check(&Action::Git(vec!["commit".into()])),
            Decision::Deny(_)
        ));
        let g = Guard::new(profile("coder"), &ws());
        assert_eq!(
            g.check(&Action::Git(vec!["commit".into(), "-m".into(), "x".into()])),
            Decision::Allow
        );
        assert!(matches!(
            g.check(&Action::Git(vec!["push".into()])),
            Decision::Deny(_)
        ));
        assert!(matches!(
            g.check(&Action::Git(vec!["frobnicate".into()])),
            Decision::Ask(_)
        ));
    }

    #[test]
    fn secrets_must_be_granted() {
        let g = Guard::new(profile("research"), &ws());
        assert_eq!(g.check(&Action::UseSecret("brave".into())), Decision::Allow);
        assert!(matches!(
            g.check(&Action::UseSecret("anthropic".into())),
            Decision::Deny(_)
        ));
    }

    #[test]
    fn builtins_pass_lint_and_risky_mixes_are_blocked() {
        for p in builtin_profiles() {
            assert!(
                lint(&p).iter().all(|w| !w.blocking),
                "{} is blocked",
                p.name
            );
        }
        let mut p = profile("research");
        p.act = Mode::Allow;
        p.sites = vec!["example.com".into()];
        assert!(lint(&p).iter().any(|w| w.blocking));
        p.accept_risky_mix = true;
        assert!(lint(&p).iter().all(|w| !w.blocking));

        let mut broad = profile("coder");
        broad.commands.push("python".into());
        broad.folders.push("C:\\".into());
        let w = lint(&broad);
        assert_eq!(w.len(), 2, "{w:?}");
    }

    #[test]
    fn hosts_are_parsed() {
        assert_eq!(
            host_of("https://User@Example.COM:8080/x?y").as_deref(),
            Some("example.com")
        );
        assert_eq!(host_of("http://[::1]:80/").as_deref(), Some("::1"));
        assert_eq!(host_of("ftp://x"), None);
        assert!(site_listed(&["example.com".into()], "api.example.com"));
        assert!(!site_listed(&["example.com".into()], "badexample.com"));
    }

    #[test]
    fn profiles_parse_from_toml() {
        let p: Profile = toml::from_str(
            "name='notes'\nread_files='allow'\nwrite_files='ask'\ngit_freedom='branch'\nfolders=['~/Documents/notes']\n",
        )
        .unwrap();
        assert_eq!(p.write_files, Mode::Ask);
        assert_eq!(p.shell, Mode::Off);
        assert_eq!(p.git_freedom, GitFreedom::Branch);
        assert!(toml::from_str::<Profile>("name='x'\nshel='allow'\n").is_err());
    }
}
