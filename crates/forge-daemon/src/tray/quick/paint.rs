//! Drawing the quick window, with plain GDI: it needs no graphics card
//! time and nothing to load.

use forge_core::programs::App;
use forge_core::Locked;
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, GetTextExtentPoint32W,
    Polyline, RoundRect, SelectObject, SetBkMode, SetTextColor, CLEARTYPE_QUALITY, DEFAULT_CHARSET,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, HDC, HFONT,
    PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};

use super::model::{title, Column, Hit, Model, Spot};
use super::{size_of, MODEL};

type Colour = u32;
const fn rgb(c: u32) -> Colour {
    ((c & 0xff) << 16) | (c & 0xff00) | (c >> 16)
}

struct Look {
    back: Colour,
    panel: Colour,
    line: Colour,
    text: Colour,
    muted: Colour,
    picked: Colour,
    accent: Colour,
    warn: Colour,
    bad: Colour,
}

const LIGHT: Look = Look {
    back: rgb(0xffffff),
    panel: rgb(0xf3f4f7),
    line: rgb(0xe1e3e9),
    text: rgb(0x16181d),
    muted: rgb(0x636a76),
    picked: rgb(0xe3eafe),
    accent: rgb(0x2b59ff),
    warn: rgb(0x8f5b0b),
    bad: rgb(0xb83227),
};
const DARK: Look = Look {
    back: rgb(0x111318),
    panel: rgb(0x1c2029),
    line: rgb(0x2c313c),
    text: rgb(0xe6e8ee),
    muted: rgb(0x9aa1af),
    picked: rgb(0x222c4d),
    accent: rgb(0x8aa2ff),
    warn: rgb(0xe3ab4d),
    bad: rgb(0xf08a7e),
};
const ORANGE: Colour = rgb(0xd9661f);

#[derive(Clone, Copy)]
enum Font {
    Small,
    Plain,
    Bold,
    Big,
}

/// The sheet being drawn on. Measures are given for a screen at 100%.
struct Sheet {
    dc: HDC,
    dpi: i32,
    fonts: [HFONT; 4],
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl Sheet {
    unsafe fn new(dc: HDC, dpi: i32) -> Self {
        let face: Vec<u16> = "Segoe UI".encode_utf16().chain(Some(0)).collect();
        let font = |px: i32, weight: i32| {
            CreateFontW(
                -px * dpi / 96,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                u32::from(DEFAULT_CHARSET),
                0,
                0,
                u32::from(CLEARTYPE_QUALITY),
                0,
                face.as_ptr(),
            )
        };
        SetBkMode(dc, TRANSPARENT as i32);
        Self {
            dc,
            dpi,
            fonts: [font(12, 400), font(13, 400), font(13, 600), font(20, 600)],
        }
    }

    unsafe fn done(self) {
        for f in self.fonts {
            DeleteObject(f);
        }
    }

    /// A measure at 100%, in this screen's pixels.
    fn s(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }

    unsafe fn fill(&self, r: Spot, c: Colour) {
        let brush = CreateSolidBrush(c);
        let rect = RECT {
            left: r.0,
            top: r.1,
            right: r.2,
            bottom: r.3,
        };
        FillRect(self.dc, &rect, brush);
        DeleteObject(brush);
    }

    /// A box with round corners.
    unsafe fn round(&self, r: Spot, fill: Colour, edge: Colour) {
        let brush = CreateSolidBrush(fill);
        let pen = CreatePen(PS_SOLID, 1, edge);
        let before = (SelectObject(self.dc, brush), SelectObject(self.dc, pen));
        let c = self.s(8);
        RoundRect(self.dc, r.0, r.1, r.2, r.3, c, c);
        SelectObject(self.dc, before.0);
        SelectObject(self.dc, before.1);
        DeleteObject(brush);
        DeleteObject(pen);
    }

    /// One line of text, cut with … where it doesn't fit.
    unsafe fn text(&self, s: &str, r: Spot, f: Font, c: Colour, right: bool) {
        let t = utf16(s);
        if t.is_empty() || r.2 <= r.0 {
            return;
        }
        SelectObject(self.dc, self.fonts[f as usize]);
        SetTextColor(self.dc, c);
        let mut rect = RECT {
            left: r.0,
            top: r.1,
            right: r.2,
            bottom: r.3,
        };
        DrawTextW(
            self.dc,
            t.as_ptr(),
            t.len() as i32,
            &mut rect,
            DT_SINGLELINE
                | DT_VCENTER
                | DT_NOPREFIX
                | DT_END_ELLIPSIS
                | if right { DT_RIGHT } else { DT_LEFT },
        );
    }

    unsafe fn width(&self, s: &str, f: Font) -> i32 {
        let t = utf16(s);
        SelectObject(self.dc, self.fonts[f as usize]);
        let mut size = std::mem::zeroed();
        GetTextExtentPoint32W(self.dc, t.as_ptr(), t.len() as i32, &mut size);
        size.cx
    }

    /// A line of values, newest at the right edge.
    unsafe fn spark(&self, r: Spot, values: &[f32], least: f32, points: usize, c: Colour) {
        if values.len() < 2 {
            return;
        }
        let top = values.iter().copied().fold(least, f32::max).max(0.001);
        let n = points.max(values.len());
        let (w, h) = ((r.2 - r.0) as f32, (r.3 - r.1 - 2) as f32);
        let pts: Vec<_> = values
            .iter()
            .enumerate()
            .map(|(i, v)| windows_sys::Win32::Foundation::POINT {
                x: r.0 + (w * (n - values.len() + i) as f32 / (n - 1) as f32) as i32,
                y: r.3 - 1 - (h * (v / top).clamp(0.0, 1.0)) as i32,
            })
            .collect();
        let pen = CreatePen(PS_SOLID, self.s(3) / 2, c);
        let before = SelectObject(self.dc, pen);
        Polyline(self.dc, pts.as_ptr(), pts.len() as i32);
        SelectObject(self.dc, before);
        DeleteObject(pen);
    }

    /// A button ending at `right`; returns its left edge.
    unsafe fn button(
        &self,
        m: &mut Model,
        look: &Look,
        label: &str,
        at: (i32, i32),
        hit: Hit,
    ) -> i32 {
        let (right, middle) = at;
        let left = right - self.width(label, Font::Small) - self.s(20);
        let r = (left, middle - self.s(12), right, middle + self.s(12));
        let over = m
            .pointer
            .is_some_and(|(x, y)| x >= r.0 && x < r.2 && y >= r.1 && y < r.3);
        let ink = if matches!(hit, Hit::End(_) | Hit::Yes { tree: false } | Hit::Force) {
            look.bad
        } else {
            look.text
        };
        self.round(
            r,
            if over { look.picked } else { look.back },
            if over { look.accent } else { look.line },
        );
        self.text(
            label,
            (r.0 + self.s(10), r.1, r.2, r.3),
            Font::Small,
            ink,
            false,
        );
        m.spots.push((r, hit));
        left
    }
}

fn gb(mb: u64) -> String {
    format!("{:.1}", mb as f64 / 1024.0)
}

fn whole_gb(mb: u64) -> u64 {
    (mb + 512) / 1024
}

fn size(mb: u64) -> String {
    if mb >= 1024 {
        format!("{} GB", gb(mb))
    } else {
        format!("{mb} MB")
    }
}

fn rate(kb_s: f64) -> String {
    if kb_s >= 1024.0 {
        format!("{:.1} MB/s", kb_s / 1024.0)
    } else if kb_s >= 1.0 {
        format!("{kb_s:.0} KB/s")
    } else {
        "0".into()
    }
}

fn percent(v: f32) -> String {
    if v < 10.0 {
        format!("{v:.1}%")
    } else {
        format!("{v:.0}%")
    }
}

/// Draw it all to a picture first, then show that, so nothing flickers.
pub unsafe fn paint(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let screen = BeginPaint(hwnd, &mut ps);
    let (w, h, dpi) = size_of(hwnd);
    let dc = CreateCompatibleDC(screen);
    let picture = CreateCompatibleBitmap(screen, w.max(1), h.max(1));
    let before = SelectObject(dc, picture);
    let sheet = Sheet::new(dc, dpi);
    if let Some(m) = MODEL.locked().as_mut() {
        draw(&sheet, m, w, h);
    }
    BitBlt(screen, 0, 0, w, h, dc, 0, 0, SRCCOPY);
    SelectObject(dc, before);
    sheet.done();
    DeleteObject(picture);
    DeleteDC(dc);
    EndPaint(hwnd, &ps);
}

unsafe fn draw(g: &Sheet, m: &mut Model, w: i32, h: i32) {
    let look = if m.dark { &DARK } else { &LIGHT };
    m.spots.clear();
    g.fill((0, 0, w, h), look.back);
    let pad = g.s(14);
    let mut y = tiles(g, m, look, (pad, pad, w - pad));
    let shown: Vec<(String, String, String)> = m
        .stands_out()
        .into_iter()
        .take(2)
        .map(|(a, k)| (title(a).to_string(), k.words.clone(), k.kind.clone()))
        .collect();
    for (name, words, kind) in shown {
        let ink = if kind == "not_responding" {
            look.bad
        } else {
            look.warn
        };
        let x = pad + g.width(&name, Font::Bold) + g.s(8);
        g.text(&name, (pad, y, w / 2, y + g.s(22)), Font::Bold, ink, false);
        g.text(
            &words,
            (x.min(w / 2), y, w - pad, y + g.s(22)),
            Font::Plain,
            look.text,
            false,
        );
        y += g.s(22);
    }
    let foot = h - g.s(46);
    list(g, m, look, (pad, y + g.s(4), w - pad, foot));
    footer(g, m, look, (pad, foot, w - pad, h));
}

/// CPU, RAM, GPU, VRAM and the busiest drive. Returns where they end.
unsafe fn tiles(g: &Sheet, m: &Model, look: &Look, at: (i32, i32, i32)) -> i32 {
    let (left, top, right) = at;
    let mine = |l: &std::collections::VecDeque<f32>| l.iter().copied().collect::<Vec<f32>>();
    let service = m.service.clone().unwrap_or_default();
    let or = |a: Vec<f32>, b: Vec<f32>| if a.len() > 1 { a } else { b };
    let w = m.whole;
    let mut list = vec![
        (
            "CPU".to_string(),
            percent(w.cpu),
            or(service.cpu_line, mine(&m.cpu)),
            100.0,
        ),
        (
            "RAM".to_string(),
            format!("{} / {} GB", gb(w.ram), whole_gb(w.total)),
            or(service.ram_line, mine(&m.ram)),
            w.total as f32,
        ),
    ];
    if let Some((busy, used, total)) = service.gpu {
        list.push(("GPU".into(), percent(busy), service.gpu_line, 100.0));
        list.push((
            "VRAM".into(),
            format!("{} / {} GB", gb(used), whole_gb(total)),
            service.vram_line,
            total as f32,
        ));
    }
    let busiest = m
        .drives
        .iter()
        .filter(|d| d.busy_percent.is_some())
        .max_by(|a, b| {
            a.busy_percent
                .partial_cmp(&b.busy_percent)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    if let Some(d) = busiest {
        let speed = d.read_kb_s.unwrap_or(0.0) + d.write_kb_s.unwrap_or(0.0);
        list.push((
            format!("Busiest drive, {}", d.letter),
            format!("{:.0}% · {}", d.busy_percent.unwrap_or(0.0), rate(speed)),
            Vec::new(),
            100.0,
        ));
    }
    let gap = g.s(8);
    let n = list.len() as i32;
    let each = (right - left - gap * (n - 1)) / n;
    let bottom = top + g.s(82);
    for (i, (name, value, line, most)) in list.iter().enumerate() {
        let x = left + i as i32 * (each + gap);
        g.round((x, top, x + each, bottom), look.panel, look.line);
        let (a, b) = (x + g.s(10), x + each - g.s(8));
        g.text(
            name,
            (a, top + g.s(5), b, top + g.s(22)),
            Font::Small,
            look.muted,
            false,
        );
        let big = g.width(value, Font::Big) <= b - a;
        g.text(
            value,
            (a, top + g.s(21), b, top + g.s(47)),
            if big { Font::Big } else { Font::Bold },
            look.text,
            false,
        );
        g.spark(
            (a, top + g.s(50), b, bottom - g.s(6)),
            line,
            *most,
            line.len(),
            ORANGE,
        );
    }
    bottom + g.s(8)
}

/// The columns' right edges, from the list's right edge.
fn columns(g: &Sheet, right: i32) -> [(Column, &'static str, i32); 4] {
    let end = right - g.s(56);
    [
        (Column::Cpu, "CPU", end - g.s(286)),
        (Column::Ram, "RAM", end - g.s(206)),
        (Column::Disk, "Disk", end - g.s(116)),
        (Column::Gpu, "GPU and VRAM", end - g.s(12)),
    ]
}

unsafe fn list(g: &Sheet, m: &mut Model, look: &Look, r: Spot) {
    let (left, top, right, bottom) = r;
    let find = if m.search.is_empty() {
        format!("{} programs. Type to find one.", m.order.len())
    } else {
        format!("Find: {}_   {} found", m.search, m.order.len())
    };
    let ink = if m.search.is_empty() {
        look.muted
    } else {
        look.accent
    };
    g.text(
        &find,
        (left, top, right, top + g.s(20)),
        Font::Small,
        ink,
        false,
    );
    let head = top + g.s(22);
    let under = head + g.s(24);
    g.fill((left, under - 1, right, under), look.line);
    let cols = columns(g, right);
    let graph = (cols[0].2 - g.s(140), cols[0].2 - g.s(56));
    let arrow = |c: Column| match (m.sort == c, m.up) {
        (false, _) => "",
        (true, false) => " ▼",
        (true, true) => " ▲",
    };
    let heads: Vec<(Column, String, i32)> = cols
        .iter()
        .map(|(c, t, x)| (*c, format!("{t}{}", arrow(*c)), *x))
        .collect();
    let name = format!("Program{}", arrow(Column::Name));
    g.text(
        &name,
        (left + g.s(6), head, graph.0, under),
        Font::Small,
        look.muted,
        false,
    );
    g.text(
        "10 min",
        (graph.0, head, graph.1, under),
        Font::Small,
        look.muted,
        false,
    );
    m.spots
        .push(((left, head, graph.0, under), Hit::Sort(Column::Name)));
    for (c, t, x) in heads {
        let from = x - g.s(if c == Column::Gpu { 98 } else { 54 });
        let ink = if m.sort == c { look.text } else { look.muted };
        g.text(&t, (from, head, x, under), Font::Small, ink, true);
        m.spots.push(((from, head, x, under), Hit::Sort(c)));
    }
    let tall = g.s(28);
    m.fits = ((bottom - under) / tall).max(1) as usize;
    m.first = m.first.min(m.order.len().saturating_sub(m.fits));
    m.list = (left, under, right, bottom);
    let rows: Vec<App> = m
        .rows()
        .into_iter()
        .skip(m.first)
        .take(m.fits)
        .cloned()
        .collect();
    if rows.is_empty() {
        let words = if m.apps.is_empty() {
            "Reading the programs…"
        } else {
            "No program running now matches."
        };
        g.text(
            words,
            (left, under + g.s(10), right, under + g.s(34)),
            Font::Plain,
            look.muted,
            false,
        );
    }
    for (i, a) in rows.iter().enumerate() {
        let y = under + tall * i as i32;
        row(
            g,
            m,
            look,
            a,
            m.first + i,
            (left, y, right, y + tall),
            graph,
        );
    }
    // How far down the list this is.
    if m.order.len() > m.fits {
        let all = m.order.len() as i32;
        let (h, x) = (bottom - under, right + g.s(4));
        let from = under + h * m.first as i32 / all;
        let to = from + (h * m.fits as i32 / all).max(g.s(20));
        g.fill((x, from, x + g.s(4), to.min(bottom)), look.line);
    }
}

unsafe fn row(
    g: &Sheet,
    m: &mut Model,
    look: &Look,
    a: &App,
    i: usize,
    r: Spot,
    graph: (i32, i32),
) {
    let (left, top, right, bottom) = r;
    let over = m
        .pointer
        .is_some_and(|(x, y)| x >= left && x < right && y >= top && y < bottom);
    if m.picked.as_ref() == Some(&a.key) {
        g.fill(r, look.picked);
    } else if over {
        g.fill(r, look.panel);
    }
    m.spots.push((r, Hit::Row(i)));
    let known = m.known(&a.key).cloned().unwrap_or_default();
    let mark = known.marks.first();
    let ink = match mark.map(|k| k.kind.as_str()) {
        Some("not_responding") => look.bad,
        Some("new") => look.accent,
        _ => look.warn,
    };
    let mut x = left + g.s(6);
    let label = title(a);
    let room = graph.0 - g.s(8) - x;
    let short = mark.map(|k| k.short.clone()).unwrap_or_default();
    let for_mark = if short.is_empty() {
        0
    } else {
        g.width(&short, Font::Small) + g.s(8)
    };
    let w = g.width(label, Font::Bold).min(room - for_mark);
    g.text(label, (x, top, x + w, bottom), Font::Bold, look.text, false);
    x += w + g.s(6);
    if !short.is_empty() {
        g.text(
            &short,
            (x, top, graph.0 - g.s(4), bottom),
            Font::Small,
            ink,
            false,
        );
    } else if a.processes > 1 {
        g.text(
            &format!("×{}", a.processes),
            (x, top, graph.0 - g.s(4), bottom),
            Font::Small,
            look.muted,
            false,
        );
    }
    let high = mark.is_some_and(|k| k.kind == "unusual" || k.kind == "leak");
    let least = known.usual_cpu.map_or(5.0, |u| (u as f32).max(5.0));
    let (values, least) = if m.sort == Column::Ram {
        (&known.graph.ram_mb, 100.0)
    } else {
        (&known.graph.cpu, least)
    };
    g.spark(
        (graph.0, top + g.s(5), graph.1, bottom - g.s(5)),
        values,
        least,
        60,
        if high { look.bad } else { ORANGE },
    );
    for (c, _, x) in columns(g, right) {
        let t = match c {
            Column::Cpu => percent(a.cpu_percent),
            Column::Ram => size(a.ram_mb),
            Column::Disk => rate(a.disk_kb_s),
            Column::Gpu => match (known.gpu, known.vram) {
                (Some(v), Some(mb)) if mb >= 100 => format!("{v:.0}% · {}", size(mb)),
                (Some(v), _) => format!("{v:.0}%"),
                (None, _) => "–".into(),
            },
            Column::Name => continue,
        };
        let ink = if m.sort == c { look.text } else { look.muted };
        g.text(
            &t,
            (
                x - g.s(if c == Column::Gpu { 98 } else { 74 }),
                top,
                x,
                bottom,
            ),
            Font::Plain,
            ink,
            true,
        );
    }
    if a.keep.is_none() {
        g.button(
            m,
            look,
            "End",
            (right - g.s(6), (top + bottom) / 2),
            Hit::End(i),
        );
    }
}

/// The question about ending something, or how the last one went.
unsafe fn footer(g: &Sheet, m: &mut Model, look: &Look, r: Spot) {
    let (left, top, right, bottom) = r;
    g.fill((left, top, right, top + 1), look.line);
    let middle = (top + bottom) / 2;
    if let Some(ask) = m.ask.clone() {
        let mut x = g.button(m, look, "Cancel", (right, middle), Hit::No) - g.s(8);
        if ask.force {
            x = g.button(m, look, "Force it to end", (x, middle), Hit::Force) - g.s(8);
        } else {
            x = g.button(
                m,
                look,
                "And everything it started",
                (x, middle),
                Hit::Yes { tree: true },
            ) - g.s(8);
            x = g.button(m, look, "End it", (x, middle), Hit::Yes { tree: false }) - g.s(8);
        }
        g.text(
            &ask.words,
            (left, top, x, bottom),
            Font::Bold,
            look.text,
            false,
        );
        return;
    }
    let x = g.button(m, look, "Open Live use", (right, middle), Hit::Forge) - g.s(8);
    let words = if !m.said.is_empty() {
        m.said.clone()
    } else if m.service.is_none() {
        "Forge's service isn't answering: no graphics card use or usual ranges for now.".into()
    } else {
        "Arrows pick, Delete ends, Esc closes. Ctrl+Alt+P opens this any time.".into()
    };
    let ink = if m.said.is_empty() {
        look.muted
    } else {
        look.text
    };
    g.text(&words, (left, top, x, bottom), Font::Small, ink, false);
}
