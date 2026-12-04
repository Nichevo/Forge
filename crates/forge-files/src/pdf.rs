//! PDFs: the text on each page, and each page's picture for pages that are
//! scans.

use anyhow::{anyhow, Result};
use image::{DynamicImage, GrayImage};

/// All the text in a PDF.
pub fn text(bytes: &[u8]) -> Result<String> {
    pdf_extract::extract_text_from_mem(bytes).map_err(|e| anyhow!("{e}"))
}

/// The text on each page; empty for pages with no text inside.
pub fn text_pages(bytes: &[u8]) -> Result<Vec<String>> {
    Ok(
        std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem_by_pages(bytes))
            .map_err(|_| anyhow!("the PDF could not be read"))?
            .unwrap_or_default(),
    )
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

pub fn decode_pdf_image(i: &lopdf::xobject::PdfImage) -> std::result::Result<DynamicImage, String> {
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
pub fn channels(i: &lopdf::xobject::PdfImage) -> Option<i64> {
    match i.color_space.as_deref() {
        Some("DeviceRGB") | Some("CalRGB") => Some(3),
        Some("DeviceCMYK") => Some(4),
        Some("DeviceGray") | Some("CalGray") | None => Some(1),
        _ => None,
    }
}

/// Undo PNG row filters (PDF predictors 10 to 15).
pub fn png_unpredict(data: &[u8], row: usize, bpp: usize) -> Vec<u8> {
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

pub fn raw_pixels(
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
                .as_chunks::<4>()
                .0
                .iter()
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
