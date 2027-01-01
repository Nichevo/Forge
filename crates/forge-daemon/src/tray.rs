//! The Forge icon in the Windows taskbar tray.
//!
//! It shows whether tasks are running, pops up a Windows notification when
//! a task finishes, fails or needs you (clicking it opens that task), and
//! has a menu to open the window or hold new tasks. Ctrl+Alt+F anywhere
//! opens a small box to jot down a new task (quick capture); Ctrl+Alt+S
//! snips part of the screen and opens that box with the picture (snip and
//! ask); Ctrl+Alt+P shows the quick window (`quick.rs`). It asks the background
//! service for news every few seconds; only one copy runs at a time.

use forge_core::Locked;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use anyhow::{bail, Result};
use forge_core::ForgeConfig;
use serde_json::Value;
use tokio::sync::mpsc;
use windows_sys::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
    OpenClipboard, RegisterClipboardFormatW,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};
use windows_sys::Win32::UI::Shell::{
    SHQueryUserNotificationState, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP,
    NIIF_ERROR, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    QUNS_ACCEPTS_NOTIFICATIONS, QUNS_APP, QUNS_BUSY, QUNS_NOT_PRESENT, QUNS_PRESENTATION_MODE,
    QUNS_QUIET_TIME, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    FindWindowW, GetCursorPos, GetMessageW, LoadIconW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu, TranslateMessage,
    IDI_APPLICATION, MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_HOTKEY, WM_LBUTTONDBLCLK,
    WM_LBUTTONUP, WM_RBUTTONUP, WM_USER, WNDCLASSW, WS_OVERLAPPED,
};

use crate::{desktop, Paths};

pub mod quick;
mod views;

/// The icon's messages to its window.
const WM_TRAY: u32 = WM_APP + 1;
/// The poller has news for the icon.
const WM_NEWS: u32 = WM_APP + 2;
/// A notification was clicked.
const NIN_BALLOONUSERCLICK: u32 = WM_USER + 5;

/// The quick capture hotkey's id, and its key: Ctrl+Alt+F.
const HOTKEY_CAPTURE: i32 = 1;
const HOTKEY_KEY: u32 = b'F' as u32;
/// Snip and ask: Ctrl+Alt+S.
const HOTKEY_SNIP: i32 = 2;
const HOTKEY_SNIP_KEY: u32 = b'S' as u32;
/// The clipboard's plain bitmap format.
const CF_DIB: u32 = 8;

const MENU_OPEN: usize = 1;
const MENU_HOLD: usize = 2;
const MENU_QUIT: usize = 3;
const MENU_STOP_BENCH: usize = 4;
const MENU_SKIP_BENCH: usize = 5;
const MENU_SNIP: usize = 6;
const MENU_MINI: usize = 7;
const MENU_CARRY_ON: usize = 8;
const MENU_CONTROLS: usize = 9;
const MENU_QUICK: usize = 10;
/// Pause everything for 30 minutes, 1 hour, 2 hours or until you say:
/// these four in a row.
const MENU_PAUSE_ALL: usize = 20;
const PAUSE_ALL_FOR: [(u32, &str); 4] = [
    (30, "For 30 minutes"),
    (60, "For 1 hour"),
    (120, "For 2 hours"),
    (0, "Until I say"),
];

/// What the icon asks the poller to do.
enum Command {
    Open(String),
    Hold(bool),
    /// Pause everything for these minutes (0: until you say).
    PauseAll(u32),
    /// End the pause of everything.
    CarryOn,
    /// Stop the running bench round (its batch).
    StopBench(String),
    /// No bench round or model trial tonight.
    SkipBench,
    /// Snip part of the screen and ask about it.
    Snip,
    /// The picture snipped, as an image file's bytes.
    Snipped(Vec<u8>),
    /// Show the mini view in its corner.
    OpenMini,
    CloseMini,
    /// Count a menu item picked, for Settings › Forge health › What you use.
    Used(&'static str),
    Quit,
}

#[derive(Default)]
struct State {
    /// The service answered the last time it was asked.
    reachable: bool,
    running: usize,
    /// Tasks, approvals and epic plans waiting for you: the icon gets an
    /// orange dot while there are any.
    needs_you: usize,
    on_hold: bool,
    /// Everything is paused: why, in words ("you paused everything until …").
    pause_all: Option<String>,
    stepping_aside: Option<String>,
    /// The bench round running now, if any.
    bench: Option<String>,
    /// Notifications not shown yet: (title, body, kind, link).
    news: VecDeque<(String, String, String, String)>,
    /// Where the last notification leads.
    last_link: String,
    /// What minimizing the window does.
    window: views::Prefs,
    /// How the last notification went, for the service: (shown, what
    /// Windows is doing, title, error).
    delivered: Option<(bool, String, String, String)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static COMMANDS: OnceLock<mpsc::UnboundedSender<Command>> = OnceLock::new();
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED: AtomicIsize = AtomicIsize::new(0);
/// Snips started: a new one ends the wait for the one before.
static SNIPS: AtomicIsize = AtomicIsize::new(0);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Copy `s` into a fixed-size UTF-16 field, cut short to fit.
fn fill(field: &mut [u16], s: &str) {
    let max = field.len() - 1;
    let mut n = 0;
    for (i, c) in s.encode_utf16().take(max).enumerate() {
        field[i] = c;
        n = i + 1;
    }
    field[n] = 0;
}

fn send(cmd: Command) {
    if let Some(tx) = COMMANDS.get() {
        let _ = tx.send(cmd);
    }
}

/// Close the tray icon if it is running (before Forge is removed).
pub fn close_running() {
    let class = wide("ForgeTrayWindow");
    // SAFETY: the class name is NUL-terminated; WM_CLOSE to a window we
    // made ends its message loop.
    unsafe {
        let hwnd = FindWindowW(class.as_ptr(), std::ptr::null());
        if hwnd.is_null() {
            return;
        }
        PostMessageW(hwnd, WM_CLOSE, 0, 0);
        // Give it a moment to go, so its program file can be replaced.
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(100));
            if FindWindowW(class.as_ptr(), std::ptr::null()).is_null() {
                break;
            }
        }
    }
}

/// Run the tray icon until it is closed from its menu.
pub fn run(paths: Paths, cfg: ForgeConfig) -> Result<()> {
    // One icon is enough: a second copy quits.
    let name = wide("Local\\ForgeTrayIcon");
    // SAFETY: the name is NUL-terminated; the handle lives until the process ends.
    let _mutex = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
    // SAFETY: reads the calling thread's last error.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Ok(());
    }
    *STATE.locked() = Some(State::default());
    let (tx, rx) = mpsc::unbounded_channel();
    let _ = COMMANDS.set(tx);

    let hwnd = create_window()?;
    WINDOW.store(hwnd as isize, Ordering::SeqCst);
    add_icon(hwnd, NIM_ADD);
    views::hook_minimize();
    views::adopt_hidden();
    // Another program may own Ctrl+Alt+F already; the window's own
    // shortcut (the N key) still works then.
    // SAFETY: the window belongs to this thread.
    unsafe {
        RegisterHotKey(
            hwnd,
            HOTKEY_CAPTURE,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            HOTKEY_KEY,
        );
        RegisterHotKey(
            hwnd,
            HOTKEY_SNIP,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            HOTKEY_SNIP_KEY,
        );
    }

    let poller = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime for the tray icon");
        rt.block_on(poll(paths, cfg, rx));
    });

    // SAFETY: a standard message loop on the thread that made the window.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // Nothing could bring a window hidden to the tray back once this
    // program has gone.
    views::show_hidden();
    send(Command::Quit);
    let _ = poller.join();
    Ok(())
}

fn create_window() -> Result<HWND> {
    let class = wide("ForgeTrayWindow");
    // SAFETY: the class and window names outlive the calls; the window
    // procedure has the signature Windows expects.
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(window_proc);
        wc.hInstance = instance;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let title = wide("Forge");
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            bail!("could not make the tray icon's window");
        }
        // Explorer sends this when the taskbar comes back after a restart.
        let created = wide("TaskbarCreated");
        TASKBAR_CREATED.store(
            RegisterWindowMessageW(created.as_ptr()) as isize,
            Ordering::SeqCst,
        );
        Ok(hwnd)
    }
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    // SAFETY: NOTIFYICONDATAW is plain data; all zeroes is a valid value.
    let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    d.hWnd = hwnd;
    d.uID = 1;
    d
}

fn tooltip() -> String {
    let state = STATE.locked();
    let Some(s) = state.as_ref() else {
        return "Forge".into();
    };
    if !s.reachable {
        return "Forge: the background service is not running".into();
    }
    let mut parts = vec![match s.running {
        0 => "nothing running".to_string(),
        1 => "1 task running".to_string(),
        n => format!("{n} tasks running"),
    }];
    match s.needs_you {
        0 => {}
        1 => parts.push("1 thing waits for you".into()),
        n => parts.push(format!("{n} things wait for you")),
    }
    if let Some(why) = &s.pause_all {
        parts.push(why.clone());
    } else if s.on_hold {
        parts.push("new tasks on hold".into());
    }
    if let Some(why) = s.stepping_aside.as_ref().filter(|_| s.pause_all.is_none()) {
        parts.push(format!("stepping aside for {why}"));
    }
    format!("Forge: {}", parts.join(", "))
}

fn add_icon(hwnd: HWND, how: u32) {
    let mut d = icon_data(hwnd);
    d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    d.uCallbackMessage = WM_TRAY;
    // SAFETY: icon 1 is Forge's icon in this program's resources; Windows'
    // own application icon stands in if it is missing.
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        // Icon 2 has an orange dot: something waits for you.
        let dot = STATE.locked().as_ref().is_some_and(|s| s.needs_you > 0);
        d.hIcon = if dot {
            LoadIconW(instance, 2 as _)
        } else {
            std::ptr::null_mut()
        };
        if d.hIcon.is_null() {
            d.hIcon = LoadIconW(instance, 1 as _);
        }
        if d.hIcon.is_null() {
            d.hIcon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
        }
    }
    fill(&mut d.szTip, &tooltip());
    // SAFETY: `d` is a filled-in NOTIFYICONDATAW for this window.
    unsafe {
        Shell_NotifyIconW(how, &d);
    }
}

fn show_news(hwnd: HWND) {
    let news: Vec<_> = {
        let mut state = STATE.locked();
        let Some(s) = state.as_mut() else { return };
        let news: Vec<_> = s.news.drain(..).collect();
        if let Some(last) = news.last() {
            s.last_link = last.3.clone();
        }
        news
    };
    // Update the tooltip either way.
    add_icon(hwnd, NIM_MODIFY);
    let Some((title, body, kind, _)) = news.last().cloned() else {
        return;
    };
    let (title, body) = if news.len() > 1 {
        (
            format!("Forge: {} updates", news.len()),
            news.iter()
                .map(|n| n.0.clone())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    } else {
        (title, body)
    };
    let windows = windows_state();
    let mut d = icon_data(hwnd);
    d.uFlags = NIF_INFO;
    fill(&mut d.szInfoTitle, &title);
    fill(&mut d.szInfo, if body.is_empty() { " " } else { &body });
    d.dwInfoFlags = match kind.as_str() {
        "failed" => NIIF_ERROR,
        "question" | "waiting" => NIIF_WARNING,
        _ => NIIF_INFO,
    };
    // SAFETY: `d` is a filled-in NOTIFYICONDATAW for this window.
    let mut shown = unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) } != 0;
    let mut error = String::new();
    if !shown {
        // The icon may have gone (Explorer restarted, or it was added
        // before the taskbar was ready): add it again and retry once.
        add_icon(hwnd, NIM_ADD);
        // SAFETY: as above.
        shown = unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) } != 0;
        if !shown {
            // SAFETY: reads the calling thread's last error.
            error = format!("Shell_NotifyIcon failed (error {})", unsafe {
                GetLastError()
            });
        }
    }
    if let Some(s) = STATE.locked().as_mut() {
        s.delivered = Some((shown, windows.to_string(), title.clone(), error));
    }
}

/// What Windows says it is doing about notifications right now.
fn windows_state() -> &'static str {
    let mut state = 0;
    // SAFETY: writes one integer.
    if unsafe { SHQueryUserNotificationState(&mut state) } != 0 {
        return "";
    }
    match state {
        QUNS_ACCEPTS_NOTIFICATIONS => "accepts",
        QUNS_BUSY => "busy",
        QUNS_RUNNING_D3D_FULL_SCREEN => "full-screen",
        QUNS_PRESENTATION_MODE => "presentation",
        QUNS_QUIET_TIME => "quiet",
        QUNS_APP => "app",
        QUNS_NOT_PRESENT => "away",
        _ => "",
    }
}

fn show_menu(hwnd: HWND) {
    let on_hold = STATE.locked().as_ref().is_some_and(|s| s.on_hold);
    let paused = STATE.locked().as_ref().and_then(|s| s.pause_all.clone());
    let bench = STATE.locked().as_ref().and_then(|s| s.bench.clone());
    // SAFETY: the menu and its strings live until TrackPopupMenu returns,
    // and the menu is destroyed after.
    let chosen = unsafe {
        let menu = CreatePopupMenu();
        let open = wide("Open Forge");
        let mini_open = views::mini().is_some();
        let mini = wide(if mini_open {
            "Close the mini view"
        } else {
            "Show the mini view"
        });
        let snip = wide("Snip and ask\tCtrl+Alt+S");
        let controls = wide("PC controls");
        let hold = wide("Hold new tasks");
        let carry_on = wide(&format!(
            "Carry on now ({})",
            paused
                .as_deref()
                .unwrap_or_default()
                .trim_start_matches("you ")
        ));
        let pause_all = wide("Pause everything");
        let pause_for: Vec<Vec<u16>> = PAUSE_ALL_FOR.iter().map(|(_, t)| wide(t)).collect();
        let quit = wide("Close this icon");
        let stop_bench = wide("Stop the bench round");
        let skip_bench = wide("Skip tonight's bench");
        AppendMenuW(menu, MF_STRING, MENU_OPEN, open.as_ptr());
        let quick = wide("What's going on\tCtrl+Alt+P");
        AppendMenuW(menu, MF_STRING, MENU_QUICK, quick.as_ptr());
        AppendMenuW(menu, MF_STRING, MENU_MINI, mini.as_ptr());
        AppendMenuW(menu, MF_STRING, MENU_SNIP, snip.as_ptr());
        AppendMenuW(menu, MF_STRING, MENU_CONTROLS, controls.as_ptr());
        if paused.is_some() {
            AppendMenuW(menu, MF_STRING, MENU_CARRY_ON, carry_on.as_ptr());
        } else {
            let sub = CreatePopupMenu();
            for (i, t) in pause_for.iter().enumerate() {
                AppendMenuW(sub, MF_STRING, MENU_PAUSE_ALL + i, t.as_ptr());
            }
            // The submenu is destroyed with the menu.
            AppendMenuW(menu, MF_STRING | MF_POPUP, sub as usize, pause_all.as_ptr());
        }
        AppendMenuW(
            menu,
            MF_STRING
                | if on_hold && paused.is_none() {
                    MF_CHECKED
                } else {
                    0
                },
            MENU_HOLD,
            hold.as_ptr(),
        );
        if bench.is_some() {
            AppendMenuW(menu, MF_STRING, MENU_STOP_BENCH, stop_bench.as_ptr());
        }
        AppendMenuW(menu, MF_STRING, MENU_SKIP_BENCH, skip_bench.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, MENU_QUIT, quit.as_ptr());
        let mut pt = POINT { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        // Without this the menu stays open when you click elsewhere.
        SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        DestroyMenu(menu);
        (chosen as usize, mini_open)
    };
    let (chosen, mini_open) = chosen;
    if let Some(name) = menu_use_name(chosen) {
        send(Command::Used(name));
    }
    match chosen {
        MENU_QUICK => quick::show(),
        MENU_CONTROLS => send(Command::Open("/controls".into())),
        MENU_OPEN => send(Command::Open("/".into())),
        MENU_SNIP => send(Command::Snip),
        MENU_MINI if mini_open => send(Command::CloseMini),
        MENU_MINI => send(Command::OpenMini),
        MENU_HOLD => send(Command::Hold(!on_hold)),
        MENU_CARRY_ON => send(Command::CarryOn),
        n if (MENU_PAUSE_ALL..MENU_PAUSE_ALL + PAUSE_ALL_FOR.len()).contains(&n) => {
            send(Command::PauseAll(PAUSE_ALL_FOR[n - MENU_PAUSE_ALL].0))
        }
        MENU_STOP_BENCH => {
            if let Some(b) = bench {
                send(Command::StopBench(b));
            }
        }
        MENU_SKIP_BENCH => send(Command::SkipBench),
        MENU_QUIT => {
            remove_icon(hwnd);
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
        }
        _ => {}
    }
}

/// The name a menu item is counted by in What you use.
fn menu_use_name(chosen: usize) -> Option<&'static str> {
    Some(match chosen {
        MENU_OPEN => "Tray › Open Forge",
        MENU_MINI => "Tray › Mini view",
        MENU_SNIP => "Tray › Snip and ask",
        MENU_QUICK => "Tray › What's going on",
        MENU_CONTROLS => "Tray › PC controls",
        MENU_HOLD => "Tray › Hold new tasks",
        MENU_CARRY_ON => "Tray › Carry on now",
        n if (MENU_PAUSE_ALL..MENU_PAUSE_ALL + PAUSE_ALL_FOR.len()).contains(&n) => {
            "Tray › Pause everything"
        }
        MENU_STOP_BENCH => "Tray › Stop the bench round",
        MENU_SKIP_BENCH => "Tray › Skip tonight's bench",
        _ => return None,
    })
}

fn remove_icon(hwnd: HWND) {
    let d = icon_data(hwnd);
    // SAFETY: `d` names this window's icon.
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &d);
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY => {
            match lparam as u32 {
                WM_LBUTTONUP | WM_LBUTTONDBLCLK => send(Command::Open("/".into())),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                NIN_BALLOONUSERCLICK => {
                    let link = STATE
                        .locked()
                        .as_ref()
                        .map(|s| s.last_link.clone())
                        .unwrap_or_default();
                    send(Command::Open(link.trim_start_matches('#').to_string()));
                }
                _ => {}
            }
            0
        }
        WM_NEWS => {
            show_news(hwnd);
            0
        }
        WM_HOTKEY if wparam as i32 == HOTKEY_CAPTURE => {
            send(Command::Open("/capture".into()));
            0
        }
        WM_HOTKEY if wparam as i32 == HOTKEY_SNIP => {
            send(Command::Snip);
            0
        }
        WM_DESTROY => {
            remove_icon(hwnd);
            PostQuitMessage(0);
            0
        }
        m if m as isize == TASKBAR_CREATED.load(Ordering::SeqCst) => {
            add_icon(hwnd, NIM_ADD);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Tell the icon's window there is news.
fn wake_icon() {
    let hwnd = WINDOW.load(Ordering::SeqCst) as HWND;
    if !hwnd.is_null() {
        // SAFETY: posting a message to our own window is always allowed.
        unsafe {
            PostMessageW(hwnd, WM_NEWS, 0, 0);
        }
    }
}

/// Ask the service for news every few seconds, and carry out the menu's
/// commands.
async fn poll(paths: Paths, cfg: ForgeConfig, mut rx: mpsc::UnboundedReceiver<Command>) {
    let base = desktop::base_url(&cfg);
    let http = reqwest::Client::new();
    let mut after: Option<u64> = None;
    let mut tick = tokio::time::interval(Duration::from_secs(4));
    // The mini view's buttons, read from its title while it is open.
    let mut watch = tokio::time::interval(Duration::from_millis(400));
    watch.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    views::per_monitor_dpi();
    // Whether Forge's window was open at the last look, and until when to
    // let a window that is opening or changing pages settle first.
    let mut had_main = false;
    let mut settle = std::time::Instant::now();
    let mut looks = 0u32;
    loop {
        tokio::select! {
            _ = tick.tick() => {
                let token = crate::read_local_token(&paths.data_dir).unwrap_or_default();
                let url = match after {
                    Some(a) => format!("{base}/api/notices?tray=true&after={a}"),
                    None => format!("{base}/api/notices?tray=true"),
                };
                let got: Option<Value> = async {
                    http.get(&url)
                        .bearer_auth(&token)
                        .timeout(Duration::from_secs(5))
                        .send()
                        .await
                        .ok()?
                        .error_for_status()
                        .ok()?
                        .json()
                        .await
                        .ok()
                }
                .await;
                {
                    let mut state = STATE.locked();
                    let Some(s) = state.as_mut() else { break };
                    match &got {
                        Some(v) => {
                            s.reachable = true;
                            s.running = v["running"].as_u64().unwrap_or(0) as usize;
                            s.needs_you = v["needs_you"].as_u64().unwrap_or(0) as usize;
                            s.on_hold = v["on_hold"].as_bool().unwrap_or(false);
                            s.stepping_aside = v["stepping_aside"].as_str().map(String::from);
                            s.pause_all = v["pause_all"]["why"].as_str().map(String::from);
                            s.bench = v["bench_batch"].as_str().map(String::from);
                            for n in v["notices"].as_array().into_iter().flatten() {
                                let text = |k: &str| n[k].as_str().unwrap_or_default().to_string();
                                s.news.push_back((text("title"), text("body"), text("kind"), text("link")));
                            }
                            after = v["latest"].as_u64().or(after);
                            if let Some(p) = views::Prefs::from_json(&v["window"]) {
                                // A change of size, corner or on-top moves an
                                // open mini view to match.
                                if p != s.window {
                                    if let Some(h) = views::mini() {
                                        views::place_mini(h, &p);
                                    }
                                }
                                s.window = p;
                            }
                            match v["tray_ask"].as_str() {
                                Some("open_mini") => send(Command::OpenMini),
                                Some("close_mini") => send(Command::CloseMini),
                                _ => {}
                            }
                        }
                        None => s.reachable = false,
                    }
                }
                wake_icon();
                // Tell the service how the last notification went.
                let delivered = STATE
                    .locked()
                    .as_mut()
                    .and_then(|s| s.delivered.take());
                if let Some((shown, windows, title, error)) = delivered {
                    let token = crate::read_local_token(&paths.data_dir).unwrap_or_default();
                    let _ = http
                        .post(format!("{base}/api/tray/report"))
                        .bearer_auth(&token)
                        .json(&serde_json::json!({
                            "shown": shown, "windows": windows, "title": title, "error": error,
                        }))
                        .timeout(Duration::from_secs(5))
                        .send()
                        .await;
                }
            }
            _ = watch.tick() => {
                let ask = views::mini_title().and_then(|t| views::mini_ask(&t));
                // Once a second: the window closed while the mini view is
                // your choice brings the mini view back.
                looks += 1;
                if looks.is_multiple_of(3) && std::time::Instant::now() >= settle {
                    let open = views::main_open();
                    let mini_mode = STATE.locked().as_ref().is_some_and(|s| s.window.mode == "mini");
                    if had_main && !open && mini_mode && views::mini().is_none() {
                        open_mini(&paths, &cfg).await;
                    }
                    had_main = open;
                }
                match ask {
                    Some(Some(page)) => {
                        views::close_mini();
                        settle = std::time::Instant::now() + Duration::from_secs(15);
                        open_page(&paths, &cfg, &page).await;
                        had_main = true;
                    }
                    // Hide it all: the window stays in the tray.
                    Some(None) => views::close_mini(),
                    None => {}
                }
            }
            cmd = rx.recv() => match cmd {
                None | Some(Command::Quit) => break,
                Some(Command::Open(page)) => {
                    settle = std::time::Instant::now() + Duration::from_secs(15);
                    open_page(&paths, &cfg, &page).await;
                    had_main = true;
                }
                Some(Command::OpenMini) => open_mini(&paths, &cfg).await,
                Some(Command::CloseMini) => views::close_mini(),
                Some(Command::StopBench(batch)) => {
                    let token = crate::read_local_token(&paths.data_dir).unwrap_or_default();
                    let _ = http
                        .post(format!("{base}/api/bench/stop"))
                        .bearer_auth(token)
                        .json(&serde_json::json!({"batch": batch}))
                        .timeout(Duration::from_secs(5))
                        .send()
                        .await;
                    tick.reset_immediately();
                }
                Some(Command::Snip) => {
                    // Windows' own snipping dims the screen for a drag and
                    // puts the picture on the clipboard; wait for it there,
                    // on a thread of its own so the menu keeps working.
                    let turn = SNIPS.fetch_add(1, Ordering::SeqCst) + 1;
                    std::thread::spawn(move || {
                        if let Some(bytes) = snip_and_wait(turn) {
                            send(Command::Snipped(bytes));
                        }
                    });
                }
                Some(Command::Snipped(bytes)) => {
                    let token = crate::read_local_token(&paths.data_dir).unwrap_or_default();
                    let sent: Option<Value> = async {
                        http.post(format!("{base}/api/snips"))
                            .bearer_auth(&token)
                            .body(bytes)
                            .timeout(Duration::from_secs(20))
                            .send()
                            .await
                            .ok()?
                            .error_for_status()
                            .ok()?
                            .json()
                            .await
                            .ok()
                    }
                    .await;
                    let page = match sent.as_ref().and_then(|v| v["name"].as_str()) {
                        Some(name) => format!("/capture/{name}"),
                        None => "/capture".into(),
                    };
                    if let Err(e) = desktop::open_window_at(&paths, &cfg, &page).await {
                        eprintln!("opening the window: {e:#}");
                    }
                }
                Some(Command::SkipBench) => {
                    let token = crate::read_local_token(&paths.data_dir).unwrap_or_default();
                    let _ = http
                        .post(format!("{base}/api/bench/skip"))
                        .bearer_auth(token)
                        .json(&serde_json::json!({"on": true}))
                        .timeout(Duration::from_secs(5))
                        .send()
                        .await;
                }
                Some(Command::PauseAll(minutes)) => {
                    let token = crate::read_local_token(&paths.data_dir).unwrap_or_default();
                    let _ = http
                        .post(format!("{base}/api/pause-all/start"))
                        .bearer_auth(token)
                        .json(&serde_json::json!({"minutes": minutes}))
                        .timeout(Duration::from_secs(5))
                        .send()
                        .await;
                    tick.reset_immediately();
                }
                Some(Command::CarryOn) => {
                    let token = crate::read_local_token(&paths.data_dir).unwrap_or_default();
                    let _ = http
                        .post(format!("{base}/api/pause-all/end"))
                        .bearer_auth(token)
                        .json(&serde_json::json!({}))
                        .timeout(Duration::from_secs(5))
                        .send()
                        .await;
                    tick.reset_immediately();
                }
                Some(Command::Used(name)) => {
                    let token = crate::read_local_token(&paths.data_dir).unwrap_or_default();
                    let _ = http
                        .post(format!("{base}/api/use"))
                        .bearer_auth(token)
                        .json(&serde_json::json!({"uses": [{"kind": "pressed", "name": name, "source": "tray"}]}))
                        .timeout(Duration::from_secs(5))
                        .send()
                        .await;
                }
                Some(Command::Hold(on)) => {
                    let token = crate::read_local_token(&paths.data_dir).unwrap_or_default();
                    let _ = http
                        .post(format!("{base}/api/hold"))
                        .bearer_auth(token)
                        .json(&serde_json::json!({"on_hold": on}))
                        .timeout(Duration::from_secs(5))
                        .send()
                        .await;
                    tick.reset_immediately();
                }
            }
        }
    }
}

/// Open the window on a page: Forge's own window comes back from the tray
/// (or to the front) for its first page; another page opens a fresh one.
/// The mini view goes either way, as the window is back.
async fn open_page(paths: &Paths, cfg: &ForgeConfig, page: &str) {
    let page = if page.is_empty() { "/" } else { page };
    views::close_mini();
    if page == "/" {
        if views::restore_main() {
            return;
        }
    } else {
        views::close_hidden();
    }
    if let Err(e) = desktop::open_window_at(paths, cfg, page).await {
        eprintln!("opening the window: {e:#}");
    }
}

/// Show the mini view in its corner: move it there if it is open, else
/// open it and wait for it to show (up to 15 seconds).
async fn open_mini(paths: &Paths, cfg: &ForgeConfig) {
    let prefs = STATE
        .locked()
        .as_ref()
        .map(|s| s.window.clone())
        .unwrap_or_default();
    if let Some(h) = views::mini() {
        views::place_mini(h, &prefs);
        return;
    }
    if let Err(e) = desktop::open_mini(paths, cfg, (prefs.width, prefs.height)).await {
        eprintln!("opening the mini view: {e:#}");
        return;
    }
    for _ in 0..60 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Some(h) = views::mini() {
            views::place_mini(h, &prefs);
            return;
        }
    }
}

/// Start Windows' snipping (a drag over the dimmed screen) and wait up to
/// 90 seconds for a new picture on the clipboard. Esc in the snip, or no
/// picture in time, gives nothing; nor does it once a later snip than
/// `turn` has started.
fn snip_and_wait(turn: isize) -> Option<Vec<u8>> {
    // SAFETY: reads a counter Windows keeps for the clipboard.
    let before = unsafe { GetClipboardSequenceNumber() };
    // explorer.exe hands the address to the snipping overlay; it is a
    // window program, so no console window shows.
    use forge_core::quiet::NoWindow;
    if std::process::Command::new("explorer.exe")
        .arg("ms-screenclip:")
        .no_window()
        .spawn()
        .is_err()
    {
        return None;
    }
    let until = std::time::Instant::now() + Duration::from_secs(90);
    while std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(300));
        if SNIPS.load(Ordering::SeqCst) != turn {
            return None;
        }
        // SAFETY: as above.
        if unsafe { GetClipboardSequenceNumber() } == before {
            continue;
        }
        if let Some(p) = clipboard_picture() {
            return Some(p);
        }
    }
    None
}

/// The picture on the clipboard: its PNG when there is one, else its
/// bitmap as a BMP file.
fn clipboard_picture() -> Option<Vec<u8>> {
    let png_name = wide("PNG");
    // SAFETY: the clipboard is opened and closed on this thread; the data
    // handles stay valid while it is open and are only read.
    unsafe {
        let png = RegisterClipboardFormatW(png_name.as_ptr());
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let mut out = None;
        if png != 0 && IsClipboardFormatAvailable(png) != 0 {
            out = global_bytes(GetClipboardData(png));
        }
        if out.is_none() && IsClipboardFormatAvailable(CF_DIB) != 0 {
            out = global_bytes(GetClipboardData(CF_DIB))
                .and_then(|d| crate::snips_api::bmp_from_dib(&d));
        }
        CloseClipboard();
        out
    }
}

/// A copy of the bytes behind a clipboard handle.
///
/// # Safety
/// `h` must be a handle from `GetClipboardData` while the clipboard is open.
unsafe fn global_bytes(h: windows_sys::Win32::Foundation::HANDLE) -> Option<Vec<u8>> {
    if h.is_null() {
        return None;
    }
    // SAFETY: as the caller promises; unlocked before returning.
    unsafe {
        let p = GlobalLock(h);
        if p.is_null() {
            return None;
        }
        let n = GlobalSize(h);
        let bytes = std::slice::from_raw_parts(p as *const u8, n).to_vec();
        GlobalUnlock(h);
        Some(bytes)
    }
}
