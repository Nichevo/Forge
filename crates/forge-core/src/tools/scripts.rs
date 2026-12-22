//! Code mode: a script that calls tools.

use super::*;

/// Tools a code-mode script may call: they read, and send nothing out
/// beyond what the task may already fetch.
pub const CODE_MODE_TOOLS: &[&str] = &[
    "list_dir",
    "read_file",
    "read_document",
    "search_files",
    "web_search",
    "web_fetch",
    "recall",
    "search_docs",
    "read_doc",
    "current_time",
    "calculate",
    "date_math",
];

/// Most tool calls one script may make.
pub const CODE_MODE_CALLS: usize = 50;

/// `forge.py`, put next to a code-mode script: `tools.read_file(path=...)`
/// writes a request file and waits for Forge's answer.
pub(super) const CODE_MODE_HELPER: &str = r#"import json, os, time, uuid

_RPC = os.path.join(os.path.dirname(os.path.abspath(__file__)), "rpc")


class ToolError(Exception):
    pass


def _read(path):
    # On Windows a file that was just renamed can be held open for a moment
    # by a virus scanner or the indexer: try again for a few seconds.
    for attempt in range(250):
        try:
            with open(path, encoding="utf-8") as f:
                r = json.load(f)
            break
        except (PermissionError, ValueError):
            if attempt == 249:
                raise
            time.sleep(0.02)
    for _ in range(50):
        try:
            os.remove(path)
            break
        except PermissionError:
            time.sleep(0.02)
        except FileNotFoundError:
            break
    return r


class _Tools:
    def __getattr__(self, name):
        def call(**arguments):
            i = "%d-%s" % (time.time_ns(), uuid.uuid4().hex[:8])
            tmp = os.path.join(_RPC, i + ".tmp")
            with open(tmp, "w", encoding="utf-8") as f:
                json.dump({"name": name, "arguments": arguments}, f)
            os.replace(tmp, os.path.join(_RPC, i + ".req"))
            res = os.path.join(_RPC, i + ".res")
            while not os.path.exists(res):
                time.sleep(0.02)
            r = _read(res)
            if "error" in r:
                raise ToolError(r["error"])
            return r["text"]

        return call


tools = _Tools()
"#;

impl Toolbox {
    /// Code mode: run a script whose `tools.name(...)` calls come back to
    /// Forge through files in `.forge/script/rpc` in the task's folder (the
    /// sandbox has no network). Only tools that read are served, and only
    /// when the task's profile allows them without asking.
    pub(super) async fn run_script(&self, code: &str) -> Result<ToolOutput> {
        let plan = self
            .sandbox
            .as_ref()
            .ok_or_else(|| anyhow!("Python is off for this task"))?;
        if plan.read_only {
            bail!("this task's folder is read-only, so scripts cannot call tools; use run_python");
        }
        self.keep_folder()?;
        // Its own folder inside .forge: removing it afterwards must not
        // take the task's kept outputs (.forge/output) and the rest with it.
        let bridge = plan.host_dir.join(".forge").join("script");
        let rpc = bridge.join("rpc");
        let _ = std::fs::remove_dir_all(&rpc);
        std::fs::create_dir_all(&rpc)?;
        std::fs::write(bridge.join("forge.py"), CODE_MODE_HELPER)?;
        let inner_dir = format!("{}/.forge/script", plan.workdir.trim_end_matches('/'));
        let script = format!("import sys; sys.path.insert(0, {inner_dir:?})\n{code}");
        let run = crate::sandbox::run_python(plan, &script);
        let (ran, log, from_web) = self.serve_script(&rpc, run).await;
        let _ = std::fs::remove_dir_all(&bridge);
        let r = ran?;
        let mut text = match (r.timed_out, r.exit_code) {
            (true, _) => format!(
                "Stopped after {} seconds, the most code may run.\n",
                plan.timeout.as_secs()
            ),
            (_, Some(0)) => String::new(),
            (_, Some(c)) => format!("Exit code {c}.\n"),
            (_, None) => "The process ended without an exit code.\n".into(),
        };
        if !log.is_empty() {
            text.push_str(&format!(
                "[{} tool call(s): {}]\n",
                log.len(),
                log.join(", ")
            ));
        }
        if !r.stdout.trim().is_empty() {
            text.push_str(&r.stdout);
        }
        if !r.stderr.trim().is_empty() {
            text.push_str("\n--- errors ---\n");
            text.push_str(&r.stderr);
        }
        if r.stdout.trim().is_empty() && r.stderr.trim().is_empty() {
            text.push_str("(no output; print what you want to see)");
        }
        Ok(ToolOutput {
            text,
            from_web,
            images: Vec::new(),
        })
    }

    /// Answer a running script's tool calls until it ends.
    pub(super) async fn serve_script<F>(
        &self,
        rpc: &Path,
        run: F,
    ) -> (Result<crate::sandbox::Ran>, Vec<String>, bool)
    where
        F: std::future::Future<Output = Result<crate::sandbox::Ran>>,
    {
        tokio::pin!(run);
        let mut calls = 0usize;
        let mut from_web = false;
        let mut log: Vec<String> = Vec::new();
        let ran = loop {
            tokio::select! {
                r = &mut run => break r,
                _ = tokio::time::sleep(Duration::from_millis(40)) => {}
            }
            let Ok(rd) = std::fs::read_dir(rpc) else {
                continue;
            };
            let mut reqs: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "req"))
                .collect();
            reqs.sort();
            for req in reqs {
                // A request a scanner still holds open is read on a later turn.
                let Ok(body) = std::fs::read_to_string(&req) else {
                    continue;
                };
                if std::fs::remove_file(&req).is_err() && req.exists() {
                    continue;
                }
                calls += 1;
                let reply = match self.script_call(&body, calls).await {
                    Ok((name, out)) => {
                        from_web |= out.from_web;
                        log.push(name);
                        json!({"text": self.secrets.redact(&truncate_middle(&out.text, MAX_OUTPUT_CHARS))})
                    }
                    Err(e) => json!({"error": format!("{e:#}")}),
                };
                let tmp = req.with_extension("restmp");
                if std::fs::write(&tmp, reply.to_string()).is_ok() {
                    // The rename can be refused for a moment on Windows too.
                    for _ in 0..50 {
                        if std::fs::rename(&tmp, req.with_extension("res")).is_ok() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                }
            }
        };
        (ran, log, from_web)
    }

    /// One tool call from a script: only reading tools the profile allows
    /// without asking.
    pub(super) async fn script_call(&self, body: &str, n: usize) -> Result<(String, ToolOutput)> {
        if n > CODE_MODE_CALLS {
            bail!("a script may call tools at most {CODE_MODE_CALLS} times");
        }
        let v: Value = serde_json::from_str(body).context("reading the tool call")?;
        let name = v["name"].as_str().unwrap_or("").to_string();
        if !CODE_MODE_TOOLS.contains(&name.as_str()) {
            bail!(
                "scripts cannot call {name}; they may call {}",
                CODE_MODE_TOOLS.join(", ")
            );
        }
        if !self.specs().iter().any(|s| s.name == name) {
            bail!("{name} is not allowed for this task");
        }
        let call = ToolCall {
            id: format!("script-{n}"),
            name: name.clone(),
            arguments: v["arguments"].clone(),
        };
        match self.plan(&call)? {
            Plan::Act(actions) => match self.decide(&actions) {
                Decision::Allow => {}
                Decision::Ask(why) => bail!(
                    "{name} needs the person's OK here ({why}); call it as a normal tool instead"
                ),
                Decision::Deny(why) => bail!("refused: {why}"),
            },
            _ => bail!("{name} cannot be called from a script"),
        }
        let out = Box::pin(self.execute_inner(&call)).await?;
        Ok((name, out))
    }
}
