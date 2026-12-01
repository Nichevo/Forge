//! Try Forge: one-click test asks on Home, each showing a feature and
//! saying what to expect. Turned off under Settings once you are done.

use forge_core::quiet::NoWindow;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use forge_core::store::NewTask;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::{ApiError, ApiResult};
use crate::Shared;

#[derive(Serialize)]
pub struct Example {
    pub key: &'static str,
    pub name: &'static str,
    /// What Forge is asked.
    pub ask: &'static str,
    /// What you should see.
    pub expect: &'static str,
    #[serde(skip)]
    profile: &'static str,
    /// Runs in a small git repository Forge makes for trying things.
    #[serde(skip)]
    repo: bool,
}

pub const EXAMPLES: &[Example] = &[
    Example {
        key: "time",
        name: "Time and date",
        ask: "What time is it in London right now, and what day is it there?",
        expect: "It uses the clock tool, not a guess: the right time and day in London, and how far behind New Zealand it is.",
        profile: "chat",
        repo: false,
    },
    Example {
        key: "maths",
        name: "Exact sums",
        ask: "What is 17.5% of 2,348.60? Then add 15% GST to that.",
        expect: "It uses the calculator: 411.005, then 472.66 with GST, with no rounding mistakes.",
        profile: "chat",
        repo: false,
    },
    Example {
        key: "python",
        name: "Python sandbox",
        ask: "Use Python to draw a line chart of the squares of 1 to 10, and tell me the total.",
        expect: "It runs Python in a locked-down container and shows the chart; the total is 385. The first run can take a minute while the container starts.",
        profile: "chat",
        repo: false,
    },
    Example {
        key: "vague",
        name: "A vague ask",
        ask: "Write a polite reply to the email.",
        expect: "It should ask you which email, at the end of the conversation with an answer box. Answer it, or press Carry on without answering.",
        profile: "chat",
        repo: false,
    },
    Example {
        key: "choices",
        name: "Answers to pick",
        ask: "Help me decide how to back up my photos every night. It is my call how long old copies are kept and whether photos I delete should go from the backup too, so ask me before you suggest a setup.",
        expect: "It asks one to three questions, each saying why it matters, with a few answers to click, what each leads to. An answer is marked Recommended only when the model has a reason, which it shows. Click your answers and send.",
        profile: "chat",
        repo: false,
    },
    Example {
        key: "assume",
        name: "Stated assumptions",
        ask: "Plan a relaxed 3-day weekend away for me.",
        expect: "It answers without asking, and lists what it assumed (where, budget, who is going) under Assumptions. Press Correct on one to run it again with your fix.",
        profile: "chat",
        repo: false,
    },
    Example {
        key: "remember",
        name: "Remember this",
        ask: "Remember that I like answers short, in New Zealand English, with costs in NZD.",
        expect: "It saves that with the remember tool and says so. It shows on the Memory page, and later tasks are given it.",
        profile: "chat",
        repo: false,
    },
    Example {
        key: "schedule",
        name: "Make a schedule",
        ask: "Every Monday at 8am, give me one short tip for planning my week.",
        expect: "It sets up a schedule. An Allow / Refuse card asks you first; once allowed it is on the Schedules page as \"every Monday at 08:00\", where you can pause or delete it.",
        profile: "chat",
        repo: false,
    },
    Example {
        key: "research",
        name: "Web research",
        ask: "Find the latest Ollama release and summarise what changed, with links.",
        expect: "It searches the web and reads pages, then answers with sources. Web text is treated as untrusted.",
        profile: "research",
        repo: false,
    },
    Example {
        key: "approval",
        name: "Asking your OK",
        ask: "Create a file called hello.txt containing \"hello\", show its contents with a command, then delete it with a command.",
        expect: "Running commands needs your OK: an Allow / Refuse card appears on the task and Home, and a deletion always asks.",
        profile: "coder",
        repo: true,
    },
    Example {
        key: "change",
        name: "A change to review",
        ask: "Add a README.md describing a small to-do list app, with a short usage section.",
        expect: "It works on its own branch in a practice git repository. When it is done, the task shows the change for you to review, then Merge or Discard.",
        profile: "coder",
        repo: true,
    },
];

/// Try Forge is on until you turn it off.
pub fn enabled(store: &forge_core::store::Store) -> anyhow::Result<bool> {
    Ok(store.get_setting("try_examples")? != Some(Value::Bool(false)))
}

pub async fn list(State(shared): State<Arc<Shared>>) -> ApiResult {
    let store = shared.store()?;
    Ok(Json(json!({
        "enabled": enabled(&store)?,
        "examples": EXAMPLES,
    })))
}

#[derive(Deserialize)]
pub struct Enable {
    on: bool,
}

pub async fn set_enabled(State(shared): State<Arc<Shared>>, Json(b): Json<Enable>) -> ApiResult {
    shared
        .store()?
        .set_setting("try_examples", &Value::Bool(b.on))?;
    Ok(Json(json!({"enabled": b.on})))
}

/// Start one example as a task.
pub async fn start(State(shared): State<Arc<Shared>>, Path(key): Path<String>) -> ApiResult {
    let ex = EXAMPLES
        .iter()
        .find(|e| e.key == key)
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("no example '{key}'")))?;
    let project = if ex.repo {
        "try-forge-repo"
    } else {
        "try-forge"
    };
    if ex.repo {
        let dir = practice_repo(&shared.env.data_dir).await.map_err(|e| {
            ApiError(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("could not make the practice repository (is git installed?): {e:#}"),
            )
        })?;
        shared
            .store()?
            .set_project(project, Some(&dir.to_string_lossy()), None)?;
    }
    let store = shared.store()?;
    let task = store.add_task(&NewTask {
        project: project.into(),
        title: ex.ask.into(),
        profile: Some(ex.profile.into()),
        queued: true,
        ..Default::default()
    })?;
    shared.wake.notify_one();
    Ok(Json(json!({"task": task})))
}

/// A small git repository under Forge's data folder, made once.
async fn practice_repo(data_dir: &std::path::Path) -> anyhow::Result<std::path::PathBuf> {
    let dir = data_dir.join("try-forge-repo");
    if dir.join(".git").is_dir() {
        return Ok(dir);
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join("todo.txt"),
        "A practice project for trying Forge.\n- buy milk\n",
    )?;
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "."],
        &[
            "-c",
            "user.name=Forge",
            "-c",
            "user.email=forge@localhost",
            "commit",
            "-q",
            "-m",
            "Start the practice project",
        ],
    ] {
        let out = tokio::process::Command::new("git")
            .no_window()
            .args(args)
            .current_dir(&dir)
            .output()
            .await?;
        if !out.status.success() {
            anyhow::bail!(
                "git {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    }
    Ok(dir)
}
