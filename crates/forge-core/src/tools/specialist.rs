//! The `use_specialist` tool: hand one job to a model in the Specialist
//! group (see `specialist.rs`).

use super::*;

impl Toolbox {
    /// The tool, when the task has specialists it may use.
    pub(super) fn specialist_spec(&self) -> Option<ToolSpec> {
        let p = self.guard.profile();
        let kinds: Vec<&Helper> = self
            .specialists
            .iter()
            .filter(|h| match h.kind.as_str() {
                "browser" => p.web_fetch != Mode::Off && self.browser.is_some(),
                "vision" => p.read_files != Mode::Off,
                _ => true,
            })
            .collect();
        if kinds.is_empty() {
            return None;
        }
        let on_hand: Vec<String> = kinds
            .iter()
            .map(|h| format!("{} ({})", h.kind, h.model))
            .collect();
        Some(spec(
            "use_specialist",
            &format!(
                "Hand one job to a specialist model and get its answer back. On hand: {}. \
                 browser: give a url and a goal; it looks at the page and clicks and types like a person, \
                 for sites web_fetch and use_browser can't manage. vision: give a picture in the workspace \
                 and a question. general: give a question.",
                on_hand.join(", ")
            ),
            json!({"type":"object","properties":{
                "kind":{"type":"string","enum": kinds.iter().map(|h| h.kind.clone()).collect::<Vec<_>>()},
                "ask":{"type":"string","description":"The goal or question, in full: the specialist sees nothing else."},
                "url":{"type":"string","description":"browser: the http(s) page to start on."},
                "picture":{"type":"string","description":"vision: a picture file, relative to the workspace."},
                "steps":{"type":"integer","description":"browser: most actions to take, default 15, at most 30."}},
                "required":["kind","ask"]}),
        ))
    }

    fn helper(&self, kind: &str) -> Result<&Helper> {
        self.specialists
            .iter()
            .find(|h| h.kind == kind)
            .ok_or_else(|| {
                anyhow!(
                    "no {kind} specialist is on hand; ones you can use: {}",
                    self.specialists
                        .iter()
                        .map(|h| h.kind.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
    }

    /// What a call would do, for the permission check.
    pub(super) fn plan_specialist(&self, a: &Value) -> Result<Plan> {
        let kind = a["kind"].as_str().unwrap_or("");
        self.helper(kind)?;
        Ok(Plan::Act(match kind {
            "browser" => {
                let url = a["url"]
                    .as_str()
                    .map(str::trim)
                    .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
                    .ok_or_else(|| anyhow!("a browser specialist needs an http(s) 'url'"))?
                    .to_string();
                // It may click and type: an outward action on that site.
                vec![
                    Action::WebFetch(url.clone()),
                    Action::Act {
                        method: "use".into(),
                        url,
                    },
                    Action::WriteFile(self.guard.path("specialist.png")),
                ]
            }
            "vision" => {
                let pic = a["picture"]
                    .as_str()
                    .ok_or_else(|| anyhow!("a vision specialist needs a 'picture'"))?;
                vec![Action::ReadFile(self.guard.path(pic))]
            }
            _ => Vec::new(),
        }))
    }

    /// Run the call.
    pub(super) async fn tool_specialist(&self, call: &ToolCall) -> Result<ToolOutput> {
        let a = &call.arguments;
        let kind = a["kind"].as_str().unwrap_or("");
        let h = self.helper(kind)?.clone();
        let ask = a["ask"].as_str().unwrap_or("").trim().to_string();
        if ask.is_empty() {
            bail!("use_specialist needs an 'ask': the goal or question in full");
        }
        let head = format!("Specialist {} ({kind}) says:\n", h.model);
        match kind {
            "browser" => {
                let browser = self
                    .browser
                    .as_ref()
                    .ok_or_else(|| anyhow!("no Chrome, Edge or Chromium was found"))?
                    .clone();
                let url = a["url"].as_str().unwrap_or("").trim().to_string();
                let steps = a["steps"]
                    .as_u64()
                    .map_or(crate::specialist::BROWSER_STEPS, |n| n as u32);
                let run = crate::specialist::drive_browser(
                    &h,
                    &browser,
                    &self.browser_profile,
                    &url,
                    &ask,
                    steps,
                )
                .await?;
                let mut text = head;
                text.push_str(run.answer.as_deref().unwrap_or(
                    "(it did not say it was done: it ran out of steps or stopped; see the page below)",
                ));
                if let Some(w) = &run.wants {
                    text.push_str(&format!(
                        "\n\nIt wanted to go to another site: {w}. Call use_specialist again with that url if it is needed."
                    ));
                }
                text.push_str(&format!(
                    "\n\nEnded on: {} ({})\nActions:\n",
                    run.url, run.title
                ));
                for (i, l) in run.log.iter().enumerate() {
                    text.push_str(&format!("{}. {l}\n", i + 1));
                }
                let mut images = Vec::new();
                if let Some(png) = run.screenshot {
                    let file = self.guard.path("specialist.png");
                    std::fs::write(&file, png)?;
                    text.push_str("\nScreenshot of the last page saved as specialist.png.\n");
                    images.push(file.to_string_lossy().into_owned());
                }
                text.push_str("\nText on the last page:\n");
                text.push_str(if run.text.trim().is_empty() {
                    "(none)"
                } else {
                    &run.text
                });
                Ok(ToolOutput {
                    text,
                    from_web: true,
                    images,
                })
            }
            "vision" => {
                let pic = self.guard.path(a["picture"].as_str().unwrap_or(""));
                let said = crate::specialist::ask_picture(&h, &pic, &ask).await?;
                Ok(ToolOutput {
                    text: head + &said,
                    from_web: false,
                    images: Vec::new(),
                })
            }
            _ => {
                let said = crate::specialist::ask_general(&h, &ask).await?;
                Ok(ToolOutput {
                    text: head + &said,
                    from_web: false,
                    images: Vec::new(),
                })
            }
        }
    }
}

use crate::specialist::Helper;
