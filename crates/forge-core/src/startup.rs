//! What starts with Windows when you sign in, with a switch for each.
//!
//! The list is the one Task Manager's Startup tab shows: the Run keys, the
//! Startup folders and the Store apps that may start. Switching one off
//! writes where Task Manager writes it, so both always agree, and nothing
//! is ever deleted. Programs that start for everyone on the PC need an
//! administrator's OK (Windows asks). Services and scheduled tasks are not
//! in this list.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

/// Where an entry is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    UserRun,
    PcRun,
    /// 32-bit programs, for everyone.
    PcRun32,
    UserFolder,
    PcFolder,
    /// A Store app.
    Store,
}

impl Place {
    /// For everyone on the PC, so switching it needs an administrator.
    pub fn for_everyone(self) -> bool {
        matches!(self, Place::PcRun | Place::PcRun32 | Place::PcFolder)
    }

    /// The key under `StartupApproved` with its switches.
    fn approved(self) -> &'static str {
        match self {
            Place::UserRun | Place::PcRun => "Run",
            Place::PcRun32 => "Run32",
            Place::UserFolder | Place::PcFolder => "StartupFolder",
            Place::Store => "",
        }
    }
}

/// Something that starts with Windows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub place: Place,
    /// As Windows keeps it: the value's or file's name, or `package\task`.
    pub id: String,
    pub name: String,
    pub command: String,
    /// The program file, where the command says it.
    pub program: String,
    pub on: bool,
    pub for_everyone: bool,
}

/// Whether a switch's bytes say on. Windows writes an even first byte for
/// on and an odd one for off; no bytes means it was never switched.
pub fn is_on(bytes: Option<&[u8]>) -> bool {
    bytes.and_then(|b| b.first()).is_none_or(|b| b % 2 == 0)
}

/// The bytes for a switch. `filetime`: when it was switched off.
pub fn switch_bytes(on: bool, filetime: u64) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[0] = if on { 2 } else { 3 };
    if !on {
        b[4..].copy_from_slice(&filetime.to_le_bytes());
    }
    b
}

/// The program file a command starts: what is in quotes, or up to the end
/// of `.exe`, else the first word.
pub fn program_of(command: &str) -> String {
    let c = command.trim();
    if let Some(rest) = c.strip_prefix('"') {
        return rest.split('"').next().unwrap_or("").to_string();
    }
    match c.to_ascii_lowercase().find(".exe") {
        Some(i) => c[..i + 4].to_string(),
        None => c.split_whitespace().next().unwrap_or("").to_string(),
    }
}

const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

/// The PowerShell that switches an entry for everyone, run as
/// administrator. The name is data: quotes in it are doubled.
pub fn switch_script(item: &Item, on: bool) -> Result<String> {
    if !item.for_everyone {
        bail!("this one needs no administrator");
    }
    let bytes = switch_bytes(on, filetime_now())
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let key = format!(r"HKLM:\{APPROVED}\{}", item.place.approved());
    // PowerShell takes the curly quotes for quotes too.
    let name: String = item
        .id
        .chars()
        .flat_map(|c| {
            let twice = matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}');
            std::iter::repeat_n(c, if twice { 2 } else { 1 })
        })
        .collect();
    Ok(format!(
        "$ErrorActionPreference = 'Stop'\n\
         if (-not (Test-Path '{key}')) {{ New-Item -Path '{key}' -Force | Out-Null }}\n\
         New-ItemProperty -LiteralPath '{key}' -Name '{name}' -PropertyType Binary -Value ([byte[]]({bytes})) -Force | Out-Null"
    ))
}

fn filetime_now() -> u64 {
    (chrono::Utc::now().timestamp_millis() + 11_644_473_600_000).max(0) as u64 * 10_000
}

/// Everything that starts when you sign in.
pub fn list() -> Result<Vec<Item>> {
    #[cfg(windows)]
    {
        Ok(imp::list())
    }
    #[cfg(not(windows))]
    bail!("the start-up list is Windows' own, so it shows on Windows only")
}

/// Switch one of your own entries. One for everyone goes through
/// [`switch_script`] instead.
pub fn switch(item: &Item, on: bool) -> Result<()> {
    if item.for_everyone {
        bail!(
            "{} starts for everyone on this PC, so switching it needs an administrator's OK",
            item.name
        );
    }
    #[cfg(windows)]
    {
        imp::switch(item, on)
    }
    #[cfg(not(windows))]
    {
        let _ = on;
        bail!("start-up switches work on Windows only")
    }
}

#[cfg(windows)]
mod imp {
    use super::{filetime_now, is_on, program_of, switch_bytes, Item, Place, APPROVED};
    use anyhow::{bail, Result};
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};

    type Key = *mut c_void;
    const USER: Key = 0x8000_0001u32 as i32 as isize as Key;
    const PC: Key = 0x8000_0002u32 as i32 as isize as Key;
    const KEY_READ: u32 = 0x0002_0019;
    const KEY_WRITE: u32 = 0x0002_0006;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const REG_BINARY: u32 = 3;
    const REG_DWORD: u32 = 4;
    const MORE_DATA: i32 = 234;

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const RUN32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
    const STORE: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(key: Key, sub: *const u16, zero: u32, access: u32, out: *mut Key) -> i32;
        fn RegCreateKeyExW(
            key: Key,
            sub: *const u16,
            zero: u32,
            class: *const u16,
            options: u32,
            access: u32,
            security: *const c_void,
            out: *mut Key,
            made: *mut u32,
        ) -> i32;
        fn RegEnumValueW(
            key: Key,
            i: u32,
            name: *mut u16,
            name_length: *mut u32,
            zero: *mut u32,
            kind: *mut u32,
            data: *mut u8,
            length: *mut u32,
        ) -> i32;
        fn RegEnumKeyExW(
            key: Key,
            i: u32,
            name: *mut u16,
            name_length: *mut u32,
            zero: *mut u32,
            class: *mut u16,
            class_length: *mut u32,
            written: *mut u64,
        ) -> i32;
        fn RegSetValueExW(
            key: Key,
            name: *const u16,
            zero: u32,
            kind: u32,
            data: *const u8,
            length: u32,
        ) -> i32;
        fn RegCloseKey(key: Key) -> i32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// An open registry key, closed when dropped.
    struct Open(Key);

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: a key this value opened.
            unsafe { RegCloseKey(self.0) };
        }
    }

    impl Open {
        fn read(root: Key, path: &str) -> Option<Self> {
            let mut k = std::ptr::null_mut();
            // SAFETY: a NUL-ended path and an out-parameter.
            let r = unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_READ, &mut k) };
            (r == 0).then_some(Open(k))
        }

        /// Open it to write, making it when it isn't there.
        fn write(root: Key, path: &str) -> Result<Self> {
            let mut k = std::ptr::null_mut();
            // SAFETY: as above; the optional pointers are null.
            let r = unsafe {
                RegCreateKeyExW(
                    root,
                    wide(path).as_ptr(),
                    0,
                    std::ptr::null(),
                    0,
                    KEY_WRITE,
                    std::ptr::null(),
                    &mut k,
                    std::ptr::null_mut(),
                )
            };
            if r != 0 {
                bail!("Windows wouldn't open the start-up switches (error {r})");
            }
            Ok(Open(k))
        }

        fn set(&self, name: &str, kind: u32, data: &[u8]) -> Result<()> {
            // SAFETY: an open key, a NUL-ended name and data of that length.
            let r = unsafe {
                RegSetValueExW(
                    self.0,
                    wide(name).as_ptr(),
                    0,
                    kind,
                    data.as_ptr(),
                    data.len() as u32,
                )
            };
            if r != 0 {
                bail!("Windows wouldn't keep the switch (error {r})");
            }
            Ok(())
        }

        /// Every value: name, kind and bytes.
        fn values(&self) -> Vec<(String, u32, Vec<u8>)> {
            let mut out = Vec::new();
            let mut data = vec![0u8; 4096];
            let mut i = 0;
            while i < 10_000 {
                // A value's name is at most 16,383 characters.
                let mut name = vec![0u16; 16_384];
                let (mut n, mut kind, mut len) = (name.len() as u32, 0u32, data.len() as u32);
                // SAFETY: buffers with their lengths, and out-parameters.
                let r = unsafe {
                    RegEnumValueW(
                        self.0,
                        i,
                        name.as_mut_ptr(),
                        &mut n,
                        std::ptr::null_mut(),
                        &mut kind,
                        data.as_mut_ptr(),
                        &mut len,
                    )
                };
                if r == MORE_DATA && data.len() < 1 << 20 {
                    data.resize((len as usize).max(data.len() * 2), 0);
                    continue;
                }
                i += 1;
                if r == MORE_DATA {
                    continue;
                }
                if r != 0 {
                    break;
                }
                out.push((
                    String::from_utf16_lossy(&name[..n as usize]),
                    kind,
                    data[..len as usize].to_vec(),
                ));
            }
            out
        }

        fn keys(&self) -> Vec<String> {
            let mut out = Vec::new();
            for i in 0..10_000 {
                let mut name = [0u16; 256];
                let mut n = name.len() as u32;
                // SAFETY: a buffer with its length; the rest is optional.
                let r = unsafe {
                    RegEnumKeyExW(
                        self.0,
                        i,
                        name.as_mut_ptr(),
                        &mut n,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    )
                };
                if r != 0 {
                    break;
                }
                out.push(String::from_utf16_lossy(&name[..n as usize]));
            }
            out
        }
    }

    fn text(bytes: &[u8]) -> String {
        let w: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        String::from_utf16_lossy(&w)
            .trim_end_matches('\0')
            .to_string()
    }

    /// `%ProgramFiles%\x` with the name filled in.
    fn expand(s: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        while let Some((before, after)) = rest.split_once('%') {
            out.push_str(before);
            match after.split_once('%') {
                Some((name, more)) => match std::env::var(name) {
                    Ok(v) if !name.is_empty() => {
                        out.push_str(&v);
                        rest = more;
                    }
                    _ => {
                        out.push('%');
                        rest = after;
                    }
                },
                None => {
                    out.push('%');
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        out
    }

    fn switches(place: Place) -> Vec<(String, Vec<u8>)> {
        let root = if place.for_everyone() { PC } else { USER };
        Open::read(root, &format!(r"{APPROVED}\{}", place.approved()))
            .map(|k| k.values().into_iter().map(|(n, _, b)| (n, b)).collect())
            .unwrap_or_default()
    }

    fn on(list: &[(String, Vec<u8>)], id: &str) -> bool {
        is_on(
            list.iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(id))
                .map(|(_, b)| b.as_slice()),
        )
    }

    fn folder(place: Place) -> Option<PathBuf> {
        let base = std::env::var_os(if place == Place::PcFolder {
            "ProgramData"
        } else {
            "APPDATA"
        })?;
        Some(Path::new(&base).join(r"Microsoft\Windows\Start Menu\Programs\Startup"))
    }

    pub fn list() -> Vec<Item> {
        let mut out = Vec::new();
        for (place, root, path) in [
            (Place::UserRun, USER, RUN),
            (Place::PcRun, PC, RUN),
            (Place::PcRun32, PC, RUN32),
        ] {
            let Some(k) = Open::read(root, path) else {
                continue;
            };
            let sw = switches(place);
            for (id, kind, bytes) in k.values() {
                if !matches!(kind, REG_SZ | REG_EXPAND_SZ) || id.is_empty() {
                    continue;
                }
                let command = expand(&text(&bytes));
                let program = program_of(&command);
                out.push(Item {
                    place,
                    name: crate::programs::maker_name(&program).unwrap_or_else(|| id.clone()),
                    on: on(&sw, &id),
                    id,
                    command,
                    program,
                    for_everyone: place.for_everyone(),
                });
            }
        }
        for place in [Place::UserFolder, Place::PcFolder] {
            let Some(files) = folder(place).and_then(|d| std::fs::read_dir(d).ok()) else {
                continue;
            };
            let sw = switches(place);
            for f in files.flatten() {
                let id = f.file_name().to_string_lossy().to_string();
                if id.eq_ignore_ascii_case("desktop.ini") || !f.path().is_file() {
                    continue;
                }
                out.push(Item {
                    place,
                    name: f
                        .path()
                        .file_stem()
                        .map_or_else(|| id.clone(), |s| s.to_string_lossy().to_string()),
                    command: f.path().to_string_lossy().to_string(),
                    program: String::new(),
                    on: on(&sw, &id),
                    for_everyone: place.for_everyone(),
                    id,
                });
            }
        }
        out.extend(store_apps());
        out.sort_by_key(|i| (!i.on, i.name.to_lowercase()));
        out
    }

    /// Store apps that may start at sign-in: each task of a package keeps
    /// its `State` (0 and 1 off, 2 on).
    fn store_apps() -> Vec<Item> {
        let mut out = Vec::new();
        let Some(root) = Open::read(USER, STORE) else {
            return out;
        };
        for package in root.keys() {
            let Some(p) = Open::read(USER, &format!(r"{STORE}\{package}")) else {
                continue;
            };
            for task in p.keys() {
                let Some(t) = Open::read(USER, &format!(r"{STORE}\{package}\{task}")) else {
                    continue;
                };
                let values = t.values();
                let number = |name: &str| {
                    values
                        .iter()
                        .find(|(n, k, b)| n == name && *k == REG_DWORD && b.len() >= 4)
                        .map(|(_, _, b)| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                };
                // Other keys here keep a State too; a start-up task also
                // notes whether and when you switched it.
                let task_like = values
                    .iter()
                    .any(|(n, _, _)| n == "UserEnabledStartupOnce" || n == "LastDisabledTime");
                let Some(state) = number("State").filter(|_| task_like) else {
                    continue;
                };
                let plain = package.split('_').next().unwrap_or(&package);
                out.push(Item {
                    place: Place::Store,
                    id: format!(r"{package}\{task}"),
                    name: plain.rsplit('.').next().unwrap_or(plain).to_string(),
                    command: package.clone(),
                    program: String::new(),
                    on: state == 2,
                    for_everyone: false,
                });
            }
        }
        out
    }

    pub fn switch(item: &Item, on: bool) -> Result<()> {
        if item.place == Place::Store {
            let k = Open::write(USER, &format!(r"{STORE}\{}", item.id))?;
            let n: u32 = if on { 2 } else { 1 };
            return k.set("State", REG_DWORD, &n.to_le_bytes());
        }
        Open::write(USER, &format!(r"{APPROVED}\{}", item.place.approved()))?.set(
            &item.id,
            REG_BINARY,
            &switch_bytes(on, filetime_now()),
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[link(name = "advapi32")]
        extern "system" {
            fn RegDeleteKeyValueW(key: Key, sub: *const u16, name: *const u16) -> i32;
        }

        /// A made-up entry of the test's own is switched off and on again,
        /// then taken away.
        #[test]
        fn an_entry_is_listed_and_switched() {
            let id = format!("ForgeTest{}", std::process::id());
            let cmd = r#""C:\No Such\forge-test.exe" --quiet"#;
            let bytes: Vec<u8> = wide(cmd).iter().flat_map(|c| c.to_le_bytes()).collect();
            Open::write(USER, RUN)
                .unwrap()
                .set(&id, REG_SZ, &bytes)
                .unwrap();
            let find = || list().into_iter().find(|i| i.id == id).unwrap();
            let first = find();
            let off = switch(&first, false).map(|()| find());
            let back = switch(&first, true).map(|()| find());
            // SAFETY: NUL-ended names of this test's own values.
            unsafe {
                RegDeleteKeyValueW(USER, wide(RUN).as_ptr(), wide(&id).as_ptr());
                let sw = format!(r"{APPROVED}\Run");
                RegDeleteKeyValueW(USER, wide(&sw).as_ptr(), wide(&id).as_ptr());
            }
            assert!(first.on && first.program == r"C:\No Such\forge-test.exe");
            assert!(!off.unwrap().on);
            assert!(back.unwrap().on);
        }

        #[test]
        fn names_in_a_command_are_filled_in() {
            assert!(!expand(r"%WINDIR%\x.exe").contains('%'));
            assert_eq!(
                expand("100% of %NoSuchNameHere%"),
                "100% of %NoSuchNameHere%"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_read_back_as_they_were_written() {
        assert!(is_on(None));
        assert!(is_on(Some(&switch_bytes(true, 7))));
        let off = switch_bytes(false, 0x0102);
        assert!(!is_on(Some(&off)));
        assert_eq!(off[..6], [3, 0, 0, 0, 2, 1]);
    }

    #[test]
    fn the_program_is_found_in_a_command() {
        assert_eq!(program_of(r#""C:\A B\a.exe" --x"#), r"C:\A B\a.exe");
        assert_eq!(program_of(r"C:\A B\a.EXE -silent"), r"C:\A B\a.EXE");
        assert_eq!(program_of("rundll32 x,y"), "rundll32");
        assert_eq!(program_of(""), "");
    }

    #[test]
    fn a_name_cannot_break_out_of_the_administrators_script() {
        let mut i = Item {
            place: Place::PcRun,
            id: "It's'; calc; '".into(),
            name: "x".into(),
            command: String::new(),
            program: String::new(),
            on: true,
            for_everyone: true,
        };
        let s = switch_script(&i, false).unwrap();
        assert!(s.contains("-Name 'It''s''; calc; '''"), "{s}");
        i.for_everyone = false;
        assert!(switch_script(&i, false).is_err());
    }
}
