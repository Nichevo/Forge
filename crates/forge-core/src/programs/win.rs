//! The calls into Windows behind the program list.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;

use super::end::Refused;
use super::{Extra, Windows};

type Handle = *mut c_void;

#[link(name = "ntdll")]
extern "system" {
    fn NtQuerySystemInformation(
        class: i32,
        buffer: *mut c_void,
        length: u32,
        needed: *mut u32,
    ) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn EnumWindows(f: unsafe extern "system" fn(Handle, isize) -> i32, param: isize) -> i32;
    // The same signature as in resources.rs: Rust wants one.
    fn GetWindowThreadProcessId(hwnd: Handle, pid: *mut u32) -> u32;
    fn IsWindowVisible(hwnd: Handle) -> i32;
    fn IsHungAppWindow(hwnd: Handle) -> i32;
    fn GetWindow(hwnd: Handle, which: u32) -> Handle;
    fn GetWindowTextLengthW(hwnd: Handle) -> i32;
    fn PostMessageW(hwnd: Handle, msg: u32, w: usize, l: isize) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn TerminateProcess(process: Handle, code: u32) -> i32;
    fn GetProcessTimes(
        process: Handle,
        created: *mut u64,
        ended: *mut u64,
        kernel: *mut u64,
        user: *mut u64,
    ) -> i32;
    fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
    fn CloseHandle(h: Handle) -> i32;
}

#[link(name = "version")]
extern "system" {
    fn GetFileVersionInfoSizeW(file: *const u16, zero: *mut u32) -> u32;
    fn GetFileVersionInfoW(file: *const u16, zero: u32, length: u32, data: *mut c_void) -> i32;
    fn VerQueryValueW(
        data: *const c_void,
        what: *const u16,
        out: *mut *mut c_void,
        length: *mut u32,
    ) -> i32;
}

const SYSTEM_PROCESS_INFORMATION: i32 = 5;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004u32 as i32;
const GW_OWNER: u32 = 4;
const WM_CLOSE: u32 = 0x0010;

/// The start of each entry Windows gives for a process, up to what is
/// needed here.
#[repr(C)]
#[derive(Clone, Copy)]
struct Entry {
    next: u32,
    threads: u32,
    private_working_set: i64,
    hard_faults: u32,
    threads_most: u32,
    cycles: u64,
    created: i64,
    user: i64,
    kernel: i64,
    name_length: u16,
    name_room: u16,
    name: *const u16,
    priority: i32,
    pid: usize,
    parent: usize,
    handles: u32,
}

/// Every process's own memory and handles, in one call.
pub fn extras() -> Option<HashMap<u32, Extra>> {
    // u64 keeps the buffer aligned for the entries.
    let mut buf: Vec<u64> = vec![0; 128 * 1024];
    let mut used = 0u32;
    for _ in 0..6 {
        let size = u32::try_from(buf.len() * 8).ok()?;
        // SAFETY: a buffer of `size` bytes and an out-parameter.
        let r = unsafe {
            NtQuerySystemInformation(
                SYSTEM_PROCESS_INFORMATION,
                buf.as_mut_ptr().cast(),
                size,
                &mut used,
            )
        };
        if r == STATUS_INFO_LENGTH_MISMATCH {
            // Programs can start between two tries: leave room.
            buf = vec![0; used as usize / 8 + 16 * 1024];
            continue;
        }
        if r < 0 {
            return None;
        }
        return Some(walk(&buf));
    }
    None
}

fn walk(buf: &[u64]) -> HashMap<u32, Extra> {
    let bytes = buf.len() * 8;
    let mut out = HashMap::new();
    let mut at = 0usize;
    while at + std::mem::size_of::<Entry>() <= bytes {
        // SAFETY: the whole entry is inside the buffer, as just checked.
        let e: Entry = unsafe {
            buf.as_ptr()
                .cast::<u8>()
                .add(at)
                .cast::<Entry>()
                .read_unaligned()
        };
        out.insert(
            e.pid as u32,
            Extra {
                private: e.private_working_set.max(0) as u64,
                handles: e.handles,
            },
        );
        if e.next == 0 {
            break;
        }
        at += e.next as usize;
    }
    out
}

/// Every top-level window, with the process it belongs to.
fn each_window(f: &mut dyn FnMut(Handle, u32)) {
    unsafe extern "system" fn one(hwnd: Handle, param: isize) -> i32 {
        // SAFETY: `param` is the closure below, alive while EnumWindows runs.
        let f = unsafe { &mut *(param as *mut &mut dyn FnMut(Handle, u32)) };
        let mut pid = 0;
        // SAFETY: a window handle and an out-parameter.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        f(hwnd, pid);
        1
    }
    let mut f = f;
    let p: *mut &mut dyn FnMut(Handle, u32) = &mut f;
    // SAFETY: the callback only uses `p` during this call.
    unsafe { EnumWindows(one, p as isize) };
}

/// A window you would call one: visible, with a title, not owned by
/// another.
fn is_main(hwnd: Handle) -> bool {
    // SAFETY: plain questions about a window handle; one that has gone by
    // now only gives 0.
    unsafe {
        IsWindowVisible(hwnd) != 0
            && GetWindow(hwnd, GW_OWNER).is_null()
            && GetWindowTextLengthW(hwnd) > 0
    }
}

pub fn windows() -> Windows {
    let mut w = Windows::default();
    each_window(&mut |hwnd, pid| {
        if is_main(hwnd) {
            w.shown.insert(pid);
            // SAFETY: as above.
            if unsafe { IsHungAppWindow(hwnd) } != 0 {
                w.hung.insert(pid);
            }
        }
    });
    w
}

/// Ask the windows of these processes to close, as the X in their corner
/// does; how many were asked.
pub fn close_windows(pids: &[u32]) -> usize {
    let pids: HashSet<u32> = pids.iter().copied().collect();
    let mut asked = 0;
    each_window(&mut |hwnd, pid| {
        // SAFETY: posting a message to a window, which may have gone.
        if pids.contains(&pid)
            && is_main(hwnd)
            && unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } != 0
        {
            asked += 1;
        }
    });
    asked
}

const PROCESS_TERMINATE: u32 = 0x0001;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const ERROR_ACCESS_DENIED: i32 = 5;
const STILL_ACTIVE: u32 = 259;

/// A process that is open for a question or an order; closed when dropped.
struct Open(Handle);

impl Open {
    /// The process `pid`, if it is still the one that started at `started`
    /// (seconds since 1970). `Ok(None)`: it has gone.
    fn of(pid: u32, started: u64, access: u32) -> Result<Option<Self>, Refused> {
        // SAFETY: plain calls; the handle is closed by Drop.
        unsafe {
            let h = OpenProcess(access | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                let denied =
                    std::io::Error::last_os_error().raw_os_error() == Some(ERROR_ACCESS_DENIED);
                return if denied { Err(Refused) } else { Ok(None) };
            }
            let p = Open(h);
            let (mut c, mut e, mut k, mut u) = (0u64, 0u64, 0u64, 0u64);
            if GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) == 0 {
                return Err(Refused);
            }
            // From 100 ns steps since 1601.
            let at = (c / 10_000_000).saturating_sub(11_644_473_600);
            let mut code = 0;
            let ended = GetExitCodeProcess(h, &mut code) != 0 && code != STILL_ACTIVE;
            Ok((at == started && !ended).then_some(p))
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: a handle this value owns.
        unsafe { CloseHandle(self.0) };
    }
}

/// End a process. Fine when it has gone already.
pub fn kill(pid: u32, started: u64) -> Result<(), Refused> {
    match Open::of(pid, started, PROCESS_TERMINATE)? {
        // SAFETY: an open handle with the right to end it.
        Some(p) if unsafe { TerminateProcess(p.0, 1) } == 0 => Err(Refused),
        _ => Ok(()),
    }
}

/// Whether that very process still runs. One Windows won't tell about
/// counts as running.
pub fn alive(pid: u32, started: u64) -> bool {
    !matches!(Open::of(pid, started, 0), Ok(None))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// "Google Chrome" for chrome.exe: the description in the file.
pub fn file_description(path: &str) -> Option<String> {
    let file = wide(path);
    let mut zero = 0;
    // SAFETY: NUL-ended names, a buffer of the size Windows asked for, and
    // pointers into that buffer read only while it lives, within the length
    // Windows gives.
    unsafe {
        let size = GetFileVersionInfoSizeW(file.as_ptr(), &mut zero);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u64; (size as usize).div_ceil(8)];
        if GetFileVersionInfoW(file.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let ask = |what: &str| {
            let (mut out, mut length) = (std::ptr::null_mut(), 0u32);
            let ok = VerQueryValueW(
                data.as_ptr().cast(),
                wide(what).as_ptr(),
                &mut out,
                &mut length,
            );
            (ok != 0 && !out.is_null() && length > 0).then_some((out, length as usize))
        };
        // The first language the file has, else US English.
        let lang = ask(r"\VarFileInfo\Translation")
            .filter(|(_, n)| *n >= 4)
            .map(|(p, _)| {
                let p = p.cast::<u16>();
                format!(
                    "{:04x}{:04x}",
                    p.read_unaligned(),
                    p.add(1).read_unaligned()
                )
            })
            .unwrap_or_else(|| "040904b0".into());
        let (p, n) = ask(&format!(r"\StringFileInfo\{lang}\FileDescription"))?;
        let text = std::slice::from_raw_parts(p.cast::<u16>(), n);
        let text = String::from_utf16_lossy(text);
        let text = text.trim_end_matches('\0').trim();
        (!text.is_empty() && text.chars().count() <= 80).then(|| text.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_gives_every_processs_own_memory() {
        let all = extras().unwrap();
        let me = all[&std::process::id()];
        assert!(me.private > 100 * 1024, "{me:?}");
        assert!(me.handles > 0, "{me:?}");
        // Asking about windows holds up, with or without any open.
        let _ = windows();
        assert_eq!(close_windows(&[]), 0);
    }

    #[test]
    fn a_program_file_says_its_name() {
        // Explorer carries one on every Windows.
        let dir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        assert!(file_description(&format!(r"{dir}\explorer.exe")).is_some());
        assert_eq!(file_description(r"C:\no\such\file.exe"), None);
    }
}
