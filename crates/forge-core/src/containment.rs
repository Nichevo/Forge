//! Where a task's work happens, in plain words, so you are never unsure:
//! whether its commands run in a container or on this PC, which folder it
//! may change, what else it may read, and whether it reaches the internet.
//! The same rules the runner follows (see `runner/setup.rs` and
//! `tools/process.rs`), worked out before the task runs.

use anyhow::Result;
use serde::Serialize;

use crate::permissions::Mode as Perm;
use crate::runner::Env;
use crate::sandbox::{self, Mode};
use crate::store::{Store, Task};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Containment {
    /// `container` (every command), `python` (python, pip and uv in a
    /// container, the rest on this PC) or `pc`.
    pub commands: String,
    /// The container, when there is one.
    pub container: Option<String>,
    /// Why commands run on this PC, when they do.
    pub why_pc: Option<String>,
    /// The folder it may change, once known.
    pub folder: Option<String>,
    /// Folders it may also read, never change (an epic's choice).
    pub reads: Vec<String>,
    /// Commands can reach the internet (never from a container).
    pub commands_online: bool,
    /// Its web tools (search, open pages) are on.
    pub web_tools: bool,
    /// It may run commands at all (its freedom's shell switch).
    pub shell: bool,
    /// One line for the badge's tooltip and the box.
    pub summary: String,
}

pub fn for_task(store: &Store, env: &Env, task: &Task) -> Result<Containment> {
    let profile = env.profile_for(task)?;
    let (sb, _) = sandbox::effective(store, &env.config.sandbox)?;
    let epic = match task.epic_id {
        Some(e) => store.get_epic(e)?,
        None => None,
    };
    let epic_python = epic
        .as_ref()
        .map(|e| e.python.trim().to_string())
        .filter(|p| !p.is_empty())
        .map(|p| if p == "off" { p } else { format!("epic:{p}") });
    let choice = task
        .sandbox
        .clone()
        .filter(|c| !c.trim().is_empty())
        .or(epic_python);
    let (mode, prof) = sandbox::parse_choice(choice.as_deref(), task.epic_id.is_some());
    let why_pc = if profile.python == Perm::Off {
        Some(format!("Python is off in its freedom ({})", profile.name))
    } else if !sb.enabled {
        Some("Python containers are turned off in Settings".to_string())
    } else if mode == Mode::Off {
        Some(if epic.is_some() {
            "you set the epic to run on this PC (Python off)".to_string()
        } else {
            "you set this task to run without a container".to_string()
        })
    } else {
        None
    };
    let all = task.epic_id.is_some()
        || choice
            .as_deref()
            .is_some_and(|c| !c.trim().is_empty() && !c.starts_with("shared"));
    // The folder it may change: its own, else its epic's, else its project's.
    let folder = task.workspace.clone().or_else(|| {
        epic.as_ref()
            .and_then(|e| {
                crate::space::epic_space(&env.data_dir, e.id, &e.space)
                    .map(|p| p.display().to_string())
            })
            .or_else(|| {
                store
                    .get_project(&task.project)
                    .ok()
                    .flatten()
                    .and_then(|p| p.root)
            })
    });
    let may_write = profile.write_files != Perm::Off;
    // Steps share the epic's container only where they share its folder
    // (no git copy each) and may change it, as `sandbox::plan` decides.
    let shares_folder = folder
        .as_deref()
        .is_some_and(|f| !std::path::Path::new(f).join(".git").exists());
    let container = why_pc.is_none().then(|| match (mode, task.epic_id) {
        (Mode::Epic, Some(e)) if may_write && shares_folder => sandbox::epic_name(e),
        (Mode::Shared, None) if task.workspace.is_none() => {
            sandbox::shared_name(&prof.clone().unwrap_or_else(|| sb.default_profile.clone()))
        }
        _ => sandbox::own_name(task.id),
    });
    let commands = match (&container, all) {
        (None, _) => "pc",
        (Some(_), true) => "container",
        (Some(_), false) => "python",
    }
    .to_string();
    let reads = match (&container, task.epic_id) {
        (Some(_), Some(e)) => crate::epics::read_paths(store, e)?,
        _ => Vec::new(),
    };
    let web_tools = profile.web_search != Perm::Off || profile.web_fetch != Perm::Off;
    let commands_online = commands != "container" && profile.shell != Perm::Off;
    let place = folder.as_deref().unwrap_or("its folder");
    let summary = match commands.as_str() {
        "container" => format!(
            "Every command runs in {} (Linux, no internet). It can change only {place}{}. Nothing runs on this PC; if Docker is off, commands fail instead.",
            container.as_deref().unwrap_or("its container"),
            if reads.is_empty() {
                String::new()
            } else {
                format!(", and read {}", reads.join(", "))
            }
        ),
        "python" => format!(
            "python, pip and uv run in {} (no internet); other commands run on this PC in {place}, asking you first where its freedom says.",
            container.as_deref().unwrap_or("the container")
        ),
        _ => format!(
            "Commands run on this PC in {place}, asking you first where its freedom says ({}).",
            why_pc.as_deref().unwrap_or("no container")
        ),
    };
    Ok(Containment {
        commands,
        container,
        why_pc,
        folder,
        reads,
        commands_online,
        web_tools,
        shell: profile.shell != Perm::Off,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::NewTask;

    fn task(store: &Store, epic: Option<i64>, sandbox: Option<&str>) -> Task {
        store
            .add_task(&NewTask {
                project: "p".into(),
                title: "Count files".into(),
                spec: "x".into(),
                profile: Some("builder".into()),
                epic_id: epic,
                sandbox: sandbox.map(Into::into),
                ..Default::default()
            })
            .unwrap()
    }

    #[test]
    fn an_ordinary_task_runs_only_python_in_the_shared_container() {
        let store = Store::open_in_memory().unwrap();
        let c = for_task(&store, &Env::ephemeral(), &task(&store, None, None)).unwrap();
        assert_eq!(c.commands, "python");
        assert!(c.container.unwrap().starts_with("forge-shared-"));
        assert!(c.commands_online && c.web_tools);
        assert!(
            c.summary.contains("other commands run on this PC"),
            "{}",
            c.summary
        );
    }

    #[test]
    fn a_task_given_its_own_container_runs_everything_there() {
        let store = Store::open_in_memory().unwrap();
        let t = task(&store, None, Some("own"));
        let c = for_task(&store, &Env::ephemeral(), &t).unwrap();
        assert_eq!(c.commands, "container");
        assert_eq!(
            c.container.as_deref(),
            Some(sandbox::own_name(t.id).as_str())
        );
        assert!(!c.commands_online);
        assert!(
            c.summary.contains("Nothing runs on this PC"),
            "{}",
            c.summary
        );
    }

    #[test]
    fn an_epic_says_what_it_may_read_and_when_it_is_on_this_pc() {
        let store = Store::open_in_memory().unwrap();
        let env = Env::ephemeral();
        let (epic, _) =
            crate::planner::start(&store, &[], "p", "Drives", "", None, None, true, false).unwrap();
        let epic = epic.id;
        let here = std::env::temp_dir().display().to_string();
        crate::epics::set_read_paths(&store, epic, std::slice::from_ref(&here)).unwrap();
        let t = task(&store, Some(epic), None);
        let c = for_task(&store, &env, &t).unwrap();
        assert_eq!(c.commands, "container");
        assert_eq!(c.reads, vec![here.clone()]);
        assert!(c.summary.contains(&here), "{}", c.summary);
        store.set_epic_python(epic, "off").unwrap();
        let c = for_task(&store, &env, &t).unwrap();
        assert_eq!(c.commands, "pc");
        assert!(c.container.is_none() && c.reads.is_empty());
        assert!(c.why_pc.unwrap().contains("Python off"));
    }

    #[test]
    fn python_off_in_its_freedom_means_this_pc() {
        let store = Store::open_in_memory().unwrap();
        let mut t = task(&store, None, Some("own"));
        let mut env = Env::ephemeral();
        let mut p = crate::permissions::find_profile(&env.config.profiles, "builder").unwrap();
        p.name = "nopy".into();
        p.python = Perm::Off;
        env.config.profiles.push(p);
        t.profile = Some("nopy".into());
        let c = for_task(&store, &env, &t).unwrap();
        assert_eq!(c.commands, "pc");
        assert!(c.why_pc.unwrap().contains("nopy"));
    }
}
