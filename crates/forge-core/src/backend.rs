//! Model backends: the places a task can run.
//!
//! Forge is not tied to one model server. Each backend is a named entry in
//! `forge.toml`, such as this PC's Ollama, a second PC on the network, a
//! llama.cpp or LM Studio server, or a cloud API with an OpenAI-compatible
//! endpoint.

use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::chat::{ChatMessage, ChatOptions, ChatResult};
use crate::ollama::{OllamaClient, RunningModel, DEFAULT_OLLAMA_URL};
use crate::openai::OpenAiClient;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackendKind {
    /// Ollama's own API. Reports loaded models and VRAM use.
    #[serde(rename = "ollama")]
    Ollama,
    /// Any OpenAI-compatible server or API.
    #[serde(rename = "openai")]
    OpenAi,
}

impl BackendKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ollama => "ollama",
            Self::OpenAi => "openai",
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
    pub url: String,
    /// Name of the environment variable that holds the API key, if any.
    /// The key itself is never stored in the config file.
    #[serde(default)]
    pub api_key_env: Option<String>,
    /// GPU memory on that machine, used later to decide what fits where.
    #[serde(default)]
    pub vram_gb: Option<f32>,
    /// True for paid or remote services. The router will only send work
    /// here when a task allows cloud escalation.
    #[serde(default)]
    pub cloud: bool,
    /// Free text, e.g. "Office PC, RTX 2080".
    #[serde(default)]
    pub note: Option<String>,
}

impl BackendConfig {
    /// True when the backend runs on this PC, so this PC's GPU readings
    /// describe it.
    pub fn is_local(&self) -> bool {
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

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForgeConfig {
    /// Backend used when neither the task nor the command line names one.
    #[serde(default)]
    pub default_backend: Option<String>,
    #[serde(default)]
    pub backends: Vec<BackendConfig>,
}

impl ForgeConfig {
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
        if self.backends.is_empty() {
            let url =
                std::env::var("OLLAMA_HOST").unwrap_or_else(|_| DEFAULT_OLLAMA_URL.to_string());
            self.backends.push(BackendConfig {
                name: "local".into(),
                kind: BackendKind::Ollama,
                url,
                api_key_env: None,
                vram_gb: None,
                cloud: false,
                note: Some("Ollama on this PC".into()),
            });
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
}

/// A connected backend.
pub struct Backend {
    config: BackendConfig,
    client: Client,
}

impl Backend {
    pub fn connect(config: &BackendConfig) -> Result<Self> {
        let client = match config.kind {
            BackendKind::Ollama => Client::Ollama(OllamaClient::new(&config.url)?),
            BackendKind::OpenAi => {
                let key = config
                    .api_key_env
                    .as_deref()
                    .and_then(|var| std::env::var(var).ok());
                Client::OpenAi(OpenAiClient::new(&config.url, key)?)
            }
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
        }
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
        })
    }

    /// Models loaded in memory, where the backend reports them (Ollama does;
    /// OpenAI-compatible servers return `None`).
    pub async fn loaded_models(&self) -> Result<Option<Vec<RunningModel>>> {
        match &self.client {
            Client::Ollama(c) => Ok(Some(c.running_models().await?)),
            Client::OpenAi(_) => Ok(None),
        }
    }

    pub async fn chat(
        &self,
        model: &str,
        messages: &[ChatMessage],
        options: &ChatOptions,
        on_token: impl FnMut(&str),
    ) -> Result<ChatResult> {
        match &self.client {
            Client::Ollama(c) => c.chat(model, messages, options, on_token).await,
            Client::OpenAi(c) => c.chat(model, messages, options, on_token).await,
        }
    }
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
    fn parses_several_backends() {
        let cfg = ForgeConfig::parse(SAMPLE).unwrap();
        assert_eq!(cfg.backends.len(), 3);
        assert_eq!(cfg.pick(None).unwrap().name, "main-pc");
        let office = cfg.pick(Some("office-pc")).unwrap();
        assert_eq!(office.vram_gb, Some(8.0));
        assert!(cfg.pick(Some("cloud")).unwrap().cloud);
        let err = cfg.pick(Some("nope")).unwrap_err().to_string();
        assert!(err.contains("main-pc, office-pc, cloud"), "{err}");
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
        assert_eq!(cfg.backends.len(), 1);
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
        assert_eq!(cfg.backends.len(), 1);
    }
}
