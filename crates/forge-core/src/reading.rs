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

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{anyhow, bail, Context, Result};
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};

use crate::backend::{Backend, ForgeConfig};
use crate::store::Store;

/// Largest file read, other than audio and video.
pub const MAX_FILE_BYTES: u64 = 60 * 1024 * 1024;
/// Largest audio or video file transcribed.
pub const MAX_MEDIA_BYTES: u64 = 1024 * 1024 * 1024;
/// Most characters one reading returns; longer text is cut with a note.
pub const MAX_TEXT_CHARS: usize = 60_000;
/// Rows of a sheet or CSV shown.
const MAX_ROWS: usize = 200;
/// Files read inside one ZIP or email.
const MAX_INNER_FILES: usize = 25;
/// Bytes unpacked from one ZIP, in all.
const MAX_UNPACKED: u64 = 200 * 1024 * 1024;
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

/// One file, read.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    /// The file's name, as shown to you.
    pub file: String,
    /// What kind of file it is, in words: "Word document", "scanned PDF".
    pub kind: String,
    /// How it was read, in a sentence.
    pub how: String,
    /// `direct`, `ocr`, `vision`, `tesseract` or `whisper`.
    pub method: String,
    /// For OCR: the share of words that look like real words or numbers.
    pub sure: Option<f32>,
    pub pages: Option<usize>,
    pub seconds: f64,
    pub text: String,
    /// Pictures a vision model can look at.
    #[serde(default)]
    pub images: Vec<String>,
    /// Parts that could not be read.
    #[serde(default)]
    pub problems: Vec<String>,
}

impl Reading {
    /// The text for the model, headed by how it was read.
    pub fn for_model(&self) -> String {
        let mut out = format!("{} ({}). {}", self.file, self.kind, self.how);
        for p in &self.problems {
            out.push_str(&format!("\nNot read: {p}"));
        }
        if self.method != "direct" {
            out.push_str(
                "\nText read by OCR or transcription can have mistakes: check names and numbers that matter.",
            );
        }
        out.push_str("\n\n");
        out.push_str(&self.text);
        out
    }

    /// What the task page shows: everything but the text.
    pub fn summary(&self) -> serde_json::Value {
        serde_json::json!({
            "file": self.file,
            "kind": self.kind,
            "how": self.how,
            "method": self.method,
            "sure": self.sure,
            "pages": self.pages,
            "seconds": (self.seconds * 10.0).round() / 10.0,
            "chars": self.text.chars().count(),
            "problems": self.problems,
        })
    }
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

/// The kinds of file Forge reads, by extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Pdf,
    Word,
    PowerPoint,
    Sheet,
    Csv,
    OpenText,
    OpenSlides,
    Rtf,
    Epub,
    Email,
    Outlook,
    Zip,
    Picture,
    Media,
    Html,
}

impl Kind {
    pub fn from_name(name: &str) -> Option<Kind> {
        let ext = Path::new(name)
            .extension()
            .and_then(|e| e.to_str())?
            .to_ascii_lowercase();
        Some(match ext.as_str() {
            "pdf" => Kind::Pdf,
            "docx" | "docm" | "dotx" => Kind::Word,
            "pptx" | "pptm" | "ppsx" => Kind::PowerPoint,
            "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" => Kind::Sheet,
            "csv" | "tsv" | "tab" => Kind::Csv,
            "odt" | "ott" => Kind::OpenText,
            "odp" => Kind::OpenSlides,
            "rtf" => Kind::Rtf,
            "epub" => Kind::Epub,
            "eml" => Kind::Email,
            "msg" => Kind::Outlook,
            "zip" => Kind::Zip,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" => Kind::Picture,
            "mp3" | "m4a" | "wav" | "flac" | "ogg" | "oga" | "aac" | "mp4" | "m4v" | "mov" => {
                Kind::Media
            }
            "html" | "htm" | "xhtml" => Kind::Html,
            "txt" | "md" | "markdown" | "rst" | "json" | "xml" | "yaml" | "yml" | "toml"
            | "log" | "ini" | "cfg" => Kind::Text,
            _ => return None,
        })
    }

    /// Guess from the first bytes, for files with no or a wrong extension.
    fn sniff(bytes: &[u8]) -> Option<Kind> {
        if bytes.starts_with(b"%PDF") {
            Some(Kind::Pdf)
        } else if bytes.starts_with(b"PK\x03\x04") {
            Some(Kind::Zip)
        } else if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
            Some(Kind::Outlook)
        } else if bytes.starts_with(b"{\\rtf") {
            Some(Kind::Rtf)
        } else if image::guess_format(bytes).is_ok() {
            Some(Kind::Picture)
        } else {
            None
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Kind::Text => "text file",
            Kind::Pdf => "PDF",
            Kind::Word => "Word document",
            Kind::PowerPoint => "PowerPoint deck",
            Kind::Sheet => "spreadsheet",
            Kind::Csv => "CSV table",
            Kind::OpenText => "OpenDocument text",
            Kind::OpenSlides => "OpenDocument slides",
            Kind::Rtf => "RTF document",
            Kind::Epub => "EPUB book",
            Kind::Email => "email",
            Kind::Outlook => "Outlook email",
            Kind::Zip => "ZIP file",
            Kind::Picture => "picture",
            Kind::Media => "recording",
            Kind::Html => "web page",
        }
    }
}

/// True for a file `read_file` can't show as it is.
pub fn needs_reader(path: &Path, head: &[u8]) -> bool {
    match Kind::from_name(&path.to_string_lossy()) {
        Some(Kind::Text) | Some(Kind::Html) => false,
        Some(_) => true,
        None => head.iter().take(8000).any(|b| *b == 0),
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
        let pages: Vec<String> = blocking(move || {
            Ok(
                std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem_by_pages(&b))
                    .map_err(|_| anyhow!("the PDF could not be read"))?
                    .unwrap_or_default(),
            )
        })
        .await?;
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
        let sure = (sure_n > 0).then(|| sure_sum / sure_n as f32);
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

fn direct(text: String, how: &str) -> Reading {
    Reading {
        how: how.into(),
        method: "direct".into(),
        text,
        ..Default::default()
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| anyhow!("reading the file stopped unexpectedly"))?
}

fn methods_words(methods: &[String]) -> String {
    let w: Vec<&str> = methods
        .iter()
        .map(|m| match m.as_str() {
            "ocr" => "with Forge's OCR",
            "vision" => "by the vision model",
            "ocr+vision" => "with OCR, checked by the vision model",
            "tesseract" => "with Tesseract",
            _ => "directly",
        })
        .collect();
    if w.is_empty() {
        "with OCR".into()
    } else {
        w.join(" and ")
    }
}

fn visible_chars(s: &str) -> usize {
    s.chars().filter(|c| !c.is_whitespace()).count()
}

/// Cut text to `max` characters, with a note of how much was left out.
pub fn cut(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max).collect();
    format!(
        "{kept}\n\n[… {} more characters not shown. Ask for fewer pages, or work on the file with run_python.]",
        n - max
    )
}

/// The real kind of a ZIP-based file: Word, PowerPoint, Excel, ODF, EPUB.
fn zip_kind(bytes: &[u8]) -> Option<Kind> {
    let z = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let has = |n: &str| z.file_names().any(|f| f == n);
    if has("word/document.xml") {
        Some(Kind::Word)
    } else if has("ppt/presentation.xml") {
        Some(Kind::PowerPoint)
    } else if has("xl/workbook.xml") {
        Some(Kind::Sheet)
    } else if has("META-INF/container.xml") && z.file_names().any(|f| f.ends_with(".opf")) {
        Some(Kind::Epub)
    } else if has("content.xml") && has("mimetype") {
        // OpenDocument: the mimetype file says which.
        let mut z = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
        let mut m = String::new();
        z.by_name("mimetype").ok()?.read_to_string(&mut m).ok()?;
        if m.contains("spreadsheet") {
            Some(Kind::Sheet)
        } else if m.contains("presentation") {
            Some(Kind::OpenSlides)
        } else {
            Some(Kind::OpenText)
        }
    } else {
        None
    }
}

fn zip_entry(z: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<String> {
    let mut f = z
        .by_name(name)
        .map_err(|_| anyhow!("{name} is missing; the file may be damaged"))?;
    if f.size() > MAX_UNPACKED {
        bail!("{name} is too large to unpack");
    }
    let mut s = String::new();
    f.read_to_string(&mut s)?;
    Ok(s)
}

/// A table as Markdown.
fn md_table(rows: &[Vec<String>]) -> String {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return String::new();
    }
    let cell = |s: &str| s.replace('|', "\\|").replace('\n', " ").trim().to_string();
    let mut out = String::new();
    for (i, r) in rows.iter().enumerate() {
        out.push('|');
        for c in 0..width {
            out.push(' ');
            out.push_str(&cell(r.get(c).map(String::as_str).unwrap_or("")));
            out.push_str(" |");
        }
        out.push('\n');
        if i == 0 {
            out.push('|');
            for _ in 0..width {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }
    out
}

fn local_name(n: &[u8]) -> &[u8] {
    match n.iter().position(|b| *b == b':') {
        Some(i) => &n[i + 1..],
        None => n,
    }
}

fn attr(e: &quick_xml::events::BytesStart, key: &[u8]) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| local_name(a.key.as_ref()) == key)
        .map(|a| String::from_utf8_lossy(&a.value).into_owned())
}

/// Text from Office Open XML (`w:` and `a:` elements): paragraphs,
/// headings, list items and tables.
fn ooxml_text(xml: &str) -> String {
    let mut r = quick_xml::Reader::from_str(xml);
    let mut out = String::new();
    let mut para = String::new();
    let mut prefix = String::new();
    // Tables, possibly inside each other: rows of cells.
    let mut tables: Vec<Vec<Vec<String>>> = Vec::new();
    let mut in_text = false;
    loop {
        match r.read_event() {
            Ok(ev @ (Event::Start(_) | Event::Empty(_))) => {
                let empty = matches!(ev, Event::Empty(_));
                let (Event::Start(e) | Event::Empty(e)) = ev else {
                    continue;
                };
                match local_name(e.name().as_ref()) {
                    b"t" => in_text = !empty,
                    b"tab" => para.push('\t'),
                    b"br" | b"cr" => para.push('\n'),
                    b"pStyle" => {
                        let v = attr(&e, b"val").unwrap_or_default().to_ascii_lowercase();
                        if v == "title" {
                            prefix = "# ".into();
                        } else if let Some(n) = v
                            .strip_prefix("heading")
                            .and_then(|n| n.trim().parse::<usize>().ok())
                        {
                            prefix = format!("{} ", "#".repeat((n + 1).min(6)));
                        } else if v.contains("list") {
                            prefix = "- ".into();
                        }
                    }
                    b"numPr" => {
                        if prefix.is_empty() {
                            prefix = "- ".into();
                        }
                    }
                    b"tbl" => tables.push(Vec::new()),
                    b"tr" => {
                        if let Some(t) = tables.last_mut() {
                            t.push(Vec::new());
                        }
                    }
                    b"tc" => {
                        if let Some(row) = tables.last_mut().and_then(|t| t.last_mut()) {
                            row.push(String::new());
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(t)) if in_text => {
                para.push_str(&t.unescape().map(|s| s.into_owned()).unwrap_or_default());
            }
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                b"t" => in_text = false,
                b"p" => {
                    let line = para.trim_end().to_string();
                    para.clear();
                    let p = std::mem::take(&mut prefix);
                    if let Some(cell) = tables
                        .last_mut()
                        .and_then(|t| t.last_mut())
                        .and_then(|row| row.last_mut())
                    {
                        if !line.is_empty() {
                            if !cell.is_empty() {
                                cell.push(' ');
                            }
                            cell.push_str(&line);
                        }
                    } else if !line.trim().is_empty() {
                        out.push_str(&p);
                        out.push_str(&line);
                        out.push_str(if p.starts_with('#') { "\n\n" } else { "\n" });
                    }
                }
                b"tbl" => {
                    if let Some(t) = tables.pop() {
                        let md = md_table(&t);
                        match tables
                            .last_mut()
                            .and_then(|t| t.last_mut())
                            .and_then(|r| r.last_mut())
                        {
                            Some(cell) => cell.push_str(&md.replace('\n', " ")),
                            None => {
                                out.push('\n');
                                out.push_str(&md);
                                out.push('\n');
                            }
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

fn word(bytes: &[u8]) -> Result<Reading> {
    let mut z =
        zip::ZipArchive::new(Cursor::new(bytes)).context("this Word file could not be opened")?;
    let xml = zip_entry(&mut z, "word/document.xml")?;
    let mut text = ooxml_text(&xml);
    // Footnotes and comments, when there are any.
    for (part, head) in [
        ("word/footnotes.xml", "Footnotes"),
        ("word/comments.xml", "Comments"),
    ] {
        if let Ok(x) = zip_entry(&mut z, part) {
            let t = ooxml_text(&x);
            if visible_chars(&t) > 0 {
                text.push_str(&format!("\n\n## {head}\n\n{t}"));
            }
        }
    }
    Ok(direct(
        text,
        "Read the document's text, headings, lists and tables.",
    ))
}

fn numbered(names: impl Iterator<Item = String>, prefix: &str) -> Vec<(usize, String)> {
    let mut v: Vec<(usize, String)> = names
        .filter_map(|n| {
            let num = n.strip_prefix(prefix)?.strip_suffix(".xml")?.parse().ok()?;
            Some((num, n))
        })
        .collect();
    v.sort();
    v
}

fn powerpoint(bytes: &[u8]) -> Result<Reading> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes))
        .context("this PowerPoint file could not be opened")?;
    let names: Vec<String> = z.file_names().map(str::to_string).collect();
    let slides = numbered(names.iter().cloned(), "ppt/slides/slide");
    let notes = numbered(names.into_iter(), "ppt/notesSlides/notesSlide");
    let mut out = String::new();
    for (n, name) in &slides {
        let text = ooxml_text(&zip_entry(&mut z, name)?);
        out.push_str(&format!("## Slide {n}\n\n{}\n", text.trim()));
        if let Some((_, nn)) = notes.iter().find(|(m, _)| m == n) {
            let t = ooxml_text(&zip_entry(&mut z, nn)?);
            // Notes pages repeat the slide number; skip ones that say nothing.
            let t: String = t
                .lines()
                .filter(|l| l.trim() != n.to_string())
                .collect::<Vec<_>>()
                .join("\n");
            if visible_chars(&t) > 0 {
                out.push_str(&format!("\nSpeaker notes: {}\n", t.trim()));
            }
        }
        out.push('\n');
    }
    let mut r = direct(out, "Read every slide's text, with speaker notes.");
    r.pages = Some(slides.len());
    r.kind = format!("PowerPoint deck, {} slides", slides.len());
    Ok(r)
}

fn open_document(bytes: &[u8], slides: bool) -> Result<Reading> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes))
        .context("this OpenDocument file could not be opened")?;
    let xml = zip_entry(&mut z, "content.xml")?;
    let mut r = quick_xml::Reader::from_str(&xml);
    let mut out = String::new();
    let mut para = String::new();
    let mut prefix = String::new();
    let mut depth_p = 0usize;
    let mut tables: Vec<Vec<Vec<String>>> = Vec::new();
    let mut slide = 0;
    let mut in_list = 0usize;
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                b"h" => {
                    depth_p += 1;
                    let lvl: usize = attr(&e, b"outline-level")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(1);
                    prefix = format!("{} ", "#".repeat((lvl + 1).min(6)));
                }
                b"p" => {
                    depth_p += 1;
                    if in_list > 0 && prefix.is_empty() {
                        prefix = "- ".into();
                    }
                }
                b"list" => in_list += 1,
                b"page" if slides => {
                    slide += 1;
                    out.push_str(&format!("\n## Slide {slide}\n\n"));
                }
                b"table" => tables.push(Vec::new()),
                b"table-row" => {
                    if let Some(t) = tables.last_mut() {
                        t.push(Vec::new());
                    }
                }
                b"table-cell" => {
                    if let Some(row) = tables.last_mut().and_then(|t| t.last_mut()) {
                        row.push(String::new());
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => match local_name(e.name().as_ref()) {
                b"s" => para.push(' '),
                b"tab" => para.push('\t'),
                b"line-break" => para.push('\n'),
                _ => {}
            },
            Ok(Event::Text(t)) if depth_p > 0 => {
                para.push_str(&t.unescape().map(|s| s.into_owned()).unwrap_or_default());
            }
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                b"h" | b"p" => {
                    depth_p = depth_p.saturating_sub(1);
                    if depth_p > 0 {
                        continue;
                    }
                    let line = std::mem::take(&mut para);
                    let p = std::mem::take(&mut prefix);
                    if let Some(cell) = tables
                        .last_mut()
                        .and_then(|t| t.last_mut())
                        .and_then(|row| row.last_mut())
                    {
                        if !cell.is_empty() {
                            cell.push(' ');
                        }
                        cell.push_str(line.trim());
                    } else if !line.trim().is_empty() {
                        out.push_str(&p);
                        out.push_str(line.trim_end());
                        out.push_str(if p.starts_with('#') { "\n\n" } else { "\n" });
                    }
                }
                b"list" => in_list = in_list.saturating_sub(1),
                b"table" => {
                    if let Some(t) = tables.pop() {
                        out.push('\n');
                        out.push_str(&md_table(&t));
                        out.push('\n');
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    let mut r = direct(out, "Read the document's text, headings, lists and tables.");
    if slides {
        r.pages = Some(slide);
        r.how = "Read every slide's text.".into();
    }
    Ok(r)
}

fn sheets(bytes: &[u8], name: &str) -> Result<Reading> {
    use calamine::{open_workbook_auto_from_rs, Data, Reader as _};
    let mut wb = open_workbook_auto_from_rs(Cursor::new(bytes.to_vec()))
        .map_err(|e| anyhow!("this spreadsheet could not be opened: {e}"))?;
    let names = wb.sheet_names().to_vec();
    let mut out = String::new();
    let mut summary = Vec::new();
    let mut cut_any = false;
    for sheet in &names {
        let Ok(range) = wb.worksheet_range(sheet) else {
            continue;
        };
        let (h, w) = range.get_size();
        summary.push(format!("\"{sheet}\" ({h} rows, {w} columns)"));
        out.push_str(&format!("## Sheet \"{sheet}\": {h} rows, {w} columns\n\n"));
        if h == 0 {
            out.push_str("(empty)\n\n");
            continue;
        }
        let show = |c: &Data| -> String {
            match c {
                Data::Empty => String::new(),
                Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", *f as i64),
                Data::DateTime(d) => d
                    .as_datetime()
                    .map(|t| {
                        if t.time() == chrono::NaiveTime::MIN {
                            t.date().to_string()
                        } else {
                            t.to_string()
                        }
                    })
                    .unwrap_or_else(|| d.to_string()),
                Data::Error(e) => format!("#{e:?}"),
                other => other.to_string(),
            }
        };
        let rows: Vec<Vec<String>> = range
            .rows()
            .take(MAX_ROWS + 1)
            .map(|r| r.iter().map(show).collect())
            .collect();
        out.push_str(&md_table(&rows));
        if h > MAX_ROWS + 1 {
            cut_any = true;
            out.push_str(&format!(
                "\n[Showing the first {MAX_ROWS} of {} rows.]\n",
                h - 1
            ));
        }
        out.push('\n');
    }
    if names.is_empty() {
        bail!("this spreadsheet has no sheets");
    }
    let mut r = direct(
        out,
        &format!(
            "Read {} sheet(s): {}.{}",
            names.len(),
            summary.join(", "),
            if cut_any {
                format!(" Long sheets are cut; for all rows or sums, open {name} with pandas in run_python.")
            } else {
                String::new()
            }
        ),
    );
    r.kind = format!("spreadsheet, {} sheet(s)", names.len());
    Ok(r)
}

fn csv_table(bytes: &[u8], name: &str) -> Result<Reading> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}');
    let first = text.lines().next().unwrap_or("");
    let delim = if name.to_ascii_lowercase().ends_with(".tsv")
        || first.matches('\t').count() > first.matches(',').count()
    {
        b'\t'
    } else if first.matches(';').count() > first.matches(',').count() {
        b';'
    } else {
        b','
    };
    let mut rd = csv::ReaderBuilder::new()
        .delimiter(delim)
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut total = 0usize;
    let mut width = 0usize;
    for rec in rd.records() {
        let rec = rec.map_err(|e| anyhow!("row {} could not be read: {e}", total + 1))?;
        width = width.max(rec.len());
        if rows.len() <= MAX_ROWS {
            rows.push(rec.iter().map(str::to_string).collect());
        }
        total += 1;
    }
    let data_rows = total.saturating_sub(1);
    let mut out = md_table(&rows);
    if total > MAX_ROWS + 1 {
        out.push_str(&format!(
            "\n[Showing the first {MAX_ROWS} of {data_rows} rows. For all of them, open {name} with pandas in run_python.]\n"
        ));
    }
    let mut r = direct(
        out,
        &format!(
            "Read {data_rows} rows and {width} columns (separated by {}).",
            match delim {
                b'\t' => "tabs",
                b';' => "semicolons",
                _ => "commas",
            }
        ),
    );
    r.kind = format!("CSV table, {data_rows} rows");
    Ok(r)
}

/// Plain text from RTF: control words dropped, special characters kept.
pub fn rtf_to_text(bytes: &[u8]) -> String {
    let s = bytes;
    let mut out = String::new();
    let mut i = 0;
    // Groups to skip (font tables, pictures…), by depth.
    let mut depth = 0i32;
    let mut skip_from: Option<i32> = None;
    let mut uc_skip = 1usize;
    let mut pending_skip = 0usize;
    while i < s.len() {
        let c = s[i];
        match c {
            b'{' => {
                depth += 1;
                i += 1;
                // {\* ...} and some named groups are not text.
                if skip_from.is_none() {
                    let rest = &s[i..s.len().min(i + 12)];
                    if rest.starts_with(b"\\*")
                        || [
                            b"\\fonttbl".as_ref(),
                            b"\\colortbl",
                            b"\\stylesheet",
                            b"\\info",
                            b"\\pict",
                            b"\\header",
                            b"\\footer",
                        ]
                        .iter()
                        .any(|k| rest.starts_with(k))
                    {
                        skip_from = Some(depth);
                    }
                }
            }
            b'}' => {
                if skip_from == Some(depth) {
                    skip_from = None;
                }
                depth -= 1;
                i += 1;
            }
            b'\\' => {
                i += 1;
                if i >= s.len() {
                    break;
                }
                let n = s[i];
                if n == b'\'' && i + 2 < s.len() {
                    let hex = std::str::from_utf8(&s[i + 1..i + 3]).unwrap_or("3f");
                    let b = u8::from_str_radix(hex, 16).unwrap_or(b'?');
                    i += 3;
                    if skip_from.is_none() {
                        if pending_skip > 0 {
                            pending_skip -= 1;
                        } else {
                            out.push(cp1252(b));
                        }
                    }
                    continue;
                }
                if !n.is_ascii_alphabetic() {
                    if skip_from.is_none() {
                        match n {
                            b'\\' | b'{' | b'}' => out.push(n as char),
                            b'~' => out.push(' '),
                            b'\n' | b'\r' => out.push('\n'),
                            _ => {}
                        }
                    }
                    i += 1;
                    continue;
                }
                let start = i;
                while i < s.len() && s[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let word = std::str::from_utf8(&s[start..i]).unwrap_or("");
                let ns = i;
                if i < s.len() && (s[i] == b'-' || s[i].is_ascii_digit()) {
                    i += 1;
                    while i < s.len() && s[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                let num: Option<i32> = std::str::from_utf8(&s[ns..i])
                    .ok()
                    .and_then(|v| v.parse().ok());
                if i < s.len() && s[i] == b' ' {
                    i += 1;
                }
                if skip_from.is_some() {
                    continue;
                }
                match word {
                    "par" | "line" | "row" | "sect" | "page" => out.push('\n'),
                    "tab" | "cell" => out.push('\t'),
                    "emdash" => out.push('—'),
                    "endash" => out.push('–'),
                    "bullet" => out.push('•'),
                    "lquote" => out.push('‘'),
                    "rquote" => out.push('’'),
                    "ldblquote" => out.push('“'),
                    "rdblquote" => out.push('”'),
                    "uc" => uc_skip = num.unwrap_or(1).max(0) as usize,
                    "u" => {
                        if let Some(v) = num {
                            let v = if v < 0 { v + 65536 } else { v } as u32;
                            out.push(char::from_u32(v).unwrap_or('?'));
                            pending_skip = uc_skip;
                        }
                    }
                    _ => {}
                }
            }
            b'\r' | b'\n' => i += 1,
            _ => {
                if skip_from.is_none() {
                    if pending_skip > 0 {
                        pending_skip -= 1;
                    } else {
                        out.push(c as char);
                    }
                }
                i += 1;
            }
        }
    }
    out
}

fn cp1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    if (0x80..0xa0).contains(&b) {
        HIGH[(b - 0x80) as usize]
    } else {
        b as char
    }
}

fn epub(bytes: &[u8]) -> Result<Reading> {
    let mut z =
        zip::ZipArchive::new(Cursor::new(bytes)).context("this EPUB could not be opened")?;
    let container = zip_entry(&mut z, "META-INF/container.xml")?;
    let opf_path = regex::Regex::new(r#"full-path="([^"]+)""#)
        .expect("valid regex")
        .captures(&container)
        .map(|c| c[1].to_string())
        .ok_or_else(|| anyhow!("this EPUB has no table of contents"))?;
    let opf = zip_entry(&mut z, &opf_path)?;
    let base = opf_path
        .rsplit_once('/')
        .map(|(b, _)| format!("{b}/"))
        .unwrap_or_default();
    let item = regex::Regex::new(r#"<item\b[^>]*>"#).expect("valid regex");
    let mut hrefs = std::collections::HashMap::new();
    for m in item.find_iter(&opf) {
        let tag = m.as_str();
        let get = |k: &str| {
            regex::Regex::new(&format!(r#"\b{k}="([^"]+)""#))
                .ok()
                .and_then(|r| r.captures(tag).map(|c| c[1].to_string()))
        };
        if let (Some(id), Some(href)) = (get("id"), get("href")) {
            hrefs.insert(id, href);
        }
    }
    let spine: Vec<String> = regex::Regex::new(r#"<itemref\b[^>]*idref="([^"]+)""#)
        .expect("valid regex")
        .captures_iter(&opf)
        .map(|c| c[1].to_string())
        .collect();
    let mut out = String::new();
    let mut n = 0;
    for id in spine {
        let Some(href) = hrefs.get(&id) else { continue };
        let href = href.split('#').next().unwrap_or(href);
        let Ok(html) = zip_entry(&mut z, &format!("{base}{href}")) else {
            continue;
        };
        let (_, text) = crate::docs::html_to_text(&html);
        if visible_chars(&text) > 0 {
            n += 1;
            out.push_str(text.trim());
            out.push_str("\n\n");
        }
    }
    let mut r = direct(out, &format!("Read {n} chapter(s) in reading order."));
    r.pages = Some(n);
    Ok(r)
}

/// A file inside a ZIP or an email: its name and bytes.
type Inner = (String, Vec<u8>);

/// An Outlook .msg file: its text, and its attachments' names and bytes.
fn outlook_msg(bytes: &[u8]) -> Result<(String, Vec<Inner>)> {
    let mut cf = cfb::CompoundFile::open(Cursor::new(bytes))
        .map_err(|_| anyhow!("this Outlook email could not be opened"))?;
    let stream = |cf: &mut cfb::CompoundFile<Cursor<&[u8]>>, path: &str| -> Option<Vec<u8>> {
        let mut s = cf.open_stream(path).ok()?;
        let mut v = Vec::new();
        s.read_to_end(&mut v).ok()?;
        Some(v)
    };
    let utf16 = |v: Vec<u8>| -> String {
        let u: Vec<u16> = v
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u)
            .trim_end_matches('\0')
            .to_string()
    };
    let prop =
        |cf: &mut cfb::CompoundFile<Cursor<&[u8]>>, root: &str, id: &str| -> Option<String> {
            let mut get = |p: &str| {
                let mut s = cf.open_stream(p).ok()?;
                let mut v = Vec::new();
                s.read_to_end(&mut v).ok()?;
                Some(v)
            };
            get(&format!("{root}/__substg1.0_{id}001F"))
                .map(utf16)
                .or_else(|| {
                    get(&format!("{root}/__substg1.0_{id}001E")).map(|v| {
                        String::from_utf8_lossy(&v)
                            .trim_end_matches('\0')
                            .to_string()
                    })
                })
        };
    let mut text = String::new();
    for (label, id) in [
        ("Subject", "0037"),
        ("From", "0C1A"),
        ("To", "0E04"),
        ("Cc", "0E03"),
    ] {
        if let Some(v) = prop(&mut cf, "", id).filter(|v| !v.trim().is_empty()) {
            text.push_str(&format!("{label}: {v}\n"));
        }
    }
    text.push('\n');
    let body = prop(&mut cf, "", "1000").unwrap_or_else(|| {
        stream(&mut cf, "/__substg1.0_10130102")
            .map(|h| crate::docs::html_to_text(&String::from_utf8_lossy(&h)).1)
            .unwrap_or_default()
    });
    text.push_str(body.trim());
    let roots: Vec<String> = cf
        .read_root_storage()
        .filter(|e| e.is_storage() && e.name().starts_with("__attach_version1.0_"))
        .map(|e| e.path().to_string_lossy().into_owned())
        .collect();
    let mut files = Vec::new();
    for root in roots {
        let name = prop(&mut cf, &root, "3707")
            .or_else(|| prop(&mut cf, &root, "3704"))
            .unwrap_or_else(|| "attachment".into());
        if let Some(data) = stream(&mut cf, &format!("{root}/__substg1.0_37010102")) {
            files.push((name, data));
        }
    }
    Ok((text, files))
}

/// A ZIP's listing, and the files in it that are worth reading.
fn unzip(bytes: &[u8]) -> Result<(String, Vec<Inner>)> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).context("this ZIP could not be opened")?;
    let count = z.len();
    let mut listing = String::new();
    let mut files = Vec::new();
    let mut unpacked = 0u64;
    for i in 0..count {
        let mut f = z.by_index(i)?;
        if f.is_dir() {
            continue;
        }
        let name = f.name().to_string();
        let size = f.size();
        if i < 500 {
            listing.push_str(&format!("- {name} ({})\n", human_size(size)));
        } else if i == 500 {
            listing.push_str(&format!("- … and {} more\n", count - 500));
        }
        if files.len() >= MAX_INNER_FILES
            || Kind::from_name(&name).is_none()
            || size > MAX_FILE_BYTES
            || unpacked + size > MAX_UNPACKED
        {
            continue;
        }
        let mut v = Vec::with_capacity(size as usize);
        // Never trust the size a ZIP claims: stop reading past it.
        (&mut f).take(size + 1).read_to_end(&mut v)?;
        unpacked += v.len() as u64;
        files.push((name, v));
    }
    Ok((listing, files))
}

pub fn human_size(n: u64) -> String {
    if n >= 1024 * 1024 {
        format!("{:.1} MB", n as f64 / 1024.0 / 1024.0)
    } else if n >= 1024 {
        format!("{} KB", n / 1024)
    } else {
        format!("{n} bytes")
    }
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
    use std::io::Write;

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
