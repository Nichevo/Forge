//! Hiding the Forge window to the tray when it is minimized, and the mini
//! view in a corner of the screen.
//!
//! The window is an Edge (or Chrome) app window, so Forge finds it by its
//! title: "Forge", or "(2) Forge" while two things wait for you, with
//! " - [Guest]" added by the browser (see `page_title`). The mini
//! view's title starts "Forge mini"; its buttons change that title to ask
//! the tray for something ("Forge mini · open:/tasks/12", "Forge mini ·
//! hide"), which the tray reads a few times a second while it is open.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Mutex;

use forge_core::Locked;
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows_sys::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowTextW, IsIconic, IsWindow, IsWindowVisible, PostMessageW,
    SetForegroundWindow, SetWindowPos, ShowWindow, EVENT_SYSTEM_MINIMIZESTART, HWND_NOTOPMOST,
    HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, SW_SHOWMINNOACTIVE,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_CLOSE,
};

use super::{send, Command, STATE};

/// What minimizing does, from the service (`window` in its news).
#[derive(Debug, Clone, PartialEq)]
pub struct Prefs {
    pub mode: String,
    pub corner: String,
    pub on_top: bool,
    pub width: u32,
    pub height: u32,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            mode: "taskbar".into(),
            corner: "bottom-right".into(),
            on_top: true,
            width: 340,
            height: 420,
        }
    }
}

impl Prefs {
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        let d = Self::default();
        Some(Self {
            mode: v["mode"].as_str()?.to_string(),
            corner: v["corner"].as_str().unwrap_or(&d.corner).to_string(),
            on_top: v["on_top"].as_bool().unwrap_or(d.on_top),
            width: v["width"].as_u64().map_or(d.width, |n| n as u32),
            height: v["height"].as_u64().map_or(d.height, |n| n as u32),
        })
    }
}

/// Forge windows hidden to the tray, newest last.
static HIDDEN: Mutex<Vec<isize>> = Mutex::new(Vec::new());
/// The mini view's window, once found.
static MINI: AtomicIsize = AtomicIsize::new(0);
/// The screen the window was on when it was minimized: the mini view goes
/// in a corner of that one.
static MONITOR: AtomicIsize = AtomicIsize::new(0);

const CHROME_CLASS: &str = "Chrome_WidgetWin_1";

/// A title without the profile name Edge and Chrome add to an app window
/// opened as a guest: "Forge - [Guest]" is "Forge" (the word follows the
/// browser's language).
fn page_title(title: &str) -> &str {
    let t = title.trim();
    t.strip_suffix(']')
        .and_then(|r| r.rsplit_once(" - ["))
        .map_or(t, |(page, _)| page.trim_end())
}

fn text_of(hwnd: HWND, class: bool) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: the buffer's length is passed; Windows writes at most that.
    let n = unsafe {
        if class {
            GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32)
        } else {
            GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32)
        }
    };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// "Forge", or "(3) Forge" while three things wait for you.
pub fn is_main_title(title: &str) -> bool {
    let t = page_title(title);
    if t == "Forge" {
        return true;
    }
    t.strip_prefix('(')
        .and_then(|r| r.split_once(") "))
        .is_some_and(|(n, rest)| {
            !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) && rest == "Forge"
        })
}

fn is_chrome_window(hwnd: HWND) -> bool {
    text_of(hwnd, true) == CHROME_CLASS
}

fn is_main(hwnd: HWND) -> bool {
    is_chrome_window(hwnd) && is_main_title(&text_of(hwnd, false))
}

fn is_mini(hwnd: HWND) -> bool {
    is_chrome_window(hwnd) && text_of(hwnd, false).starts_with("Forge mini")
}

/// Watch for windows being minimized (on the icon's thread, which runs
/// the message loop the hook needs).
pub fn hook_minimize() {
    // SAFETY: an out-of-context hook; the callback has the signature
    // Windows expects and runs on this thread's message loop.
    unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MINIMIZESTART,
            std::ptr::null_mut(),
            Some(on_minimize),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        );
    }
}

unsafe extern "system" fn on_minimize(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    // Only whole windows (OBJID_WINDOW), and only Forge's own.
    if id_object != 0 || hwnd.is_null() || !is_main(hwnd) {
        return;
    }
    let mode = STATE
        .locked()
        .as_ref()
        .map(|s| s.window.mode.clone())
        .unwrap_or_default();
    if mode != "tray" && mode != "mini" {
        return;
    }
    // SAFETY: `hwnd` is a live top-level window Windows just named.
    unsafe {
        MONITOR.store(
            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) as isize,
            Ordering::SeqCst,
        );
        ShowWindow(hwnd, SW_HIDE);
    }
    let mut hidden = HIDDEN.locked();
    hidden.retain(|h| *h != hwnd as isize);
    hidden.push(hwnd as isize);
    drop(hidden);
    if mode == "mini" {
        send(Command::OpenMini);
    }
}

fn all_windows(want: fn(HWND) -> bool) -> Vec<isize> {
    struct Found {
        want: fn(HWND) -> bool,
        out: Vec<isize>,
    }
    unsafe extern "system" fn each(hwnd: HWND, l: LPARAM) -> BOOL {
        // SAFETY: `l` is the `Found` below, alive for the whole call.
        let found = unsafe { &mut *(l as *mut Found) };
        if (found.want)(hwnd) {
            found.out.push(hwnd as isize);
        }
        1
    }
    let mut found = Found {
        want,
        out: Vec::new(),
    };
    // SAFETY: the callback only uses `found`, which outlives the call.
    unsafe {
        EnumWindows(Some(each), &mut found as *mut Found as LPARAM);
    }
    found.out
}

/// Bring the Forge window back: the one hidden to the tray, else one that
/// is open (or minimized to the taskbar). False when there is none.
pub fn restore_main() -> bool {
    let hidden: Vec<isize> = std::mem::take(&mut *HIDDEN.locked());
    let mut shown = false;
    // SAFETY: each handle is checked with IsWindow before use; showing and
    // bringing forward a window is allowed for the tray after a click.
    unsafe {
        for h in hidden.iter().rev() {
            let hwnd = *h as HWND;
            if IsWindow(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
                if !shown {
                    SetForegroundWindow(hwnd);
                }
                shown = true;
            }
        }
        if shown {
            return true;
        }
        let open = all_windows(|h| IsWindowVisible(h) != 0 && is_main(h));
        if let Some(h) = open.first() {
            let hwnd = *h as HWND;
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
            return true;
        }
    }
    false
}

/// Take over Forge windows an earlier tray icon hid and left behind (an
/// update ends it by force), so the icon brings them back. The tray only
/// hides minimized windows, so any other hidden one isn't Forge's doing.
pub fn adopt_hidden() {
    // SAFETY: both calls only read a live window's state.
    let left =
        all_windows(|h| unsafe { IsWindowVisible(h) == 0 && IsIconic(h) != 0 } && is_main(h));
    let mut hidden = HIDDEN.locked();
    for h in left {
        if !hidden.contains(&h) {
            hidden.push(h);
        }
    }
}

/// Put the windows hidden to the tray back on the taskbar, minimized (the
/// tray icon is closing).
pub fn show_hidden() {
    for h in std::mem::take(&mut *HIDDEN.locked()) {
        // SAFETY: the handle is checked with IsWindow before use.
        unsafe {
            if IsWindow(h as HWND) != 0 {
                ShowWindow(h as HWND, SW_SHOWMINNOACTIVE);
            }
        }
    }
}

/// Whether Forge's window is open: hidden to the tray, minimized to the
/// taskbar or on screen.
pub fn main_open() -> bool {
    let mut hidden = HIDDEN.locked();
    // SAFETY: IsWindow only checks a handle.
    hidden.retain(|h| unsafe { IsWindow(*h as HWND) } != 0);
    if !hidden.is_empty() {
        return true;
    }
    drop(hidden);
    // SAFETY: as above.
    !all_windows(|h| (unsafe { IsWindowVisible(h) != 0 }) && is_main(h)).is_empty()
}

/// Close the windows hidden to the tray (a new one opens on another page).
pub fn close_hidden() {
    for h in std::mem::take(&mut *HIDDEN.locked()) {
        // SAFETY: posting WM_CLOSE to a window is always allowed.
        unsafe {
            PostMessageW(h as HWND, WM_CLOSE, 0, 0);
        }
    }
}

/// The mini view's window, if it is open.
pub fn mini() -> Option<isize> {
    let h = MINI.load(Ordering::SeqCst);
    // SAFETY: IsWindow only checks a handle.
    if h != 0 && unsafe { IsWindow(h as HWND) } != 0 && is_mini(h as HWND) {
        return Some(h);
    }
    let found = all_windows(|h| {
        // SAFETY: as above.
        (unsafe { IsWindowVisible(h) != 0 }) && is_mini(h)
    })
    .first()
    .copied();
    MINI.store(found.unwrap_or(0), Ordering::SeqCst);
    found
}

/// The mini view's title now: what its buttons ask for.
pub fn mini_title() -> Option<String> {
    let h = MINI.load(Ordering::SeqCst);
    // SAFETY: IsWindow only checks a handle.
    if h == 0 || unsafe { IsWindow(h as HWND) } == 0 {
        MINI.store(0, Ordering::SeqCst);
        return None;
    }
    Some(text_of(h as HWND, false))
}

pub fn close_mini() {
    if let Some(h) = mini() {
        // SAFETY: posting WM_CLOSE to a window is always allowed.
        unsafe {
            PostMessageW(h as HWND, WM_CLOSE, 0, 0);
        }
    }
    MINI.store(0, Ordering::SeqCst);
}

/// Work in real screen pixels on this thread, so the mini view lands in
/// the corner on any display scaling.
pub fn per_monitor_dpi() {
    // SAFETY: changes only this thread's DPI awareness.
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Where the mini view goes: `(x, y, width, height)` in screen pixels,
/// in `corner` of `work` (the screen less the taskbar), with a small gap.
pub fn corner_spot(work: (i32, i32, i32, i32), corner: &str, w: i32, h: i32) -> (i32, i32) {
    let (left, top, right, bottom) = work;
    let gap = 12;
    let x = if corner.ends_with("left") {
        left + gap
    } else {
        right - w - gap
    };
    let y = if corner.starts_with("top") {
        top + gap
    } else {
        bottom - h - gap
    };
    (x.max(left), y.max(top))
}

/// Put the mini view in its corner, its size scaled for the screen, and
/// above other windows when asked.
pub fn place_mini(hwnd: isize, prefs: &Prefs) {
    let hwnd = hwnd as HWND;
    // SAFETY: plain calls on a live window and monitor handle; MONITORINFO
    // is plain data with its size filled in.
    unsafe {
        let mut monitor = MONITOR.load(Ordering::SeqCst) as _;
        if monitor as isize == 0 {
            monitor = MonitorFromPoint(
                windows_sys::Win32::Foundation::POINT { x: 0, y: 0 },
                MONITOR_DEFAULTTOPRIMARY,
            );
        }
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            monitor = MonitorFromPoint(
                windows_sys::Win32::Foundation::POINT { x: 0, y: 0 },
                MONITOR_DEFAULTTOPRIMARY,
            );
            GetMonitorInfoW(monitor, &mut info);
        }
        let RECT {
            left,
            top,
            right,
            bottom,
        } = info.rcWork;
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let w = prefs.width as i32 * dpi / 96;
        let h = prefs.height as i32 * dpi / 96;
        let (x, y) = corner_spot((left, top, right, bottom), &prefs.corner, w, h);
        let after = if prefs.on_top {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        SetWindowPos(hwnd, after, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

/// What a mini view title asks for: `Some(Some(page))` to open Forge on
/// a page, `Some(None)` to hide everything, `None` for nothing.
pub fn mini_ask(title: &str) -> Option<Option<String>> {
    let rest = page_title(title).strip_prefix("Forge mini · ")?;
    if rest == "hide" {
        return Some(None);
    }
    let page = rest.strip_prefix("open:")?;
    Some(Some(if page.is_empty() {
        "/".into()
    } else {
        page.into()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_titles() {
        assert!(is_main_title("Forge"));
        assert!(is_main_title("(3) Forge"));
        assert!(!is_main_title("Forge mini"));
        assert!(!is_main_title("Forge - Personal - Microsoft Edge"));
        assert!(!is_main_title("(x) Forge"));
        // As Edge shows them for a window opened as a guest.
        assert!(is_main_title("Forge - [Guest]"));
        assert!(is_main_title("(3) Forge - [Guest]"));
        assert!(is_main_title("Forge - [Gast]"));
        assert!(!is_main_title("Forge mini - [Guest]"));
        assert!(!is_main_title("Forge - [Guest] - Microsoft Edge"));
    }

    #[test]
    fn mini_asks() {
        assert_eq!(mini_ask("Forge mini"), None);
        assert_eq!(mini_ask("Forge mini · hide"), Some(None));
        assert_eq!(mini_ask("Forge mini · hide - [Guest]"), Some(None));
        assert_eq!(mini_ask("Forge mini - [Guest]"), None);
        assert_eq!(
            mini_ask("Forge mini · open:/tasks/12 - [Guest]"),
            Some(Some("/tasks/12".into()))
        );
        assert_eq!(mini_ask("Forge mini · open:"), Some(Some("/".into())));
        assert_eq!(
            mini_ask("Forge mini · open:/tasks/12"),
            Some(Some("/tasks/12".into()))
        );
    }

    #[test]
    fn corners() {
        let work = (0, 0, 1920, 1040);
        assert_eq!(corner_spot(work, "bottom-right", 340, 400), (1568, 628));
        assert_eq!(corner_spot(work, "top-left", 340, 400), (12, 12));
    }
}
