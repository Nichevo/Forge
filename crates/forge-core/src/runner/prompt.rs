//! The messages a run starts with: the task, the person, the time, attachments and earlier answers.

use super::*;

/// The opening messages for a task: instructions, the task, and its
/// conversation so far (your corrections, answers and attachments, and
/// earlier hand-backs).
/// Put the date and time now into the instructions, replacing any earlier
/// note of it (a resumed run). `everyday_only` says the model has only the
/// everyday tools, so it is told what they are for.
pub fn note_the_time(
    messages: &mut [ChatMessage],
    zone: chrono_tz::Tz,
    everyday_only: bool,
    about: Option<&str>,
) {
    let Some(system) = messages.iter_mut().find(|m| m.role == "system") else {
        return;
    };
    let kept: Vec<&str> = system
        .content
        .split("\n\n")
        .filter(|p| {
            !p.starts_with("It is now ")
                && !p.starts_with(EVERYDAY_NOTE)
                && !p.starts_with(ABOUT_HEAD)
                && !p.starts_with(crate::rules::HEAD)
        })
        .collect();
    let mut text = kept.join("\n\n");
    text.push_str("\n\n");
    text.push_str(&crate::everyday::now_line(zone));
    if let Some(about) = about.filter(|a| !a.trim().is_empty()) {
        text.push_str("\n\n");
        text.push_str(about.trim());
    }
    if everyday_only {
        text.push_str("\n\n");
        text.push_str(EVERYDAY_NOTE);
    }
    system.content = text;
}

pub(super) const ABOUT_HEAD: &str = "What Forge knows about the person";

/// What Forge already knows about the person, so a model does not ask:
/// where they are, their currency, and answers they asked Forge to
/// remember. Remembered answers stay off cloud models.
pub fn about_person(env: &Env, store: &Store, zone: chrono_tz::Tz, cloud: bool) -> String {
    let mut lines = Vec::new();
    match crate::everyday::country_for_zone(zone.name()) {
        Some(c) => lines.push(format!("- They are in {c} (time zone {}).", zone.name())),
        None => lines.push(format!("- Their time zone is {}.", zone.name())),
    }
    if let Ok(c) = crate::costs::effective(store, &env.config.costs) {
        lines.push(format!("- They use {} for money.", c.currency));
    }
    if !cloud {
        if let Ok(m) = env.memory(store) {
            let facts = m.all().unwrap_or_default();
            for f in facts
                .iter()
                .filter(|f| {
                    f.status == crate::memory::Status::Active
                        && f.project.is_empty()
                        && f.tags.iter().any(|t| t == ABOUT_YOU_TAG)
                })
                .take(20)
            {
                lines.push(format!("- {}", f.body.trim()));
            }
        }
    }
    format!(
        "{ABOUT_HEAD} (use it; do not ask for it again):\n{}",
        lines.join("\n")
    )
}

/// Memory tag for answers and corrections you asked Forge to remember.
pub const ABOUT_YOU_TAG: &str = "about-you";

pub(super) const EVERYDAY_NOTE: &str =
    "You have tools for the current time anywhere, exact arithmetic, \
date sums and this PC's details, and may have sandboxed Python. Use them instead of guessing.";

/// For a step that was the person's to do, picked up by a model after
/// they replied on it.
pub const SIGN_OFF_REPLY: &str = "This step was the person's to do, and they replied on it instead. \
Take what they wrote as their decision: where they changed or added to the defaults in the task, their words win; \
where they said nothing, keep the defaults. If they asked a question, answer it plainly. Then finish the step: \
your answer is what later steps are told, so start it with \"Decided:\" and list every decision in full, one per line \
starting with \"- \". Ask the person something only if their reply leaves a decision that cannot be defaulted.";

/// Task kinds that plan or check work rather than do it.
pub(super) const PLANNING_KINDS: &[&str] = &["plan", "replan", "verify"];

/// Tools that change things outside the task's folder. Planning never gets
/// them: a plan that wants a schedule says so in a step.
pub(super) const ACTING_TOOLS: &[&str] = &[
    "create_schedule",
    "update_schedule",
    "remember",
    "remind_me",
    "change_connection",
];

/// The first word on your dangerous list that any command uses.
pub(super) fn dangerous_word(
    rules: &crate::allow::CommandRules,
    actions: &[crate::permissions::Action],
) -> Option<String> {
    actions.iter().find_map(|a| match a {
        crate::permissions::Action::Run(c) => rules.dangerous(c),
        _ => None,
    })
}

/// What the task has to work with, said up front so a model doesn't go
/// looking around the PC to find out (where Python is, which version).
/// `no_sandbox` says why the task has no Python container, when it has none.
/// `all_contained`: the task has its own or its epic's container, so
/// every command runs there rather than on the PC.
pub fn environment(
    tools: &[&str],
    no_sandbox: Option<&str>,
    all_contained: bool,
    reads: &[(std::path::PathBuf, String)],
) -> Option<String> {
    if !tools.contains(&"run_command") && !tools.contains(&"run_python") {
        return None;
    }
    let contained = all_contained && tools.contains(&"run_python");
    let os = if contained {
        "Linux inside this task's container (run_command uses sh there, with no internet; the \
         current folder is this task's folder and nothing else of the PC is visible)"
    } else if cfg!(windows) {
        "Windows, and run_command uses cmd.exe"
    } else if cfg!(target_os = "macos") {
        "macOS, and run_command uses sh"
    } else {
        "Linux, and run_command uses sh"
    };
    let mut s = format!(
        "Where you are working: {}{os}. Stay inside your workspace. Do not look at or run things \
         elsewhere on the PC (other folders, installed programs, system settings) unless the task needs it, \
         and never just to see what is there.",
        if contained { "" } else { "this PC runs " }
    );
    if tools.contains(&"run_python") {
        s.push_str(
            " For Python, use run_python, or python, pip or uv in run_command: they all run in the same \
             Linux container, never on the PC. It sees only this task's folder, has no internet, and nothing \
             can be installed. Do not look for Python on the PC or check its version. Use / in paths.",
        );
    } else if let Some(why) = no_sandbox {
        s.push_str(&format!(
            " There is no Python container for this task ({why}). Do not install Python or look for it on the \
             PC: do the work with your other tools, or ask_human if it can't be done without Python."
        ));
    } else if tools.contains(&"run_command") {
        s.push_str(" To run Python, call it as python; no need to check first that it is there or which version it is.");
    }
    if tools.contains(&"run_python") && !reads.is_empty() {
        let list: Vec<String> = reads
            .iter()
            .map(|(h, t)| format!("{} is at {t}", h.display()))
            .collect();
        s.push_str(&format!(
            " The container can also read these folders of the PC, but not change them: {}. Use those paths \
             in code and commands (not drive letters).",
            list.join("; ")
        ));
    }
    s.push_str(
        " Facts about this PC (drive space, memory, GPU, what is running) come from system_info; \
         work that repeats (every day, every week) is a Forge schedule. Never install software on the PC \
         (winget, pip, installers) unless the task asks for it.",
    );
    if tools.contains(&"run_command") {
        s.push_str(" Run programs by name (python, git, npm), never by their full path.");
    }
    Some(s)
}

/// What a run can do by itself, as far as its opening messages go. With
/// nothing here, all it needs is in the text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Means {
    pub tools: bool,
    /// It may open files itself.
    pub files: bool,
    /// The model can look at pictures.
    pub sees: bool,
}

pub fn build_messages(
    task: &Task,
    notes: &[Note],
    ws: Option<&Path>,
    means: Means,
    role: Option<&Role>,
    earlier: &[(String, String)],
    prompts: &crate::prompts::Prompts,
) -> Vec<ChatMessage> {
    let tools = means.tools;
    // A planning task gets the planner's instructions and nothing else.
    let mut system = if task.kind == "plan" {
        prompts.planner.text.clone()
    } else if crate::epics::is_goal_replan(task) {
        format!("{}{}", prompts.planner.text, crate::epics::REPLAN_GOAL)
    } else if task.kind == "replan" {
        format!("{}{}", prompts.planner.text, crate::epics::REPLAN)
    } else if task.kind == "verify" {
        crate::epics::VERIFY.to_string()
    } else {
        prompts.system.text.clone()
    };
    if let Some(r) = role {
        system.push_str("\n\n");
        system.push_str(&r.prompt());
    }
    if task.kind == "sign-off" {
        system.push_str("\n\n");
        system.push_str(SIGN_OFF_REPLY);
    }
    // Two minds: this run merges the two answers handed back.
    if task.minds == 1 && !earlier.is_empty() {
        system.push_str("\n\n");
        system.push_str(crate::minds::MERGE);
    }
    // Research pair: this run writes the final answer from the rounds.
    if task.minds == crate::pair::ON && !earlier.is_empty() {
        system.push_str("\n\n");
        system.push_str(crate::pair::FINISH);
    }
    if tools {
        system.push_str("\n\n");
        system.push_str(&prompts.tools.text);
        if let Some(ws) = ws {
            system.push_str(&format!(
                "\n\nYour workspace is {}. Paths are relative to it.",
                ws.display()
            ));
            // A new scratch folder: say so, so the model does not go
            // looking for files that are not there.
            let empty = std::fs::read_dir(ws).is_ok_and(|mut d| d.next().is_none());
            if empty {
                system.push_str(
                    " It is empty: there are no files in it yet, so do not search it. \
                     What earlier work handed over is in the task text.",
                );
            }
            // Where things are, so a small model need not search for them.
            if let Some(map) = crate::repomap::map(ws, crate::repomap::MAX_CHARS) {
                system.push_str(
                    "\n\nMap of the code in the workspace (each file and what it declares; open files to see more):\n",
                );
                system.push_str(&map);
            }
        }
    }
    let mut user = format!("Task: {}", task.title.trim());
    if !task.spec.trim().is_empty() {
        user.push_str("\n\n");
        user.push_str(task.spec.trim());
    }
    let attached = attached_list(notes, means);
    if !attached.is_empty() {
        user.push_str("\n\nAttached:");
        user.push_str(&attached);
    }
    if !earlier.is_empty() {
        user.push_str("\n\nWhat the earlier steps handed back:");
        for (title, result) in earlier {
            user.push_str(&format!("\n\n### {title}\n{}", result.trim()));
        }
    }
    let mut thread: Vec<String> = Vec::new();
    for n in notes {
        match n.kind.as_str() {
            crate::feedback::ASK_CLAUDE_NOTE | crate::feedback::ASK_CLAUDE_DONE_NOTE => {}
            // One attached later on belongs with what was said around it.
            "attachment" if thread.is_empty() => {}
            "attachment" => {
                let b = n.body.trim();
                let name = Path::new(b).file_name().and_then(|f| f.to_str());
                let name = name.filter(|_| !b.contains("://")).unwrap_or(b);
                thread.push(format!("[{} attached] {name} (listed above)", n.author));
            }
            kind => thread.push(format!("[{} {kind}] {}", n.author, n.body.trim())),
        }
    }
    if !thread.is_empty() {
        user.push_str("\n\nConversation about this task so far (newest last). Corrections from the person override the task text:");
        for line in thread {
            user.push_str(&format!("\n- {line}"));
        }
    }
    vec![ChatMessage::system(system), ChatMessage::user(user)]
}

/// The attachments among a task's notes, a line each, with what you marked
/// on a picture.
fn attached_list(notes: &[Note], means: Means) -> String {
    let attached = || notes.iter().filter(|n| n.kind == "attachment");
    let pictures = attached().filter(|a| is_picture(&a.body)).count();
    let mut out = String::new();
    let mut nth = 0;
    for a in attached() {
        out.push_str(&format!("\n- {}", describe_attachment(&a.body, means)));
        if !is_picture(&a.body) {
            continue;
        }
        // Models get pictures as a row with no names on them.
        nth += 1;
        if pictures > 1 {
            out.push_str(&format!(" [picture {nth} of {pictures}]"));
        }
        let marks = crate::marks::of(Path::new(a.body.trim()));
        if !marks.is_empty() {
            out.push_str(&format!(". {}", crate::marks::words(&marks)));
        }
    }
    out
}

/// Files you attached after the run's opening messages were written: with
/// your answer to its question, or while it works. They are read out
/// whatever the task may open, as its folders were settled at the start.
pub(super) async fn hand_over(
    toolbox: &Toolbox,
    files: &[Note],
) -> (ChatMessage, Vec<serde_json::Value>) {
    let means = Means {
        sees: toolbox.vision,
        ..Default::default()
    };
    let mut m = ChatMessage::user(format!(
        "The person attached:{}",
        attached_list(files, means)
    ));
    let events = attach_to(toolbox, files, false, &mut m).await;
    (m, events)
}

/// Is this attachment a picture on this PC?
fn is_picture(body: &str) -> bool {
    let b = body.trim();
    crate::reading::Kind::from_name(b) == Some(crate::reading::Kind::Picture)
        && Path::new(b).is_file()
}

/// One attachment in words. A file the model can't open itself is read out
/// below (see `attach_readings`).
pub(super) fn describe_attachment(body: &str, means: Means) -> String {
    let b = body.trim();
    if means.sees && is_picture(b) {
        return format!("picture {b} (shown to you with this message)");
    }
    if b.starts_with("http://") || b.starts_with("https://") {
        return format!("web page {b} (open it with web_fetch if you need it)");
    }
    let p = Path::new(b);
    if p.is_dir() {
        return format!("folder {b} (you may read it)");
    }
    if p.is_file() && crate::clips::is_clip(b) {
        return format!("clip {b} (a recording the person made to show you something; its frames and what they said follow below)");
    }
    if p.is_file() {
        let head: Vec<u8> = std::fs::read(p)
            .map(|v| v.into_iter().take(8000).collect())
            .unwrap_or_default();
        if crate::reading::needs_reader(p, &head) {
            let kind = crate::reading::Kind::from_name(b)
                .map(|k| k.words())
                .unwrap_or("file Forge can read");
            return if means.files {
                format!("{kind} {b} (read it with read_document)")
            } else {
                format!("{kind} {b} (its text follows below)")
            };
        }
        if is_small(p) {
            if let Ok(text) = std::fs::read_to_string(p) {
                return format!("file {b}:\n```\n{}\n```", text.trim_end());
            }
        }
        return if means.files {
            format!("file {b} (you may read it)")
        } else {
            format!("file {b} (its text follows below)")
        };
    }
    format!("{b} (not found)")
}

/// Small enough for its text to go in the list of attachments.
fn is_small(p: &Path) -> bool {
    p.metadata().is_ok_and(|m| m.len() <= 20_000)
}

/// Attached pictures go straight to a model that can see. A model that
/// can't open files gets the attached ones read out.
pub(super) async fn attach_readings(
    toolbox: &Toolbox,
    notes: &[Note],
    messages: &mut [ChatMessage],
) -> Vec<serde_json::Value> {
    match messages.iter_mut().find(|m| m.role == "user") {
        Some(user) => attach_to(toolbox, notes, toolbox.reader.is_some(), user).await,
        None => Vec::new(),
    }
}

/// Put the attached files in a message: pictures and frames to look at, or
/// the text in them.
async fn attach_to(
    toolbox: &Toolbox,
    notes: &[Note],
    opens: bool,
    user: &mut ChatMessage,
) -> Vec<serde_json::Value> {
    let mut events = Vec::new();
    let reader = toolbox.reader.as_ref().or(toolbox.given_reader.as_ref());
    for n in notes.iter().filter(|n| n.kind == "attachment") {
        let p = Path::new(n.body.trim());
        if !p.is_file() {
            continue;
        }
        if crate::clips::is_clip(n.body.trim()) {
            if let Some(ev) = attach_clip(toolbox.vision, reader, p, user).await {
                events.push(ev);
            }
            continue;
        }
        let kind = crate::reading::Kind::from_name(n.body.trim());
        if toolbox.vision && kind == Some(crate::reading::Kind::Picture) {
            user.images.push(p.to_string_lossy().into_owned());
            continue;
        }
        let Some(reader) = reader.filter(|_| !opens) else {
            continue;
        };
        let head: Vec<u8> = std::fs::read(p)
            .map(|v| v.into_iter().take(8000).collect())
            .unwrap_or_default();
        if !crate::reading::needs_reader(p, &head) && is_small(p) {
            continue;
        }
        // Your circles would only get in the way of reading its text.
        let plain = crate::marks::without(p);
        match reader.read(plain.as_deref().unwrap_or(p)).await {
            Ok(r) => {
                events.push(r.summary());
                user.content.push_str(&format!(
                    "\n\n### {}\n{}",
                    n.body.trim(),
                    crate::reading::cut(&r.for_model(), 20_000)
                ));
            }
            Err(e) => {
                events.push(
                    json!({"file": n.body.trim(), "kind": "file", "how": "Could not be read.",
                            "method": "direct", "seconds": 0.0, "problems": [format!("{e:#}")]}),
                );
            }
        }
    }
    events
}

/// A clip you attached: its frames go to a model that can see (else the
/// vision model on this PC says what they show), with what you said and
/// when. Returns the reading event the task page shows.
async fn attach_clip(
    see: bool,
    reader: Option<&crate::reading::Reader>,
    p: &Path,
    user: &mut ChatMessage,
) -> Option<serde_json::Value> {
    let file = p.to_string_lossy().to_string();
    let started = std::time::Instant::now();
    let Some(reader) = reader else {
        user.content.push_str(&format!(
            "\n\n### Clip {file}\nForge could not take frames from it here (reading files is off for this task)."
        ));
        return None;
    };
    let mut clip = match crate::clips::prepare(reader, p).await {
        Ok(c) => c,
        Err(e) => {
            user.content.push_str(&format!(
                "\n\n### Clip {file}\nForge could not take frames from it: {e:#}. Ask the person to describe it in words if you need it."
            ));
            return Some(
                json!({"file": file, "kind": "clip", "how": "Could not be read.",
                    "method": "clip", "seconds": 0.0, "problems": [format!("{e:#}")]}),
            );
        }
    };
    if see {
        user.images
            .extend(clip.frames.iter().map(|f| f.path.clone()));
    } else if let Err(e) = crate::clips::describe(reader, &mut clip).await {
        clip.problems.push(format!("{e:#}"));
    }
    user.content.push_str("\n\n");
    user.content.push_str(&clip.for_model(see));
    let how = format!(
        "{} frames{}{}",
        clip.frames.len(),
        if clip.transcript.trim().is_empty() {
            ""
        } else {
            " and what you said (Whisper on this PC)"
        },
        if see {
            ", shown to the model as pictures."
        } else {
            ", described by the vision model on this PC because this model can't see."
        }
    );
    Some(json!({
        "file": file,
        "kind": format!("clip, {}", crate::transcribe::clock(clip.seconds)),
        "how": how,
        "method": "clip",
        "seconds": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
        "chars": clip.transcript.chars().count(),
        "problems": clip.problems,
    }))
}

/// Folders and files from attachments, which the task may read.
pub(super) fn attachment_paths(notes: &[Note]) -> Vec<String> {
    notes
        .iter()
        .filter(|n| n.kind == "attachment")
        .map(|n| n.body.trim().to_string())
        .filter(|b| Path::new(b).exists())
        .collect()
}

/// Most of an earlier answer carried into a follow-up.
pub(super) const EARLIER_ANSWER_CHARS: usize = 4000;

/// The task's notes with its earlier answers put in among them, when you
/// wrote after an answer: the model then sees what it said before your
/// follow-up. Answers are added as notes by `model`, kind `reply`.
pub fn with_earlier_answers(store: &Store, task_id: i64, notes: Vec<Note>) -> Result<Vec<Note>> {
    let yours = |n: &Note| {
        n.author == "you" && matches!(n.kind.as_str(), "message" | "correction" | "answer")
    };
    let Some(last_yours) = notes.iter().filter(|n| yours(n)).map(|n| n.at).max() else {
        return Ok(notes);
    };
    let mut out = notes;
    for r in store.list_runs(Some(task_id))? {
        let Some(done) = r.finished_at else { continue };
        let text = r.output.trim();
        if text.is_empty() || done > last_yours || r.outcome.as_deref() == Some("waiting") {
            continue;
        }
        let mut body: String = text.chars().take(EARLIER_ANSWER_CHARS).collect();
        if body.len() < text.len() {
            body.push_str(" …");
        }
        out.push(Note {
            id: 0,
            task_id,
            at: done,
            author: "model".into(),
            kind: "reply".into(),
            body,
        });
    }
    out.sort_by_key(|n| n.at);
    Ok(out)
}
