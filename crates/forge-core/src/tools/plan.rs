//! Turning a tool call into the actions it would take, for the permission check.

use super::*;

impl Toolbox {
    /// Work out what a call would do, without doing it.
    pub fn plan(&self, call: &ToolCall) -> Result<Plan> {
        let a = &call.arguments;
        let s = |key: &str| -> Result<String> {
            a.get(key)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| anyhow!("{} needs a '{key}' text argument", call.name))
        };
        let path = |key: &str| -> Result<PathBuf> { Ok(self.guard.path(&s(key)?)) };
        Ok(match call.name.as_str() {
            "list_dir" => Plan::Act(vec![Action::ListDir(
                path("path").unwrap_or_else(|_| self.guard.path(".")),
            )]),
            "read_file" | "read_document" | "look_at" => {
                Plan::Act(vec![Action::ReadFile(path("path")?)])
            }
            "search_files" => {
                let dir = s("path")
                    .map(|p| self.guard.path(&p))
                    .unwrap_or_else(|_| self.guard.path("."));
                Plan::Act(vec![Action::ReadFile(dir)])
            }
            "write_file" | "replace_in_file" => Plan::Act(vec![Action::WriteFile(path("path")?)]),
            "run_command" => self.plan_command(s("command")?),
            "run_saved" => self.plan_command(self.saved_line(a)?),
            "git" => {
                let args: Vec<String> = a
                    .get("args")
                    .and_then(Value::as_array)
                    .ok_or_else(|| anyhow!("git needs an 'args' list"))?
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| v.to_string())
                    })
                    .collect();
                if args.is_empty() {
                    bail!("git needs at least one argument");
                }
                Plan::Act(vec![Action::Git(args)])
            }
            "web_search" => {
                let key = reference_name(&self.search.api_key)
                    .unwrap_or("brave")
                    .to_string();
                Plan::Act(vec![Action::WebSearch(s("query")?), Action::UseSecret(key)])
            }
            "web_fetch" => Plan::Act(vec![Action::WebFetch(s("url")?)]),
            "get_repo" => {
                let (url, name) = repo_address(&s("url")?)?;
                Plan::Act(vec![
                    Action::WebFetch(url),
                    Action::WriteFile(self.guard.path(&format!("repos/{name}"))),
                ])
            }
            "http_request" => {
                let method = s("method")?.to_ascii_uppercase();
                let url = s("url")?;
                let mut actions = vec![Action::Act { method, url }];
                for name in secret_refs_in(a.get("headers").unwrap_or(&Value::Null)) {
                    actions.push(Action::UseSecret(name));
                }
                Plan::Act(actions)
            }
            "screenshot_page" => {
                let page = path("path")?;
                Plan::Act(vec![
                    Action::ReadFile(page.clone()),
                    Action::WriteFile(page.with_extension("png")),
                ])
            }
            "use_browser" => {
                let (target, steps) = self.browser_call(a)?;
                let acts = steps.iter().any(|st| st.acts());
                let mut actions = Vec::new();
                let shot = self.browser_shot_path(&target);
                match target {
                    BrowseTarget::File(page) => {
                        actions.push(Action::ReadFile(page));
                        if a.get("screenshot").and_then(Value::as_bool) == Some(true) {
                            actions.push(Action::WriteFile(shot));
                        }
                    }
                    BrowseTarget::Web(url) => {
                        actions.push(Action::WebFetch(url.clone()));
                        // Clicking and typing on a site can change things
                        // there, like a form sent: an outward action.
                        if acts {
                            actions.push(Action::Act {
                                method: "use".into(),
                                url,
                            });
                        }
                        if a.get("screenshot").and_then(Value::as_bool) == Some(true) {
                            actions.push(Action::WriteFile(shot));
                        }
                    }
                }
                Plan::Act(actions)
            }
            "generate_image" => Plan::Act(vec![
                Action::GenerateImage(s("prompt")?),
                Action::WriteFile(self.image_dir().join("image.png")),
            ]),
            "run_python" | "run_script" => {
                let code = s("code")?;
                let first = code
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                Plan::Act(vec![Action::Python(first)])
            }
            "recall" => Plan::Act(vec![Action::Recall(s("query")?)]),
            "remember" => Plan::Act(vec![Action::Remember(s("fact")?)]),
            "create_schedule" => {
                let (plan, cron) = crate::schedule_plan::plan_from_args(a, chrono::Utc::now())?;
                let when = cron.as_deref().map(crate::schedule::describe);
                Plan::Act(vec![Action::Schedule {
                    when: plan.short(when.as_deref()),
                    ask: s("ask")?,
                }])
            }
            "report_outcome" if self.schedule_run => {
                crate::schedule_plan::Report::from_args(a)?;
                Plan::Act(Vec::new())
            }
            "check_back_later" if self.can_check_back => {
                crate::schedule::start_time(&s("in")?, chrono::Local::now())?;
                s("note")?;
                Plan::Act(Vec::new())
            }
            // Only shown to the person later; it does nothing by itself.
            crate::moments::TOOL if self.can_remind => {
                s("note")?;
                s("when")?;
                Plan::Act(Vec::new())
            }
            "list_schedules" => Plan::Act(vec![Action::ListSchedules]),
            "forge_activity" => Plan::Act(Vec::new()),
            "use_specialist" => self.plan_specialist(a)?,
            // Each call the helper makes is checked on its own.
            "look_into" => Plan::Act(Vec::new()),
            "update_schedule" => {
                let name = s("name")?;
                let change = crate::schedule::Change::from_args(a)?;
                Plan::Act(vec![Action::ChangeSchedule {
                    name,
                    change: change.describe(),
                }])
            }
            "ask_human" => Plan::AskHuman(crate::question::Asked::from_args(a)?),
            "hand_to_you" => Plan::AskHuman(crate::handoff::question(a, self.guard.workspace())?),
            "ask_for_space" => Plan::AskHuman(crate::space::question(
                a.get("reason").and_then(Value::as_str).unwrap_or(""),
                self.epic_id,
            )),
            "hand_back" => {
                let kind = a
                    .get("kind")
                    .and_then(Value::as_str)
                    .filter(|k| ["too_hard", "needs_you", "not_possible"].contains(k))
                    .unwrap_or("needs_you")
                    .to_string();
                let mut reason = s("reason")?;
                if let Some(t) = a
                    .get("tried")
                    .and_then(Value::as_str)
                    .filter(|t| !t.trim().is_empty())
                {
                    reason.push_str(&format!(" (tried: {})", t.trim()));
                }
                Plan::HandBack(reason, kind)
            }
            "split_task" => {
                if !self.can_split {
                    bail!("this step cannot be split; do it, or hand it back");
                }
                let parts: Vec<crate::steps::Part> = a
                    .get("steps")
                    .and_then(Value::as_array)
                    .ok_or_else(|| anyhow!("split_task needs a 'steps' list"))?
                    .iter()
                    .map(crate::steps::Part::from_value)
                    .filter(|p| !p.title.trim().is_empty())
                    .map(|mut p| {
                        // Only roles that exist.
                        if p.role.as_ref().is_some_and(|r| !self.roles.contains(r)) {
                            p.role = None;
                        }
                        // Models pick a model through the router, not here.
                        p.model = None;
                        p
                    })
                    .collect();
                crate::steps::check_parts(&parts)?;
                let reason = a
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                Plan::Split(parts, reason)
            }
            "make_epic" => {
                if !self.can_make_epic {
                    bail!("this task cannot become an epic; do it, split it, or hand it back");
                }
                let reason = a
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                Plan::MakeEpic(s("goal")?, reason)
            }
            // Kept by Forge itself (see the runner), so always allowed.
            "update_checklist" => Plan::Act(Vec::new()),
            // Only this task's own background commands, started with its
            // permission already.
            "check_command" | "stop_command" => background_plan(call)?,
            "request_tool" if self.can_request_tool => {
                s("name")?;
                Plan::Act(Vec::new())
            }
            "ask_stronger_model" => match &self.stronger_model {
                Some(model) => Plan::Act(vec![Action::AskCloud {
                    model: model.clone(),
                    question: s("question")?,
                }]),
                None => bail!("there is no stronger model to ask for this task"),
            },
            "queue_task" => {
                if !self.can_queue {
                    bail!("this task cannot suggest other tasks");
                }
                s("title")?;
                Plan::Act(Vec::new())
            }
            // Read nothing and send nothing, so always allowed.
            name if crate::everyday::NAMES.contains(&name) => Plan::Act(Vec::new()),
            // Forge's own fixed, read-only PC checks and the code list:
            // nothing the model writes runs, and nothing changes.
            name if crate::pccare::trouble::tool::NAMES.contains(&name) => Plan::Act(Vec::new()),
            // Docs the person attached, read from Forge's own index.
            "search_docs" | "read_doc" => Plan::Act(Vec::new()),
            "read_connection" | "change_connection" => {
                let name = s("name")?;
                let (c, level) = self
                    .connections
                    .iter()
                    .find(|(c, _)| c.name == name)
                    .ok_or_else(|| {
                        anyhow!("there is no connection called '{name}' for this task")
                    })?;
                if call.name == "read_connection" {
                    // The person chose who may read it on the Connections page.
                    Plan::Act(vec![Action::Connection {
                        name: c.name.clone(),
                        title: c.title().to_string(),
                        change: None,
                    }])
                } else {
                    if *level != crate::connections::Level::Change {
                        bail!("{} may only be read by this task", c.title());
                    }
                    let what = format!(
                        "{} {}: {}",
                        s("method")?.to_uppercase(),
                        s("path")?,
                        a.get("why").and_then(Value::as_str).unwrap_or("")
                    );
                    Plan::Act(vec![Action::Connection {
                        name: c.name.clone(),
                        title: c.title().to_string(),
                        change: Some(truncate_middle(&what, 300)),
                    }])
                }
            }
            "delegate" => {
                let agent = s("agent")?;
                let d = self
                    .delegates
                    .iter()
                    .find(|d| d.name == agent)
                    .ok_or_else(|| anyhow!("there is no coding agent called '{agent}'"))?;
                let instructions = s("instructions")?;
                // Checked like a command: `commands = ["aider"]` lets it run
                // without asking.
                Plan::Act(vec![Action::Run(format!(
                    "{} \"{}\"",
                    d.name,
                    truncate_middle(&instructions.replace('"', "'"), 300)
                ))])
            }
            name if name.starts_with("mcp_") => {
                let t = self
                    .mcp
                    .as_ref()
                    .and_then(|m| m.tool(name))
                    .ok_or_else(|| anyhow!("there is no tool named '{name}'"))?;
                Plan::Act(vec![Action::Mcp {
                    server: t.server.clone(),
                    tool: t.tool.clone(),
                    read_only: t.read_only,
                    args: a.to_string(),
                }])
            }
            other => bail!("there is no tool named '{other}'"),
        })
    }
}

/// check_command and stop_command only touch this task's own background
/// commands, so they need nothing but the command's number.
fn background_plan(call: &ToolCall) -> Result<Plan> {
    call.arguments
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("{} needs the command's number as 'id'", call.name))?;
    Ok(Plan::Act(Vec::new()))
}

impl Toolbox {
    /// What running a command line would do: run it here or in the
    /// task's container, using the keys it names.
    fn plan_command(&self, command: String) -> Plan {
        let mut actions: Vec<Action> = command_secret_refs(&command)
            .into_iter()
            .map(Action::UseSecret)
            .collect();
        // A task with a container runs every command there.
        actions.insert(
            0,
            if self.contained(&command) {
                Action::Contained(command)
            } else {
                Action::Run(command)
            },
        );
        Plan::Act(actions)
    }
}
