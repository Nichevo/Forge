//! Forge's own OCR: reads the text in a picture on this PC with the ocrs
//! models, and judges how sure it is.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{anyhow, Context, Result};
use image::DynamicImage;

/// Where Forge's OCR models come from.
pub const MODEL_URLS: [(&str, &str); 2] = [
    (
        "text-detection.onnx",
        "https://ocrs-models.s3-accelerate.amazonaws.com/text-detection.onnx",
    ),
    (
        "text-recognition.onnx",
        "https://ocrs-models.s3-accelerate.amazonaws.com/text-recognition.onnx",
    ),
];

/// Below this, Forge asks the vision model to read the page as well.
pub const UNSURE: f32 = 0.8;

/// Longest side of a picture given to OCR, in pixels.
pub const MAX_SIDE: u32 = 3000;

/// Longest side of a picture given to a vision model.
pub const VISION_SIDE: u32 = 1600;

/// Text read from one picture.
#[derive(Debug, Clone, PartialEq)]
pub struct OcrText {
    pub text: String,
    /// The share of words that look like real words or numbers.
    pub sure: Option<f32>,
    /// `ocr`, `vision`, `ocr+vision` or `tesseract`.
    pub method: String,
    /// The picture, saved, for a vision model to look at.
    pub picture: Option<String>,
}

pub fn models_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("reading").join("ocr")
}

/// Forge's OCR models are here.
pub fn models_ready(data_dir: &Path) -> bool {
    MODEL_URLS
        .iter()
        .all(|(f, _)| models_dir(data_dir).join(f).is_file())
}

pub type Engine = Arc<ocrs::OcrEngine>;

pub fn engine(data_dir: &Path) -> Result<Engine> {
    static ENGINE: OnceLock<Mutex<Option<(PathBuf, Engine)>>> = OnceLock::new();
    let cell = ENGINE.get_or_init(|| Mutex::new(None));
    let mut guard = cell.lock().map_err(|_| anyhow!("OCR is busy"))?;
    let dir = models_dir(data_dir);
    if let Some((d, e)) = guard.as_ref() {
        if *d == dir {
            return Ok(e.clone());
        }
    }
    let load = |f: &str| {
        rten::Model::load_file(dir.join(f))
            .map_err(|e| anyhow!("Forge's OCR model {f} could not be loaded ({e}); set it up again in Settings > Reading files"))
    };
    let e = Arc::new(
        ocrs::OcrEngine::new(ocrs::OcrEngineParams {
            detection_model: Some(load(MODEL_URLS[0].0)?),
            recognition_model: Some(load(MODEL_URLS[1].0)?),
            ..Default::default()
        })
        .map_err(|e| anyhow!("OCR could not start: {e}"))?,
    );
    *guard = Some((dir, e.clone()));
    Ok(e)
}

/// Read a picture with Forge's own OCR.
pub fn builtin(data_dir: &Path, img: &DynamicImage) -> Result<String> {
    let e = engine(data_dir)?;
    let img = shrink(img, MAX_SIDE).into_rgb8();
    let src = ocrs::ImageSource::from_bytes(img.as_raw(), img.dimensions())
        .map_err(|e| anyhow!("the picture could not be prepared for OCR: {e}"))?;
    let input = e
        .prepare_input(src)
        .map_err(|e| anyhow!("the picture could not be prepared for OCR: {e}"))?;
    let words = e
        .detect_words(&input)
        .map_err(|e| anyhow!("OCR failed: {e}"))?;
    let lines = e.find_text_lines(&input, &words);
    let text = e
        .recognize_text(&input, &lines)
        .map_err(|e| anyhow!("OCR failed: {e}"))?
        .into_iter()
        .flatten()
        .map(|l| l.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    Ok(text)
}

pub fn shrink(img: &DynamicImage, side: u32) -> DynamicImage {
    if img.width().max(img.height()) <= side {
        img.clone()
    } else {
        img.resize(side, side, image::imageops::FilterType::Triangle)
    }
}

/// Save a picture as PNG under `dir`, named after `name`, and return the
/// path.
pub fn save_png(img: &DynamicImage, dir: &Path, name: &str) -> Result<String> {
    std::fs::create_dir_all(dir)?;
    let stem: String = Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "picture".into())
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    let n: u32 = rand_u32();
    let path = dir.join(format!("{stem}-{n:08x}.png"));
    img.save_with_format(&path, image::ImageFormat::Png)
        .with_context(|| format!("saving {}", path.display()))?;
    Ok(path.to_string_lossy().into_owned())
}

pub fn rand_u32() -> u32 {
    let mut b = [0u8; 4];
    let _ = getrandom::getrandom(&mut b);
    u32::from_le_bytes(b)
}

/// How much of `text` looks like real words or numbers, 0 to 1. OCR that
/// went wrong gives runs like `l1|/;i` that this counts against it.
pub fn plausibility(text: &str) -> f32 {
    let mut good = 0usize;
    let mut all = 0usize;
    for raw in text.split_whitespace() {
        let w = raw.trim_matches(|c: char| ".,;:!?\"'()[]{}*-–—•".contains(c));
        if w.is_empty() {
            continue;
        }
        let n = w.chars().count().min(12);
        all += n;
        let letters = w.chars().filter(|c| c.is_alphabetic()).count();
        let digits = w.chars().filter(|c| c.is_ascii_digit()).count();
        let others = w.chars().count() - letters - digits;
        let vowel = w.chars().any(|c| "aeiouyAEIOUYáéíóúāēīōū".contains(c));
        let word = letters > 0
            && digits == 0
            && others <= 1
            && (vowel || letters <= 3)
            && w.chars().count() <= 24;
        let number = digits > 0
            && letters <= 2
            && w.chars()
                .all(|c| c.is_ascii_digit() || "$€£%.,:/-+#xX".contains(c) || c.is_alphabetic());
        if word || number {
            good += n;
        }
    }
    if all == 0 {
        0.0
    } else {
        good as f32 / all as f32
    }
}
