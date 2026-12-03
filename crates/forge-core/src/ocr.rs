//! Reading the text in scans and pictures, on this PC.
//!
//! Forge's own OCR is [ocrs](https://github.com/robertknight/ocrs), built
//! in: its two small models are fetched once into the data folder, so there
//! is nothing to install. Pages it is unsure of go to a local vision model
//! (see `reading::vision_helper`), and Tesseract is used when you pick it
//! and it is installed.
//!
//! Scanned PDFs are pictures inside a PDF: Forge takes each page's picture
//! out (JPEG, Flate or fax-coded) and reads that.

use crate::quiet::NoWindow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{anyhow, bail, Context, Result};
use image::{DynamicImage, GrayImage};

use crate::chat::{ChatMessage, ChatOptions};
use crate::reading::{OcrMode, Reader};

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
const MAX_SIDE: u32 = 3000;
/// Longest side of a picture given to a vision model.
const VISION_SIDE: u32 = 1600;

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

/// Fetch the OCR models (about 12 MB), once.
pub async fn download_models(http: &reqwest::Client, data_dir: &Path) -> Result<()> {
    let dir = models_dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    for (file, url) in MODEL_URLS {
        let dest = dir.join(file);
        if dest.is_file() {
            continue;
        }
        crate::transcribe::download(http, url, &dest, |_, _| {})
            .await
            .with_context(|| format!("fetching Forge's OCR model {file}"))?;
    }
    Ok(())
}

type Engine = Arc<ocrs::OcrEngine>;

fn engine(data_dir: &Path) -> Result<Engine> {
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

fn shrink(img: &DynamicImage, side: u32) -> DynamicImage {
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

fn rand_u32() -> u32 {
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

/// Read the text in one picture as the settings say.
pub async fn read_picture(reader: &Reader, img: DynamicImage, what: &str) -> Result<OcrText> {
    let mode = reader.settings.ocr;
    match mode {
        OcrMode::Off => bail!("reading text in pictures is off in Settings > Reading files"),
        OcrMode::Vision => vision(reader, &img, what).await,
        OcrMode::Tesseract => tesseract(reader, &img).await,
        OcrMode::Builtin | OcrMode::Auto => {
            let first = match ours(reader, &img).await {
                Ok(t) => Ok(t),
                Err(e) if mode == OcrMode::Auto => {
                    // No built-in OCR (offline, say): try the others.
                    if crate::tools::on_path("tesseract").is_some() {
                        return tesseract(reader, &img).await;
                    }
                    if reader.vision.is_some() {
                        return vision(reader, &img, what).await;
                    }
                    Err(e)
                }
                Err(e) => Err(e),
            }?;
            let unsure = first.sure.unwrap_or(0.0) < UNSURE || first.text.trim().len() < 4;
            if mode == OcrMode::Auto && unsure && reader.vision.is_some() {
                if let Ok(v) = vision(reader, &img, what).await {
                    if !v.text.trim().is_empty() || first.text.trim().is_empty() {
                        return Ok(OcrText {
                            method: "ocr+vision".into(),
                            ..v
                        });
                    }
                }
            }
            Ok(first)
        }
    }
}

async fn ours(reader: &Reader, img: &DynamicImage) -> Result<OcrText> {
    if !models_ready(&reader.data_dir) {
        download_models(&reader.http, &reader.data_dir).await.context(
            "Forge's OCR models could not be fetched; check the internet connection, or pick another way to read pictures in Settings > Reading files",
        )?;
    }
    let (dir, img2) = (reader.data_dir.clone(), img.clone());
    let text = tokio::task::spawn_blocking(move || builtin(&dir, &img2))
        .await
        .map_err(|_| anyhow!("OCR stopped unexpectedly"))??;
    Ok(OcrText {
        sure: Some(plausibility(&text)),
        text,
        method: "ocr".into(),
        picture: None,
    })
}

async fn tesseract(reader: &Reader, img: &DynamicImage) -> Result<OcrText> {
    let prog = crate::tools::on_path("tesseract").ok_or_else(|| {
        anyhow!("Tesseract is not installed; install it, or pick Forge's own OCR in Settings > Reading files")
    })?;
    let png = save_png(&shrink(img, MAX_SIDE), &reader.scratch_dir(), "ocr")?;
    let out = tokio::process::Command::new(prog)
        .no_window()
        .arg(&png)
        .arg("stdout")
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .context("running Tesseract")?;
    let _ = std::fs::remove_file(&png);
    if !out.status.success() {
        bail!(
            "Tesseract failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    Ok(OcrText {
        sure: Some(plausibility(&text)),
        text,
        method: "tesseract".into(),
        picture: None,
    })
}

const VISION_PROMPT: &str = "Write out all the text in this picture exactly as it appears, top to bottom. \
Keep line breaks, headings and lists; write tables as Markdown tables. Copy numbers, prices and dates exactly. \
Write [unclear] for anything you cannot read; never guess. Do not describe the picture or add anything else. \
If there is no text at all, reply with exactly: (no text)";

async fn vision(reader: &Reader, img: &DynamicImage, what: &str) -> Result<OcrText> {
    let helper = reader.vision.as_ref().ok_or_else(|| {
        anyhow!("no vision model is installed; install one (such as qwen2.5vl or gemma3) on the Models page")
    })?;
    let png = save_png(&shrink(img, VISION_SIDE), &reader.scratch_dir(), what)?;
    let mut msg = ChatMessage::user(VISION_PROMPT);
    msg.images = vec![png.clone()];
    let reply = ask_vision(helper, vec![msg]).await?;
    let text = if reply.trim() == "(no text)" {
        String::new()
    } else {
        reply
    };
    Ok(OcrText {
        sure: None,
        text,
        method: "vision".into(),
        picture: Some(png),
    })
}

pub(crate) async fn ask_vision(
    helper: &crate::reading::VisionHelper,
    messages: Vec<ChatMessage>,
) -> Result<String> {
    let opts = ChatOptions {
        num_ctx: Some(8192),
        temperature: Some(0.0),
        ..Default::default()
    };
    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(300),
        helper
            .backend
            .chat(&helper.model, &messages, &[], &opts, |_| {}),
    )
    .await
    .map_err(|_| anyhow!("the vision model {} took more than 5 minutes", helper.model))?
    .with_context(|| format!("asking the vision model {}", helper.model))?;
    Ok(reply.content.trim().to_string())
}

/// Describe a picture for a model that can't see it.
pub async fn describe(reader: &Reader, picture: &str, question: &str) -> Result<(String, String)> {
    let helper = reader.vision.as_ref().ok_or_else(|| {
        anyhow!("no vision model is installed to look at pictures; install one (such as qwen2.5vl or gemma3) on the Models page")
    })?;
    let img = image::open(picture).with_context(|| format!("opening {picture}"))?;
    let png = save_png(&shrink(&img, VISION_SIDE), &reader.scratch_dir(), picture)?;
    let mut ask = String::from(
        "Describe this picture for someone who cannot see it: what it shows, its layout, and any text in it word for word. \
         Be specific and factual; say when something is unclear.",
    );
    if !question.trim().is_empty() {
        ask.push_str(&format!(" They want to know: {}", question.trim()));
    }
    let mut msg = ChatMessage::user(ask);
    msg.images = vec![png.clone()];
    let text = ask_vision(helper, vec![msg]).await;
    let _ = std::fs::remove_file(&png);
    Ok((text?, helper.model.clone()))
}

/// Each page's main picture, for pages that are scans. `Ok(None)` for a
/// page with no picture; `Err` says why a page's picture can't be opened.
pub fn pdf_page_images(bytes: &[u8]) -> Vec<std::result::Result<Option<DynamicImage>, String>> {
    let Ok(doc) = lopdf::Document::load_mem(bytes) else {
        return Vec::new();
    };
    doc.get_pages()
        .into_values()
        .map(|id| {
            let rotate = doc
                .get_dictionary(id)
                .ok()
                .and_then(|d| d.get(b"Rotate").ok())
                .and_then(|r| r.as_i64().ok())
                .unwrap_or(0);
            let imgs = doc.get_page_images(id).unwrap_or_default();
            let Some(biggest) = imgs.into_iter().max_by_key(|i| i.width * i.height) else {
                return Ok(None);
            };
            if biggest.width < 200 || biggest.height < 200 {
                return Ok(None);
            }
            let img = decode_pdf_image(&biggest)?;
            Ok(Some(match rotate.rem_euclid(360) {
                90 => img.rotate90(),
                180 => img.rotate180(),
                270 => img.rotate270(),
                _ => img,
            }))
        })
        .collect()
}

fn decode_pdf_image(i: &lopdf::xobject::PdfImage) -> std::result::Result<DynamicImage, String> {
    let filters = i.filters.clone().unwrap_or_default();
    let (w, h) = (i.width as u32, i.height as u32);
    let mut data = i.content.to_vec();
    let params = i
        .origin_dict
        .get(b"DecodeParms")
        .ok()
        .and_then(|p| match p {
            lopdf::Object::Array(a) => a.iter().find_map(|o| o.as_dict().ok()),
            other => other.as_dict().ok(),
        });
    let param = |k: &[u8]| {
        params
            .and_then(|p| p.get(k).ok())
            .and_then(|v| v.as_i64().ok())
    };
    for f in &filters {
        match f.as_str() {
            "FlateDecode" | "Fl" => {
                use std::io::Read;
                let mut out = Vec::new();
                flate2::read::ZlibDecoder::new(&data[..])
                    .read_to_end(&mut out)
                    .map_err(|_| "its picture data is damaged".to_string())?;
                data = out;
                if param(b"Predictor").unwrap_or(1) >= 10 {
                    let colors = param(b"Colors").or(channels(i)).unwrap_or(1) as usize;
                    let bpc = param(b"BitsPerComponent").unwrap_or(i.bits_per_component.unwrap_or(8)) as usize;
                    let cols = param(b"Columns").unwrap_or(i.width) as usize;
                    data = png_unpredict(&data, (colors * bpc * cols).div_ceil(8), (colors * bpc).div_ceil(8));
                }
            }
            "DCTDecode" | "DCT" => {
                return image::load_from_memory_with_format(&data, image::ImageFormat::Jpeg)
                    .map_err(|e| format!("its JPEG picture could not be opened: {e}"));
            }
            "CCITTFaxDecode" | "CCF" => {
                let k = param(b"K").unwrap_or(0);
                let cols = param(b"Columns").unwrap_or(1728) as u16;
                let rows = param(b"Rows").map(|r| r as u16).filter(|r| *r > 0).or(Some(h as u16));
                let mut pixels: Vec<u8> = Vec::with_capacity(cols as usize * h as usize);
                let mut lines = 0u32;
                let mut push = |line: &[u16]| {
                    for c in fax::decoder::pels(line, cols) {
                        pixels.push(if c == fax::Color::Black { 0 } else { 255 });
                    }
                    lines += 1;
                };
                let ok = if k < 0 {
                    fax::decoder::decode_g4(data.iter().copied(), cols, rows, &mut push)
                } else {
                    fax::decoder::decode_g3(data.iter().copied(), &mut push)
                };
                if ok.is_none() && lines == 0 {
                    return Err("its fax-coded picture could not be opened".into());
                }
                return GrayImage::from_raw(cols as u32, lines, pixels)
                    .map(DynamicImage::ImageLuma8)
                    .ok_or_else(|| "its fax-coded picture could not be opened".into());
            }
            "JBIG2Decode" => {
                return Err("its picture uses JBIG2 compression, which Forge can't open; use the \"files\" Python container (pdftoppm, tesseract) for this one".into())
            }
            "JPXDecode" => {
                return Err("its picture uses JPEG 2000, which Forge can't open; use the \"files\" Python container (pdftoppm, tesseract) for this one".into())
            }
            other => return Err(format!("its picture uses {other}, which Forge can't open")),
        }
    }
    raw_pixels(i, &data, w, h)
}

/// Colour channels, when the colour space says; `None` for ICC-based and
/// other spaces, which are worked out from the data's length.
fn channels(i: &lopdf::xobject::PdfImage) -> Option<i64> {
    match i.color_space.as_deref() {
        Some("DeviceRGB") | Some("CalRGB") => Some(3),
        Some("DeviceCMYK") => Some(4),
        Some("DeviceGray") | Some("CalGray") | None => Some(1),
        _ => None,
    }
}

/// Undo PNG row filters (PDF predictors 10 to 15).
fn png_unpredict(data: &[u8], row: usize, bpp: usize) -> Vec<u8> {
    let bpp = bpp.max(1);
    let mut out: Vec<u8> = Vec::with_capacity(data.len());
    let mut prev = vec![0u8; row];
    for chunk in data.chunks(row + 1) {
        if chunk.len() < row + 1 {
            break;
        }
        let kind = chunk[0];
        let mut cur = chunk[1..].to_vec();
        for x in 0..row {
            let a = if x >= bpp { cur[x - bpp] as i32 } else { 0 };
            let b = prev[x] as i32;
            let c = if x >= bpp { prev[x - bpp] as i32 } else { 0 };
            let add = match kind {
                1 => a,
                2 => b,
                3 => (a + b) / 2,
                4 => {
                    let p = a + b - c;
                    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
                _ => 0,
            };
            cur[x] = (cur[x] as i32 + add) as u8;
        }
        out.extend_from_slice(&cur);
        prev = cur;
    }
    out
}

fn raw_pixels(
    i: &lopdf::xobject::PdfImage,
    data: &[u8],
    w: u32,
    h: u32,
) -> std::result::Result<DynamicImage, String> {
    let bpc = i.bits_per_component.unwrap_or(8);
    let n = channels(i).unwrap_or_else(|| {
        let px = (w as usize * h as usize).max(1);
        if bpc == 8 {
            (data.len() / px).clamp(1, 4) as i64
        } else {
            1
        }
    });
    let bad = || "its picture data is shorter than its size says".to_string();
    match (bpc, n) {
        (8, 1) => GrayImage::from_raw(w, h, data.get(..(w * h) as usize).ok_or_else(bad)?.to_vec())
            .map(DynamicImage::ImageLuma8)
            .ok_or_else(bad),
        (8, 3) => image::RgbImage::from_raw(
            w,
            h,
            data.get(..(w * h * 3) as usize).ok_or_else(bad)?.to_vec(),
        )
        .map(DynamicImage::ImageRgb8)
        .ok_or_else(bad),
        (8, 4) => {
            let px = data.get(..(w * h * 4) as usize).ok_or_else(bad)?;
            let rgb: Vec<u8> = px
                .chunks_exact(4)
                .flat_map(|c| {
                    let k = 255 - c[3] as u32;
                    [c[0], c[1], c[2]].map(|v| ((255 - v as u32) * k / 255) as u8)
                })
                .collect();
            image::RgbImage::from_raw(w, h, rgb)
                .map(DynamicImage::ImageRgb8)
                .ok_or_else(bad)
        }
        (1, 1) => {
            // Black and white: 1 is white unless /Decode [1 0] says otherwise.
            let invert = i
                .origin_dict
                .get(b"Decode")
                .ok()
                .and_then(|d| d.as_array().ok())
                .and_then(|a| {
                    a.first()
                        .and_then(|v| v.as_i64().ok().or(v.as_float().ok().map(|f| f as i64)))
                })
                == Some(1);
            let row = (w as usize).div_ceil(8);
            if data.len() < row * h as usize {
                return Err(bad());
            }
            let mut px = Vec::with_capacity((w * h) as usize);
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let bit = (data[y * row + x / 8] >> (7 - (x % 8))) & 1;
                    let white = (bit == 1) != invert;
                    px.push(if white { 255 } else { 0 });
                }
            }
            GrayImage::from_raw(w, h, px)
                .map(DynamicImage::ImageLuma8)
                .ok_or_else(bad)
        }
        _ => Err(format!(
            "its picture has {bpc}-bit colour, which Forge can't open"
        )),
    }
}

/// A one-page PDF that is only a JPEG picture, like a scan, for tests.
#[cfg(test)]
pub(crate) fn tests_pdf(jpeg: Vec<u8>) -> Vec<u8> {
    tests::scanned_pdf(Some("DCTDecode"), jpeg, 400, 500, "DeviceGray", 8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{dictionary, Document, Object, Stream};

    #[test]
    fn plausibility_tells_text_from_noise() {
        let good =
            plausibility("Hospitality Ltd\nLunch for two  $86.50\nGST 15% 11.28\n12/10/2026");
        assert!(good > 0.9, "{good}");
        let noise = plausibility("l1|/;i 7Fj#q! ,;x7 zzkq'| ]]1l");
        assert!(noise < 0.5, "{noise}");
        assert_eq!(plausibility(""), 0.0);
    }

    /// A one-page PDF whose page is only a picture, like a scan.
    pub(super) fn scanned_pdf(
        filter: Option<&str>,
        content: Vec<u8>,
        w: i64,
        h: i64,
        cs: &str,
        bpc: i64,
    ) -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let mut d = dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => w,
            "Height" => h,
            "ColorSpace" => cs,
            "BitsPerComponent" => bpc,
        };
        if let Some(f) = filter {
            d.set("Filter", Object::Name(f.as_bytes().to_vec()));
        }
        let img_id = doc.add_object(Stream::new(d, content));
        let contents = doc.add_object(Stream::new(
            dictionary! {},
            b"q 600 0 0 800 0 0 cm /Im0 Do Q".to_vec(),
        ));
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
            "Contents" => contents,
            "Resources" => dictionary! { "XObject" => dictionary! { "Im0" => img_id } },
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(
                dictionary! { "Type" => "Pages", "Kids" => vec![page_id.into()], "Count" => 1 },
            ),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set("Root", catalog);
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    #[test]
    fn takes_jpeg_and_flate_pictures_out_of_scanned_pdfs() {
        let img = DynamicImage::ImageLuma8(GrayImage::from_fn(300, 400, |x, _| {
            image::Luma([(x % 256) as u8])
        }));
        let mut jpg = Vec::new();
        img.write_to(&mut Cursor::new(&mut jpg), image::ImageFormat::Jpeg)
            .unwrap();
        let pdf = scanned_pdf(Some("DCTDecode"), jpg, 300, 400, "DeviceGray", 8);
        let pages = pdf_page_images(&pdf);
        assert_eq!(pages.len(), 1);
        let got = pages[0].as_ref().unwrap().as_ref().unwrap();
        assert_eq!((got.width(), got.height()), (300, 400));

        use std::io::Write;
        let raw = img.to_luma8().into_raw();
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        z.write_all(&raw).unwrap();
        let pdf = scanned_pdf(
            Some("FlateDecode"),
            z.finish().unwrap(),
            300,
            400,
            "DeviceGray",
            8,
        );
        let got = pdf_page_images(&pdf).remove(0).unwrap().unwrap();
        assert_eq!(got.to_luma8().get_pixel(10, 5).0[0], 10);

        // One bit per pixel, as most black-and-white scans are.
        let row = 300usize.div_ceil(8);
        let mut bits = vec![0xFFu8; row * 400];
        bits[0] = 0x7F; // the first pixel is black
        let pdf = scanned_pdf(None, bits, 300, 400, "DeviceGray", 1);
        let got = pdf_page_images(&pdf).remove(0).unwrap().unwrap().to_luma8();
        assert_eq!(got.get_pixel(0, 0).0[0], 0);
        assert_eq!(got.get_pixel(1, 0).0[0], 255);
    }

    #[test]
    fn says_why_a_picture_cannot_be_opened() {
        let pdf = scanned_pdf(Some("JBIG2Decode"), vec![0; 10], 300, 400, "DeviceGray", 1);
        let err = pdf_page_images(&pdf).remove(0).unwrap_err();
        assert!(err.contains("JBIG2"), "{err}");
    }

    #[test]
    fn png_predictors_are_undone() {
        // Two rows of 3 bytes, "up" filter on the second.
        let data = [0u8, 1, 2, 3, 2, 1, 1, 1];
        assert_eq!(png_unpredict(&data, 3, 1), vec![1, 2, 3, 2, 3, 4]);
    }

    use std::io::Cursor;
}
