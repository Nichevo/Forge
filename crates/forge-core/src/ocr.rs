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
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use forge_files::image::{self, DynamicImage};

use crate::chat::{ChatMessage, ChatOptions};
use crate::reading::{OcrMode, Reader};

pub use forge_files::ocr::*;
pub use forge_files::pdf::*;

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

/// A one-page PDF that is only a JPEG picture, like a scan, for tests.
#[cfg(test)]
pub(crate) fn tests_pdf(jpeg: Vec<u8>) -> Vec<u8> {
    tests::scanned_pdf(Some("DCTDecode"), jpeg, 400, 500, "DeviceGray", 8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_files::image::GrayImage;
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
