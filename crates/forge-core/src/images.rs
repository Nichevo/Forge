//! Image generation through ComfyUI.
//!
//! A template is a ComfyUI workflow in API format (in ComfyUI: Workflow >
//! Export (API)) with placeholders: `{{prompt}}`, `{{negative}}`,
//! `{{seed}}`, `{{width}}`, `{{height}}`, `{{steps}}` and `{{checkpoint}}`.
//! Forge has three built in (`concept`, `icon`, `sketch`, all for an SDXL
//! checkpoint); put your own `.json` files in the templates folder.
//!
//! Every image is saved with a `.json` file beside it holding the prompt,
//! seed, template and settings, so "the same, but blue" can be made again.
//! When ComfyUI runs on this PC, Forge first unloads the chat models from
//! Ollama so the two do not fight over VRAM.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Image settings (`[images]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ImagesConfig {
    /// ComfyUI's address.
    pub url: String,
    /// Checkpoint file the built-in templates use, as ComfyUI lists it.
    pub checkpoint: String,
    /// Folder with your own templates; `image-templates` in the data folder if unset.
    pub templates: Option<String>,
    /// Unload Ollama's models before generating, when ComfyUI is on this PC.
    pub free_gpu: bool,
    pub width: u32,
    pub height: u32,
    pub steps: u32,
    /// When ComfyUI can't be reached, make pictures with a cloud model
    /// instead: off unless you turn it on, only for tasks whose profile has
    /// `cloud` on, and within the `[cloud]` spend caps.
    pub cloud_fallback: bool,
    /// The cloud backend for pictures: an `openai`-kind backend whose API
    /// has `/images/generations` (OpenAI, or Gemini's OpenAI-compatible
    /// address).
    pub cloud_backend: Option<String>,
    /// The model there, e.g. `gpt-image-1` or `imagen-4.0-generate-001`.
    pub cloud_model: String,
    /// What one picture costs there, in US dollars.
    pub cloud_usd_per_image: f64,
}

impl Default for ImagesConfig {
    fn default() -> Self {
        Self {
            url: "http://127.0.0.1:8188".into(),
            checkpoint: "sd_xl_base_1.0.safetensors".into(),
            templates: None,
            free_gpu: true,
            width: 1024,
            height: 1024,
            steps: 25,
            cloud_fallback: false,
            cloud_backend: None,
            cloud_model: "gpt-image-1".into(),
            cloud_usd_per_image: 0.04,
        }
    }
}

impl ImagesConfig {
    pub fn is_local(&self) -> bool {
        let u = self.url.to_ascii_lowercase();
        u.contains("://127.0.0.1") || u.contains("://localhost") || u.contains("://[::1]")
    }
}

/// What to make.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ImageRequest {
    pub prompt: String,
    #[serde(default)]
    pub negative: String,
    #[serde(default)]
    pub template: String,
    #[serde(default)]
    pub seed: Option<u64>,
    #[serde(default)]
    pub count: u32,
}

/// One image made, and how.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Made {
    pub file: String,
    pub prompt: String,
    pub negative: String,
    pub template: String,
    pub seed: u64,
    pub checkpoint: String,
    pub width: u32,
    pub height: u32,
    pub steps: u32,
    pub created: String,
}

/// The built-in templates: one SDXL text-to-image graph with different
/// prompt framing.
fn builtin(name: &str) -> Option<(Value, &'static str, &'static str)> {
    let (prefix, neg) = match name {
        "concept" => ("concept art, ", "blurry, low quality, watermark, text"),
        "icon" => (
            "a simple flat app icon, centered, plain background, ",
            "photo, text, letters, watermark, busy background",
        ),
        "sketch" => (
            "a clean pencil sketch, wireframe style, ",
            "color, photo, blurry",
        ),
        _ => return None,
    };
    let graph = json!({
        "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": "{{checkpoint}}"}},
        "5": {"class_type": "EmptyLatentImage", "inputs": {"width": "{{width}}", "height": "{{height}}", "batch_size": 1}},
        "6": {"class_type": "CLIPTextEncode", "inputs": {"text": "{{prompt}}", "clip": ["4", 1]}},
        "7": {"class_type": "CLIPTextEncode", "inputs": {"text": "{{negative}}", "clip": ["4", 1]}},
        "3": {"class_type": "KSampler", "inputs": {
            "seed": "{{seed}}", "steps": "{{steps}}", "cfg": 7, "sampler_name": "dpmpp_2m", "scheduler": "karras",
            "denoise": 1, "model": ["4", 0], "positive": ["6", 0], "negative": ["7", 0], "latent_image": ["5", 0]}},
        "8": {"class_type": "VAEDecode", "inputs": {"samples": ["3", 0], "vae": ["4", 2]}},
        "9": {"class_type": "SaveImage", "inputs": {"filename_prefix": "forge", "images": ["8", 0]}}
    });
    Some((graph, prefix, neg))
}

pub const BUILTIN_TEMPLATES: &[&str] = &["concept", "icon", "sketch"];

/// Template names: built-in ones and `.json` files in `dir`.
pub fn template_names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = BUILTIN_TEMPLATES.iter().map(|s| s.to_string()).collect();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("json") {
                if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                    if !out.iter().any(|o| o == stem) {
                        out.push(stem.to_string());
                    }
                }
            }
        }
    }
    out
}

/// Replace `{{name}}` placeholders. A string that is only a placeholder
/// takes the value's type (so seeds stay numbers).
pub fn fill(v: &Value, vars: &[(&str, Value)]) -> Value {
    match v {
        Value::String(s) => {
            for (k, val) in vars {
                if s == &format!("{{{{{k}}}}}") {
                    return val.clone();
                }
            }
            let mut out = s.clone();
            for (k, val) in vars {
                let text = match val {
                    Value::String(t) => t.clone(),
                    other => other.to_string(),
                };
                out = out.replace(&format!("{{{{{k}}}}}"), &text);
            }
            Value::String(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| fill(x, vars)).collect()),
        Value::Object(o) => {
            Value::Object(o.iter().map(|(k, x)| (k.clone(), fill(x, vars))).collect())
        }
        other => other.clone(),
    }
}

/// Pictures from a cloud model, through an OpenAI-style
/// `/images/generations` API.
pub struct CloudImages {
    /// The backend's name, for the spend log.
    pub backend: String,
    pub model: String,
    pub usd_per_image: f64,
    url: String,
    key: Option<String>,
    size: String,
    http: reqwest::Client,
}

impl CloudImages {
    pub fn new(cfg: &ImagesConfig, backend: &str, url: &str, key: Option<String>) -> Result<Self> {
        // The sizes these APIs take; the nearest to [images] width and height.
        let size = match (cfg.width, cfg.height) {
            (w, h) if w > h => "1536x1024",
            (w, h) if h > w => "1024x1536",
            _ => "1024x1024",
        };
        Ok(Self {
            backend: backend.into(),
            model: cfg.cloud_model.clone(),
            usd_per_image: cfg.cloud_usd_per_image.max(0.0),
            url: url.trim_end_matches('/').to_string(),
            key,
            size: size.into(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(300))
                .build()?,
        })
    }

    /// Make the pictures and save them in `out_dir`, like ComfyUI's.
    pub async fn generate(&self, req: &ImageRequest, out_dir: &Path) -> Result<Vec<Made>> {
        use base64::Engine;
        if req.prompt.trim().is_empty() {
            bail!("say what the image should show");
        }
        let count = req.count.clamp(1, 4);
        let mut prompt = req.prompt.trim().to_string();
        if !req.negative.trim().is_empty() {
            prompt.push_str(&format!(". Avoid: {}", req.negative.trim()));
        }
        let mut r = self
            .http
            .post(format!("{}/images/generations", self.url))
            .json(&json!({"model": self.model, "prompt": prompt, "n": count, "size": self.size}));
        if let Some(k) = &self.key {
            r = r.bearer_auth(k);
        }
        let resp = r
            .send()
            .await
            .with_context(|| format!("reaching {} for pictures", self.backend))?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let why = body["error"]["message"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| body.to_string());
            bail!("{} refused the picture: {why}", self.model);
        }
        let items = body["data"]
            .as_array()
            .ok_or_else(|| anyhow!("{} returned no pictures", self.model))?;
        std::fs::create_dir_all(out_dir)?;
        let (w, h) = self
            .size
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
            .unwrap_or((1024, 1024));
        let mut made = Vec::new();
        for (i, item) in items.iter().enumerate() {
            let bytes = if let Some(b) = item["b64_json"].as_str() {
                base64::engine::general_purpose::STANDARD
                    .decode(b)
                    .context("reading the picture")?
            } else if let Some(u) = item["url"].as_str() {
                self.http.get(u).send().await?.bytes().await?.to_vec()
            } else {
                continue;
            };
            let seed = random_seed().wrapping_add(i as u64);
            let stem = format!("{}-{seed}", slug(&req.prompt));
            let file = out_dir.join(format!("{stem}.png"));
            std::fs::write(&file, &bytes)?;
            let m = Made {
                file: file.to_string_lossy().into_owned(),
                prompt: prompt.clone(),
                negative: req.negative.trim().to_string(),
                template: format!("cloud:{}", self.model),
                seed,
                checkpoint: self.model.clone(),
                width: w,
                height: h,
                steps: 0,
                created: chrono::Utc::now().to_rfc3339(),
            };
            std::fs::write(
                out_dir.join(format!("{stem}.json")),
                serde_json::to_string_pretty(&m)?,
            )?;
            made.push(m);
        }
        if made.is_empty() {
            bail!("{} returned no pictures", self.model);
        }
        Ok(made)
    }
}

pub struct Comfy {
    pub cfg: ImagesConfig,
    templates_dir: PathBuf,
    http: reqwest::Client,
}

impl Comfy {
    pub fn new(cfg: &ImagesConfig, data_dir: &Path) -> Result<Self> {
        let templates_dir = cfg
            .templates
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir.join("image-templates"));
        Ok(Self {
            cfg: cfg.clone(),
            templates_dir,
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(120))
                .build()?,
        })
    }

    /// Whether ComfyUI answers.
    pub async fn reachable(&self) -> bool {
        self.http
            .get(self.url("/system_stats"))
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
    }

    pub fn templates_dir(&self) -> &Path {
        &self.templates_dir
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.cfg.url.trim_end_matches('/'))
    }

    fn load_template(&self, name: &str) -> Result<(Value, String, String)> {
        let name = if name.trim().is_empty() {
            "concept"
        } else {
            name.trim()
        };
        let file = self.templates_dir.join(format!("{name}.json"));
        if file.is_file() {
            let text = std::fs::read_to_string(&file)?;
            let v: Value = serde_json::from_str(&text)
                .with_context(|| format!("{} is not a ComfyUI API workflow", file.display()))?;
            return Ok((v, String::new(), String::new()));
        }
        let (v, prefix, neg) = builtin(name).ok_or_else(|| {
            anyhow!(
                "there is no image template '{name}'; choose from {}",
                template_names(&self.templates_dir).join(", ")
            )
        })?;
        Ok((v, prefix.to_string(), neg.to_string()))
    }

    /// Make the images and save them in `out_dir`.
    pub async fn generate(&self, req: &ImageRequest, out_dir: &Path) -> Result<Vec<Made>> {
        if req.prompt.trim().is_empty() {
            bail!("say what the image should show");
        }
        let (graph, prefix, default_neg) = self.load_template(&req.template)?;
        let template = if req.template.trim().is_empty() {
            "concept".to_string()
        } else {
            req.template.trim().to_string()
        };
        let count = req.count.clamp(1, 4);
        let base_seed = req.seed.unwrap_or_else(random_seed);
        std::fs::create_dir_all(out_dir)?;
        let mut made = Vec::new();
        for i in 0..count {
            let seed = base_seed.wrapping_add(i as u64);
            let prompt = format!("{prefix}{}", req.prompt.trim());
            let negative = if req.negative.trim().is_empty() {
                default_neg.clone()
            } else {
                req.negative.trim().to_string()
            };
            let wf = fill(
                &graph,
                &[
                    ("prompt", json!(prompt)),
                    ("negative", json!(negative)),
                    ("seed", json!(seed)),
                    ("width", json!(self.cfg.width)),
                    ("height", json!(self.cfg.height)),
                    ("steps", json!(self.cfg.steps)),
                    ("checkpoint", json!(self.cfg.checkpoint)),
                ],
            );
            let bytes = self.run(&wf).await?;
            let stem = format!("{}-{seed}", slug(&req.prompt));
            let file = out_dir.join(format!("{stem}.png"));
            std::fs::write(&file, &bytes)?;
            let m = Made {
                file: file.to_string_lossy().into_owned(),
                prompt,
                negative,
                template: template.clone(),
                seed,
                checkpoint: self.cfg.checkpoint.clone(),
                width: self.cfg.width,
                height: self.cfg.height,
                steps: self.cfg.steps,
                created: chrono::Utc::now().to_rfc3339(),
            };
            std::fs::write(
                out_dir.join(format!("{stem}.json")),
                serde_json::to_string_pretty(&m)?,
            )?;
            made.push(m);
        }
        Ok(made)
    }

    /// Queue one workflow, wait for it, and return the first image.
    async fn run(&self, wf: &Value) -> Result<Vec<u8>> {
        let resp = self
            .http
            .post(self.url("/prompt"))
            .json(&json!({"prompt": wf, "client_id": "forge"}))
            .send()
            .await
            .with_context(|| {
                format!(
                    "could not reach ComfyUI at {}; is it running? (set [images] url in forge.toml)",
                    self.cfg.url
                )
            })?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let why = body["error"]["message"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| body.to_string());
            bail!("ComfyUI refused the workflow: {why}");
        }
        let id = body["prompt_id"]
            .as_str()
            .ok_or_else(|| anyhow!("ComfyUI did not return a prompt id"))?
            .to_string();
        let deadline = std::time::Instant::now() + Duration::from_secs(900);
        loop {
            let h: Value = self
                .http
                .get(self.url(&format!("/history/{id}")))
                .send()
                .await?
                .json()
                .await
                .unwrap_or(Value::Null);
            let entry = &h[&id];
            if entry["status"]["status_str"] == "error" {
                bail!(
                    "ComfyUI could not make the image: {}",
                    entry["status"]["messages"]
                );
            }
            if let Some(outputs) = entry["outputs"].as_object() {
                for node in outputs.values() {
                    if let Some(img) = node["images"].as_array().and_then(|a| a.first()) {
                        let resp = self
                            .http
                            .get(self.url("/view"))
                            .query(&[
                                ("filename", img["filename"].as_str().unwrap_or("")),
                                ("subfolder", img["subfolder"].as_str().unwrap_or("")),
                                ("type", img["type"].as_str().unwrap_or("output")),
                            ])
                            .send()
                            .await?;
                        if !resp.status().is_success() {
                            bail!("fetching the image from ComfyUI: {}", resp.status());
                        }
                        return Ok(resp.bytes().await?.to_vec());
                    }
                }
            }
            if std::time::Instant::now() > deadline {
                bail!("ComfyUI took more than 15 minutes");
            }
            tokio::time::sleep(Duration::from_millis(700)).await;
        }
    }
}

fn slug(s: &str) -> String {
    let w: Vec<String> = s
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(5)
        .map(str::to_string)
        .collect();
    if w.is_empty() {
        "image".into()
    } else {
        w.join("-")
    }
}

fn random_seed() -> u64 {
    let mut b = [0u8; 8];
    let _ = getrandom::getrandom(&mut b);
    u64::from_le_bytes(b) >> 16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_filled_and_keep_their_type() {
        let (g, _, _) = builtin("concept").unwrap();
        let f = fill(
            &g,
            &[
                ("seed", json!(42)),
                ("prompt", json!("a forge")),
                ("width", json!(512)),
            ],
        );
        assert_eq!(f["3"]["inputs"]["seed"], 42);
        assert_eq!(f["5"]["inputs"]["width"], 512);
        assert_eq!(f["6"]["inputs"]["text"], "a forge");
        let mixed = fill(
            &json!("a {{prompt}}, seed {{seed}}"),
            &[("prompt", json!("cat")), ("seed", json!(7))],
        );
        assert_eq!(mixed, "a cat, seed 7");
    }
}
