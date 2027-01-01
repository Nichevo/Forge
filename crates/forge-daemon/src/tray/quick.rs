//! "What's going on": the small native task manager. Ctrl+Alt+P, the tray
//! menu and `forge-desktop --quick` (Window Dock's menu) show it.
//!
//! It is made for the moment the PC is struggling, when a browser page
//! takes many seconds to open: the window is made once and kept hidden,
//! its thread runs at a high priority, some memory is held for it so
//! Windows doesn't move it to the disk, and it lists the programs by
//! itself. What the background service knows (graphics card use, what is
//! usual) is added when the service answers; nothing waits for it.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use forge_core::programs::{self, end, App, Proc};
use forge_core::{ForgeConfig, Locked};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::SetProcessWorkingSetSizeEx;
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetCurrentThread, OpenProcessToken, SetThreadPriority,
    THREAD_PRIORITY_HIGHEST,
};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, TrackMouseEvent, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, TME_LEAVE,
    TRACKMOUSEEVENT, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_NEXT, VK_PRIOR, VK_RETURN, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW,
    GetClientRect, GetCursorPos, GetMessageW, GetWindowThreadProcessId, IsWindowVisible,
    LoadCursorW, LoadIconW, PostMessageW, RegisterClassW, SetForegroundWindow, SetWindowPos,
    ShowWindow, TranslateMessage, HWND_TOPMOST, IDC_ARROW, MINMAXINFO, MSG, SWP_NOACTIVATE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, WM_APP, WM_CHAR, WM_CLOSE, WM_DPICHANGED, WM_ERASEBKGND,
    WM_GETMINMAXINFO, WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_SETTINGCHANGE, WM_SIZE, WNDCLASSW, WS_CAPTION, WS_EX_TOPMOST, WS_SYSMENU, WS_THICKFRAME,
};

use super::{send, wide, Command};
use crate::{desktop, Paths};

mod model;
mod paint;

use model::{Ask, Hit, Model, Service, Whole};

const CLASS: &str = "ForgeQuick";
/// Show the window (or, from the hotkey, hide it when it is in front).
const WM_SHOW: u32 = WM_APP + 1;
/// New numbers are in [`MODEL`].
const WM_NEW: u32 = WM_APP + 2;
/// Ctrl+Alt+P.
const HOTKEY: i32 = 1;
const HOTKEY_KEY: u32 = b'P' as u32;
/// The window's size on a screen at 100%.
const SIZE: (i32, i32) = (820, 620);
const LEAST: (i32, i32) = (640, 380);
/// Memory kept in RAM for this program while it waits, in bytes.
const HELD: usize = 24 * 1024 * 1024;

static WINDOW: AtomicIsize = AtomicIsize::new(0);
static MODEL: Mutex<Option<Model>> = Mutex::new(None);
static SHOWN: Mutex<bool> = Mutex::new(false);
static SHOW: Condvar = Condvar::new();
/// The readers hurry their next look: the window has just been opened.
static FRESH: AtomicBool = AtomicBool::new(false);

/// Make the window, hidden, with its own threads. Does nothing when
/// another Forge tray already has one.
pub fn start(paths: &Paths, cfg: &ForgeConfig) {
    let name = wide("Local\\ForgeQuickWindow");
    // SAFETY: the name is NUL-terminated; the handle is kept until the
    // process ends, unless another one has it.
    unsafe {
        let m = CreateMutexW(std::ptr::null(), 1, name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(m);
            return;
        }
    }
    *MODEL.locked() = Some(Model::default());
    let _ = std::thread::Builder::new()
        .name("quick window".into())
        .spawn(run);
    let _ = std::thread::Builder::new()
        .name("quick list".into())
        .spawn(list_programs);
    let _ = std::thread::Builder::new()
        .name("quick drives".into())
        .spawn(read_drives);
    let (data, base) = (paths.data_dir.clone(), desktop::base_url(cfg));
    let _ = std::thread::Builder::new()
        .name("quick extras".into())
        .spawn(move || ask_service(&data, &base));
}

/// Show the window of the Forge tray that is running. False when there is
/// none.
pub fn show_running() -> bool {
    let class = wide(CLASS);
    // SAFETY: the class name is NUL-terminated; posting to another
    // program's window is allowed, and it may come to the front because
    // this program, started by a click, lets it.
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), std::ptr::null());
        if hwnd.is_null() {
            return false;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        AllowSetForegroundWindow(pid);
        PostMessageW(hwnd, WM_SHOW, 0, 0) != 0
    }
}

/// Show it, from the tray's own menu.
pub(super) fn show() {
    post(WM_SHOW);
}

fn post(msg: u32) {
    let hwnd = WINDOW.load(Ordering::SeqCst) as HWND;
    if !hwnd.is_null() {
        // SAFETY: posting to this program's own window.
        unsafe { PostMessageW(hwnd, msg, 0, 0) };
    }
}

/// Keep this thread ahead of the programs that keep the PC busy.
fn hurry() {
    // SAFETY: changes only this thread's priority.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
}

/// Ask Windows to leave some of this program in RAM while it waits. It is
/// only a help: where Windows says no, the window still works.
fn hold_memory() {
    use windows_sys::Win32::Security::{
        AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    /// `QUOTA_LIMITS_HARDWS_MIN_ENABLE | QUOTA_LIMITS_HARDWS_MAX_DISABLE`.
    const KEEP_LEAST: u32 = 0x1 | 0x8;
    let name = wide("SeIncreaseWorkingSetPrivilege");
    // SAFETY: the structures live for the calls, and the token is closed.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        ) != 0
        {
            let mut p: TOKEN_PRIVILEGES = std::mem::zeroed();
            p.PrivilegeCount = 1;
            p.Privileges[0] = LUID_AND_ATTRIBUTES {
                Luid: std::mem::zeroed(),
                Attributes: SE_PRIVILEGE_ENABLED,
            };
            if LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut p.Privileges[0].Luid)
                != 0
            {
                AdjustTokenPrivileges(token, 0, &p, 0, std::ptr::null_mut(), std::ptr::null_mut());
            }
            CloseHandle(token);
        }
        SetProcessWorkingSetSizeEx(GetCurrentProcess(), HELD, 16 * HELD, KEEP_LEAST);
    }
}

fn run() {
    hurry();
    super::views::per_monitor_dpi();
    let class = wide(CLASS);
    let title = wide("What's going on");
    // SAFETY: the names outlive the calls, the window procedure has the
    // signature Windows expects, and the loop runs on the window's thread.
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(window_proc);
        wc.hInstance = instance;
        wc.lpszClassName = class.as_ptr();
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.hIcon = LoadIconW(instance, 1 as _);
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            class.as_ptr(),
            title.as_ptr(),
            WS_CAPTION | WS_SYSMENU | WS_THICKFRAME,
            0,
            0,
            SIZE.0,
            SIZE.1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            forge_core::log_err!("could not make the quick window (error {})", GetLastError());
            return;
        }
        WINDOW.store(hwnd as isize, Ordering::SeqCst);
        theme(hwnd);
        if RegisterHotKey(
            hwnd,
            HOTKEY,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            HOTKEY_KEY,
        ) == 0
        {
            forge_core::log_err!(
                "another program already uses Ctrl+Alt+P; the tray menu still opens What's going on"
            );
        }
        hold_memory();
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Whether Windows' apps are set to dark.
fn is_dark() -> bool {
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value = wide("AppsUseLightTheme");
    let (mut light, mut size) = (1_u32, 4_u32);
    // SAFETY: both names are NUL-terminated and the value is one DWORD.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut light).cast::<c_void>(),
            &mut size,
        );
    }
    light == 0
}

unsafe fn theme(hwnd: HWND) {
    let dark = is_dark();
    if let Some(m) = MODEL.locked().as_mut() {
        m.dark = dark;
    }
    let on = i32::from(dark);
    DwmSetWindowAttribute(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
        (&raw const on).cast::<c_void>(),
        4,
    );
}

/// Put it in the middle of the screen the pointer is on, in front.
unsafe fn bring_up(hwnd: HWND) {
    if IsWindowVisible(hwnd) == 0 {
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST), &mut mi);
        let work = mi.rcWork;
        // Moving it there first gives it that screen's scaling.
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            work.left,
            work.top,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOZORDER | windows_sys::Win32::UI::WindowsAndMessaging::SWP_NOSIZE,
        );
        let s = |v: i32| v * GetDpiForWindow(hwnd).max(96) as i32 / 96;
        let (w, h) = (
            s(SIZE.0).min(work.right - work.left),
            s(SIZE.1).min(work.bottom - work.top),
        );
        if let Some(m) = MODEL.locked().as_mut() {
            m.opened();
        }
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            work.left + (work.right - work.left - w) / 2,
            work.top + (work.bottom - work.top - h) / 2,
            w,
            h,
            SWP_SHOWWINDOW,
        );
    }
    SetForegroundWindow(hwnd);
    FRESH.store(true, Ordering::SeqCst);
    *SHOWN.locked() = true;
    SHOW.notify_all();
}

unsafe fn hide(hwnd: HWND) {
    *SHOWN.locked() = false;
    ShowWindow(hwnd, SW_HIDE);
}

/// Wait until the window is open, then for `pause` (less when it has just
/// been opened).
fn wait_open(pause: Duration) {
    let shown = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    if *shown {
        drop(SHOW.wait_timeout(shown, pause));
        return;
    }
    drop(SHOW.wait_while(shown, |s| !*s));
}

/// Lists the programs once a second while the window is open.
fn list_programs() {
    hurry();
    let mut lister = programs::Lister::default();
    loop {
        wait_open(Duration::from_secs(1));
        if FRESH.swap(false, Ordering::SeqCst) {
            // CPU and disk use need two looks: names and memory first,
            // the rest a moment later.
            let procs = lister.read();
            lister.pc();
            note(&mut lister, procs, true);
            std::thread::sleep(Duration::from_millis(350));
        }
        let procs = lister.read();
        note(&mut lister, procs, false);
    }
}

fn note(lister: &mut programs::Lister, procs: Vec<Proc>, first: bool) {
    let (cpu, ram, total) = lister.pc();
    let apps = programs::apps(&procs, &programs::windows());
    if let Some(m) = MODEL.locked().as_mut() {
        m.take(apps, procs, Whole { cpu, ram, total }, first);
    }
    post(WM_NEW);
}

/// Asks the background service what it knows every two seconds while the
/// window is open.
fn ask_service(data: &std::path::Path, base: &str) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    let http = reqwest::Client::new();
    loop {
        let token = crate::read_local_token(data).unwrap_or_default();
        let get = |path: &'static str| {
            let ask = http
                .get(format!("{base}{path}"))
                .bearer_auth(&token)
                .timeout(Duration::from_secs(3));
            async move {
                ask.send()
                    .await
                    .ok()?
                    .error_for_status()
                    .ok()?
                    .json::<serde_json::Value>()
                    .await
                    .ok()
            }
        };
        let (list, pc) = rt.block_on(async {
            tokio::join!(get("/api/pc/programs"), get("/api/resources?minutes=10"))
        });
        let service = list.map(|l| Service::read(&l, pc.as_ref()));
        if let Some(m) = MODEL.locked().as_mut() {
            m.service = service;
            m.again();
        }
        post(WM_NEW);
        wait_open(Duration::from_secs(2));
    }
}

/// Reads the drives every two seconds while the window is open. A drive
/// that is asleep or stuck can hold this up, so it has its own thread.
fn read_drives() {
    loop {
        wait_open(Duration::from_secs(2));
        let drives = forge_core::drives_now::all();
        if let Some(m) = MODEL.locked().as_mut() {
            m.drives = drives;
        }
        post(WM_NEW);
    }
}

/// End a program away from the window's thread, and say how it went.
fn end_it(ask: Ask, procs: Vec<Proc>) {
    std::thread::spawn(move || {
        hurry();
        let pick: Vec<Proc> = procs
            .iter()
            .filter(|p| programs::key_of(p) == ask.key)
            .cloned()
            .collect();
        let done = end::end(
            &ask.name,
            &pick,
            &procs,
            ask.tree,
            ask.force,
            &mut end::ThisPc,
        );
        if let Some(m) = MODEL.locked().as_mut() {
            m.ended(ask, done);
        }
        post(WM_NEW);
    });
}

/// Do what a click or key asks for.
unsafe fn act(hwnd: HWND, hit: Hit) {
    let mut ending = None;
    let mut close = false;
    {
        let mut guard = MODEL.locked();
        let Some(m) = guard.as_mut() else { return };
        match hit {
            Hit::Sort(c) => m.sort_by(c),
            Hit::Row(i) => m.pick(i),
            Hit::End(i) => {
                m.pick(i);
                m.ask_end();
            }
            Hit::Yes { tree } => ending = m.confirm(tree),
            Hit::Force => ending = m.confirm_force(),
            Hit::No => m.ask = None,
            Hit::Forge => close = true,
            Hit::Nothing => return,
        }
    }
    if let Some((ask, procs)) = ending {
        end_it(ask, procs);
    }
    if close {
        send(Command::Used("What's going on › Open Live use"));
        send(Command::Open("/system".into()));
        hide(hwnd);
    }
    InvalidateRect(hwnd, std::ptr::null(), 0);
}

unsafe fn key(hwnd: HWND, vk: u16) -> bool {
    let hit = {
        let mut guard = MODEL.locked();
        let Some(m) = guard.as_mut() else {
            return false;
        };
        match vk {
            VK_ESCAPE if m.back() => Hit::Nothing,
            VK_ESCAPE => {
                drop(guard);
                hide(hwnd);
                return true;
            }
            VK_UP => m.step(-1),
            VK_DOWN => m.step(1),
            VK_PRIOR => m.step(-10),
            VK_NEXT => m.step(10),
            VK_DELETE if m.ask.as_ref().is_some_and(|a| a.force) => Hit::Force,
            VK_DELETE => {
                m.ask_end();
                Hit::Nothing
            }
            // Enter says yes to ending, never to forcing: pressed twice by
            // accident it would lose work that isn't saved.
            VK_RETURN if m.ask.as_ref().is_some_and(|a| !a.force) => Hit::Yes { tree: false },
            _ => return false,
        }
    };
    act(hwnd, hit);
    InvalidateRect(hwnd, std::ptr::null(), 0);
    true
}

/// A message's x and y.
fn place(l: LPARAM) -> (i32, i32) {
    (
        i32::from((l & 0xffff) as u16 as i16),
        i32::from(((l >> 16) & 0xffff) as u16 as i16),
    )
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HOTKEY if wparam as i32 == HOTKEY => {
            let front = windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() == hwnd;
            if IsWindowVisible(hwnd) != 0 && front {
                hide(hwnd);
            } else {
                bring_up(hwnd);
                send(Command::Used("Ctrl+Alt+P › What's going on"));
            }
        }
        WM_SHOW => bring_up(hwnd),
        WM_NEW => {
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
        WM_PAINT => paint::paint(hwnd),
        // Painting covers it all; erasing first would flicker.
        WM_ERASEBKGND => return 1,
        WM_SIZE => {
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
        WM_SETTINGCHANGE => {
            theme(hwnd);
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
        WM_DPICHANGED => {
            let r = &*(lparam as *const RECT);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
        WM_GETMINMAXINFO => {
            let s = |v: i32| v * GetDpiForWindow(hwnd).max(96) as i32 / 96;
            let m = &mut *(lparam as *mut MINMAXINFO);
            m.ptMinTrackSize = POINT {
                x: s(LEAST.0),
                y: s(LEAST.1),
            };
        }
        WM_LBUTTONDOWN => {
            let at = place(lparam);
            let hit = MODEL
                .locked()
                .as_ref()
                .map_or(Hit::Nothing, |m| m.hit(at.0, at.1));
            act(hwnd, hit);
        }
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut t);
            let moved = MODEL
                .locked()
                .as_mut()
                .is_some_and(|m| m.point_at(Some(place(lparam))));
            if moved {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
        }
        WM_MOUSELEAVE => {
            if let Some(m) = MODEL.locked().as_mut() {
                m.point_at(None);
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
        WM_MOUSEWHEEL => {
            let turns = i32::from(((wparam >> 16) & 0xffff) as u16 as i16);
            if let Some(m) = MODEL.locked().as_mut() {
                m.scroll(-turns * 3 / 120);
            }
            InvalidateRect(hwnd, std::ptr::null(), 0);
        }
        WM_KEYDOWN if key(hwnd, wparam as u16) => {}
        WM_CHAR => {
            let typed = MODEL
                .locked()
                .as_mut()
                .is_some_and(|m| m.typed(char::from_u32(wparam as u32).unwrap_or('\0')));
            if typed {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
        }
        // Closing only hides it, so the next time is instant.
        WM_CLOSE => hide(hwnd),
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    0
}

/// The window's size in pixels and its scaling (96 is 100%).
unsafe fn size_of(hwnd: HWND) -> (i32, i32, i32) {
    let mut r: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut r);
    (r.right, r.bottom, GetDpiForWindow(hwnd).max(96) as i32)
}
