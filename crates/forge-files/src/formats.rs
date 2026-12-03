//! Files of many kinds turned into text: Word, PowerPoint, OpenDocument,
//! spreadsheets, CSV, RTF, EPUB, Outlook email and ZIP. No model and no
//! network: just the bytes in and text out.

use std::io::{Cursor, Read};
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};

/// Largest file read, other than audio and video.
pub const MAX_FILE_BYTES: u64 = 60 * 1024 * 1024;

/// Largest audio or video file transcribed.
pub const MAX_MEDIA_BYTES: u64 = 1024 * 1024 * 1024;

/// Most characters one reading returns; longer text is cut with a note.
pub const MAX_TEXT_CHARS: usize = 60_000;

/// Rows of a sheet or CSV shown.
pub const MAX_ROWS: usize = 200;

/// Files read inside one ZIP or email.
pub const MAX_INNER_FILES: usize = 25;

/// Bytes unpacked from one ZIP, in all.
pub const MAX_UNPACKED: u64 = 200 * 1024 * 1024;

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
    pub fn sniff(bytes: &[u8]) -> Option<Kind> {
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

pub fn direct(text: String, how: &str) -> Reading {
    Reading {
        how: how.into(),
        method: "direct".into(),
        text,
        ..Default::default()
    }
}

pub fn methods_words(methods: &[String]) -> String {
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

pub fn visible_chars(s: &str) -> usize {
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
pub fn zip_kind(bytes: &[u8]) -> Option<Kind> {
    let z = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let names: Vec<String> = z.file_names().flatten().map(|f| f.into_owned()).collect();
    let has = |n: &str| names.iter().any(|f| f == n);
    if has("word/document.xml") {
        Some(Kind::Word)
    } else if has("ppt/presentation.xml") {
        Some(Kind::PowerPoint)
    } else if has("xl/workbook.xml") {
        Some(Kind::Sheet)
    } else if has("META-INF/container.xml") && names.iter().any(|f| f.ends_with(".opf")) {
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

pub fn zip_entry(z: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<String> {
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
pub fn md_table(rows: &[Vec<String>]) -> String {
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

pub fn local_name(n: &str) -> &str {
    n.rsplit_once(':').map_or(n, |(_, local)| local)
}

pub fn attr(e: &quick_xml::events::BytesStart, key: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| local_name(a.key.as_ref()) == key)
        .map(|a| {
            quick_xml::escape::unescape(&a.value)
                .map_or_else(|_| a.value.to_string(), |v| v.into_owned())
        })
}

/// The text an entity reference such as `&amp;` or `&#233;` stands for.
/// The XML reader hands these over on their own, between text events.
pub fn entity(r: &quick_xml::events::BytesRef) -> String {
    let raw = format!("&{};", r.xml10_content());
    quick_xml::escape::unescape(&raw).map_or(raw.clone(), |s| s.into_owned())
}

/// Text from Office Open XML (`w:` and `a:` elements): paragraphs,
/// headings, list items and tables.
pub fn ooxml_text(xml: &str) -> String {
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
                    "t" => in_text = !empty,
                    "tab" => para.push('\t'),
                    "br" | "cr" => para.push('\n'),
                    "pStyle" => {
                        let v = attr(&e, "val").unwrap_or_default().to_ascii_lowercase();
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
                    "numPr" => {
                        if prefix.is_empty() {
                            prefix = "- ".into();
                        }
                    }
                    "tbl" => tables.push(Vec::new()),
                    "tr" => {
                        if let Some(t) = tables.last_mut() {
                            t.push(Vec::new());
                        }
                    }
                    "tc" => {
                        if let Some(row) = tables.last_mut().and_then(|t| t.last_mut()) {
                            row.push(String::new());
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Text(t)) if in_text => para.push_str(&t.xml10_content()),
            Ok(Event::GeneralRef(g)) if in_text => para.push_str(&entity(&g)),
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                "t" => in_text = false,
                "p" => {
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
                "tbl" => {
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

pub fn word(bytes: &[u8]) -> Result<Reading> {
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

pub fn numbered(names: impl Iterator<Item = String>, prefix: &str) -> Vec<(usize, String)> {
    let mut v: Vec<(usize, String)> = names
        .filter_map(|n| {
            let num = n.strip_prefix(prefix)?.strip_suffix(".xml")?.parse().ok()?;
            Some((num, n))
        })
        .collect();
    v.sort();
    v
}

pub fn powerpoint(bytes: &[u8]) -> Result<Reading> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes))
        .context("this PowerPoint file could not be opened")?;
    let names: Vec<String> = z.file_names().flatten().map(|f| f.into_owned()).collect();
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

pub fn open_document(bytes: &[u8], slides: bool) -> Result<Reading> {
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
                "h" => {
                    depth_p += 1;
                    let lvl: usize = attr(&e, "outline-level")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(1);
                    prefix = format!("{} ", "#".repeat((lvl + 1).min(6)));
                }
                "p" => {
                    depth_p += 1;
                    if in_list > 0 && prefix.is_empty() {
                        prefix = "- ".into();
                    }
                }
                "list" => in_list += 1,
                "page" if slides => {
                    slide += 1;
                    out.push_str(&format!("\n## Slide {slide}\n\n"));
                }
                "table" => tables.push(Vec::new()),
                "table-row" => {
                    if let Some(t) = tables.last_mut() {
                        t.push(Vec::new());
                    }
                }
                "table-cell" => {
                    if let Some(row) = tables.last_mut().and_then(|t| t.last_mut()) {
                        row.push(String::new());
                    }
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => match local_name(e.name().as_ref()) {
                "s" => para.push(' '),
                "tab" => para.push('\t'),
                "line-break" => para.push('\n'),
                _ => {}
            },
            Ok(Event::Text(t)) if depth_p > 0 => para.push_str(&t.xml10_content()),
            Ok(Event::GeneralRef(g)) if depth_p > 0 => para.push_str(&entity(&g)),
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                "h" | "p" => {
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
                "list" => in_list = in_list.saturating_sub(1),
                "table" => {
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

pub fn sheets(bytes: &[u8], name: &str) -> Result<Reading> {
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

pub fn csv_table(bytes: &[u8], name: &str) -> Result<Reading> {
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

pub fn cp1252(b: u8) -> char {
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

pub fn epub(bytes: &[u8]) -> Result<Reading> {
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
        let (_, text) = crate::html::html_to_text(&html);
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
pub type Inner = (String, Vec<u8>);

/// An Outlook .msg file: its text, and its attachments' names and bytes.
pub fn outlook_msg(bytes: &[u8]) -> Result<(String, Vec<Inner>)> {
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
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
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
            .map(|h| crate::html::html_to_text(&String::from_utf8_lossy(&h)).1)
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
pub fn unzip(bytes: &[u8]) -> Result<(String, Vec<Inner>)> {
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
        // Names that are not valid text, or that zip refuses as unsafe.
        let Ok(name) = f.name().map(|n| n.into_owned()) else {
            continue;
        };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn office_text_keeps_entities_and_headings() {
        let xml = r#"<w:document><w:body>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Fish &amp; chips</w:t></w:r></w:p>
            <w:p><w:r><w:t>Caf&#233; &lt;open&gt;</w:t></w:r></w:p>
        </w:body></w:document>"#;
        let text = ooxml_text(xml);
        assert!(text.contains("## Fish & chips"), "{text}");
        assert!(text.contains("Café <open>"), "{text}");
    }

    #[test]
    fn local_names_drop_the_prefix() {
        assert_eq!(local_name("w:t"), "t");
        assert_eq!(local_name("table"), "table");
    }
}
