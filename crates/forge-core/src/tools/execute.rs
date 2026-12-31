//! Running a tool call once it is allowed.

use super::*;
use crate::Locked;

impl Toolbox {
    pub(super) async fn execute_inner(&self, call: &ToolCall) -> Result<ToolOutput> {
        let a = &call.arguments;
        let s = |key: &str| a.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        // A web address given as a file: say so plainly, not "does not exist".
        if matches!(
            call.name.as_str(),
            "read_file" | "read_document" | "look_at" | "list_dir"
        ) && is_web_address(&s("path"))
        {
            bail!(
                "{} is a web address, not a file. Open it with web_fetch (it reads PDFs and \
                 documents too){}",
                s("path").trim(),
                if self.guard.profile().web_fetch != crate::permissions::Mode::Off {
                    ""
                } else {
                    "; this task has no web access, so ask for it or hand back"
                }
            );
        }
        match call.name.as_str() {
            name if crate::everyday::NAMES.contains(&name) => {
                let (name, args, zone) = (name.to_string(), a.clone(), self.timezone);
                let text =
                    tokio::task::spawn_blocking(move || crate::everyday::run(&name, &args, zone))
                        .await??;
                Ok(local(text))
            }
            name if crate::pccare::trouble::tool::NAMES.contains(&name) => {
                let (name, args) = (name.to_string(), a.clone());
                let text = tokio::task::spawn_blocking(move || {
                    crate::pccare::trouble::tool::run(&name, &args)
                })
                .await??;
                Ok(local(text))
            }
            "read_connection" | "change_connection" => self.tool_connection(call).await,
            "search_docs" | "read_doc" => self.tool_docs(call).await,
            "run_python" => self.tool_python(call).await,
            "run_script" => self.run_script(&s("code")).await,
            "list_dir" => {
                let raw = s("path");
                let dir = self.guard.path(if raw.is_empty() { "." } else { &raw });
                Ok(local(list_dir(&dir, &|p| self.guard.ignored(p))?))
            }
            "read_file" => {
                let p = self.guard.path(&s("path"));
                let head = std::fs::read(&p)
                    .map(|b| b.into_iter().take(8000).collect::<Vec<u8>>())
                    .unwrap_or_default();
                if self.reader.is_some() && p.is_file() && crate::reading::needs_reader(&p, &head) {
                    return self.read_document(&p).await;
                }
                let text = read_text(&p)?;
                let from = call.arguments["from_line"].as_u64();
                let count = call.arguments["lines"].as_u64();
                Ok(local(if from.is_some() || count.is_some() {
                    some_lines(&text, from.unwrap_or(1), count)
                } else {
                    text
                }))
            }
            "read_document" => self.read_document(&self.guard.path(&s("path"))).await,
            "look_at" => {
                self.look_at(&self.guard.path(&s("path")), &s("question"))
                    .await
            }
            "screenshot_page" => self.tool_screenshot(call).await,
            "use_browser" => self.tool_browser(call).await,
            "use_specialist" => self.tool_specialist(call).await,
            "look_into" => self.tool_look_into(call).await,
            "generate_image" => self.tool_image(call).await,
            "recall" => self.tool_recall(call).await,
            "remember" => self.tool_remember(call).await,
            "search_files" => {
                let raw = s("path");
                let dir = self.guard.path(if raw.is_empty() { "." } else { &raw });
                Ok(local(search_files(
                    &dir,
                    &s("pattern"),
                    self.guard.workspace(),
                    &|p| self.guard.ignored(p),
                )?))
            }
            "write_file" => self.tool_write_file(call).await,
            "replace_in_file" => self.tool_replace_in_file(call).await,
            "run_command" if a.get("background").and_then(Value::as_bool) == Some(true) => {
                Ok(local(self.run_command_background(&s("command"))?))
            }
            "run_command" => Ok(local(self.run_command(&s("command")).await?)),
            "run_saved" => {
                let line = self.saved_line(a)?;
                Ok(local(self.run_command(&line).await?))
            }
            "check_command" => Ok(local(
                self.check_background(
                    a.get("id").and_then(Value::as_u64).unwrap_or(0),
                    a.get("wait_seconds").and_then(Value::as_u64).unwrap_or(0),
                )
                .await?,
            )),
            "stop_command" => Ok(local(
                self.stop_background(a.get("id").and_then(Value::as_u64).unwrap_or(0))?,
            )),
            "git" => {
                let args: Vec<String> = a["args"]
                    .as_array()
                    .map(|v| {
                        v.iter()
                            .map(|x| x.as_str().unwrap_or("").to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                Ok(local(
                    run_git(self.guard.workspace(), &args, self.command_timeout).await?,
                ))
            }
            "web_search" => Ok(ToolOutput {
                text: self.web_search(&s("query")).await?,
                from_web: true,
                images: Vec::new(),
            }),
            "web_fetch" => Ok(ToolOutput {
                text: self
                    .web_fetch(
                        &s("url"),
                        a.get("render").and_then(Value::as_bool).unwrap_or(false),
                    )
                    .await?,
                from_web: true,
                images: Vec::new(),
            }),
            "get_repo" => Ok(ToolOutput {
                text: self.get_repo(&s("url")).await?,
                from_web: true,
                images: Vec::new(),
            }),
            "http_request" => Ok(ToolOutput {
                text: self.http_request(a).await?,
                from_web: true,
                images: Vec::new(),
            }),
            "delegate" => Ok(local(self.delegate(&s("agent"), &s("instructions")).await?)),
            name if name.starts_with("mcp_") => {
                let set = self
                    .mcp
                    .as_ref()
                    .ok_or_else(|| anyhow!("MCP tools are not set up"))?;
                let (text, trusted) = set.call(name, a.clone()).await?;
                Ok(ToolOutput {
                    text,
                    from_web: !trusted,
                    images: Vec::new(),
                })
            }
            other => bail!("'{other}' is not a tool that runs"),
        }
    }

    /// The `read_connection` and `change_connection` tools.
    async fn tool_connection(&self, call: &ToolCall) -> Result<ToolOutput> {
        let a = &call.arguments;
        let s = |key: &str| a.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let name = s("name");
        let (c, _) = self
            .connections
            .iter()
            .find(|(c, _)| c.name == name)
            .ok_or_else(|| anyhow!("there is no connection called '{name}' for this task"))?
            .clone();
        let ctx = crate::connections::Ctx::new(&self.http, &self.secrets, self.timezone);
        let (what, r) = if call.name == "read_connection" {
            let q = s("query");
            (q.clone(), crate::connections::read(&c, &q, &ctx).await)
        } else {
            let what = format!("{} {}", s("method").to_uppercase(), s("path"));
            (
                what,
                crate::connections::change(&c, &s("method"), &s("path"), &s("body"), &ctx).await,
            )
        };
        self.connection_log.locked().push((
            name,
            what,
            r.as_ref().map(|t| t.clone()).map_err(|e| format!("{e:#}")),
        ));
        let text = r?;
        Ok(ToolOutput {
            text,
            // From outside Forge: an MCP server you marked trusted is
            // the only outside source that is not tainting.
            from_web: c.kind.leaves_pc(),
            images: Vec::new(),
        })
    }

    /// The `search_docs` and `read_doc` tools.
    async fn tool_docs(&self, call: &ToolCall) -> Result<ToolOutput> {
        let a = &call.arguments;
        let d = self
            .docs
            .clone()
            .ok_or_else(|| anyhow!("no reference docs are attached to this task"))?;
        let s = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        if call.name == "search_docs" {
            let pack = s("pack");
            let (text, how) = d
                .search_text_ranked(&s("query"), Some(pack.as_str()))
                .await?;
            if !how.by_meaning.is_empty() || how.reranked {
                self.docs_found.locked().push(how);
            }
            return Ok(local(text));
        }
        let reference = s("ref");
        let text = tokio::task::spawn_blocking(move || d.read_text(&reference)).await??;
        Ok(local(text))
    }

    /// The `run_python` tool.
    async fn tool_python(&self, call: &ToolCall) -> Result<ToolOutput> {
        let a = &call.arguments;
        let s = |key: &str| a.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let plan = self
            .sandbox
            .as_ref()
            .ok_or_else(|| anyhow!("Python is off for this task"))?;
        self.keep_folder()?;
        let r = crate::sandbox::run_python(plan, &s("code")).await?;
        let mut text = match (r.timed_out, r.exit_code) {
            (true, _) => format!(
                "Stopped after {} seconds, the most code may run.\n",
                plan.timeout.as_secs()
            ),
            (_, Some(0)) => String::new(),
            (_, Some(c)) => format!("Exit code {c}.\n"),
            (_, None) => "The process ended without an exit code.\n".into(),
        };
        if !r.stdout.trim().is_empty() {
            text.push_str(&r.stdout);
        }
        if !r.stderr.trim().is_empty() {
            text.push_str("\n--- errors ---\n");
            text.push_str(&r.stderr);
        }
        if text.trim().is_empty() {
            text = "(no output; print what you want to see)".into();
        }
        Ok(local(text))
    }

    /// The `screenshot_page` tool.
    async fn tool_screenshot(&self, call: &ToolCall) -> Result<ToolOutput> {
        let a = &call.arguments;
        let s = |key: &str| a.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let browser = self
            .browser
            .as_ref()
            .ok_or_else(|| anyhow!("no Chrome, Edge or Chromium was found"))?;
        let page = self.guard.path(&s("path"));
        if !page.is_file() {
            bail!("{} does not exist", rel(&page, self.guard.workspace()));
        }
        let png = page.with_extension("png");
        let size = |k: &str, d: u64| {
            a.get(k)
                .and_then(Value::as_u64)
                .unwrap_or(d)
                .clamp(200, 3840) as u32
        };
        let (w, h) = (size("width", 1280), size("height", 800));
        let url = crate::browser::file_url(&page);
        crate::browser::screenshot(browser, &self.browser_profile, &url, &png, w, h).await?;
        Ok(ToolOutput {
            text: format!(
                "Saved {} ({w}x{h}).{}",
                rel(&png, self.guard.workspace()),
                if self.vision {
                    " The picture is attached; check it against the brief."
                } else {
                    ""
                }
            ),
            from_web: false,
            images: vec![png.to_string_lossy().into_owned()],
        })
    }

    /// The `use_browser` tool.
    async fn tool_browser(&self, call: &ToolCall) -> Result<ToolOutput> {
        let a = &call.arguments;
        let browser = self
            .browser
            .as_ref()
            .ok_or_else(|| anyhow!("no Chrome, Edge or Chromium was found"))?
            .clone();
        let (target, steps) = self.browser_call(a)?;
        let (url, from_web) = match &target {
            BrowseTarget::File(p) => {
                if !p.is_file() {
                    bail!("{} does not exist", rel(p, self.guard.workspace()));
                }
                (crate::browser::file_url(p), false)
            }
            BrowseTarget::Web(u) => (u.clone(), true),
        };
        let shot = a.get("screenshot").and_then(Value::as_bool) == Some(true);
        let got =
            crate::browser::browse(&browser, &self.browser_profile, &url, &steps, shot).await?;
        let mut text = format!("Page: {}\nTitle: {}\n", got.url, got.title);
        if !got.log.is_empty() {
            text.push_str("\nSteps:\n");
            for l in &got.log {
                text.push_str(&format!("- {l}\n"));
            }
        }
        let mut images = Vec::new();
        if let Some(png) = got.screenshot {
            let file = self.browser_shot_path(&target);
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&file, png)?;
            text.push_str(&format!(
                "\nScreenshot saved as {}.\n",
                rel(&file, self.guard.workspace())
            ));
            images.push(file.to_string_lossy().into_owned());
        }
        text.push_str("\nText on the page:\n");
        text.push_str(if got.text.trim().is_empty() {
            "(none)"
        } else {
            &got.text
        });
        Ok(ToolOutput {
            text,
            from_web,
            images,
        })
    }

    /// The `generate_image` tool.
    async fn tool_image(&self, call: &ToolCall) -> Result<ToolOutput> {
        let a = &call.arguments;
        let s = |key: &str| a.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let comfy = self
            .images
            .as_ref()
            .ok_or_else(|| anyhow!("image generation is not set up"))?;
        if comfy.cfg.free_gpu && comfy.cfg.is_local() {
            for b in &self.free_before_image {
                let _ = b.unload_own(&[]).await;
            }
        }
        let req = crate::images::ImageRequest {
            prompt: s("prompt"),
            negative: s("negative"),
            template: s("template"),
            seed: a.get("seed").and_then(Value::as_u64),
            count: a.get("count").and_then(Value::as_u64).unwrap_or(1) as u32,
        };
        let mut note = String::new();
        let made = match (&self.image_cloud, comfy.reachable().await) {
            (Some(c), false) => {
                let cost = c.usd_per_image * req.count.clamp(1, 4) as f64;
                let so_far: f64 = self.spent.locked().iter().map(|s| s.2).sum();
                if so_far + cost > self.image_budget_usd {
                    bail!(
                        "ComfyUI isn't running, and making this in the cloud (${cost:.2}) would pass the spend cap"
                    );
                }
                let made = c.generate(&req, &self.image_dir()).await?;
                let usd = c.usd_per_image * made.len() as f64;
                self.spent
                    .locked()
                    .push((c.backend.clone(), c.model.clone(), usd));
                note = format!(
                    "\nComfyUI wasn't running, so {} in the cloud made it (${usd:.2}).",
                    c.model
                );
                made
            }
            _ => comfy.generate(&req, &self.image_dir()).await?,
        };
        let files: Vec<String> = made.iter().map(|m| m.file.clone()).collect();
        let lines: Vec<String> = made
            .iter()
            .map(|m| {
                format!(
                    "- {} (seed {})",
                    rel(Path::new(&m.file), self.guard.workspace()),
                    m.seed
                )
            })
            .collect();
        Ok(ToolOutput {
            text: format!("Made {} image(s):\n{}{note}", made.len(), lines.join("\n")),
            from_web: false,
            images: files,
        })
    }

    /// The `recall` tool.
    async fn tool_recall(&self, call: &ToolCall) -> Result<ToolOutput> {
        let a = &call.arguments;
        let s = |key: &str| a.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let m = self
            .memory
            .as_ref()
            .ok_or_else(|| anyhow!("memory is not available"))?;
        let found = m.search(&s("query"), 8)?;
        Ok(local(if found.is_empty() {
            "Nothing remembered about that.".into()
        } else {
            found
                .iter()
                .map(|f| format!("- {}", f.line()))
                .collect::<Vec<_>>()
                .join("\n")
        }))
    }

    /// The `remember` tool.
    async fn tool_remember(&self, call: &ToolCall) -> Result<ToolOutput> {
        let a = &call.arguments;
        let s = |key: &str| a.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let m = self
            .memory
            .as_ref()
            .ok_or_else(|| anyhow!("memory is not available"))?;
        let tainted = self.guard.is_tainted();
        let ask = self.guard.profile().memory == Mode::Ask;
        // Kept to this project: asked for, a project fact, or a project
        // that keeps to its own memory.
        let project = match &m.view {
            Some(v) if v.only_own || s("for") == "this_project" => v.project.clone(),
            Some(v) if s("type") == "project" && s("for") != "every_task" => v.project.clone(),
            _ => String::new(),
        };
        let f = m.add(
            &crate::memory::NewFact {
                body: s("fact"),
                kind: s("type"),
                confidence: s("confidence"),
                source: self
                    .task_id
                    .map(|t| format!("task:{t}"))
                    .unwrap_or_else(|| "task".into()),
                pending: tainted || ask,
                project,
                ..Default::default()
            },
            &self.secrets,
        )?;
        let kept = if f.project.is_empty() {
            String::new()
        } else {
            format!(" Only tasks in project {} will be given it.", f.project)
        };
        Ok(local(if f.status == crate::memory::Status::Pending {
            format!("Saved as {} for the person to approve (this task read web content, or the profile asks first).{kept}", f.id)
        } else {
            format!("Remembered as {}.{kept}", f.id)
        }))
    }

    /// The `write_file` tool.
    async fn tool_write_file(&self, call: &ToolCall) -> Result<ToolOutput> {
        let a = &call.arguments;
        let s = |key: &str| a.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let p = self.guard.path(&s("path"));
        let content = s("content");
        self.check_no_secret(&content)?;
        self.keep_copy(&p)?;
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&p, &content).with_context(|| format!("writing {}", p.display()))?;
        Ok(local(format!(
            "Wrote {} ({} bytes).",
            rel(&p, self.guard.workspace()),
            content.len()
        )))
    }

    /// The `replace_in_file` tool.
    async fn tool_replace_in_file(&self, call: &ToolCall) -> Result<ToolOutput> {
        let a = &call.arguments;
        let s = |key: &str| a.get(key).and_then(Value::as_str).unwrap_or("").to_string();
        let p = self.guard.path(&s("path"));
        let (old, new) = (s("old"), s("new"));
        self.check_no_secret(&new)?;
        let text =
            std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
        let found = super::edit::find(&text, &old, &new)
            .map_err(|why| anyhow!("{}: {}", rel(&p, self.guard.workspace()), why))?;
        self.keep_copy(&p)?;
        std::fs::write(
            &p,
            format!(
                "{}{}{}",
                &text[..found.start],
                found.new,
                &text[found.end..]
            ),
        )?;
        Ok(local(format!(
            "Updated {}{}.",
            rel(&p, self.guard.workspace()),
            if found.how.is_empty() {
                String::new()
            } else {
                format!(" ({})", found.how)
            }
        )))
    }
}

/// A tool result that came from this PC, not the web.
fn local(text: String) -> ToolOutput {
    ToolOutput {
        text,
        from_web: false,
        images: Vec::new(),
    }
}

/// True for an http(s) address.
pub(super) fn is_web_address(raw: &str) -> bool {
    let t = raw.trim().to_ascii_lowercase();
    t.starts_with("http://") || t.starts_with("https://") || t.starts_with("www.")
}
