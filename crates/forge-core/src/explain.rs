//! What an action that needs your OK will do, in plain words.
//!
//! The approval card shows three things besides the action itself: why the
//! model wants it (its own one-line reason, the `why` argument every tool
//! that changes things takes), what it will do and where (worked out here,
//! from the command or action itself, so it is right even when the model's
//! reason is vague), and what happens after you answer.
//!
//! Commands are read, never run: common Windows (cmd.exe) and Unix
//! commands get a description and tags such as "Reads only", "Deletes
//! files" or "Uses the internet". Anything Forge does not know is said so
//! plainly ("Forge can't tell what this does").

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::permissions::Action;

mod heredoc;
mod scripts;
pub use heredoc::Doc;
pub use scripts::Advice;

/// The command with text fed to programs (`python - <<EOF … EOF`) taken
/// out, so only the shell's own words are left to check.
pub fn shell_text(cmd: &str) -> String {
    split_quoted_python(&heredoc::split_off(cmd).0)
}

/// What a tag says about an action. The order is how bad it is: the card
/// is coloured by the worst one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Effect {
    /// Only looks at things.
    Reads,
    /// Sends or fetches something over the internet.
    Network,
    /// Creates or changes files.
    Changes,
    /// Runs a program or script, which can do anything it is written to.
    RunsCode,
    /// Installs software.
    Installs,
    /// Uses one of your saved keys.
    Secret,
    /// Forge can't tell what it does.
    Unknown,
    /// Deletes files or throws away work.
    Deletes,
    /// Changes the PC itself: services, the registry, users, power.
    System,
}

impl Effect {
    pub fn label(self) -> &'static str {
        match self {
            Self::Reads => "Reads only",
            Self::Network => "Uses the internet",
            Self::Changes => "Changes files",
            Self::RunsCode => "Runs a program",
            Self::Installs => "Installs software",
            Self::Secret => "Uses a saved key",
            Self::Unknown => "Forge can't tell",
            Self::Deletes => "Deletes files",
            Self::System => "Changes this PC",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tag {
    pub kind: Effect,
    pub label: String,
}

/// Everything the approval card shows besides the buttons.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Details {
    /// Short form for the card's title: "run a command", "use git"…
    pub headline: String,
    /// The command, git arguments or code, shown as it is.
    pub command: String,
    /// The model's own reason, in its words.
    pub why: String,
    /// Which model gave the reason.
    pub why_by: String,
    /// What it will do, in Forge's words.
    pub what: String,
    pub tags: Vec<Tag>,
    /// The folder it runs in.
    pub folder: String,
    /// What happens if you allow it, and if you refuse.
    pub then: String,
    /// A screening model's second opinion, if one is set.
    pub opinion: String,
    /// What "Always allow" would cover, e.g. `["dir"]`; empty when the
    /// command is not safe enough to offer it.
    pub always: Vec<String>,
    /// Why "Always allow" isn't offered, when it isn't.
    pub always_why_not: String,
    /// What Forge read in the Python it runs: the script, its tests, the
    /// task's own modules it uses, and any risky lines.
    pub script: String,
    /// Forge's recommendation, from all of the above.
    pub advice: Advice,
}

impl Details {
    /// The worst effect, for colouring the card.
    pub fn worst(&self) -> Option<Effect> {
        self.tags.iter().map(|t| t.kind).max()
    }

    /// A few lines for a notification or the terminal.
    pub fn lines(&self) -> String {
        let mut out = Vec::new();
        if !self.why.is_empty() {
            out.push(format!("Why: {}", self.why));
        }
        if !self.what.is_empty() {
            out.push(format!("What it does: {}", self.what));
        }
        if !self.tags.is_empty() || !self.folder.is_empty() {
            let mut t: Vec<String> = self.tags.iter().map(|t| t.label.clone()).collect();
            if !self.folder.is_empty() {
                t.push(format!("in {}", self.folder));
            }
            out.push(t.join(" · "));
        }
        if !self.opinion.is_empty() {
            out.push(self.opinion.clone());
        }
        out.join("\n")
    }
}

/// How changes in the task's folder can be undone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Undo {
    /// A git project: the task works on its own branch.
    Branch,
    /// A folder without git: Forge keeps copies first.
    Snapshot,
    None,
}

/// Explain the actions of one tool call.
pub fn details(actions: &[Action], workspace: &Path, undo: Undo) -> Details {
    let mut d = Details {
        folder: workspace.display().to_string(),
        ..Default::default()
    };
    let mut whats: Vec<String> = Vec::new();
    let mut effects: Vec<Effect> = Vec::new();
    let mut runs = false;
    let mut scans: Vec<crate::pyscan::Scan> = Vec::new();
    let mut contained = false;
    for a in actions {
        let (headline, what, mut fx) = action(a, workspace);
        if let Action::Run(c) | Action::Contained(c) = a {
            let inside = matches!(a, Action::Contained(_));
            contained |= inside;
            if let Some((said, scan)) = scripts::read(c, workspace, inside) {
                if !said.is_empty() {
                    d.script = said;
                }
                fx.extend(scan.effects());
                scans.push(scan);
            }
        }
        if d.headline.is_empty() {
            d.headline = headline;
        }
        match a {
            Action::Run(c) => {
                d.command = c.clone();
                d.always = always_offer(c);
                d.always_why_not = always_why_not(c).unwrap_or_default();
                runs = true;
            }
            Action::Contained(c) => {
                d.command = c.clone();
                runs = true;
            }
            Action::Git(args) => d.command = format!("git {}", args.join(" ")),
            Action::Python(first) => d.command = first.clone(),
            _ => {}
        }
        if !what.is_empty() {
            whats.push(what);
        }
        effects.extend(fx);
    }
    if actions.iter().any(|a| matches!(a, Action::UseSecret(_))) {
        d.always.clear();
        d.always_why_not = "Can't be always allowed: it uses one of your saved keys.".into();
    }
    // "Reads only" means nothing else happens.
    if effects.iter().any(|e| *e != Effect::Reads) {
        effects.retain(|e| *e != Effect::Reads);
    }
    effects.sort();
    effects.dedup();
    effects.reverse();
    d.tags = effects
        .iter()
        .map(|&kind| Tag {
            kind,
            label: kind.label().to_string(),
        })
        .collect();
    d.what = whats.join(" ");
    d.then = then(&effects, undo, runs);
    let mut all = crate::pyscan::Scan::default();
    for s in &scans {
        all.findings.extend(s.findings.iter().cloned());
    }
    d.advice = scripts::advise(
        &effects,
        (!scans.is_empty()).then_some(&all),
        contained,
        runs,
    );
    d
}

/// What happens after you answer.
fn then(effects: &[Effect], undo: Undo, runs: bool) -> String {
    let mut s = if runs {
        "If you allow, it runs once and what it prints goes back to the model, which carries on."
            .to_string()
    } else {
        "If you allow, it goes ahead and the model carries on with the result.".to_string()
    };
    let touches = effects.iter().any(|e| {
        matches!(
            e,
            Effect::Changes | Effect::Deletes | Effect::RunsCode | Effect::Unknown
        )
    });
    if touches {
        match undo {
            Undo::Branch => s.push_str(
                " Changes in the task folder stay on the task's own branch until you merge them.",
            ),
            Undo::Snapshot => s.push_str(
                " Forge keeps a copy of the folder first, so Undo on the task page can put files back.",
            ),
            Undo::None => {}
        }
    }
    if effects
        .iter()
        .any(|e| matches!(e, Effect::Installs | Effect::System))
    {
        s.push_str(" Installs and changes to this PC can't be undone by Forge.");
    } else if effects.contains(&Effect::Network) && !runs {
        s.push_str(" Anything sent over the internet can't be taken back.");
    }
    s.push_str(" If you refuse, the model is told no and tries another way or asks you.");
    s
}

fn short(s: &str, n: usize) -> String {
    crate::tools::truncate_middle(s.trim(), n)
}

/// `(headline, what it does, effects)` for one action.
fn action(a: &Action, workspace: &Path) -> (String, String, Vec<Effect>) {
    use Effect::*;
    let rel = |p: &Path| -> String {
        p.strip_prefix(workspace)
            .map(|r| r.display().to_string())
            .ok()
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| p.display().to_string())
    };
    match a {
        Action::Run(c) => {
            let (what, fx) = command_at(
                c,
                Some(Place {
                    workspace,
                    contained: false,
                }),
            );
            ("run a command".into(), what, fx)
        }
        Action::Contained(c) => {
            let (what, fx) = command_at(
                c,
                Some(Place {
                    workspace,
                    contained: true,
                }),
            );
            (
                "run a command in its container".into(),
                format!(
                    "In the task's container (Linux, no internet, sees only the task folder): {}",
                    lower_first(&what)
                ),
                fx,
            )
        }
        Action::Git(args) => {
            let (what, fx) = git(args);
            ("use git".into(), what, fx)
        }
        Action::ListDir(p) => (
            "look in a folder".into(),
            format!("Lists what is in {}.", rel(p)),
            vec![Reads],
        ),
        Action::ReadFile(p) => (
            "read a file".into(),
            format!("Reads {}.", rel(p)),
            vec![Reads],
        ),
        Action::WriteFile(p) => {
            let verb = if p.exists() {
                "Overwrites"
            } else {
                "Creates"
            };
            (
                "write a file".into(),
                format!("{verb} {}.", rel(p)),
                vec![Changes],
            )
        }
        Action::WebSearch(q) => (
            "search the web".into(),
            format!("Searches the web for \"{}\".", short(q, 120)),
            vec![Network],
        ),
        Action::WebFetch(u) => (
            "open a web page".into(),
            format!("Opens {} and reads the page.", short(u, 160)),
            vec![Network],
        ),
        Action::Act { method, url } => (
            "act on a website".into(),
            if method == "use" {
                format!(
                    "Clicks and types on {}, which can change things there, such as sending a form.",
                    short(url, 160)
                )
            } else {
                format!(
                    "Sends a {method} request to {}, which can change things on that site.",
                    short(url, 160)
                )
            },
            vec![Network, Changes],
        ),
        Action::UseSecret(n) => (
            "use a saved key".into(),
            format!("Uses your saved key '{n}'. The model never sees its value."),
            vec![Secret],
        ),
        Action::Recall(q) => (
            "look in memory".into(),
            format!("Looks up \"{}\" in Forge's memory.", short(q, 120)),
            vec![Reads],
        ),
        Action::Remember(f) => (
            "remember a fact".into(),
            format!("Adds \"{}\" to Forge's memory.", short(f, 160)),
            vec![Changes],
        ),
        Action::GenerateImage(p) => (
            "make a picture".into(),
            format!("Makes a picture of \"{}\".", short(p, 120)),
            vec![RunsCode],
        ),
        Action::Python(_) => (
            "run Python".into(),
            "Runs Python in the task's own container. It can change files in the folder the container is given."
                .into(),
            vec![RunsCode],
        ),
        Action::Schedule { when, ask } => (
            "add a schedule".into(),
            format!(
                "Adds a schedule that asks \"{}\" {when}.",
                short(ask, 120)
            ),
            vec![Changes],
        ),
        Action::AskCloud { model, question } => (
            "ask a cloud model".into(),
            format!(
                "Sends this task and the question \"{}\" to {model}, which costs a little money, within your cloud spend caps.",
                short(question, 160)
            ),
            vec![Network],
        ),
        Action::ListSchedules => (
            "list schedules".into(),
            "Lists the schedules Forge already has.".into(),
            vec![Reads],
        ),
        Action::ChangeSchedule { name, change } => (
            "change a schedule".into(),
            format!("Changes the schedule '{name}': {change}."),
            vec![Changes],
        ),
        Action::Connection {
            title,
            change: None,
            ..
        } => (
            format!("read {title}"),
            format!("Reads your {title} connection."),
            vec![Reads],
        ),
        Action::Connection {
            title,
            change: Some(what),
            ..
        } => (
            format!("change {title}"),
            format!("Changes something in your {title} connection: {what}"),
            vec![Changes],
        ),
        Action::Mcp {
            server,
            tool,
            read_only,
            ..
        } => (
            format!("use {tool} on {server}"),
            if *read_only {
                format!("Uses {tool} on your {server} MCP server, listed as read-only.")
            } else {
                format!("Uses {tool} on your {server} MCP server, which can change things there.")
            },
            vec![if *read_only { Reads } else { Changes }],
        ),
    }
}

/// Explain a shell command: what each part does, and its effects.
pub fn command(cmd: &str) -> (String, Vec<Effect>) {
    command_at(cmd, None)
}

/// Where a command runs, for reading the Python it is given: the task's
/// folder, and whether it runs in the task's container.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    pub workspace: &'a Path,
    pub contained: bool,
}

/// Python given inside the command: `python - <<EOF … EOF` or
/// `python -c "…"`.
/// `piece` is the part of the command as written, before its words were
/// joined back up, so the code keeps its own quotes.
fn inline_python(words: &[String], piece: &str, doc: Option<&Doc>) -> Option<String> {
    if !matches!(name_of(&words[0]).as_str(), "python" | "python3" | "py") {
        return None;
    }
    if let Some(d) = doc {
        return Some(d.body.clone());
    }
    let raw = self::words(piece);
    let i = raw.iter().position(|w| w == "-c")?;
    raw.get(i + 1).cloned()
}

/// As `command`, reading the Python the command is given as Python.
pub fn command_at(cmd: &str, place: Option<Place>) -> (String, Vec<Effect>) {
    let mut parts: Vec<String> = Vec::new();
    let mut fx: Vec<Effect> = Vec::new();
    let (_, docs) = heredoc::split_off(cmd);
    if has_substitution(cmd) {
        return (
            "Runs a command that builds part of itself from another command, so Forge can't tell what runs."
                .into(),
            vec![Effect::Unknown],
        );
    }
    let pieces = split(cmd);
    if pieces.is_empty() {
        return ("Runs an empty command.".into(), vec![Effect::Unknown]);
    }
    for (i, (piece, piped)) in pieces.iter().enumerate() {
        let doc = heredoc::doc_of(piece).and_then(|n| docs.get(n));
        let (body, out_file) = redirect(piece);
        let words = words(&body);
        if words.is_empty() {
            continue;
        }
        let (mut what, mut e) = if let Some(code) = inline_python(&words, piece, doc) {
            let lines = code.lines().filter(|l| !l.trim().is_empty()).count();
            let (ws, contained) =
                place.map_or((Path::new(""), false), |p| (p.workspace, p.contained));
            let scan = crate::pyscan::scan_code(&code, ws, contained);
            (
                format!(
                    "Runs a Python script written into the command ({lines} line{}). {}",
                    if lines == 1 { "" } else { "s" },
                    scan.inline()
                ),
                scan.effects(),
            )
        } else {
            let (w, mut e) = program(&words);
            match doc {
                Some(d) => {
                    let n = d.body.lines().count();
                    if !d.quoted && has_substitution(&d.body) {
                        e.push(Effect::Unknown);
                    }
                    (
                        format!(
                            "{}, fed {n} line{} of text written into the command",
                            w.trim_end_matches('.'),
                            if n == 1 { "" } else { "s" }
                        ),
                        e,
                    )
                }
                None => (w, e),
            }
        };
        if *piped && i > 0 {
            what = format!("passes the output to {}", short(&words[0], 40));
        }
        if let Some(f) = out_file {
            if f.eq_ignore_ascii_case("nul") || f == "/dev/null" {
                // Output thrown away: nothing written.
            } else {
                what = format!(
                    "{} and writes the output to {f}",
                    what.trim_end_matches('.')
                );
                e.push(Effect::Changes);
            }
        }
        parts.push(what);
        fx.extend(e);
    }
    let mut text = String::new();
    for (i, p) in parts.iter().enumerate() {
        let p = p.trim_end_matches('.');
        if i == 0 {
            text.push_str(p);
        } else if p.starts_with("passes the output") {
            text.push_str(", and ");
            text.push_str(p);
        } else {
            text.push_str(". Then it ");
            text.push_str(&lower_first(p));
        }
    }
    text.push('.');
    fx.sort();
    fx.dedup();
    (text, fx)
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Split on `&&`, `||`, `;`, `&` and `|`, outside quotes. Each piece says
/// whether it is fed by a pipe.
fn split(cmd: &str) -> Vec<(String, bool)> {
    let cmd = &heredoc::split_off(cmd).0;
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut piped = false;
    let chars: Vec<char> = cmd.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
        match (quote, c) {
            (Some(q), _) if c == q => {
                quote = None;
                cur.push(c);
            }
            (Some(_), _) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                cur.push(c);
            }
            // 2>&1 and >&2 are redirections, not separators.
            (None, '&') if prev == Some('>') => cur.push(c),
            (None, '&' | '|' | ';' | '\n' | '\r') => {
                let pipe = c == '|' && next != Some('|');
                if (c == '&' || c == '|') && next == Some(c) {
                    i += 1;
                }
                if !cur.trim().is_empty() {
                    out.push((cur.trim().to_string(), piped));
                }
                cur.clear();
                piped = pipe;
            }
            _ => cur.push(c),
        }
        i += 1;
    }
    if !cur.trim().is_empty() {
        out.push((cur.trim().to_string(), piped));
    }
    out
}

/// Take a `> file` or `>> file` off a piece, and `2>&1`-style bits.
fn redirect(piece: &str) -> (String, Option<String>) {
    let ws = words(piece);
    let mut body = Vec::new();
    let mut file = None;
    let mut i = 0;
    while i < ws.len() {
        let w = &ws[i];
        let bare = w.trim_start_matches(|c: char| c.is_ascii_digit());
        if bare.starts_with('>') {
            let target = bare.trim_start_matches('>');
            if target.starts_with('&') {
                // 2>&1
            } else if !target.is_empty() {
                file = Some(target.to_string());
            } else if let Some(t) = ws.get(i + 1) {
                file = Some(t.clone());
                i += 1;
            }
            // 2> file is errors only; still a file written.
        } else if w.starts_with("<<#") {
            // Text written into the command (see `heredoc`).
        } else if w == "<" {
            i += 1;
        } else {
            body.push(w.clone());
        }
        i += 1;
    }
    (body.join(" "), file)
}

/// Words, with quotes taken off.
fn words(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for c in s.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                any = true;
            }
            None if c.is_whitespace() => {
                if !cur.is_empty() || any {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            None => cur.push(c),
        }
    }
    if !cur.is_empty() || any {
        out.push(cur);
    }
    out
}

/// Arguments that are not switches (`/b`, `-la`).
fn plain(args: &[String]) -> Vec<&str> {
    args.iter()
        .map(String::as_str)
        .filter(|a| !a.starts_with('-') && !(a.starts_with('/') && a.len() <= 3))
        .collect()
}

fn has(args: &[String], flags: &[&str]) -> bool {
    args.iter().any(|a| {
        let l = a.to_ascii_lowercase();
        flags.iter().any(|f| l == *f)
    })
}

fn list(xs: &[&str]) -> String {
    match xs.len() {
        0 => String::new(),
        1 => xs[0].to_string(),
        _ => format!("{} and {}", xs[..xs.len() - 1].join(", "), xs[xs.len() - 1]),
    }
}

fn or_here(xs: &[&str], here: &str) -> String {
    if xs.is_empty() {
        here.to_string()
    } else {
        list(xs)
    }
}

/// Arguments that only ask a program for its version or help.
const PROBES: &[&str] = &["--version", "-version", "--help", "/?", "version"];

/// One program and its arguments.
#[allow(clippy::too_many_lines)] // a table of known programs
fn program(words: &[String]) -> (String, Vec<Effect>) {
    use Effect::*;
    let raw = &words[0];
    let name = raw
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(raw)
        .to_ascii_lowercase();
    let name = name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".com"))
        .unwrap_or(&name)
        .to_string();
    let args = &words[1..];
    // `python --version`, `git --help`, `dir /?`: a known program only
    // says what it is.
    if !args.is_empty()
        && args
            .iter()
            .all(|a| PROBES.contains(&a.to_ascii_lowercase().as_str()))
    {
        let (_, base) = program(&words[..1]);
        let unknown = base.contains(&Unknown) && base.contains(&RunsCode);
        if !unknown && !base.contains(&System) {
            let what = if args
                .iter()
                .any(|a| a.to_ascii_lowercase().contains("version"))
            {
                "version"
            } else {
                "help"
            };
            return (
                format!("Shows the {what} of {name}; changes nothing."),
                vec![Reads],
            );
        }
    }
    let p = plain(args);
    let sub = p
        .first()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match name.as_str() {
        "dir" | "ls" | "gci" | "get-childitem" => {
            let deep = has(args, &["/s", "-r", "-recurse"]);
            let what = match p.as_slice() {
                [] => "the task folder".to_string(),
                [one] if one.contains('*') || one.contains('?') => {
                    format!("the files matching {one} in the task folder")
                }
                xs => list(xs),
            };
            (
                format!(
                    "Lists the names of {what}{}",
                    if deep {
                        ", and in every folder under it."
                    } else {
                        "."
                    }
                ),
                vec![Reads],
            )
        }
        "tree" => ("Shows the folder tree.".into(), vec![Reads]),
        "type" | "cat" | "more" | "less" | "head" | "tail" | "get-content" | "gc" => (
            format!("Shows what is in {}.", or_here(&p, "the input")),
            vec![Reads],
        ),
        "rg" if args.iter().any(|a| a.starts_with("--pre")) => (
            "Searches files, running a helper program on each first.".into(),
            vec![RunsCode],
        ),
        "findstr" | "grep" | "rg" | "select-string" | "ag" => {
            let (pat, rest) = p.split_first().map(|(a, b)| (*a, b)).unwrap_or(("", &[]));
            (
                format!(
                    "Searches {} for \"{pat}\" and shows the lines that match.",
                    or_here(rest, "the input")
                ),
                vec![Reads],
            )
        }
        "find" if args.iter().any(|a| a.starts_with("-fprint") || a == "-fls") => (
            "Finds files and writes the list to a file.".into(),
            vec![Changes],
        ),
        "find"
            if args
                .iter()
                .any(|a| matches!(a.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir")) =>
        {
            (
                "Finds files and runs a command on each one it finds.".into(),
                vec![RunsCode],
            )
        }
        "find" if args.iter().any(|a| a == "-delete") => (
            format!(
                "Finds files under {} and {} each one it finds.",
                or_here(&p, "the task folder"),
                if args.iter().any(|a| a == "-delete") {
                    "deletes"
                } else {
                    "runs a command on"
                }
            ),
            vec![if args.iter().any(|a| a == "-delete") {
                Deletes
            } else {
                RunsCode
            }],
        ),
        "find" | "where" | "which" | "fd" | "locate" => {
            (format!("Looks for {}.", or_here(&p, "files")), vec![Reads])
        }
        "sort"
            if has(args, &["/o", "-o", "--output"])
                || args.iter().any(|a| a.starts_with("--output=")) =>
        {
            ("Sorts text and writes it to a file.".into(), vec![Changes])
        }
        "wc" | "sort" | "uniq" | "fc" | "diff" | "comp" | "cmp" | "measure-object" => (
            format!("Compares or counts {}.", or_here(&p, "the input")),
            vec![Reads],
        ),
        "echo" | "write-output" | "printf" => ("Prints some text.".into(), vec![Reads]),
        "cd" | "chdir" | "set-location" | "pushd" if !p.is_empty() => {
            (format!("Goes into the folder {}.", p[0]), vec![Reads])
        }
        "cd" | "chdir" | "pwd" | "set-location" | "pushd" | "popd" => {
            ("Shows or changes the current folder.".into(), vec![Reads])
        }
        "whoami" | "hostname" | "ver" | "systeminfo" | "uname" | "date" | "time" | "nvidia-smi"
        | "tasklist" | "ps" | "env" | "printenv" | "ipconfig" => {
            ("Shows information about this PC.".into(), vec![Reads])
        }
        "set" if p.is_empty() || !args.iter().any(|a| a.contains('=')) => {
            ("Shows environment settings.".into(), vec![Reads])
        }
        "set" | "export" => (
            "Sets an environment value for this command only.".into(),
            vec![Reads],
        ),
        "mkdir" | "md" | "new-item" | "ni" => (
            format!("Creates the folder {}.", or_here(&p, "named")),
            vec![Changes],
        ),
        "touch" => (format!("Creates or touches {}.", list(&p)), vec![Changes]),
        "copy" | "cp" | "xcopy" | "robocopy" | "copy-item" => {
            let mirror = has(args, &["/mir", "/purge"]);
            let (srcs, dst) = p.split_at(p.len().saturating_sub(1));
            (
                format!(
                    "Copies {} to {}{}",
                    or_here(srcs, "files"),
                    dst.first().copied().unwrap_or("another place"),
                    if mirror {
                        ", deleting files there that are not in the source."
                    } else {
                        ", replacing files with the same name."
                    }
                ),
                if mirror {
                    vec![Changes, Deletes]
                } else {
                    vec![Changes]
                },
            )
        }
        "move" | "mv" | "ren" | "rename" | "move-item" | "rename-item" => {
            let (srcs, dst) = p.split_at(p.len().saturating_sub(1));
            (
                format!(
                    "Moves or renames {} to {}.",
                    or_here(srcs, "files"),
                    dst.first().copied().unwrap_or("another name")
                ),
                vec![Changes],
            )
        }
        "del" | "erase" | "rm" | "remove-item" | "ri" | "rmdir" | "rd" | "unlink" => {
            let deep = has(args, &["/s", "-r", "-rf", "-fr", "-recurse"]);
            let quiet = has(args, &["/q", "-f", "-rf", "-fr", "-force"]);
            let mut s = format!("Deletes {}", or_here(&p, "files"));
            if deep {
                s.push_str(" and everything in the folders under it");
            }
            if quiet {
                s.push_str(", without asking");
            }
            s.push('.');
            (s, vec![Deletes])
        }
        "attrib" | "chmod" | "chown" | "icacls" | "takeown" => (
            format!(
                "Changes the permissions or attributes of {}.",
                or_here(&p, "files")
            ),
            vec![Changes],
        ),
        "sed" if has(args, &["-i"]) || args.iter().any(|a| a.starts_with("-i")) => (
            format!("Edits {} in place.", or_here(&p[1.min(p.len())..], "files")),
            vec![Changes],
        ),
        // sed scripts can write files (w) or run commands (e), and awk can
        // run commands: only plain sed reshaping counts as reading.
        "sed" if !p.first().is_some_and(|s| s.contains(['w', 'W', 'e'])) => {
            ("Reshapes text and prints the result.".into(), vec![Reads])
        }
        "cut" | "tr" | "jq" => ("Reshapes text and prints the result.".into(), vec![Reads]),
        "sed" | "awk" | "gawk" => (
            format!("Runs a {name} program over text; it can write files or run other commands."),
            vec![RunsCode],
        ),
        "curl" | "wget" | "invoke-webrequest" | "iwr" | "invoke-restmethod" | "irm" => {
            let url = p
                .iter()
                .find(|a| a.contains("://"))
                .copied()
                .unwrap_or("a web address");
            let saves = has(args, &["-o", "-O", "--output", "-outfile"]) || name == "wget";
            let sends = has(
                args,
                &["-d", "--data", "-x", "-f", "--form", "-method", "-body"],
            );
            let mut fx = vec![Network];
            if saves {
                fx.push(Changes);
            }
            (
                format!(
                    "{} {url}{}",
                    if sends { "Sends data to" } else { "Downloads" },
                    if saves {
                        " and saves it to a file."
                    } else {
                        "."
                    }
                ),
                fx,
            )
        }
        "ping" | "tracert" | "traceroute" | "nslookup" => (
            format!(
                "Checks the network connection to {}.",
                or_here(&p, "a host")
            ),
            vec![Network],
        ),
        "ssh" | "scp" | "rsync" | "sftp" => (
            format!(
                "Connects to another computer ({}).",
                or_here(&p, "a remote host")
            ),
            vec![Network, RunsCode],
        ),
        "git" => git(args),
        "pip" | "pip3" | "uv" | "poetry" | "conda" | "pipx" => match sub.as_str() {
            "install" | "add" | "sync" => {
                let pkgs: Vec<&str> = p.iter().skip(1).copied().filter(|a| *a != "pip").collect();
                (
                    format!(
                        "Downloads and installs the Python package{} {}.",
                        if pkgs.len() == 1 { "" } else { "s" },
                        or_here(&pkgs, "listed")
                    ),
                    vec![Network, Installs],
                )
            }
            "uninstall" | "remove" => (
                format!("Removes the Python package {}.", list(&p[1..])),
                vec![Installs],
            ),
            "list" | "show" | "freeze" | "--version" => {
                ("Lists the installed Python packages.".into(), vec![Reads])
            }
            "run" if name == "uv" => uv_run(args),
            "run" if args.len() > 1 => program(&args[1..]),
            "tool" if name == "uv" && p.get(1).is_some_and(|w| *w == "run") => (
                format!(
                    "Downloads if needed and runs the Python tool {}.",
                    or_here(&p[2..], "named")
                ),
                vec![Network, RunsCode],
            ),
            _ => (format!("Runs {name} {sub}."), vec![Unknown]),
        },
        "uvx" => (
            format!(
                "Downloads if needed and runs the Python tool {}.",
                or_here(&p, "named")
            ),
            vec![Network, RunsCode],
        ),
        "npm" | "pnpm" | "yarn" | "bun" => match sub.as_str() {
            "install" | "i" | "ci" | "add" | "" => (
                format!(
                    "Downloads and installs the JavaScript packages {}.",
                    if p.len() > 1 {
                        list(&p[1..])
                    } else {
                        "the project lists".into()
                    }
                ),
                vec![Network, Installs],
            ),
            "run" | "test" | "start" | "exec" | "x" => (
                format!(
                    "Runs the project's \"{}\" script from package.json.",
                    if sub == "run" {
                        p.get(1).copied().unwrap_or("")
                    } else {
                        &sub
                    }
                ),
                vec![RunsCode],
            ),
            "ls" | "list" | "outdated" | "view" => {
                ("Lists the JavaScript packages.".into(), vec![Reads])
            }
            _ => (format!("Runs {name} {sub}."), vec![Unknown]),
        },
        "npx" => (
            format!("Downloads if needed and runs {}.", or_here(&p, "a package")),
            vec![Network, RunsCode],
        ),
        "cargo" => match sub.as_str() {
            "build" | "check" | "clippy" => (
                "Builds the Rust project; it may download its crates first.".into(),
                vec![RunsCode],
            ),
            "test" | "run" | "bench" => (
                format!(
                    "Builds and runs the Rust project's {}.",
                    if sub == "run" { "program" } else { "tests" }
                ),
                vec![RunsCode],
            ),
            "fmt" => ("Reformats the Rust code.".into(), vec![Changes]),
            "install" | "add" => (
                "Downloads and installs Rust crates.".into(),
                vec![Network, Installs],
            ),
            "clean" => ("Deletes the Rust build folder.".into(), vec![Deletes]),
            _ => (format!("Runs cargo {sub}."), vec![Unknown]),
        },
        "python" | "python3" | "py" | "pythonw" => python(args),
        "pytest" | "unittest" | "tox" | "nox" => ("Runs the Python tests.".into(), vec![RunsCode]),
        "node" | "deno" | "ruby" | "perl" | "php" | "java" | "dotnet" | "go" | "make" | "cmake"
        | "gradle" | "mvn" | "msbuild" | "ninja" => (
            format!(
                "Runs {name}{}. It can do whatever that program or script does.",
                p.first().map(|f| format!(" with {f}")).unwrap_or_default()
            ),
            vec![RunsCode],
        ),
        "powershell" | "pwsh" | "cmd" | "bash" | "sh" | "zsh" | "wsl" => {
            // The inner command, if given with -c / /c / -Command.
            let inner = args
                .iter()
                .position(|a| {
                    let l = a.to_ascii_lowercase();
                    l == "-c" || l == "/c" || l == "/k" || l == "-command"
                })
                .map(|i| args[i + 1..].join(" "))
                .filter(|s| !s.trim().is_empty());
            match inner {
                Some(c) => {
                    let (w, fx) = command(&c);
                    (format!("Starts {name} to run: {}", lower_first(&w)), fx)
                }
                None => (
                    format!(
                        "Starts {name}{}.",
                        p.first()
                            .map(|f| format!(" to run {f}"))
                            .unwrap_or_default()
                    ),
                    vec![RunsCode],
                ),
            }
        }
        "winget" | "choco" | "scoop" | "apt" | "apt-get" | "brew" | "msiexec" => (
            format!(
                "Installs or changes software on this PC ({name} {}).",
                list(&p)
            ),
            vec![Network, Installs, System],
        ),
        "shutdown"
        | "reg"
        | "regedit"
        | "sc"
        | "net"
        | "netsh"
        | "setx"
        | "taskkill"
        | "kill"
        | "format"
        | "diskpart"
        | "bcdedit"
        | "schtasks"
        | "sudo"
        | "runas"
        | "stop-process"
        | "set-executionpolicy" => (
            format!("Changes settings of this PC itself ({name})."),
            vec![System],
        ),
        "start" | "explorer" | "open" | "xdg-open" | "start-process" => (
            format!("Opens {} in its own window.", or_here(&p, "a program")),
            vec![RunsCode],
        ),
        "timeout" | "sleep" | "pause" | "cls" | "clear" | "title" | "rem" | "true" | "exit" => (
            "Waits or tidies the console; changes nothing.".into(),
            vec![Reads],
        ),
        _ if name.ends_with(".bat")
            || name.ends_with(".cmd")
            || name.ends_with(".ps1")
            || name.ends_with(".sh") =>
        {
            (
                format!("Runs the script {raw}. Forge can't see what it does."),
                vec![RunsCode, Unknown],
            )
        }
        _ if name.ends_with(".py") => python(words),
        _ => (
            format!("Runs {raw}, a program Forge does not know, so it can't say what it does."),
            vec![RunsCode, Unknown],
        ),
    }
}

/// `uv run [options] program ...`: what the program does, run through uv.
fn uv_run(args: &[String]) -> (String, Vec<Effect>) {
    use Effect::*;
    // Options that take a value, as `--python 3.12` or `-p 3.12`.
    const WITH_VALUE: &[&str] = &[
        "--python",
        "-p",
        "--with",
        "--project",
        "--directory",
        "--env-file",
        "--extra",
        "--group",
        "--index",
        "--from",
        "--with-requirements",
        "--package",
    ];
    let mut i = args
        .iter()
        .position(|a| a.eq_ignore_ascii_case("run"))
        .map_or(args.len(), |r| r + 1);
    let mut python = None;
    let mut extra = false;
    while i < args.len() && args[i].starts_with('-') {
        let a = args[i].to_ascii_lowercase();
        let (flag, inline) = a
            .split_once('=')
            .map_or((a.as_str(), None), |(f, v)| (f, Some(v)));
        if flag == "--with" || flag == "--with-requirements" {
            extra = true;
        }
        if WITH_VALUE.contains(&flag) {
            let v = inline
                .map(str::to_string)
                .or_else(|| args.get(i + 1).cloned());
            if flag == "--python" || flag == "-p" {
                python = v;
            }
            if inline.is_none() {
                i += 1;
            }
        }
        i += 1;
    }
    if i >= args.len() {
        return (
            "Runs the project's Python program through uv.".into(),
            vec![RunsCode],
        );
    }
    let (what, mut fx) = program(&args[i..]);
    let mut how = String::from("Through uv");
    if let Some(v) = python {
        how.push_str(&format!(" with Python {v}"));
    }
    if extra {
        how.push_str(", downloading the extra packages it names");
        fx.push(Network);
    }
    (format!("{how}: {}", lower_first(&what)), fx)
}

fn python(args: &[String]) -> (String, Vec<Effect>) {
    use Effect::*;
    let p = plain(args);
    if has(args, &["--version", "-v", "-V"]) && p.is_empty() {
        return ("Shows the Python version.".into(), vec![Reads]);
    }
    if let Some(i) = args.iter().position(|a| a == "-m") {
        let module = args.get(i + 1).map(String::as_str).unwrap_or("");
        return match module {
            "pip" => {
                let (w, fx) = program(&args[i + 1..]);
                (w, fx)
            }
            "pytest" | "unittest" => ("Runs the Python tests.".into(), vec![RunsCode]),
            "py_compile" | "compileall" | "tabnanny" => (
                format!(
                    "Checks {} for Python syntax errors; it only reads the code.",
                    or_here(&plain(&args[i + 2..]), "the Python files")
                ),
                vec![Reads],
            ),
            "venv" => (
                "Creates a Python virtual environment folder.".into(),
                vec![Changes],
            ),
            "http.server" => (
                "Starts a small web server for this folder.".into(),
                vec![RunsCode],
            ),
            m => (
                format!("Runs the Python module {m}. It can do whatever that module does."),
                vec![RunsCode],
            ),
        };
    }
    if has(args, &["-c"]) {
        return (
            "Runs a line of Python code. It can do whatever that code does.".into(),
            vec![RunsCode],
        );
    }
    match p.iter().find(|a| a.ends_with(".py")) {
        Some(script) => (
            format!("Runs the Python script {script}. It can read and change files, as the script is written to."),
            vec![RunsCode],
        ),
        None => ("Starts Python.".into(), vec![RunsCode]),
    }
}

/// Explain git arguments.
pub fn git(args: &[String]) -> (String, Vec<Effect>) {
    use Effect::*;
    let sub = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let rest: Vec<&str> = args
        .iter()
        .skip_while(|a| a.to_ascii_lowercase() != sub)
        .skip(1)
        .map(String::as_str)
        .collect();
    let named: Vec<&str> = rest
        .iter()
        .copied()
        .filter(|a| !a.starts_with('-'))
        .collect();
    let flag = |f: &str| rest.contains(&f);
    match sub.as_str() {
        "status" | "log" | "diff" | "show" | "blame" | "shortlog" | "describe" | "rev-parse"
        | "ls-files" | "grep" => (
            format!("Shows the project's git {sub}; changes nothing."),
            vec![Reads],
        ),
        "branch" if named.is_empty() => ("Lists the git branches.".into(), vec![Reads]),
        "branch" if flag("-D") || flag("-d") => (
            format!("Deletes the branch {}.", list(&named)),
            vec![Deletes],
        ),
        "branch" => (
            format!("Creates the branch {}.", list(&named)),
            vec![Changes],
        ),
        "add" => (
            format!(
                "Marks {} to go in the next commit.",
                or_here(&named, "changes")
            ),
            vec![Changes],
        ),
        "commit" => {
            let msg = rest
                .iter()
                .position(|a| *a == "-m")
                .and_then(|i| rest.get(i + 1))
                .map(|m| format!(" with the message \"{}\"", short(m, 100)))
                .unwrap_or_default();
            (
                format!("Saves the marked changes as a commit{msg}."),
                vec![Changes],
            )
        }
        "checkout" | "switch" | "restore" if flag("--") || sub == "restore" => (
            format!(
                "Throws away uncommitted changes to {}.",
                or_here(&named, "files")
            ),
            vec![Deletes],
        ),
        "checkout" | "switch" => (
            format!("Switches to {}.", or_here(&named, "another branch")),
            vec![Changes],
        ),
        "merge" | "rebase" | "cherry-pick" | "revert" | "am" | "apply" => (
            format!(
                "Brings changes from {} into this branch.",
                or_here(&named, "another commit")
            ),
            vec![Changes],
        ),
        "reset" if flag("--hard") => (
            "Throws away every uncommitted change and moves the branch back.".into(),
            vec![Deletes],
        ),
        "reset" => (
            "Unmarks changes or moves the branch back, keeping files.".into(),
            vec![Changes],
        ),
        "clean" => ("Deletes files git is not tracking.".into(), vec![Deletes]),
        "rm" => (
            format!("Deletes {} and records it in git.", list(&named)),
            vec![Deletes],
        ),
        "mv" => (
            format!("Moves {} and records it in git.", list(&named)),
            vec![Changes],
        ),
        "stash" => match named.first().copied() {
            Some("drop") | Some("clear") => ("Throws away stashed changes.".into(), vec![Deletes]),
            Some("list") | Some("show") => ("Lists stashed changes.".into(), vec![Reads]),
            _ => (
                "Puts uncommitted changes aside, or brings them back.".into(),
                vec![Changes],
            ),
        },
        "tag" if named.is_empty() => ("Lists the tags.".into(), vec![Reads]),
        "tag" => (format!("Adds the tag {}.", list(&named)), vec![Changes]),
        "push" => {
            let force = flag("--force") || flag("-f") || flag("--force-with-lease");
            (
                format!(
                    "Sends this branch's commits to {}{}",
                    or_here(&named, "the remote"),
                    if force {
                        ", overwriting what is there."
                    } else {
                        ", where other people and services can see them."
                    }
                ),
                if force {
                    vec![Network, Deletes]
                } else {
                    vec![Network, Changes]
                },
            )
        }
        "pull" => (
            "Downloads new commits and merges them into this branch.".into(),
            vec![Network, Changes],
        ),
        "fetch" => (
            "Downloads new commits without changing your files.".into(),
            vec![Network],
        ),
        "clone" => (
            format!("Downloads a copy of {}.", or_here(&named, "a repository")),
            vec![Network, Changes],
        ),
        "remote" if named.is_empty() || named[0] == "-v" => {
            ("Lists the remotes.".into(), vec![Reads])
        }
        "config" if rest.len() <= 1 || flag("--get") || flag("--list") || flag("-l") => {
            ("Shows git settings.".into(), vec![Reads])
        }
        "config" | "remote" => (format!("Changes git's {sub} settings."), vec![Changes]),
        "" => ("Runs git with no command.".into(), vec![Reads]),
        _ => (format!("Runs git {sub}."), vec![Unknown]),
    }
}

/// `$(…)`, backticks and `<(…)` run another command to build this one.
fn has_substitution(cmd: &str) -> bool {
    let (shell, docs) = heredoc::split_off(cmd);
    let subs =
        |t: &str| t.contains("$(") || t.contains('`') || t.contains("<(") || t.contains(">(");
    // Python given in `python -c "…"` is Python, not shell.
    let shell_only: String = split_quoted_python(&shell);
    subs(&shell_only)
        || docs
            .iter()
            .any(|d| !d.quoted && (d.body.contains("$(") || d.body.contains('`')))
}

/// The shell text with the code of `python -c '…'` blanked, when it is in
/// single quotes (the shell leaves those as they are).
fn split_quoted_python(shell: &str) -> String {
    let Some(at) = shell.find("-c '") else {
        return shell.to_string();
    };
    let before = &shell[..at];
    let prog = before.rsplit(['&', '|', ';']).next().unwrap_or(before);
    if !prog.trim_start().to_ascii_lowercase().starts_with("python")
        && !prog.trim_start().starts_with("py ")
    {
        return shell.to_string();
    }
    let rest = &shell[at + 4..];
    match rest.find('\'') {
        Some(end) => format!("{before}-c ''{}", split_quoted_python(&rest[end + 1..])),
        None => shell.to_string(),
    }
}

/// Could this argument point outside the task's folder? Strict: anything
/// that might is treated as if it does.
fn escapes(token: &str) -> bool {
    let t = token.trim();
    if t.is_empty() {
        return false;
    }
    // cmd.exe switches: /b, /s, /c:text.
    if let Some(rest) = t.strip_prefix('/') {
        let letters: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphabetic() || *c == '?')
            .collect();
        if !letters.is_empty() && letters.len() <= 2 {
            let after = &rest[letters.len()..];
            if after.is_empty() {
                return false;
            }
            if let Some(v) = after.strip_prefix(':') {
                return value_escapes(v);
            }
        }
        return true;
    }
    // -o, --output=file, -ofile.
    if t.starts_with('-') {
        if let Some((_, v)) = t.split_once('=') {
            return value_escapes(v);
        }
        let v = t
            .trim_start_matches('-')
            .trim_start_matches(|c: char| c.is_ascii_alphabetic());
        return value_escapes(v);
    }
    value_escapes(t)
}

fn value_escapes(v: &str) -> bool {
    let v = v.trim();
    if v.is_empty() {
        return false;
    }
    let b = v.as_bytes();
    v.starts_with('/')
        || v.starts_with('\\')
        || v.starts_with('~')
        || v.contains("..")
        || v.contains('%')
        || v.contains('$')
        || v.contains("://")
        || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        || v.to_ascii_uppercase().starts_with("HKLM")
        || v.to_ascii_uppercase().starts_with("HKCU")
}

/// Does every path, folder and file the command names stay inside the
/// task's folder? No absolute paths, drive letters, `..`, `~`, environment
/// values or web addresses.
pub fn stays_inside(cmd: &str) -> bool {
    if has_substitution(cmd) {
        return false;
    }
    split(cmd).iter().all(|(piece, _)| {
        let (body, out) = redirect(piece);
        let ws = words(&body);
        let target_ok = match out.as_deref() {
            None => true,
            Some(f) if f.eq_ignore_ascii_case("nul") || f == "/dev/null" => true,
            Some(f) => !value_escapes(f),
        };
        let program_ok = ws.first().is_none_or(|w| !escapes(w) || program_path_ok(w));
        target_ok && program_ok && ws.iter().skip(1).all(|w| !escapes(w))
    })
}

/// The program itself may be named by its full path, such as
/// `C:\...\WindowsApps\python.exe`: running a program Forge knows by
/// name is not reaching into another folder. Never with `..`, `~`,
/// environment values or a web address, and never a program Forge doesn't
/// know.
fn program_path_ok(w: &str) -> bool {
    if w.contains("..")
        || w.contains('%')
        || w.contains('$')
        || w.contains('~')
        || w.contains("://")
    {
        return false;
    }
    let (_, fx) = program(&[w.to_string()]);
    !fx.contains(&Effect::Unknown)
}

/// A command that only reads, inside the task's folder.
pub fn read_only(cmd: &str) -> bool {
    let (_, fx) = command(cmd);
    fx == [Effect::Reads] && stays_inside(cmd)
}

/// A command that only reads and changes files, inside the task's folder:
/// nothing deleted, nothing run, nothing sent or fetched.
pub fn only_in_folder(cmd: &str) -> bool {
    let (_, fx) = command(cmd);
    !fx.is_empty()
        && fx
            .iter()
            .all(|e| matches!(e, Effect::Reads | Effect::Changes))
        && stays_inside(cmd)
}

/// Programs whose second word says what they do: `git status`, `pip list`.
const TWO_WORD: &[&str] = &[
    "git", "pip", "pip3", "uv", "poetry", "conda", "npm", "pnpm", "yarn", "bun", "cargo", "dotnet",
    "go",
];

/// What kind of command each part is, for "Always allow": `dir`,
/// `git status`, `python -m pytest`, `python build_report.py`.
pub fn kinds(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (piece, _) in split(cmd) {
        let (body, _) = redirect(&piece);
        let ws = words(&body);
        let Some(first) = ws.first() else { continue };
        let name = name_of(first);
        let args: Vec<&str> = ws[1..].iter().map(String::as_str).collect();
        let first_plain = args
            .iter()
            .find(|a| !a.starts_with('-') && !a.starts_with('/'));
        let kind = if TWO_WORD.contains(&name.as_str()) {
            match first_plain {
                Some(sub) => format!("{name} {}", sub.to_ascii_lowercase()),
                None => name,
            }
        } else if matches!(name.as_str(), "python" | "python3" | "py") {
            if let Some(i) = args.iter().position(|a| *a == "-m") {
                format!("{name} -m {}", args.get(i + 1).copied().unwrap_or(""))
            } else if args.contains(&"-c") {
                format!("{name} -c")
            } else {
                match first_plain {
                    Some(script) => format!("{name} {script}"),
                    None => name,
                }
            }
        } else {
            name
        };
        if !out.contains(&kind) {
            out.push(kind);
        }
    }
    out
}

/// The kinds an "Always allow" button may offer for this command: none
/// when it deletes, installs, uses the internet or a key, changes the PC,
/// can't be read, or names anything outside the task's folder.
pub fn always_offer(cmd: &str) -> Vec<String> {
    if always_why_not(cmd).is_some() {
        return Vec::new();
    }
    kinds(cmd)
}

/// Why a command can't be always allowed, in a sentence for the card, or
/// None when it can.
pub fn always_why_not(cmd: &str) -> Option<String> {
    let (_, fx) = command(cmd);
    let why = if fx.contains(&Effect::Unknown) || fx.is_empty() {
        "Forge can't tell what it does"
    } else if fx.contains(&Effect::Deletes) {
        "it deletes files"
    } else if fx.contains(&Effect::System) {
        "it changes this PC's settings"
    } else if fx.contains(&Effect::Installs) {
        "it installs software"
    } else if fx.contains(&Effect::Network) {
        "it uses the internet"
    } else if !stays_inside(cmd) {
        "it names a place outside the task folder"
    } else {
        return None;
    };
    Some(format!("Can't be always allowed: {why}."))
}

/// A program's plain name: `C:\...\python.exe` is `python`.
fn name_of(w: &str) -> String {
    let n = w
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(w)
        .to_ascii_lowercase();
    n.strip_suffix(".exe").unwrap_or(&n).to_string()
}

/// The programs a command runs, by plain name.
pub fn programs(cmd: &str) -> Vec<String> {
    split(cmd)
        .iter()
        .filter_map(|(piece, _)| words(&redirect(piece).0).first().map(|w| name_of(w)))
        .collect()
}

/// The folders a command moves into with `cd` or `pushd`, as written.
pub fn cd_targets(cmd: &str) -> Vec<String> {
    split(cmd)
        .iter()
        .filter_map(|(piece, _)| {
            let ws = words(&redirect(piece).0);
            let first = ws.first().map(|w| name_of(w))?;
            if first != "cd" && first != "pushd" && first != "chdir" {
                return None;
            }
            ws[1..]
                .iter()
                .rev()
                .find(|a| !a.starts_with('/') && !a.starts_with('-'))
                .cloned()
        })
        .collect()
}

/// A command that only runs Python and its tools (python, pip, uv,
/// pytest), with echo between: it belongs in the task's container.
pub fn python_only(cmd: &str) -> bool {
    let progs = programs(cmd);
    let py = |p: &str| {
        p.starts_with("python")
            || matches!(
                p,
                "py" | "pip" | "pip3" | "uv" | "uvx" | "pytest" | "ruff" | "mypy"
            )
    };
    progs.iter().any(|p| py(p)) && progs.iter().all(|p| py(p) || p == "echo")
}

/// The first entry of your dangerous list that the command uses. A single
/// word matches a program or argument (`del`, `reg`, `-EncodedCommand`);
/// an entry with a space or `|` matches anywhere in the command (`| iex`).
pub fn danger_word(cmd: &str, danger: &[String]) -> Option<String> {
    // Python given in the command is Python: `del x[0]` is not a delete.
    let low = shell_text(cmd).to_ascii_lowercase();
    let tokens: Vec<String> = split(&low)
        .iter()
        .flat_map(|(p, _)| words(p))
        .flat_map(|w| [name_of(&w), w])
        .collect();
    danger
        .iter()
        .map(|d| d.trim())
        .filter(|d| !d.is_empty())
        .find(|d| {
            let d = d.to_ascii_lowercase();
            if d.contains(char::is_whitespace) || d.contains('|') {
                low.contains(&d)
            } else {
                tokens.contains(&d)
            }
        })
        .map(str::to_string)
}

/// A command Forge doesn't know, made harmless by your safe list: each
/// part is a program on the list (`where`), or asks one only for things on
/// it (`poetry show`, `node --version`). Switches must be on the list too.
/// Nothing written, nothing named outside the folder. The caller checks
/// the programs aren't files the task wrote. Parts Forge knows only read
/// count when `reads_ok` (your read-only rule is on).
pub fn safe_by_words(cmd: &str, safe: &[String], reads_ok: bool) -> bool {
    let safe: Vec<String> = safe.iter().map(|w| w.trim().to_ascii_lowercase()).collect();
    let on = |w: &str| safe.iter().any(|s| *s == w.to_ascii_lowercase());
    if has_substitution(cmd) || !stays_inside(cmd) {
        return false;
    }
    let pieces = split(cmd);
    !pieces.is_empty()
        && pieces.iter().all(|(piece, _)| {
            let (body, out) = redirect(piece);
            if out.is_some_and(|f| !f.eq_ignore_ascii_case("nul") && f != "/dev/null") {
                return false;
            }
            let ws = words(&body);
            let Some(first) = ws.first() else { return true };
            let (_, fx) = program(&ws);
            if fx == [Effect::Reads] {
                return reads_ok;
            }
            if !fx.contains(&Effect::Unknown)
                || fx
                    .iter()
                    .any(|e| !matches!(e, Effect::Unknown | Effect::RunsCode))
            {
                return false;
            }
            let args = &ws[1..];
            let switches_ok = args
                .iter()
                .filter(|a| a.starts_with('-') || a.starts_with('/'))
                .all(|a| on(a));
            let sub = args
                .iter()
                .find(|a| !a.starts_with('-') && !a.starts_with('/'));
            switches_ok
                && (on(&name_of(first))
                    || sub.is_some_and(|a| on(a))
                    || (!args.is_empty() && args.iter().all(|a| on(a))))
        })
}

/// A command in the grey middle: Forge can't tell what it does, but it
/// stays in the folder and nothing known about it is risky. Your check
/// model may decide these.
pub fn grey(cmd: &str) -> bool {
    let (_, fx) = command(cmd);
    fx.contains(&Effect::Unknown)
        && fx
            .iter()
            .all(|e| matches!(e, Effect::Reads | Effect::Unknown | Effect::RunsCode))
        && !has_substitution(cmd)
        && stays_inside(cmd)
}

/// The model's reason for a call: its `why` argument, or else what it
/// wrote just before the call.
pub fn reason(arguments: &serde_json::Value, said_before: &str) -> String {
    let why = arguments
        .get("why")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let pick = if why.is_empty() {
        said_before.trim()
    } else {
        why
    };
    let one: String = pick.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::tools::truncate_middle(&one, 300)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn run(c: &str) -> Details {
        details(
            &[Action::Run(c.into())],
            &PathBuf::from("/work/reports"),
            Undo::Snapshot,
        )
    }

    #[test]
    fn python_written_into_the_command_is_read_as_python() {
        let cmd = "cd /work && python - <<'EOF'\nimport sys\nsys.path.insert(0, 'tests')\nimport json\nprev = {'drives': {'G:': 1}}\ndel prev['drives']['G:']\ntry:\n    print(prev)\nexcept Exception as e:\n    print(repr(e))\nEOF";
        let d = details(
            &[Action::Contained(cmd.into())],
            &PathBuf::from("/nowhere-forge-test"),
            Undo::Snapshot,
        );
        assert!(!d.what.contains("does not know"), "{}", d.what);
        assert!(
            d.what.contains("Python script written into the command"),
            "{}",
            d.what
        );
        assert!(!kinds(&d).contains(&Effect::Deletes), "{:?}", d.tags);
        assert!(!kinds(&d).contains(&Effect::Unknown), "{:?}", d.tags);
        assert_eq!(d.advice.level, "ok", "{:?}", d.advice);
        // `del` in Python is not the del command on your dangerous list.
        assert_eq!(danger_word(cmd, &["del".to_string()]), None);
        assert_eq!(
            danger_word("del notes.txt", &["del".to_string()]),
            Some("del".into())
        );
        // A deleting script in the command still says so.
        let (what, fx) = command("python -c \"import shutil; shutil.rmtree('out')\"");
        assert!(fx.contains(&Effect::Deletes), "{what}");
    }

    fn kinds(d: &Details) -> Vec<Effect> {
        d.tags.iter().map(|t| t.kind).collect()
    }

    #[test]
    fn uv_run_says_what_it_runs() {
        let (w, fx) = command(
            "uv run --python 3.12 python -m py_compile disk_check/tool.py && echo SYNTAX_OK",
        );
        assert!(
            w.starts_with(
                "Through uv with Python 3.12: checks disk_check/tool.py for Python syntax errors"
            ),
            "{w}"
        );
        assert!(!fx.contains(&Effect::Unknown), "{fx:?}");
        let (w, fx) = command("uv run --with pandas script.py");
        assert!(
            w.contains("downloading the extra packages") && w.contains("script.py"),
            "{w}"
        );
        assert!(fx.contains(&Effect::Network));
        let (w, _) = command("uvx ruff check .");
        assert!(w.contains("Python tool ruff"), "{w}");
    }

    #[test]
    fn python_commands_are_known() {
        assert!(python_only(
            "uv run --python 3.12 python -m py_compile t.py && echo OK"
        ));
        assert!(python_only("pip install pandas"));
        assert!(python_only("python3.12 tool.py"));
        assert!(!python_only("dir && python t.py"));
        assert!(!python_only("winget install Python.Python.3.12"));
    }

    #[test]
    fn container_commands_say_where_they_run() {
        let d = details(
            &[Action::Contained("python -m py_compile tool.py".into())],
            &PathBuf::from("/work"),
            Undo::Snapshot,
        );
        assert_eq!(d.headline, "run a command in its container");
        assert!(d.what.contains("no internet"), "{}", d.what);
    }

    #[test]
    fn listing_python_files_only_reads() {
        let d = run("dir /b *.py");
        assert_eq!(d.headline, "run a command");
        assert_eq!(d.command, "dir /b *.py");
        assert_eq!(
            d.what,
            "Lists the names of the files matching *.py in the task folder."
        );
        assert_eq!(kinds(&d), vec![Effect::Reads]);
        assert_eq!(d.tags[0].label, "Reads only");
        assert_eq!(d.folder, "/work/reports");
        assert!(d.then.starts_with("If you allow, it runs once"));
        assert!(!d.then.contains("Undo"), "nothing to undo: {}", d.then);
        assert!(d.then.contains("If you refuse"));
    }

    #[test]
    fn deleting_says_so_and_how_to_undo() {
        let d = run("del /s /q build\\*");
        assert_eq!(
            d.what,
            "Deletes build\\* and everything in the folders under it, without asking."
        );
        assert_eq!(d.worst(), Some(Effect::Deletes));
        assert!(d.then.contains("Undo on the task page"));
        let d = run("rm -rf target");
        assert_eq!(kinds(&d), vec![Effect::Deletes]);
    }

    #[test]
    fn installs_use_the_internet_and_cannot_be_undone() {
        let d = run("pip install openpyxl");
        assert_eq!(
            d.what,
            "Downloads and installs the Python package openpyxl."
        );
        assert_eq!(kinds(&d), vec![Effect::Installs, Effect::Network]);
        assert!(d.then.contains("can't be undone"));
        let (w, _) = command("python -m pip install -r requirements.txt");
        assert!(w.starts_with("Downloads and installs"), "{w}");
    }

    #[test]
    fn compound_commands_and_redirects() {
        let (w, fx) = command("cd src && findstr /s \"TODO\" *.py > todo.txt");
        assert_eq!(
            w,
            "Goes into the folder src. Then it searches *.py for \"TODO\" and shows the lines that match and writes the output to todo.txt."
        );
        assert!(fx.contains(&Effect::Changes));
        let (w, fx) = command("type notes.txt | findstr error 2>&1");
        assert_eq!(
            w,
            "Shows what is in notes.txt, and passes the output to findstr."
        );
        assert_eq!(fx, vec![Effect::Reads]);
        let (_, fx) = command("dir > nul");
        assert_eq!(fx, vec![Effect::Reads]);
    }

    #[test]
    fn unknown_programs_are_said_to_be_unknown() {
        let d = run("frobnicate --all");
        assert!(d.what.contains("Forge does not know"));
        assert_eq!(d.worst(), Some(Effect::Unknown));
        let (w, fx) = command("powershell -Command Remove-Item -Recurse old");
        assert!(
            w.starts_with("Starts powershell to run: deletes old"),
            "{w}"
        );
        assert!(fx.contains(&Effect::Deletes));
    }

    #[test]
    fn git_commands() {
        let g = |a: &[&str]| git(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(g(&["status"]).1, vec![Effect::Reads]);
        assert_eq!(g(&["reset", "--hard", "HEAD~1"]).1, vec![Effect::Deletes]);
        assert_eq!(
            g(&["commit", "-m", "Fix the report"]).0,
            "Saves the marked changes as a commit with the message \"Fix the report\"."
        );
        assert_eq!(
            g(&["push", "origin", "main"]).1,
            vec![Effect::Network, Effect::Changes]
        );
        assert_eq!(
            g(&["push", "--force"]).1,
            vec![Effect::Network, Effect::Deletes]
        );
        let d = details(
            &[Action::Git(vec![
                "checkout".into(),
                "-b".into(),
                "fix".into(),
            ])],
            &PathBuf::from("/w"),
            Undo::Branch,
        );
        assert_eq!(d.headline, "use git");
        assert_eq!(d.command, "git checkout -b fix");
        assert!(d.then.contains("task's own branch"));
    }

    #[test]
    fn other_actions_and_secrets() {
        let d = details(
            &[
                Action::Run(
                    "curl -H \"Authorization: {{secret:gh}}\" https://api.example.com".into(),
                ),
                Action::UseSecret("gh".into()),
            ],
            &PathBuf::from("/w"),
            Undo::None,
        );
        assert_eq!(d.headline, "run a command");
        assert!(
            d.what.contains("Downloads https://api.example.com."),
            "{}",
            d.what
        );
        assert!(d.what.contains("saved key 'gh'"));
        assert_eq!(kinds(&d), vec![Effect::Secret, Effect::Network]);
        let d = details(
            &[Action::WriteFile(PathBuf::from("/w/out/report.md"))],
            &PathBuf::from("/w"),
            Undo::Snapshot,
        );
        assert_eq!(d.what, "Creates out/report.md.");
        assert!(d.then.starts_with("If you allow, it goes ahead"));
        assert!(d.then.contains("Undo on the task page"));
    }

    #[test]
    fn reason_comes_from_why_or_the_text_before() {
        let args = serde_json::json!({"command": "dir", "why": "  To find\n the scripts. "});
        assert_eq!(reason(&args, "ignored"), "To find the scripts.");
        let args = serde_json::json!({"command": "dir"});
        assert_eq!(
            reason(&args, "Let me look at the files."),
            "Let me look at the files."
        );
        assert_eq!(reason(&args, ""), "");
    }

    #[test]
    fn lines_for_notifications() {
        let mut d = run("dir /b *.py");
        d.why = "To find the scripts.".into();
        assert_eq!(
            d.lines(),
            "Why: To find the scripts.\nWhat it does: Lists the names of the files matching *.py in the task folder.\nReads only · in /work/reports"
        );
    }
}
