//! GPU use and VRAM of each program, from Windows' own performance
//! counters (the ones Task Manager shows), for showing only.
//!
//! NVML can't say per program on Windows, so these come from
//! `\GPU Engine(*)\Utilization Percentage` and
//! `\GPU Process Memory(*)\Dedicated Usage`, read through PDH with one query
//! that stays open, on a thread of its own, every few seconds. Each entry's
//! name carries the process id and the graphics card (by LUID), so only the
//! card the readings are about is counted.
//!
//! The VRAM programs hold here adds up to more than the driver says is in
//! use (shared allocations count for each program), so it is good for the
//! order and rough sizes, not for the total. Nothing here feeds the rules
//! for when Forge starts work or steps aside.

use std::collections::HashMap;

const MB: f64 = 1024.0 * 1024.0;

/// A counter's entries: each one's name and value.
pub type Entries = Vec<(String, f64)>;

/// One program's use of the graphics card, by process id.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PidUse {
    /// Like Task Manager: the busiest engine type's share, 0 to 100.
    pub gpu_percent: f32,
    pub vram_mb: u64,
}

/// What a counter entry's name says: process, card and engine type.
#[derive(Debug, Clone, PartialEq)]
struct Entry<'a> {
    pid: u32,
    /// `0x00000000_0x0000C2F3`, as written in the name (high, then low).
    luid: &'a str,
    engtype: &'a str,
}

/// Read `pid_1234_luid_0x..._0x..._phys_0_eng_0_engtype_3D` (or the
/// memory counter's shorter `pid_1234_luid_0x..._0x..._phys_0`).
fn parse(name: &str) -> Option<Entry<'_>> {
    let rest = name.strip_prefix("pid_")?;
    let (pid, rest) = rest.split_once('_')?;
    let pid = pid.parse().ok()?;
    let rest = rest.strip_prefix("luid_")?;
    // Two hex parts, `0x..._0x...`.
    let mut cut = 0;
    let mut parts = 0;
    for (i, c) in rest.char_indices() {
        if c == '_' {
            parts += 1;
            if parts == 2 {
                cut = i;
                break;
            }
        }
    }
    let luid = if parts == 2 { &rest[..cut] } else { rest };
    let engtype = name
        .split_once("engtype_")
        .map(|(_, t)| t.trim())
        .unwrap_or("");
    Some(Entry { pid, luid, engtype })
}

/// The way a card's LUID is written in counter names.
pub fn luid_key(high: i32, low: u32) -> String {
    format!("0x{:08X}_0x{low:08X}", high as u32)
}

fn same_card(entry: &str, luid: &str) -> bool {
    entry.eq_ignore_ascii_case(luid)
}

/// The card to count when Windows couldn't say which is which: the one
/// whose programs hold the most VRAM.
fn busiest_card(memory: &[(String, f64)]) -> Option<String> {
    let mut by_card: HashMap<String, f64> = HashMap::new();
    for (name, v) in memory {
        if let Some(e) = parse(name) {
            *by_card.entry(e.luid.to_ascii_uppercase()).or_default() += v;
        }
    }
    by_card
        .into_iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(k, _)| k)
}

/// Each program's use of one card, from the two counters' entries (name,
/// value): GPU use per engine type added up, the highest type kept, as Task
/// Manager does; dedicated VRAM in bytes added up. `luid` `None` takes the
/// card whose programs hold the most VRAM.
pub fn per_pid(
    engines: &[(String, f64)],
    memory: &[(String, f64)],
    luid: Option<&str>,
) -> HashMap<u32, PidUse> {
    let fallback;
    let luid = match luid {
        Some(l) => l,
        None => {
            fallback = busiest_card(memory).unwrap_or_default();
            fallback.as_str()
        }
    };
    let mut by_type: HashMap<(u32, String), f64> = HashMap::new();
    for (name, v) in engines {
        let Some(e) = parse(name) else { continue };
        if same_card(e.luid, luid) && v.is_finite() && *v > 0.0 {
            *by_type
                .entry((e.pid, e.engtype.to_ascii_lowercase()))
                .or_default() += v;
        }
    }
    let mut out: HashMap<u32, PidUse> = HashMap::new();
    for ((pid, _), v) in by_type {
        let u = out.entry(pid).or_default();
        u.gpu_percent = u.gpu_percent.max(v.min(100.0) as f32);
    }
    let mut bytes: HashMap<u32, f64> = HashMap::new();
    for (name, v) in memory {
        let Some(e) = parse(name) else { continue };
        if same_card(e.luid, luid) && v.is_finite() && *v > 0.0 {
            *bytes.entry(e.pid).or_default() += v;
        }
    }
    for (pid, b) in bytes {
        out.entry(pid).or_default().vram_mb = (b / MB) as u64;
    }
    out
}

/// A graphics card as Windows lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Adapter {
    pub name: String,
    pub vendor_id: u32,
    pub dedicated_mb: u64,
    /// As in counter names, see [`luid_key`].
    pub luid: String,
}

/// The card called `want` (the name NVML gives it); when none is called
/// that, the NVIDIA card with the most memory. Two of the same name: the
/// one with more memory.
pub fn pick_adapter(list: &[Adapter], want: &str) -> Option<String> {
    let want = want.trim();
    let named = list
        .iter()
        .filter(|a| a.name.trim().eq_ignore_ascii_case(want))
        .max_by_key(|a| a.dedicated_mb);
    named
        .or_else(|| {
            list.iter()
                .filter(|a| a.vendor_id == 0x10DE)
                .max_by_key(|a| a.dedicated_mb)
        })
        .map(|a| a.luid.clone())
}

/// The latest reading for the card called `card` (as NVML names it), by
/// process id. `None` when the counters can't be read, before the first
/// reading, and on other systems. The first call starts the reader.
pub fn latest(card: &str) -> Option<HashMap<u32, PidUse>> {
    imp::latest(card)
}

#[cfg(not(windows))]
mod imp {
    use super::PidUse;
    use std::collections::HashMap;

    pub fn latest(_card: &str) -> Option<HashMap<u32, PidUse>> {
        None
    }
}

/// Reading Windows' performance counters, also for `drives_now.rs`.
#[cfg(windows)]
pub(crate) mod pdh {
    use super::Entries;
    use std::ffi::c_void;

    const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
    const PDH_FMT_NOCAP100: u32 = 0x0000_8000;
    const PDH_MORE_DATA: u32 = 0x8000_07D2;
    const PDH_CSTATUS_VALID_DATA: u32 = 0;
    const PDH_CSTATUS_NEW_DATA: u32 = 1;

    #[repr(C)]
    struct FmtValue {
        status: u32,
        // The union: an f64 with PDH_FMT_DOUBLE, 8-byte aligned.
        value: f64,
    }

    #[repr(C)]
    struct FmtItem {
        name: *const u16,
        value: FmtValue,
    }

    #[link(name = "pdh")]
    extern "system" {
        fn PdhOpenQueryW(source: *const u16, user: usize, query: *mut *mut c_void) -> u32;
        fn PdhAddEnglishCounterW(
            query: *mut c_void,
            path: *const u16,
            user: usize,
            counter: *mut *mut c_void,
        ) -> u32;
        fn PdhCollectQueryData(query: *mut c_void) -> u32;
        fn PdhGetFormattedCounterArrayW(
            counter: *mut c_void,
            format: u32,
            size: *mut u32,
            count: *mut u32,
            items: *mut FmtItem,
        ) -> u32;
        fn PdhCloseQuery(query: *mut c_void) -> u32;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// One query that stays open, with its wildcard counters.
    pub(crate) struct Query {
        query: *mut c_void,
        counters: Vec<*mut c_void>,
    }

    // SAFETY: the handles are only used from the reader thread that made
    // them; Send lets them live in its loop.
    unsafe impl Send for Query {}

    impl Query {
        /// A query of these counters, or `None` when one can't be read.
        pub(crate) fn open(paths: &[&str]) -> Option<Self> {
            let mut query = std::ptr::null_mut();
            // SAFETY: a null source means this PC; plain out-parameter.
            if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) } != 0 {
                return None;
            }
            let mut q = Self {
                query,
                counters: Vec::new(),
            };
            for path in paths {
                let p = wide(path);
                let mut c = std::ptr::null_mut();
                // SAFETY: an open query, a NUL-ended path, an out-parameter.
                if unsafe { PdhAddEnglishCounterW(query, p.as_ptr(), 0, &mut c) } != 0 {
                    return None;
                }
                q.counters.push(c);
            }
            // Use is a rate: the first collection only sets the start.
            // SAFETY: an open query.
            unsafe { PdhCollectQueryData(query) };
            Some(q)
        }

        /// Each counter's entries now, in the order they were asked for, or
        /// `None` when the query broke. Percentages can pass 100.
        pub(crate) fn read(&self) -> Option<Vec<Entries>> {
            // SAFETY: an open query.
            if unsafe { PdhCollectQueryData(self.query) } != 0 {
                return None;
            }
            Some(
                self.counters
                    .iter()
                    .map(|c| items(*c, PDH_FMT_DOUBLE | PDH_FMT_NOCAP100))
                    .collect(),
            )
        }
    }

    impl Drop for Query {
        fn drop(&mut self) {
            // SAFETY: closing the query also frees its counters.
            unsafe { PdhCloseQuery(self.query) };
        }
    }

    /// Every entry of a wildcard counter, by name. Empty when it can't be
    /// read this time (no program uses the card, or the first reading).
    fn items(counter: *mut c_void, format: u32) -> Entries {
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: asking for the size: a null buffer with size 0.
        let r = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                format,
                &mut size,
                &mut count,
                std::ptr::null_mut(),
            )
        };
        if r != PDH_MORE_DATA || size == 0 {
            return Vec::new();
        }
        // Items first, then the names they point to, in one buffer of
        // `size` bytes; u64 keeps it aligned for the items.
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: a buffer of at least `size` bytes, aligned for FmtItem.
        let r = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                format,
                &mut size,
                &mut count,
                buf.as_mut_ptr().cast(),
            )
        };
        if r != 0 {
            return Vec::new();
        }
        let ptr: *const FmtItem = buf.as_ptr().cast();
        (0..count as usize)
            .filter_map(|i| {
                // SAFETY: PDH wrote `count` items at the start of the buffer.
                let it = unsafe { &*ptr.add(i) };
                if it.value.status != PDH_CSTATUS_VALID_DATA
                    && it.value.status != PDH_CSTATUS_NEW_DATA
                {
                    return None;
                }
                if it.name.is_null() {
                    return None;
                }
                // SAFETY: a NUL-ended name inside the same buffer.
                let name = unsafe {
                    let mut n = 0;
                    while *it.name.add(n) != 0 {
                        n += 1;
                    }
                    String::from_utf16_lossy(std::slice::from_raw_parts(it.name, n))
                };
                Some((name, it.value.value))
            })
            .collect()
    }
}

#[cfg(windows)]
mod imp {
    use super::pdh::Query;
    use super::{per_pid, pick_adapter, Adapter, PidUse};
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    const COUNTERS: [&str; 2] = [
        r"\GPU Engine(*)\Utilization Percentage",
        r"\GPU Process Memory(*)\Dedicated Usage",
    ];
    /// How often the reader takes a reading.
    const EVERY: Duration = Duration::from_secs(3);
    /// A reading older than this is not shown.
    const FRESH: Duration = Duration::from_secs(15);

    #[derive(Default)]
    struct State {
        /// The card the readings should be about, by NVML's name.
        card: String,
        latest: Option<(Instant, HashMap<u32, PidUse>)>,
    }

    fn state() -> &'static Mutex<State> {
        static STATE: OnceLock<Mutex<State>> = OnceLock::new();
        STATE.get_or_init(|| {
            let _ = std::thread::Builder::new()
                .name("forge-gpu-counters".into())
                .spawn(reader);
            Mutex::new(State::default())
        })
    }

    pub fn latest(card: &str) -> Option<HashMap<u32, PidUse>> {
        let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
        if s.card != card {
            s.card = card.to_string();
        }
        let (at, map) = s.latest.as_ref()?;
        (at.elapsed() < FRESH).then(|| map.clone())
    }

    fn reader() {
        // Wait to be told which card; then find it among Windows' cards.
        let mut luid: Option<String> = None;
        let mut for_card = String::new();
        let mut query: Option<Query> = None;
        let mut failed_at: Option<Instant> = None;
        loop {
            std::thread::sleep(EVERY);
            let card = state()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .card
                .clone();
            if card != for_card {
                for_card = card;
                luid = pick_adapter(&adapters(), &for_card);
            }
            if query.is_none() {
                if failed_at.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
                    continue;
                }
                query = Query::open(&COUNTERS);
                if query.is_none() {
                    failed_at = Some(Instant::now());
                    continue;
                }
            }
            let Some(q) = query.as_ref() else { continue };
            match q.read() {
                Some(v) => {
                    let map = per_pid(&v[0], &v[1], luid.as_deref());
                    state().lock().unwrap_or_else(|e| e.into_inner()).latest =
                        Some((Instant::now(), map));
                }
                None => {
                    // Start afresh next time, after a pause.
                    query = None;
                    failed_at = Some(Instant::now());
                }
            }
        }
    }

    // --- DXGI: which card is which --------------------------------------

    #[repr(C)]
    struct Guid {
        d1: u32,
        d2: u16,
        d3: u16,
        d4: [u8; 8],
    }

    /// IID_IDXGIFactory1.
    const IID_FACTORY1: Guid = Guid {
        d1: 0x770a_ae78,
        d2: 0xf26f,
        d3: 0x4dba,
        d4: [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87],
    };

    #[repr(C)]
    struct AdapterDesc1 {
        description: [u16; 128],
        vendor_id: u32,
        device_id: u32,
        sub_sys_id: u32,
        revision: u32,
        dedicated_video_memory: usize,
        dedicated_system_memory: usize,
        shared_system_memory: usize,
        luid_low: u32,
        luid_high: i32,
        flags: u32,
    }

    #[link(name = "dxgi")]
    extern "system" {
        fn CreateDXGIFactory1(riid: *const Guid, factory: *mut *mut c_void) -> i32;
    }

    type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;
    type EnumAdapters1Fn = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;
    type GetDesc1Fn = unsafe extern "system" fn(*mut c_void, *mut AdapterDesc1) -> i32;

    /// The `n`th function in a COM object's table.
    ///
    /// SAFETY: `obj` must be a live COM object with at least `n + 1`
    /// functions, and `F` must be the function's real type.
    unsafe fn method<F: Copy>(obj: *mut c_void, n: usize) -> F {
        let table = *(obj as *const *const *const c_void);
        let f = *table.add(n);
        std::mem::transmute_copy(&f)
    }

    /// The graphics cards Windows knows, with their LUIDs. Looked up at
    /// each start: a LUID can change when the PC restarts.
    fn adapters() -> Vec<Adapter> {
        let mut out = Vec::new();
        let mut factory = std::ptr::null_mut();
        // SAFETY: a known interface id and an out-parameter; every object
        // got is released, and the table slots are IDXGIFactory1's
        // EnumAdapters1 (12), IDXGIAdapter1's GetDesc1 (10) and Release (2).
        unsafe {
            if CreateDXGIFactory1(&IID_FACTORY1, &mut factory) < 0 || factory.is_null() {
                return out;
            }
            let enum_adapters: EnumAdapters1Fn = method(factory, 12);
            for i in 0..16 {
                let mut adapter = std::ptr::null_mut();
                if enum_adapters(factory, i, &mut adapter) < 0 || adapter.is_null() {
                    break;
                }
                let get_desc: GetDesc1Fn = method(adapter, 10);
                let mut d: AdapterDesc1 = std::mem::zeroed();
                if get_desc(adapter, &mut d) >= 0 {
                    let len = d.description.iter().position(|c| *c == 0).unwrap_or(128);
                    out.push(Adapter {
                        name: String::from_utf16_lossy(&d.description[..len]),
                        vendor_id: d.vendor_id,
                        dedicated_mb: (d.dedicated_video_memory / (1024 * 1024)) as u64,
                        luid: super::luid_key(d.luid_high, d.luid_low),
                    });
                }
                let release: ReleaseFn = method(adapter, 2);
                release(adapter);
            }
            let release: ReleaseFn = method(factory, 2);
            release(factory);
        }
        out
    }

    #[cfg(test)]
    mod tests {
        /// The calls into Windows hold up on a real PC (CI's has no GPU:
        /// the lists may be empty, but nothing may crash).
        #[test]
        fn windows_lists_its_cards_and_counters_read() {
            for a in super::adapters() {
                assert!(a.luid.starts_with("0x"), "{a:?}");
            }
            if let Some(q) = super::Query::open(&super::COUNTERS) {
                std::thread::sleep(std::time::Duration::from_millis(300));
                for _ in 0..2 {
                    if let Some(v) = q.read() {
                        let _ = super::per_pid(&v[0], &v[1], None);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: &str = "0x00000000_0x0000C2F3";
    const OTHER: &str = "0x00000000_0x0000A001";

    fn e(pid: u32, luid: &str, eng: u32, ty: &str, v: f64) -> (String, f64) {
        (
            format!("pid_{pid}_luid_{luid}_phys_0_eng_{eng}_engtype_{ty}"),
            v,
        )
    }

    fn m(pid: u32, luid: &str, mb: f64) -> (String, f64) {
        (format!("pid_{pid}_luid_{luid}_phys_0"), mb * MB)
    }

    #[test]
    fn names_give_the_process_card_and_engine() {
        let p = parse("pid_1234_luid_0x00000000_0x0000C2F3_phys_0_eng_0_engtype_3D").unwrap();
        assert_eq!(p.pid, 1234);
        assert_eq!(p.luid, CARD);
        assert_eq!(p.engtype, "3D");
        let p = parse("pid_7_luid_0x00000000_0x0000C2F3_phys_0").unwrap();
        assert_eq!((p.pid, p.luid, p.engtype), (7, CARD, ""));
        assert!(parse("_Total").is_none());
        assert_eq!(luid_key(0, 0xC2F3), CARD);
    }

    #[test]
    fn use_is_the_busiest_engine_type_and_only_the_cards_own() {
        let engines = vec![
            // Two 3D engines add up; copy is lower; the top type wins.
            e(10, CARD, 0, "3D", 50.0),
            e(10, CARD, 1, "3D", 30.0),
            e(10, CARD, 2, "Copy", 40.0),
            e(11, CARD, 3, "VideoDecode", 5.0),
            // The other card is not counted.
            e(12, OTHER, 0, "3D", 90.0),
            e(10, &CARD.to_ascii_lowercase(), 4, "Compute_0", 2.0),
        ];
        let memory = vec![
            m(10, CARD, 3000.0),
            m(13, CARD, 14000.0),
            m(12, OTHER, 500.0),
        ];
        let got = per_pid(&engines, &memory, Some(CARD));
        assert_eq!(got[&10].gpu_percent, 80.0);
        assert_eq!(got[&10].vram_mb, 3000);
        assert_eq!(got[&11].gpu_percent, 5.0);
        assert_eq!(got[&13].vram_mb, 14000);
        assert_eq!(got[&13].gpu_percent, 0.0);
        assert!(!got.contains_key(&12));
    }

    #[test]
    fn without_knowing_the_card_the_one_holding_most_is_used() {
        let engines = vec![e(1, CARD, 0, "3D", 20.0), e(2, OTHER, 0, "3D", 60.0)];
        let memory = vec![m(1, CARD, 8000.0), m(2, OTHER, 300.0)];
        let got = per_pid(&engines, &memory, None);
        assert_eq!(got.len(), 1);
        assert_eq!(got[&1].gpu_percent, 20.0);
    }

    #[test]
    fn the_card_is_found_by_name_then_by_maker() {
        let list = vec![
            Adapter {
                name: "Built-in Graphics".into(),
                vendor_id: 0x8086,
                dedicated_mb: 128,
                luid: OTHER.into(),
            },
            Adapter {
                name: "Some NVIDIA Card".into(),
                vendor_id: 0x10DE,
                dedicated_mb: 24000,
                luid: CARD.into(),
            },
        ];
        assert_eq!(
            pick_adapter(&list, "Built-in Graphics").as_deref(),
            Some(OTHER)
        );
        assert_eq!(pick_adapter(&list, "Unknown name").as_deref(), Some(CARD));
        assert_eq!(pick_adapter(&[], "x"), None);
    }
}
