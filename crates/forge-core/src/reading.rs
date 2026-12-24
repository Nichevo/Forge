//! Read anything: turn a file of almost any kind into text a model can use.
//!
//! Word, PowerPoint, Excel, CSV, OpenDocument, RTF, EPUB, email (.eml and
//! Outlook .msg) and ZIP files are read directly. PDFs are read page by
//! page; a page with no text inside (a scan) and pictures go through OCR
//! (`ocr.rs`), and audio and video are transcribed (`transcribe.rs`).
//! Everything runs on this PC.
//!
//! Each reading says how the file was read, so you can check the guesswork:
//! the task page shows it as a "Read N files" step.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::backend::{Backend, ForgeConfig};
use crate::store::Store;

pub use forge_files::formats::*;
use forge_files::image;

const SETTING: &str = "reading";

/// How text in scans and pictures is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum OcrMode {
    /// Forge's own OCR, then the vision model for pages it is unsure of.
    #[default]
    Auto,
    /// Forge's own OCR only.
    Builtin,
    /// The vision model only: slower, better with tables and handwriting.
    Vision,
    /// Tesseract, if it is installed.
    Tesseract,
    Off,
}

/// Settings > Reading files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReadingSettings {
    pub ocr: OcrMode,
    /// The model that reads hard pages and describes pictures. Unset: the
    /// task's own model when it can see, else the best local vision model.
    pub vision_backend: Option<String>,
    pub vision_model: Option<String>,
    /// Transcribe audio and video.
    pub speech: bool,
    /// Whisper model: `large-v3-turbo`, `medium`, `small` or `base`.
    pub whisper_model: String,
    /// whisper.cpp's program, if not the one Forge set up.
    pub whisper_program: Option<String>,
    /// Keep slow readings (OCR, transcripts), so a file is not read twice.
    pub keep: bool,
}

impl Default for ReadingSettings {
    fn default() -> Self {
        Self {
            ocr: OcrMode::Auto,
            vision_backend: None,
            vision_model: None,
            speech: true,
            whisper_model: "large-v3-turbo".into(),
            whisper_program: None,
            keep: true,
        }
    }
}

pub fn load(store: &Store) -> Result<ReadingSettings> {
    Ok(store
        .get_setting(SETTING)?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub fn save(store: &Store, s: &ReadingSettings) -> Result<ReadingSettings> {
    let mut s = s.clone();
    if !crate::transcribe::WHISPER_MODELS
        .iter()
        .any(|(n, _)| *n == s.whisper_model)
    {
        bail!(
            "'{}' is not a Whisper model Forge knows; pick one of {}",
            s.whisper_model,
            crate::transcribe::WHISPER_MODELS
                .iter()
                .map(|(n, _)| *n)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    let trim = |o: &Option<String>| {
        o.as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    s.vision_backend = trim(&s.vision_backend);
    s.vision_model = trim(&s.vision_model);
    s.whisper_program = trim(&s.whisper_program);
    store.set_setting(SETTING, &serde_json::to_value(&s)?)?;
    Ok(s)
}

/// A model that can look at pictures, for hard pages and descriptions.
#[derive(Clone)]
pub struct VisionHelper {
    pub backend: Arc<Backend>,
    pub model: String,
}

/// Reads files for one task, or for the docs library.
#[derive(Clone)]
pub struct Reader {
    pub settings: ReadingSettings,
    /// Forge's data folder: OCR and Whisper models, and kept readings.
    pub data_dir: PathBuf,
    pub vision: Option<VisionHelper>,
    pub http: reqwest::Client,
}

impl std::fmt::Debug for Reader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reader")
            .field("settings", &self.settings)
            .field("data_dir", &self.data_dir)
            .field("vision", &self.vision.as_ref().map(|v| &v.model))
            .finish()
    }
}

impl Reader {
    /// A reader with the settings saved in the window, for a task whose
    /// model is `task_model` (used for pictures when it can see).
    pub fn for_task(
        store: &Store,
        cfg: &ForgeConfig,
        secrets: &crate::secrets::Secrets,
        data_dir: &Path,
        task_model: Option<(&Backend, &str, bool)>,
    ) -> Result<Reader> {
        let settings = load(store)?;
        let vision = vision_helper(store, cfg, secrets, &settings, task_model);
        Ok(Reader {
            settings,
            data_dir: data_dir.to_path_buf(),
            vision,
            http: reqwest::Client::builder()
                .user_agent("Forge")
                .build()
                .unwrap_or_default(),
        })
    }

    /// Read a file on this PC.
    pub async fn read(&self, path: &Path) -> Result<Reading> {
        let meta =
            std::fs::metadata(path).with_context(|| format!("reading {}", path.display()))?;
        if meta.is_dir() {
            bail!("{} is a folder; list it with list_dir", path.display());
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let kind = Kind::from_name(&name);
        let limit = if kind == Some(Kind::Media) {
            MAX_MEDIA_BYTES
        } else {
            MAX_FILE_BYTES
        };
        if meta.len() > limit {
            bail!(
                "{name} is {} MB; Forge reads files up to {} MB. Split it, or work on it with run_python",
                meta.len() / 1024 / 1024,
                limit / 1024 / 1024
            );
        }
        let bytes = tokio::fs::read(path)
            .await
            .with_context(|| format!("reading {}", path.display()))?;
        let mut r = self.read_bytes(&name, bytes, Some(path), 0).await?;
        if r.images.is_empty() && kind == Some(Kind::Picture) {
            r.images.push(path.to_string_lossy().into_owned());
        }
        Ok(r)
    }

    /// Read a file from its bytes. `path` is where it is on disk, if it is.
    /// `depth` counts ZIPs and emails inside each other.
    pub fn read_bytes<'a>(
        &'a self,
        name: &'a str,
        bytes: Vec<u8>,
        path: Option<&'a Path>,
        depth: usize,
    ) -> futures_util::future::BoxFuture<'a, Result<Reading>> {
        Box::pin(async move {
            let started = Instant::now();
            let kind = Kind::from_name(name)
                .or_else(|| Kind::sniff(&bytes))
                .or_else(|| {
                    (!bytes.iter().take(8000).any(|b| *b == 0)).then_some(Kind::Text)
                })
                .ok_or_else(|| {
                    anyhow!(
                        "Forge can't read {name}: it is not a kind of file Forge knows. Try run_python, or tell the person"
                    )
                })?;
            // ZIP-based files that were named oddly.
            let kind = if kind == Kind::Zip {
                zip_kind(&bytes).unwrap_or(Kind::Zip)
            } else {
                kind
            };
            let key = self.keep_key(kind, &bytes);
            if let Some(k) = &key {
                if let Some(mut r) = self.kept(k) {
                    r.file = name.to_string();
                    r.how = format!("{} (read before; kept copy used)", r.how);
                    r.seconds = started.elapsed().as_secs_f64();
                    return Ok(r);
                }
            }
            let mut r = match kind {
                Kind::Text => direct(
                    String::from_utf8_lossy(&bytes).into_owned(),
                    "Read as text.",
                ),
                Kind::Html => {
                    let (_, text) = crate::docs::html_to_text(&String::from_utf8_lossy(&bytes));
                    direct(text, "Read the page's text, without menus and scripts.")
                }
                Kind::Word => blocking(move || word(&bytes)).await?,
                Kind::PowerPoint => blocking(move || powerpoint(&bytes)).await?,
                Kind::OpenText | Kind::OpenSlides => {
                    blocking(move || open_document(&bytes, kind == Kind::OpenSlides)).await?
                }
                Kind::Sheet => {
                    let n = name.to_string();
                    blocking(move || sheets(&bytes, &n)).await?
                }
                Kind::Csv => {
                    let n = name.to_string();
                    blocking(move || csv_table(&bytes, &n)).await?
                }
                Kind::Rtf => direct(rtf_to_text(&bytes), "Read the document's text."),
                Kind::Epub => blocking(move || epub(&bytes)).await?,
                Kind::Email => self.email(&bytes, depth).await?,
                Kind::Outlook => self.outlook(&bytes, depth).await?,
                Kind::Zip => self.zip(&bytes, depth).await?,
                Kind::Pdf => self.pdf(bytes).await?,
                Kind::Picture => self.picture(name, &bytes, path).await?,
                Kind::Media => crate::transcribe::transcribe(self, name, &bytes).await?,
            };
            r.file = name.to_string();
            if r.kind.is_empty() {
                r.kind = kind.words().to_string();
            }
            r.text = cut(r.text.trim(), MAX_TEXT_CHARS);
            r.seconds = started.elapsed().as_secs_f64();
            if let Some(k) = key {
                self.keep(&k, &r);
            }
            Ok(r)
        })
    }

    /// A key for keeping slow readings: the file's hash and the settings
    /// that change how it is read.
    fn keep_key(&self, kind: Kind, bytes: &[u8]) -> Option<String> {
        use sha2::Digest;
        let slow = matches!(kind, Kind::Pdf | Kind::Picture | Kind::Media | Kind::Zip);
        if !self.settings.keep || !slow || bytes.len() < 1024 {
            return None;
        }
        let mut h = sha2::Sha256::new();
        h.update(bytes);
        h.update(format!(
            "{:?}|{}|{}|{}",
            self.settings.ocr,
            self.settings.whisper_model,
            self.settings.speech,
            self.vision.as_ref().map(|v| v.model.as_str()).unwrap_or("")
        ));
        let d = h.finalize();
        Some(d.iter().take(16).map(|b| format!("{b:02x}")).collect())
    }

    fn keep_dir(&self) -> PathBuf {
        self.data_dir.join("reading").join("kept")
    }

    fn kept(&self, key: &str) -> Option<Reading> {
        let text = std::fs::read_to_string(self.keep_dir().join(format!("{key}.json"))).ok()?;
        let r: Reading = serde_json::from_str(&text).ok()?;
        // Pictures it pointed at may be gone.
        r.images.iter().all(|i| Path::new(i).exists()).then_some(r)
    }

    fn keep(&self, key: &str, r: &Reading) {
        if r.text.trim().is_empty() {
            return;
        }
        let dir = self.keep_dir();
        if std::fs::create_dir_all(&dir).is_ok() {
            if let Ok(json) = serde_json::to_string(r) {
                let _ = std::fs::write(dir.join(format!("{key}.json")), json);
            }
        }
    }

    /// Where page images and pictures from inside files go.
    pub fn scratch_dir(&self) -> PathBuf {
        self.data_dir.join("reading").join("pages")
    }

    async fn pdf(&self, bytes: Vec<u8>) -> Result<Reading> {
        let b = bytes.clone();
        let pages: Vec<String> = blocking(move || forge_files::pdf::text_pages(&b)).await?;
        let images = blocking(move || Ok(crate::ocr::pdf_page_images(&bytes))).await?;
        let total = pages.len().max(images.len());
        if total == 0 {
            bail!(
                "this PDF has no pages Forge can read; it may be damaged or locked with a password"
            );
        }
        let mut out = String::new();
        let mut scanned = 0;
        let mut sure_sum = 0.0;
        let mut sure_n = 0;
        let mut methods: Vec<String> = Vec::new();
        let mut problems = Vec::new();
        let mut shown: Vec<String> = Vec::new();
        for i in 0..total {
            let text = pages.get(i).map(|t| t.trim()).unwrap_or("");
            let mut page_text = text.to_string();
            if visible_chars(text) < 25 {
                match images.get(i) {
                    Some(Ok(Some(img))) => {
                        scanned += 1;
                        match self
                            .ocr_image(img.clone(), &format!("page {}", i + 1))
                            .await
                        {
                            Ok(o) => {
                                if let Some(s) = o.sure {
                                    sure_sum += s;
                                    sure_n += 1;
                                }
                                if !methods.contains(&o.method) {
                                    methods.push(o.method.clone());
                                }
                                if let Some(p) = o.picture {
                                    shown.push(p);
                                }
                                page_text = o.text;
                            }
                            Err(e) => problems.push(format!("page {}: {e:#}", i + 1)),
                        }
                    }
                    Some(Err(e)) if text.is_empty() => {
                        problems.push(format!("page {}: {e}", i + 1));
                    }
                    _ => {}
                }
            }
            if total > 1 {
                out.push_str(&format!("\n\n## Page {}\n\n", i + 1));
            }
            out.push_str(page_text.trim());
        }
        let sure = (sure_n > 0).then_some(sure_sum / sure_n as f32);
        let (kind, how, method) = if scanned == 0 {
            (
                "PDF".to_string(),
                if total == 1 {
                    "1 page with text inside, read directly.".to_string()
                } else {
                    format!("{total} pages with text inside, read directly.")
                },
                "direct".to_string(),
            )
        } else {
            let by = methods_words(&methods);
            (
                if scanned == total {
                    "scanned PDF".into()
                } else {
                    "PDF with scanned pages".into()
                },
                format!(
                    "{} so {} read {by}{}.",
                    match (scanned, total) {
                        (1, 1) => "The page had no text inside (a scan),".to_string(),
                        (s, t) if s == t =>
                            format!("None of the {t} pages had text inside (a scan),"),
                        (1, t) => format!("1 of {t} pages had no text inside,"),
                        (s, t) => format!("{s} of {t} pages had no text inside,"),
                    },
                    if scanned == 1 { "it was" } else { "they were" },
                    sure.map(|s| format!(", {}% sure", (s * 100.0).round()))
                        .unwrap_or_default()
                ),
                methods.first().cloned().unwrap_or_else(|| "ocr".into()),
            )
        };
        Ok(Reading {
            kind,
            how,
            method,
            sure,
            pages: Some(total),
            text: out,
            images: shown.into_iter().take(4).collect(),
            problems,
            ..Default::default()
        })
    }

    async fn picture(&self, name: &str, bytes: &[u8], path: Option<&Path>) -> Result<Reading> {
        let b = bytes.to_vec();
        let img = blocking(move || {
            image::load_from_memory(&b)
                .map_err(|e| anyhow!("this picture could not be opened: {e}"))
        })
        .await?;
        let (w, h) = (img.width(), img.height());
        let shown = match path {
            Some(p) => p.to_string_lossy().into_owned(),
            None => crate::ocr::save_png(&img, &self.scratch_dir(), name)?,
        };
        let mut r = Reading {
            kind: format!("picture, {w}×{h}"),
            images: vec![shown],
            ..Default::default()
        };
        if self.settings.ocr == OcrMode::Off {
            r.method = "direct".into();
            r.how =
                "Reading text in pictures is off in Settings, so only the picture is passed on."
                    .into();
            return Ok(r);
        }
        match self.ocr_image(img, name).await {
            Ok(o) => {
                r.method = o.method.clone();
                r.sure = o.sure;
                r.how = if o.text.trim().is_empty() {
                    format!("No text found {}.", methods_words(&[o.method]))
                } else {
                    format!(
                        "Text in it read {}{}.",
                        methods_words(&[o.method]),
                        o.sure
                            .map(|s| format!(", {}% sure", (s * 100.0).round()))
                            .unwrap_or_default()
                    )
                };
                r.text = o.text;
            }
            Err(e) => {
                r.method = "direct".into();
                r.how = "Only the picture is passed on.".into();
                r.problems.push(format!("the text in it: {e:#}"));
            }
        }
        Ok(r)
    }

    /// Read the text in one picture with the OCR the settings pick.
    pub async fn ocr_image(
        &self,
        img: image::DynamicImage,
        what: &str,
    ) -> Result<crate::ocr::OcrText> {
        crate::ocr::read_picture(self, img, what).await
    }

    async fn email(&self, bytes: &[u8], depth: usize) -> Result<Reading> {
        use mail_parser::MimeHeaders;
        let msg = mail_parser::MessageParser::default()
            .parse(bytes)
            .ok_or_else(|| anyhow!("this email could not be read"))?;
        let addr = |a: Option<&mail_parser::Address>| -> String {
            a.map(|a| {
                a.iter()
                    .map(|x| match (x.name(), x.address()) {
                        (Some(n), Some(e)) => format!("{n} <{e}>"),
                        (None, Some(e)) => e.to_string(),
                        (Some(n), None) => n.to_string(),
                        _ => String::new(),
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
        };
        let mut text = String::new();
        text.push_str(&format!("Subject: {}\n", msg.subject().unwrap_or("")));
        text.push_str(&format!("From: {}\n", addr(msg.from())));
        text.push_str(&format!("To: {}\n", addr(msg.to())));
        let cc = addr(msg.cc());
        if !cc.is_empty() {
            text.push_str(&format!("Cc: {cc}\n"));
        }
        if let Some(d) = msg.date() {
            text.push_str(&format!("Date: {}\n", d.to_rfc3339()));
        }
        text.push('\n');
        let body = msg
            .body_text(0)
            .map(|t| t.into_owned())
            .or_else(|| msg.body_html(0).map(|h| crate::docs::html_to_text(&h).1))
            .unwrap_or_default();
        text.push_str(body.trim());
        let attached: Vec<(String, Vec<u8>)> = msg
            .attachments()
            .map(|a| {
                (
                    a.attachment_name().unwrap_or("attachment").to_string(),
                    a.contents().to_vec(),
                )
            })
            .collect();
        let (more, problems, n) = self.inner_files(attached, depth).await;
        text.push_str(&more);
        Ok(Reading {
            how: if n == 0 {
                "Read the email.".into()
            } else {
                format!("Read the email and {n} attachment(s).")
            },
            method: "direct".into(),
            text,
            problems,
            ..Default::default()
        })
    }

    async fn outlook(&self, bytes: &[u8], depth: usize) -> Result<Reading> {
        let b = bytes.to_vec();
        let (text, attached) = blocking(move || outlook_msg(&b)).await?;
        let mut text = text;
        let (more, problems, n) = self.inner_files(attached, depth).await;
        text.push_str(&more);
        Ok(Reading {
            how: if n == 0 {
                "Read the email.".into()
            } else {
                format!("Read the email and {n} attachment(s).")
            },
            method: "direct".into(),
            text,
            problems,
            ..Default::default()
        })
    }

    async fn zip(&self, bytes: &[u8], depth: usize) -> Result<Reading> {
        let b = bytes.to_vec();
        let (listing, files) = blocking(move || unzip(&b)).await?;
        let mut text = format!("Files inside:\n{listing}");
        let (more, mut problems, n) = self.inner_files(files, depth).await;
        text.push_str(&more);
        if n == 0 {
            problems.push("none of the files inside are kinds Forge reads".into());
        }
        Ok(Reading {
            how: format!("Listed the ZIP and read {n} file(s) inside."),
            method: "direct".into(),
            text,
            problems,
            ..Default::default()
        })
    }

    /// Read files found inside a ZIP or an email, one level deep.
    async fn inner_files(
        &self,
        files: Vec<(String, Vec<u8>)>,
        depth: usize,
    ) -> (String, Vec<String>, usize) {
        let mut out = String::new();
        let mut problems = Vec::new();
        let mut n = 0;
        if depth >= 2 {
            if !files.is_empty() {
                problems.push(format!("{} file(s) nested too deep to open", files.len()));
            }
            return (out, problems, 0);
        }
        for (name, bytes) in files.into_iter().take(MAX_INNER_FILES) {
            let known = Kind::from_name(&name).or_else(|| Kind::sniff(&bytes));
            if known.is_none() || known == Some(Kind::Media) {
                continue;
            }
            match self.read_bytes(&name, bytes, None, depth + 1).await {
                Ok(r) => {
                    n += 1;
                    out.push_str(&format!(
                        "\n\n---\n### {} ({})\n{}\n\n{}",
                        name, r.kind, r.how, r.text
                    ));
                    problems.extend(r.problems.into_iter().map(|p| format!("{name}: {p}")));
                }
                Err(e) => problems.push(format!("{name}: {e:#}")),
            }
        }
        (out, problems, n)
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| anyhow!("reading the file stopped unexpectedly"))?
}

/// The model that reads hard pages and looks at pictures: the one you
/// chose, else the task's own model when it can see, else the best local
/// vision model. Never a cloud model: your files stay on your PCs.
pub fn vision_helper(
    store: &Store,
    cfg: &ForgeConfig,
    secrets: &crate::secrets::Secrets,
    s: &ReadingSettings,
    task_model: Option<(&Backend, &str, bool)>,
) -> Option<VisionHelper> {
    let connect = |name: &str| -> Option<Arc<Backend>> {
        let bc = cfg.find(name)?;
        if bc.cloud {
            return None;
        }
        Backend::connect_with(bc, Some(secrets)).ok().map(Arc::new)
    };
    if let Some(m) = &s.vision_model {
        let backend = s
            .vision_backend
            .clone()
            .or_else(|| cfg.default_backend.clone())
            .or_else(|| {
                cfg.backends
                    .iter()
                    .find(|b| b.is_local() && !b.cloud)
                    .map(|b| b.name.clone())
            })?;
        return Some(VisionHelper {
            backend: connect(&backend)?,
            model: m.clone(),
        });
    }
    if let Some((b, m, true)) = task_model {
        if !b.config().cloud {
            return Some(VisionHelper {
                backend: Arc::new(Backend::connect_with(b.config(), Some(secrets)).ok()?),
                model: m.to_string(),
            });
        }
    }
    let (backend, model) = best_vision_model(store, cfg)?;
    Some(VisionHelper {
        backend: connect(&backend)?,
        model,
    })
}

/// The best installed vision model on a local backend: families known to
/// read well first, then the largest.
pub fn best_vision_model(store: &Store, cfg: &ForgeConfig) -> Option<(String, String)> {
    const GOOD: &[&str] = &[
        "qwen3-vl",
        "qwen2.5vl",
        "qwen2.5-vl",
        "mistral-small3",
        "gemma3",
        "llama4",
        "minicpm-v",
        "llama3.2-vision",
        "granite3.2-vision",
        "llava",
    ];
    let mut best: Option<(usize, u64, String, String)> = None;
    for b in cfg.backends.iter().filter(|b| !b.cloud && b.is_local()) {
        for m in store
            .list_models(Some(&b.name))
            .ok()?
            .into_iter()
            .filter(|m| m.has_vision())
        {
            let rank = GOOD
                .iter()
                .position(|g| m.name.starts_with(g))
                .unwrap_or(GOOD.len());
            let size = m.size_mb.unwrap_or(0);
            // Leave room for the task's own model: skip ones over 24 GB.
            if size > 24_000 {
                continue;
            }
            let better = match &best {
                None => true,
                Some((r, s, _, _)) => rank < *r || (rank == *r && size > *s),
            };
            if better {
                best = Some((rank, size, b.name.clone(), m.name.clone()));
            }
        }
    }
    best.map(|(_, _, b, m)| (b, m))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let opts: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default();
            for (n, c) in files {
                z.start_file(*n, opts).unwrap();
                z.write_all(c.as_bytes()).unwrap();
            }
            z.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn word_keeps_headings_lists_and_tables() {
        let doc = r#"<?xml version="1.0"?><w:document xmlns:w="w"><w:body>
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Expenses</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">Lunch &amp; taxi </w:t></w:r><w:r><w:t>in October.</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/></w:numPr></w:pPr><w:r><w:t>First item</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Item</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>NZ$</w:t></w:r></w:p></w:tc></w:tr>
<w:tr><w:tc><w:p><w:r><w:t>Lunch</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>86.50</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body></w:document>"#;
        let bytes = zip_of(&[("word/document.xml", doc)]);
        let r = word(&bytes).unwrap();
        assert!(r.text.contains("## Expenses"), "{}", r.text);
        assert!(r.text.contains("Lunch & taxi in October."), "{}", r.text);
        assert!(r.text.contains("- First item"), "{}", r.text);
        assert!(r.text.contains("| Lunch | 86.50 |"), "{}", r.text);
        assert_eq!(zip_kind(&bytes), Some(Kind::Word));
    }

    #[test]
    fn powerpoint_reads_slides_in_order_with_notes() {
        let slide = |t: &str| {
            format!(
                r#"<p:sld xmlns:a="a" xmlns:p="p"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>{t}</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
            )
        };
        let (s1, s2, s10) = (slide("Welcome"), slide("Second"), slide("Tenth"));
        let notes = r#"<p:notes xmlns:a="a" xmlns:p="p"><a:p><a:r><a:t>Say hello</a:t></a:r></a:p></p:notes>"#;
        let bytes = zip_of(&[
            ("ppt/presentation.xml", "<p:presentation xmlns:p=\"p\"/>"),
            ("ppt/slides/slide10.xml", &s10),
            ("ppt/slides/slide2.xml", &s2),
            ("ppt/slides/slide1.xml", &s1),
            ("ppt/notesSlides/notesSlide1.xml", notes),
        ]);
        let r = powerpoint(&bytes).unwrap();
        let a = r.text.find("Welcome").unwrap();
        let b = r.text.find("Second").unwrap();
        let c = r.text.find("Tenth").unwrap();
        assert!(a < b && b < c, "{}", r.text);
        assert!(r.text.contains("Speaker notes: Say hello"));
        assert_eq!(r.pages, Some(3));
    }

    #[test]
    fn open_document_text_and_tables() {
        let content = r#"<office:document-content xmlns:office="o" xmlns:text="t" xmlns:table="tb"><office:body><office:text>
<text:h text:outline-level="1">Plan</text:h>
<text:p>Hello<text:s/>world</text:p>
<text:list><text:list-item><text:p>One</text:p></text:list-item></text:list>
<table:table><table:table-row><table:table-cell><text:p>A</text:p></table:table-cell><table:table-cell><text:p>B</text:p></table:table-cell></table:table-row></table:table>
</office:text></office:body></office:document-content>"#;
        let bytes = zip_of(&[
            ("mimetype", "application/vnd.oasis.opendocument.text"),
            ("content.xml", content),
        ]);
        assert_eq!(zip_kind(&bytes), Some(Kind::OpenText));
        let r = open_document(&bytes, false).unwrap();
        assert!(r.text.contains("## Plan"), "{}", r.text);
        assert!(r.text.contains("Hello world"), "{}", r.text);
        assert!(r.text.contains("- One"), "{}", r.text);
        assert!(r.text.contains("| A | B |"), "{}", r.text);
    }

    #[test]
    fn excel_sheets_become_tables() {
        let files = [
            (
                "[Content_Types].xml",
                r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#,
            ),
            (
                "_rels/.rels",
                r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
            ),
            (
                "xl/workbook.xml",
                r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Claims" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Item</t></is></c><c r="B1" t="inlineStr"><is><t>Amount</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>Lunch</t></is></c><c r="B2"><v>86.5</v></c></row><row r="3"><c r="A3" t="inlineStr"><is><t>Taxi</t></is></c><c r="B3"><v>34</v></c></row></sheetData></worksheet>"#,
            ),
        ];
        let bytes = zip_of(&files);
        assert_eq!(zip_kind(&bytes), Some(Kind::Sheet));
        let r = sheets(&bytes, "x.xlsx").unwrap();
        assert!(
            r.text.contains("Sheet \"Claims\": 3 rows, 2 columns"),
            "{}",
            r.text
        );
        assert!(r.text.contains("| Lunch | 86.5 |"), "{}", r.text);
        assert!(r.text.contains("| Taxi | 34 |"), "{}", r.text);
    }

    #[test]
    fn csv_guesses_the_separator_and_counts_rows() {
        let r = csv_table(b"payee;amount\n\"Smith; Co\";12\nB;3\n", "a.csv").unwrap();
        assert!(r.how.contains("2 rows and 2 columns"), "{}", r.how);
        assert!(r.how.contains("semicolons"));
        assert!(r.text.contains("| Smith; Co | 12 |"), "{}", r.text);
        let mut big = String::from("n\n");
        for i in 0..500 {
            big.push_str(&format!("{i}\n"));
        }
        let r = csv_table(big.as_bytes(), "b.csv").unwrap();
        assert!(r.text.contains("first 200 of 500 rows"), "{}", r.text);
    }

    #[test]
    fn rtf_text_without_control_words() {
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}{\colortbl;\red0\green0\blue0;}\f0 Hello \b world\b0 !\par Caf\'e9 \u8364? 5\par}";
        let t = rtf_to_text(rtf);
        assert!(t.contains("Hello world!"), "{t:?}");
        assert!(t.contains("Café € 5"), "{t:?}");
        assert!(!t.contains("Arial"));
    }

    #[test]
    fn epub_chapters_in_spine_order() {
        let bytes = zip_of(&[
            ("mimetype", "application/epub+zip"),
            (
                "META-INF/container.xml",
                r#"<container><rootfiles><rootfile full-path="OEBPS/book.opf"/></rootfiles></container>"#,
            ),
            (
                "OEBPS/book.opf",
                r#"<package><manifest><item id="b" href="b.xhtml"/><item id="a" href="a.xhtml"/></manifest><spine><itemref idref="a"/><itemref idref="b"/></spine></package>"#,
            ),
            (
                "OEBPS/a.xhtml",
                "<html><body><p>Chapter one text</p></body></html>",
            ),
            (
                "OEBPS/b.xhtml",
                "<html><body><p>Chapter two text</p></body></html>",
            ),
        ]);
        assert_eq!(zip_kind(&bytes), Some(Kind::Epub));
        let r = epub(&bytes).unwrap();
        assert!(
            r.text.find("one").unwrap() < r.text.find("two").unwrap(),
            "{}",
            r.text
        );
    }

    #[test]
    fn needs_reader_for_office_files_but_not_text() {
        assert!(needs_reader(Path::new("a.docx"), b"PK"));
        assert!(needs_reader(Path::new("scan.PDF"), b"%PDF"));
        assert!(!needs_reader(Path::new("notes.md"), b"hello"));
        assert!(!needs_reader(Path::new("main.rs"), b"fn main() {}"));
        assert!(needs_reader(Path::new("blob"), b"\x00\x01"));
    }

    #[test]
    fn cut_says_how_much_was_left_out() {
        let t = cut(&"a".repeat(30), 10);
        assert!(t.starts_with("aaaaaaaaaa\n"));
        assert!(t.contains("20 more characters"));
    }

    #[tokio::test]
    async fn zips_and_emails_read_what_is_inside() {
        let dir = std::env::temp_dir().join(format!("forge-read-{}", std::process::id()));
        let reader = Reader {
            settings: ReadingSettings::default(),
            data_dir: dir.clone(),
            vision: None,
            http: reqwest::Client::new(),
        };
        let zip = zip_of(&[
            ("notes/a.txt", "alpha text"),
            ("b.csv", "x,y\n1,2\n"),
            ("tool.exe", "MZ"),
        ]);
        let r = reader.read_bytes("bundle.zip", zip, None, 0).await.unwrap();
        assert!(r.text.contains("alpha text"), "{}", r.text);
        assert!(r.text.contains("| 1 | 2 |"), "{}", r.text);
        assert!(r.text.contains("tool.exe"));
        assert!(r.how.contains("2 file(s)"), "{}", r.how);

        let eml = "From: Ann <ann@example.com>\r\nTo: you@example.com\r\nSubject: Receipt\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nHere is the receipt.\r\n--b\r\nContent-Type: text/csv; name=\"r.csv\"\r\nContent-Disposition: attachment; filename=\"r.csv\"\r\n\r\nitem,cost\r\nlunch,86.50\r\n--b--\r\n";
        let r = reader
            .read_bytes("mail.eml", eml.as_bytes().to_vec(), None, 0)
            .await
            .unwrap();
        assert!(r.text.contains("Subject: Receipt"), "{}", r.text);
        assert!(r.text.contains("Ann <ann@example.com>"), "{}", r.text);
        assert!(r.text.contains("Here is the receipt."));
        assert!(r.text.contains("| lunch | 86.50 |"), "{}", r.text);
        assert_eq!(r.kind, "email");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn outlook_messages_and_their_attachments() {
        let mut cf = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        let utf16 =
            |t: &str| -> Vec<u8> { t.encode_utf16().flat_map(|u| u.to_le_bytes()).collect() };
        for (path, v) in [
            ("/__substg1.0_0037001F", utf16("Taxi receipt")),
            ("/__substg1.0_0C1A001F", utf16("Ann Example")),
            ("/__substg1.0_1000001F", utf16("Receipt attached.")),
        ] {
            cf.create_stream(path).unwrap().write_all(&v).unwrap();
        }
        cf.create_storage("/__attach_version1.0_#00000000").unwrap();
        cf.create_stream("/__attach_version1.0_#00000000/__substg1.0_3707001F")
            .unwrap()
            .write_all(&utf16("fare.txt"))
            .unwrap();
        cf.create_stream("/__attach_version1.0_#00000000/__substg1.0_37010102")
            .unwrap()
            .write_all(b"NZ$34.00 airport")
            .unwrap();
        cf.flush().unwrap();
        let bytes = cf.into_inner().into_inner();
        let (text, files) = outlook_msg(&bytes).unwrap();
        assert!(text.contains("Subject: Taxi receipt"), "{text}");
        assert!(text.contains("From: Ann Example"), "{text}");
        assert!(text.contains("Receipt attached."), "{text}");
        assert_eq!(
            files,
            vec![("fare.txt".to_string(), b"NZ$34.00 airport".to_vec())]
        );
    }

    #[tokio::test]
    async fn scanned_pages_say_why_they_were_not_read() {
        // A one-page PDF that is only a picture, with OCR off and no vision model.
        let img = image::DynamicImage::ImageLuma8(image::GrayImage::from_pixel(
            400,
            500,
            image::Luma([255]),
        ));
        let mut jpg = Vec::new();
        img.write_to(&mut Cursor::new(&mut jpg), image::ImageFormat::Jpeg)
            .unwrap();
        let pdf = crate::ocr::tests_pdf(jpg);
        let dir = std::env::temp_dir().join(format!("forge-scan-{}", std::process::id()));
        let mut reader = Reader {
            settings: ReadingSettings {
                ocr: OcrMode::Off,
                ..Default::default()
            },
            data_dir: dir.clone(),
            vision: None,
            http: reqwest::Client::new(),
        };
        let r = reader
            .read_bytes("scan.pdf", pdf.clone(), None, 0)
            .await
            .unwrap();
        assert_eq!(r.pages, Some(1));
        assert!(
            r.problems[0].contains("off in Settings"),
            "{:?}",
            r.problems
        );
        reader.settings.ocr = OcrMode::Vision;
        let r = reader.read_bytes("scan.pdf", pdf, None, 0).await.unwrap();
        assert!(
            r.problems[0].contains("no vision model"),
            "{:?}",
            r.problems
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
