//! Model backends: the places a task can run.
//!
//! Forge is not tied to one model server. Each backend is a named entry in
//! `forge.toml`, such as this PC's Ollama, a second PC on the network, a
//! llama.cpp or LM Studio server, or a cloud API with an OpenAI-compatible
//! endpoint.

use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::chat::{ChatMessage, ChatOptions, ChatResult, ToolSpec};
use crate::ollama::{OllamaClient, RunningModel, DEFAULT_OLLAMA_URL};
use crate::openai::OpenAiClient;
use crate::permissions::Profile;
use crate::secrets::{reference_name, Secrets, SecretsConfig};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackendKind {
    /// Ollama's own API. Reports loaded models and VRAM use.
    #[serde(rename = "ollama")]
    Ollama,
    /// Any OpenAI-compatible server or API.
    #[serde(rename = "openai")]
    OpenAi,
    /// Claude, through Anthropic's Messages API.
    #[serde(rename = "anthropic")]
    Anthropic,
    /// You. Tasks sent here wait in your "Waiting for you" list.
    #[serde(rename = "human")]
    Human,
}

impl BackendKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ollama => "ollama",
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::Human => "human",
        }
    }
}

/// One `[[backends]]` entry in `forge.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackendConfig {
    /// Short name used on the command line and stored with each run.
    pub name: String,
    pub kind: BackendKind,
    /// Server address. Not used for `human`.
    #[serde(default)]
    pub url: String,
    /// Name of the environment variable that holds the API key, if any.
    /// The key itself is never stored in the config file.
    #[serde(default)]
    pub api_key_env: Option<String>,
    /// The API key as a secret reference, e.g. `secret:anthropic`. Plain
    /// keys are refused.
    #[serde(default)]
    pub api_key: Option<String>,
    /// How many tasks may run here at once. On a GPU the real limit is
    /// free VRAM, which Forge also checks. Defaults to 1.
    #[serde(default)]
    pub max_parallel: Option<u32>,
    /// GPU memory on that machine, used later to decide what fits where.
    #[serde(default)]
    pub vram_gb: Option<f32>,
    /// RAM on that machine, for whether a model too big for the GPU can
    /// still run partly from RAM. Forge reads it itself for this PC.
    #[serde(default)]
    pub ram_gb: Option<f32>,
    /// True for paid or remote services. The router will only send work
    /// here when a task allows cloud escalation.
    #[serde(default)]
    pub cloud: bool,
    /// Free text, e.g. "Office PC, RTX 2080".
    #[serde(default)]
    pub note: Option<String>,
    /// Address of `forge agent` on that machine, which reports its GPU,
    /// e.g. `http://office-pc.tail1234.ts.net:7172`.
    #[serde(default)]
    pub agent_url: Option<String>,
    /// The agent's token as a secret reference, e.g. `secret:office-agent`.
    #[serde(default)]
    pub agent_token: Option<String>,
    /// For Claude: how hard it thinks (`low`, `medium`, `high`, `xhigh`,
    /// `max`). Defaults to `high`.
    #[serde(default)]
    pub effort: Option<String>,
}

impl BackendConfig {
    /// True when the backend runs on this PC, so this PC's GPU readings
    /// describe it.
    pub fn is_local(&self) -> bool {
        if matches!(self.kind, BackendKind::Human | BackendKind::Anthropic) {
            return false;
        }
        let url = self.url.trim();
        let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
        let host = if let Some(v6) = rest.strip_prefix('[') {
            v6.split(']').next().unwrap_or("")
        } else {
            rest.split(['/', ':']).next().unwrap_or("")
        };
        matches!(
            host.to_ascii_lowercase().as_str(),
            "localhost" | "127.0.0.1" | "0.0.0.0" | "::1" | ""
        )
    }
}

/// Web search settings (`[search]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SearchConfig {
    /// `brave` (needs a key), `browser` or `duckduckgo` (no key).
    pub provider: String,
    /// The API key as a secret reference.
    pub api_key: String,
    pub results: u32,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            provider: "brave".into(),
            api_key: "secret:brave".into(),
            results: 8,
        }
    }
}

/// Browser settings (`[browser]`). Forge uses its own Chromium profile,
/// signed in to nothing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BrowserConfig {
    /// Path to chrome.exe, msedge.exe or chromium. Found automatically if unset.
    pub path: Option<String>,
}

/// Background service settings (`[daemon]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DaemonConfig {
    /// Address to listen on. Only this PC (127.0.0.1) or a Tailscale
    /// address (100.64.0.0/10) is accepted; never 0.0.0.0.
    pub listen: String,
    /// ntfy topic URL for phone notifications, e.g. `http://ntfy.my-tailnet.ts.net/forge`.
    pub ntfy_url: Option<String>,
    /// Hours an approval waits before the task is set aside.
    pub approval_timeout_hours: u32,
    /// If set, requests that arrive through `tailscale serve` must come from
    /// one of these Tailscale logins.
    pub tailscale_users: Vec<String>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:7171".into(),
            ntfy_url: None,
            approval_timeout_hours: 12,
            tailscale_users: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForgeConfig {
    /// Backend used when neither the task nor the command line names one.
    #[serde(default)]
    pub default_backend: Option<String>,
    /// Model used when neither the task nor the command line names one.
    #[serde(default)]
    pub default_model: Option<String>,
    /// Profile used when a task does not name one. Defaults to `chat`.
    #[serde(default)]
    pub default_profile: Option<String>,
    #[serde(default)]
    pub backends: Vec<BackendConfig>,
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub secrets: SecretsConfig,
    #[serde(default)]
    pub search: SearchConfig,
    #[serde(default)]
    pub browser: BrowserConfig,
    #[serde(default)]
    pub daemon: DaemonConfig,
    #[serde(default)]
    pub update: crate::update::UpdateConfig,
    #[serde(default)]
    pub router: crate::router::RouterConfig,
    #[serde(default)]
    pub roles: Vec<crate::roles::Role>,
    #[serde(default)]
    pub playbooks: Vec<crate::roles::Playbook>,
    #[serde(default)]
    pub memory: crate::memory::MemoryConfig,
    /// The brief each task gets before it starts (see `brief.rs`).
    #[serde(default)]
    pub brief: crate::brief::BriefConfig,
    #[serde(default)]
    pub backup: crate::backup::BackupConfig,
    #[serde(default)]
    pub images: crate::images::ImagesConfig,
    #[serde(default)]
    pub limits: crate::resources::LimitsConfig,
    #[serde(default)]
    pub placement: PlacementConfig,
    #[serde(default)]
    pub cloud: crate::cloud::CloudConfig,
    #[serde(default)]
    pub report: crate::report::ReportConfig,
    #[serde(default)]
    pub costs: crate::costs::CostsConfig,
    /// Every AI model run on this PC, not only Forge's (see `ai_use`).
    #[serde(default)]
    pub ai_use: crate::ai_use::AiUseConfig,
    #[serde(default)]
    pub sandbox: crate::sandbox::SandboxConfig,
    #[serde(default)]
    pub models: crate::models::ModelsConfig,
    /// Your Claude Code and Codex sessions (see `sessions.rs`).
    #[serde(default)]
    pub sessions: crate::sessions::SessionsConfig,
    /// Your MCP servers, offered to tasks whose profile allows `mcp`.
    #[serde(default)]
    pub mcp_servers: Vec<crate::mcp_client::McpServerConfig>,
    /// Coding agents tasks may hand work to (aider, opencode).
    #[serde(default)]
    pub delegates: Vec<crate::tools::DelegateConfig>,
    /// A local model's second opinion on actions that need your OK.
    #[serde(default)]
    pub screen: crate::permissions::ScreenConfig,
    /// Your time zone, such as "Pacific/Auckland". Unset: the one Windows
    /// is set to.
    #[serde(default)]
    pub timezone: Option<String>,
}

/// `[placement]`: let Forge choose which PC runs a task.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PlacementConfig {
    /// Off by default: tasks run on the default backend unless they name
    /// one. On, a task that names no backend goes to whichever of
    /// `workers` has room and a model for it, so both GPUs work at once.
    pub auto: bool,
    /// Ollama backends that take work, in order of preference. Empty means
    /// every Ollama backend that is not cloud.
    pub workers: Vec<String>,
}

impl ForgeConfig {
    /// The backends automatic placement may use, in order of preference.
    pub fn workers(&self) -> Vec<&BackendConfig> {
        if self.placement.workers.is_empty() {
            self.backends
                .iter()
                .filter(|b| b.kind == BackendKind::Ollama && !b.cloud)
                .collect()
        } else {
            self.placement
                .workers
                .iter()
                .filter_map(|n| self.find(n))
                .collect()
        }
    }

    /// Parse `forge.toml` text and fill in defaults.
    pub fn parse(text: &str) -> Result<Self> {
        let mut cfg: ForgeConfig = toml::from_str(text).context("reading forge.toml")?;
        cfg.finish()?;
        Ok(cfg)
    }

    /// Load `forge.toml` from `path`. A missing file gives the defaults: one
    /// Ollama backend at `OLLAMA_HOST` or the standard address.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).with_context(|| format!("in {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut cfg = Self::default();
                cfg.finish()?;
                Ok(cfg)
            }
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    fn finish(&mut self) -> Result<()> {
        if let Some(z) = &self.timezone {
            crate::everyday::find_zone(z).context("timezone in forge.toml")?;
        }
        self.costs
            .guess_from_zone(crate::everyday::local_zone(self.timezone.as_deref()));
        if self.backends.is_empty() {
            let url =
                std::env::var("OLLAMA_HOST").unwrap_or_else(|_| DEFAULT_OLLAMA_URL.to_string());
            self.backends.push(BackendConfig {
                name: "local".into(),
                kind: BackendKind::Ollama,
                url,
                api_key_env: None,
                api_key: None,
                max_parallel: None,
                vram_gb: None,
                ram_gb: None,
                cloud: false,
                note: Some("Ollama on this PC".into()),
                agent_url: None,
                agent_token: None,
                effort: None,
            });
        }
        // You are always a place a task can go.
        if !self.backends.iter().any(|b| b.kind == BackendKind::Human) && self.find("you").is_none()
        {
            self.backends.push(BackendConfig {
                name: "you".into(),
                kind: BackendKind::Human,
                url: String::new(),
                api_key_env: None,
                api_key: None,
                max_parallel: None,
                vram_gb: None,
                ram_gb: None,
                cloud: false,
                note: Some("Tasks for you to do or decide".into()),
                agent_url: None,
                agent_token: None,
                effort: None,
            });
        }
        for b in &self.backends {
            if let Some(k) = &b.api_key {
                if reference_name(k).is_none() {
                    bail!(
                        "backend '{}': api_key must be a secret reference like 'secret:{}', not the key itself",
                        b.name, b.name
                    );
                }
            }
            if let Some(k) = &b.agent_token {
                if reference_name(k).is_none() {
                    bail!(
                        "backend '{}': agent_token must be a secret reference like 'secret:{}-agent', not the token itself",
                        b.name, b.name
                    );
                }
            }
            if b.kind == BackendKind::Anthropic && !b.cloud {
                bail!(
                    "backend '{}' is Claude, a paid cloud service: add cloud = true",
                    b.name
                );
            }
            if !matches!(b.kind, BackendKind::Human | BackendKind::Anthropic)
                && b.url.trim().is_empty()
            {
                bail!("backend '{}' needs a url", b.name);
            }
        }
        let mut names = std::collections::HashSet::new();
        for p in &self.profiles {
            if !names.insert(p.name.as_str()) {
                bail!("two profiles are named '{}'", p.name);
            }
        }
        if let Some(d) = &self.default_profile {
            crate::permissions::find_profile(&self.profiles, d)?;
        }
        if reference_name(&self.search.api_key).is_none() {
            bail!("[search] api_key must be a secret reference like 'secret:brave'");
        }
        let mut seen = std::collections::HashSet::new();
        for b in &self.backends {
            if b.name.trim().is_empty() {
                bail!("every backend needs a name");
            }
            if !seen.insert(b.name.as_str()) {
                bail!("two backends are named '{}'", b.name);
            }
        }
        if let Some(c) = &self.cloud.backend {
            match self.find(c) {
                None => bail!("[cloud] backend '{c}' is not one of the backends listed"),
                Some(b) if !b.cloud => bail!("[cloud] backend '{c}' needs cloud = true"),
                _ => {}
            }
        }
        for w in &self.placement.workers {
            match self.find(w) {
                None => bail!("[placement] worker '{w}' is not one of the backends listed"),
                Some(b) if b.cloud || b.kind == BackendKind::Human => {
                    bail!("[placement] worker '{w}' must be a PC with a GPU, not cloud or you")
                }
                _ => {}
            }
        }
        if let Some(d) = &self.default_backend {
            if self.find(d).is_none() {
                bail!("default_backend '{d}' is not one of the backends listed");
            }
        }
        Ok(())
    }

    pub fn find(&self, name: &str) -> Option<&BackendConfig> {
        self.backends.iter().find(|b| b.name == name)
    }

    /// The backend to use: `wanted` if given, else `default_backend`, else
    /// the first one listed.
    pub fn pick(&self, wanted: Option<&str>) -> Result<&BackendConfig> {
        let name = wanted.or(self.default_backend.as_deref());
        match name {
            Some(n) => self.find(n).ok_or_else(|| {
                let names: Vec<_> = self.backends.iter().map(|b| b.name.as_str()).collect();
                anyhow!("no backend named '{n}'. Configured: {}", names.join(", "))
            }),
            None => Ok(&self.backends[0]),
        }
    }
}

/// A model as listed by any backend.
#[derive(Debug, Clone, Serialize)]
pub struct ModelEntry {
    pub name: String,
    pub size_bytes: Option<u64>,
    pub parameter_size: Option<String>,
    pub quantization: Option<String>,
}

enum Client {
    Ollama(OllamaClient),
    OpenAi(OpenAiClient),
    Anthropic(crate::anthropic::AnthropicClient),
    Human,
}

/// A connected backend.
pub struct Backend {
    config: BackendConfig,
    client: Client,
}

impl Backend {
    /// Connect using only environment variables for API keys.
    pub fn connect(config: &BackendConfig) -> Result<Self> {
        Self::connect_with(config, None)
    }

    /// Connect, resolving `api_key = "secret:..."` through `secrets`.
    pub fn connect_with(config: &BackendConfig, secrets: Option<&Secrets>) -> Result<Self> {
        let client =
            match config.kind {
                BackendKind::Ollama => Client::Ollama(OllamaClient::new(&config.url)?),
                BackendKind::OpenAi => {
                    let mut key = config
                        .api_key_env
                        .as_deref()
                        .and_then(|var| std::env::var(var).ok());
                    if key.is_none() {
                        if let (Some(r), Some(s)) = (config.api_key.as_deref(), secrets) {
                            key = Some(s.resolve_reference(r).with_context(|| {
                                format!("API key for backend '{}'", config.name)
                            })?);
                        }
                    }
                    Client::OpenAi(OpenAiClient::new(&config.url, key)?)
                }
                BackendKind::Anthropic => {
                    let mut key = config
                        .api_key_env
                        .as_deref()
                        .and_then(|var| std::env::var(var).ok());
                    if key.is_none() {
                        if let (Some(r), Some(s)) = (config.api_key.as_deref(), secrets) {
                            key = Some(s.resolve_reference(r).with_context(|| {
                                format!("API key for backend '{}'", config.name)
                            })?);
                        }
                    }
                    Client::Anthropic(crate::anthropic::AnthropicClient::new(
                        &config.url,
                        key,
                        config.effort.as_deref(),
                    )?)
                }
                BackendKind::Human => Client::Human,
            };
        Ok(Self {
            config: config.clone(),
            client,
        })
    }

    pub fn name(&self) -> &str {
        &self.config.name
    }

    pub fn config(&self) -> &BackendConfig {
        &self.config
    }

    pub fn url(&self) -> &str {
        match &self.client {
            Client::Ollama(c) => c.base_url(),
            Client::OpenAi(c) => c.base_url(),
            Client::Anthropic(_) => crate::anthropic::DEFAULT_URL,
            Client::Human => "",
        }
    }

    pub fn is_human(&self) -> bool {
        matches!(self.client, Client::Human)
    }

    pub async fn list_models(&self) -> Result<Vec<ModelEntry>> {
        Ok(match &self.client {
            Client::Ollama(c) => c
                .list_models()
                .await?
                .into_iter()
                .map(|m| {
                    let d = m.details.unwrap_or_default();
                    ModelEntry {
                        name: m.name,
                        size_bytes: Some(m.size).filter(|s| *s > 0),
                        parameter_size: d.parameter_size,
                        quantization: d.quantization_level,
                    }
                })
                .collect(),
            Client::OpenAi(c) => c
                .list_models()
                .await?
                .into_iter()
                .map(|m| ModelEntry {
                    name: m.id,
                    size_bytes: None,
                    parameter_size: None,
                    quantization: None,
                })
                .collect(),
            Client::Anthropic(c) => c
                .list_models()
                .await?
                .into_iter()
                .map(|m| ModelEntry {
                    name: m.id,
                    size_bytes: None,
                    parameter_size: None,
                    quantization: None,
                })
                .collect(),
            Client::Human => Vec::new(),
        })
    }

    /// Models loaded in memory, where the backend reports them (Ollama does;
    /// OpenAI-compatible servers return `None`).
    pub async fn loaded_models(&self) -> Result<Option<Vec<RunningModel>>> {
        match &self.client {
            Client::Ollama(c) => Ok(Some(c.running_models().await?)),
            Client::OpenAi(_) | Client::Anthropic(_) | Client::Human => Ok(None),
        }
    }

    /// What the backend says about a model, where it can: Ollama, and
    /// OpenAI-compatible servers that report their context window (vLLM,
    /// SGLang). Those are assumed to take tools.
    pub async fn model_facts(&self, model: &str) -> Result<Option<crate::ollama::ModelFacts>> {
        match &self.client {
            Client::Ollama(c) => Ok(Some(c.show(model).await?)),
            Client::OpenAi(c) => Ok(c
                .list_models()
                .await?
                .into_iter()
                .find(|m| m.id == model)
                .and_then(|m| m.max_model_len)
                .map(|len| crate::ollama::ModelFacts {
                    context_length: Some(len),
                    capabilities: vec!["completion".into(), "tools".into()],
                    ..Default::default()
                })),
            Client::Anthropic(_) | Client::Human => Ok(None),
        }
    }

    /// True if Forge can download and remove models on this backend.
    pub fn manages_models(&self) -> bool {
        matches!(self.client, Client::Ollama(_))
    }

    /// Download a model onto this backend.
    pub async fn pull_model(
        &self,
        model: &str,
        on_progress: impl FnMut(&str, Option<u64>, Option<u64>),
    ) -> Result<()> {
        match &self.client {
            Client::Ollama(c) => c.pull(model, on_progress).await,
            _ => bail!(
                "Forge can only download models onto Ollama; add them to '{}' with its own tools",
                self.config.name
            ),
        }
    }

    /// Remove a model from this backend.
    pub async fn delete_model(&self, model: &str) -> Result<()> {
        match &self.client {
            Client::Ollama(c) => c.delete(model).await,
            _ => bail!(
                "Forge can only remove models from Ollama; remove it from '{}' with its own tools",
                self.config.name
            ),
        }
    }

    /// Unload one model from memory now, to free the GPU.
    pub async fn unload(&self, model: &str) -> Result<()> {
        match &self.client {
            Client::Ollama(c) => c.unload(model).await,
            _ => bail!(
                "Forge can only unload models from Ollama; '{}' manages its own memory",
                self.config.name
            ),
        }
    }

    /// Unload the models Forge itself used on this backend, to free the
    /// GPU for something else. Models Forge never asked, and the ones in
    /// `keep` (another app is using them now), stay loaded: the model
    /// you have open in Open WebUI is yours, not Forge's to unload.
    /// Returns the models unloaded.
    pub async fn unload_own(&self, keep: &[String]) -> Result<Vec<String>> {
        let Client::Ollama(c) = &self.client else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for m in c.running_models().await? {
            if keep.contains(&m.name) || !forge_used(&self.config.url, &m.name) {
                continue;
            }
            c.unload(&m.name).await?;
            out.push(m.name);
        }
        Ok(out)
    }

    /// Unload every model in memory except the ones in `keep` (in use
    /// right now), whoever loaded it: for when you pause everything.
    /// Returns the models unloaded.
    pub async fn unload_idle(&self, keep: &[String]) -> Result<Vec<String>> {
        let Client::Ollama(c) = &self.client else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for m in c.running_models().await? {
            if keep.contains(&m.name) {
                continue;
            }
            c.unload(&m.name).await?;
            out.push(m.name);
        }
        Ok(out)
    }

    /// Unload every model this backend has in memory, to free the GPU.
    /// Only for when you ask for it (`forge image` from the command line);
    /// Forge's own stepping aside uses [`Backend::unload_own`].
    pub async fn unload_all(&self) -> Result<usize> {
        match &self.client {
            Client::Ollama(c) => {
                let loaded = c.running_models().await?;
                for m in &loaded {
                    c.unload(&m.name).await?;
                }
                Ok(loaded.len())
            }
            Client::OpenAi(_) | Client::Anthropic(_) | Client::Human => Ok(0),
        }
    }

    /// Turn texts into vectors with an embedding model, one per text.
    pub async fn embed(&self, model: &str, input: &[String]) -> Result<Vec<Vec<f32>>> {
        let _busy = self.config.is_local().then(|| OwnWork::start(model));
        self.note_own_model(model);
        let out = match &self.client {
            Client::Ollama(c) => c.embed(model, input).await?,
            Client::OpenAi(c) => c.embed(model, input).await?,
            Client::Anthropic(_) => bail!(
                "'{}' has no embedding models; use an Ollama backend for the variety map",
                self.config.name
            ),
            Client::Human => bail!("'{}' is a person, not a model", self.config.name),
        };
        if out.len() != input.len() {
            bail!(
                "{model} gave {} vectors for {} texts",
                out.len(),
                input.len()
            );
        }
        Ok(out)
    }

    /// A chat whose answer must be a JSON object. The model answers freely
    /// first (a schema from the start can make small models give valid but
    /// wrong answers); only if no JSON object can be read is it asked once
    /// more, held to `schema` where the server can do that (Ollama).
    pub async fn chat_json(
        &self,
        model: &str,
        messages: &[ChatMessage],
        options: &ChatOptions,
        schema: serde_json::Value,
    ) -> Result<ChatResult> {
        let first = self.chat(model, messages, &[], options, |_| {}).await?;
        if json_object_in(&first.content) {
            return Ok(first);
        }
        let mut again = messages.to_vec();
        again.push(ChatMessage::assistant(first.content.clone(), Vec::new()));
        again.push(ChatMessage::user(
            "That could not be read as JSON. Reply with only the JSON object, in the shape asked for.",
        ));
        let mut o = options.clone();
        if self.config.kind == BackendKind::Ollama {
            o.format = Some(schema);
        }
        let mut second = self.chat(model, &again, &[], &o, |_| {}).await?;
        second.stats.prompt_tokens += first.stats.prompt_tokens;
        second.stats.completion_tokens += first.stats.completion_tokens;
        Ok(second)
    }

    pub async fn chat(
        &self,
        model: &str,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        options: &ChatOptions,
        on_token: impl FnMut(&str),
    ) -> Result<ChatResult> {
        let _busy = self.config.is_local().then(|| OwnWork::start(model));
        self.note_own_model(model);
        match &self.client {
            Client::Ollama(c) => c.chat(model, messages, tools, options, on_token).await,
            Client::OpenAi(c) => c.chat(model, messages, tools, options, on_token).await,
            Client::Anthropic(c) => c.chat(model, messages, tools, options, on_token).await,
            Client::Human => bail!("'{}' is a person, not a model", self.config.name),
        }
    }
}

impl Backend {
    /// Remember that Forge asked this model on a local Ollama, so stepping
    /// aside may unload it later.
    fn note_own_model(&self, model: &str) {
        if self.config.is_local() && self.config.kind == BackendKind::Ollama {
            own_models()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert((url_key(&self.config.url), model.to_string()));
        }
    }
}

/// Models Forge itself has asked since it started, by model server.
fn own_models() -> &'static std::sync::Mutex<std::collections::HashSet<(String, String)>> {
    static OWN: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<(String, String)>>> =
        std::sync::OnceLock::new();
    OWN.get_or_init(Default::default)
}

fn url_key(url: &str) -> String {
    url.trim().trim_end_matches('/').to_ascii_lowercase()
}

/// Has Forge asked `model` on the model server at `url` since it started?
/// Ollama names a model with `:latest` where Forge may have left it off.
pub fn forge_used(url: &str, model: &str) -> bool {
    let key = url_key(url);
    let bare = model.strip_suffix(":latest").unwrap_or(model);
    own_models()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|(u, m)| *u == key && m.strip_suffix(":latest").unwrap_or(m) == bare)
}

/// Forge's own model calls on this PC's model servers: tasks, and the
/// background work (scores, the variety map, the bench, quick chat) that
/// runs outside any task. While one is out, or just after, a busy GPU is
/// Forge's own doing, not a reason to step aside for something else.
static OWN_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static OWN_LAST_END_MS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

struct OwnWork {
    model: String,
}

/// Each model Forge's own calls on this PC use: how many are out now, and
/// when the last one ended (ms).
fn own_now() -> &'static std::sync::Mutex<std::collections::HashMap<String, (usize, i64)>> {
    static NOW: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, (usize, i64)>>,
    > = std::sync::OnceLock::new();
    NOW.get_or_init(Default::default)
}

impl OwnWork {
    fn start(model: &str) -> OwnWork {
        OWN_CALLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        own_now()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(model.to_string())
            .or_insert((0, 0))
            .0 += 1;
        OwnWork {
            model: model.to_string(),
        }
    }
}

impl Drop for OwnWork {
    fn drop(&mut self) {
        let now = chrono::Utc::now().timestamp_millis();
        if let Some(e) = own_now()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&self.model)
        {
            e.0 = e.0.saturating_sub(1);
            e.1 = now;
        }
        OWN_LAST_END_MS.store(now, std::sync::atomic::Ordering::SeqCst);
        OWN_CALLS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The models Forge is asking on this PC now, or asked within `within`:
/// tasks and background work alike (scores, quick chat, the bench), so
/// This PC › AI use doesn't credit them to another app that happened to be
/// connected to Ollama at the time.
pub fn own_models_now(within: std::time::Duration) -> Vec<String> {
    let now = chrono::Utc::now().timestamp_millis();
    let mut out: Vec<String> = own_now()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, (out, end))| *out > 0 || (*end > 0 && now - end < within.as_millis() as i64))
        .map(|(m, _)| m.clone())
        .collect();
    out.sort();
    out
}

/// Is Forge asking a model on this PC now, or did it within `within`?
pub fn own_model_work(within: std::time::Duration) -> bool {
    use std::sync::atomic::Ordering;
    if OWN_CALLS.load(Ordering::SeqCst) > 0 {
        return true;
    }
    let last = OWN_LAST_END_MS.load(Ordering::SeqCst);
    last > 0 && chrono::Utc::now().timestamp_millis() - last < within.as_millis() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
default_backend = "main-pc"

[[backends]]
name = "main-pc"
kind = "ollama"
url = "http://127.0.0.1:11434"
vram_gb = 32

[[backends]]
name = "office-pc"
kind = "ollama"
url = "http://192.168.1.50:11434"
vram_gb = 8
note = "RTX 2080"

[[backends]]
name = "cloud"
kind = "openai"
url = "https://api.example.com/v1"
api_key_env = "EXAMPLE_API_KEY"
cloud = true
"#;

    #[test]
    fn only_models_forge_asked_count_as_its_own() {
        let cfg = ForgeConfig::parse(SAMPLE).unwrap();
        let b = Backend::connect(cfg.pick(Some("main-pc")).unwrap()).unwrap();
        b.note_own_model("qwen3.8:27b");
        assert!(forge_used("http://127.0.0.1:11434/", "qwen3.8:27b"));
        assert!(!forge_used("http://127.0.0.1:11434", "gemma3:27b"));
        assert!(!forge_used("http://192.168.1.50:11434", "qwen3.8:27b"));
        b.note_own_model("phi4");
        assert!(forge_used("http://127.0.0.1:11434", "phi4:latest"));
        // A model on another PC is not this PC's to free.
        let office = Backend::connect(cfg.pick(Some("office-pc")).unwrap()).unwrap();
        office.note_own_model("llama3");
        assert!(!forge_used("http://192.168.1.50:11434", "llama3"));
    }

    #[test]
    fn own_model_work_counts_while_out_and_just_after() {
        {
            let _w = OwnWork::start("own-test:1b");
            assert!(own_model_work(std::time::Duration::ZERO));
            assert!(own_models_now(std::time::Duration::ZERO).contains(&"own-test:1b".to_string()));
        }
        assert!(own_model_work(std::time::Duration::from_secs(60)));
        assert!(
            own_models_now(std::time::Duration::from_secs(60)).contains(&"own-test:1b".to_string())
        );
    }

    #[test]
    fn parses_several_backends() {
        let cfg = ForgeConfig::parse(SAMPLE).unwrap();
        assert_eq!(cfg.backends.len(), 4, "three listed plus you");
        assert_eq!(cfg.find("you").unwrap().kind, BackendKind::Human);
        assert_eq!(cfg.pick(None).unwrap().name, "main-pc");
        let office = cfg.pick(Some("office-pc")).unwrap();
        assert_eq!(office.vram_gb, Some(8.0));
        assert!(cfg.pick(Some("cloud")).unwrap().cloud);
        let err = cfg.pick(Some("nope")).unwrap_err().to_string();
        assert!(err.contains("main-pc, office-pc, cloud, you"), "{err}");
    }

    #[test]
    fn knows_which_backends_are_on_this_pc() {
        let cfg = ForgeConfig::parse(SAMPLE).unwrap();
        assert!(cfg.find("main-pc").unwrap().is_local());
        assert!(!cfg.find("office-pc").unwrap().is_local());
        assert!(!cfg.find("cloud").unwrap().is_local());
        let mut b = cfg.find("main-pc").unwrap().clone();
        b.url = "localhost".into();
        assert!(b.is_local());
        b.url = "http://[::1]:11434".into();
        assert!(b.is_local());
    }

    #[test]
    fn empty_config_gets_a_local_ollama() {
        let cfg = ForgeConfig::parse("").unwrap();
        assert_eq!(cfg.backends.len(), 2);
        assert_eq!(cfg.backends[0].kind, BackendKind::Ollama);
        assert_eq!(cfg.pick(None).unwrap().name, "local");
    }

    #[test]
    fn rejects_bad_configs() {
        let dup = "[[backends]]\nname='a'\nkind='ollama'\nurl='x'\n[[backends]]\nname='a'\nkind='openai'\nurl='y'\n";
        assert!(ForgeConfig::parse(dup).is_err());
        let bad_default = "default_backend='zzz'\n[[backends]]\nname='a'\nkind='ollama'\nurl='x'\n";
        assert!(ForgeConfig::parse(bad_default).is_err());
        let typo = "[[backends]]\nname='a'\nkind='ollama'\nurl='x'\nvram=8\n";
        assert!(
            ForgeConfig::parse(typo).is_err(),
            "unknown keys are reported"
        );
    }

    #[test]
    fn missing_file_gives_defaults() {
        let cfg = ForgeConfig::load(Path::new("/definitely/not/here/forge.toml")).unwrap();
        assert_eq!(cfg.backends.len(), 2);
    }

    #[test]
    fn api_keys_must_be_secret_references() {
        let ok = "[[backends]]\nname='c'\nkind='openai'\nurl='x'\napi_key='secret:anthropic'\n";
        assert!(ForgeConfig::parse(ok).is_ok());
        let plain = "[[backends]]\nname='c'\nkind='openai'\nurl='x'\napi_key='sk-ant-123'\n";
        let err = ForgeConfig::parse(plain).unwrap_err().to_string();
        assert!(err.contains("secret reference"), "{err}");
    }

    #[test]
    fn profiles_and_sections_parse() {
        let text = "default_profile='notes'\n[[profiles]]\nname='notes'\nread_files='allow'\n[secrets]\nbitwarden_folder='Keys'\n[daemon]\nlisten='127.0.0.1:9000'\n";
        let cfg = ForgeConfig::parse(text).unwrap();
        assert_eq!(cfg.profiles[0].name, "notes");
        assert_eq!(cfg.secrets.bitwarden_folder, "Keys");
        assert_eq!(cfg.daemon.listen, "127.0.0.1:9000");
        assert!(ForgeConfig::parse("default_profile='nope'\n").is_err());
    }
}

/// Does `text` (thinking left out) hold a JSON object Forge can read?
pub fn json_object_in(text: &str) -> bool {
    let t = crate::runner::visible(text);
    match (t.find('{'), t.rfind('}')) {
        (Some(a), Some(b)) if a < b => {
            serde_json::from_str::<serde_json::Value>(&t[a..=b]).is_ok_and(|v| v.is_object())
        }
        _ => false,
    }
}

#[cfg(test)]
mod json_tests {
    #[test]
    fn json_objects_are_found_past_thinking_and_words() {
        assert!(super::json_object_in(
            "<think>{maybe}</think>Sure: {\"a\": 1}"
        ));
        assert!(!super::json_object_in("{not json}"));
        assert!(!super::json_object_in("no braces"));
    }
}
