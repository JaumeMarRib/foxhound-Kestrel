//! The display driver's shader cache files, taken out of the process's memory once the driver
//! has read them (`VICTORY_CACHE_FILES=1`; off unless asked for).
//!
//! NVIDIA's driver keeps what it compiled in files of its own (`*.nvph`, in its `DXCache`
//! folder) and maps them into the process that uses them. For this title they are large: on
//! the 5070 PC the files written on 2026-12-04 add up to 12.8 GB. Making pipelines reads them,
//! and what was read stays in the process's working set. On a PC of 32 GB that memory is taken
//! from the process's own private pages: in the user's 51-minute session the process held 28-31
//! GB private with 14-16 GB in the working set, 10,000-34,000 page faults a second and up to
//! 9,000 pages a second read from disk; of the 2.18 GB of the copies' CPU sides 0.78 GB was in
//! memory. Mappings of files at the host's addresses held 3-4 GB of the working set in the runs
//! of 2026-11-26 that walked the address space (`VICTORY_MEMORY_MAP=1`, older tree).
//!
//! They are pages of a file, unchanged: taken out of the working set they are free memory at
//! once (nothing is written anywhere), and a page the driver reads again comes back from
//! Windows' cache of the file, or from the disk if the memory went to something else. So,
//! after the first minute and then once a minute, when no pipeline has been made or loaded for
//! ten seconds, a thread of its own walks the host's mappings and unlocks those of cache files
//! (`VirtualUnlock` on pages that are not locked takes them out of the working set).
//!
//! After VIctory-Neo (KyleS98/VIctory-Neo `041a9592`, `crates/victory-gpu/src/residency.rs`,
//! `mod cache_files`), which measured 13.1 GB of a 40 GB working set in these files on a PC of
//! 64 GB, and frames around a pass as without one (111 passes). Here the passes come more often
//! (a minute, not five): the PC has half the memory and the driver keeps reading.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static BUSY: AtomicBool = AtomicBool::new(false);
/// When the next pass is due (ms of `crate::host::now_ms`; 0: not looked yet).
static NEXT: AtomicU64 = AtomicU64::new(0);
/// When a pipeline was last made or loaded (ms of `crate::host::now_ms`).
static PIPELINE_AT: AtomicU64 = AtomicU64::new(0);
/// Passes, bytes the working set came down by in them, cache files' bytes mapped at the last.
static PASSES: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// After the first look, between passes, and how long no pipeline may have been made or loaded
/// before one, ms (`VICTORY_CACHE_FILES_S=<first>,<every>` in seconds names the first two).
const FIRST: u64 = 60_000;
const EVERY: u64 = 60_000;
const QUIET: u64 = 10_000;
/// Mappings smaller than this are not asked about.
const SMALLEST: usize = 16 << 20;
/// The title's memory lies below this, everything of the host's far above
/// (`crate::residency::memory_map`).
const HOST_FROM: usize = 1 << 40;

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_CACHE_FILES"))
}

/// The first pass's delay and the time between passes (ms), from `VICTORY_CACHE_FILES_S`.
fn schedule(asked: Option<&str>) -> (u64, u64) {
    let mut parts = asked.iter().flat_map(|v| v.split(',')).map(|p| p.trim().parse::<u64>().ok());
    match (parts.next().flatten(), parts.next().flatten()) {
        (Some(first), Some(every)) if every >= 1 => (first * 1000, every * 1000),
        _ => (FIRST, EVERY),
    }
}

fn times() -> (u64, u64) {
    static TIMES: OnceLock<(u64, u64)> = OnceLock::new();
    *TIMES.get_or_init(|| schedule(std::env::var("VICTORY_CACHE_FILES_S").ok().as_deref()))
}

/// Whether a mapped file of that name is a shader cache of the display driver.
fn is_cache(name: &str) -> bool {
    name.rsplit(['\\', '/'])
        .next()
        .is_some_and(|file| file.len() > 5 && file.to_ascii_lowercase().ends_with(".nvph"))
}

/// A pipeline was made or loaded: the driver read its files.
pub(crate) fn pipeline_touched() {
    PIPELINE_AT.store(crate::host::now_ms(), Ordering::Relaxed);
}

/// Asked once a second by the host's sweep.
pub(crate) fn look() {
    if !on() {
        return;
    }
    let now = crate::host::now_ms().max(1);
    let next = NEXT.load(Ordering::Relaxed);
    if next == 0 {
        NEXT.store(now + times().0, Ordering::Relaxed);
        tracing::info!(
            target: "victory_gpu::memory",
            "the display driver's shader cache files are taken out of the process's memory (VICTORY_CACHE_FILES=1): \
             the first pass after {} s, then every {} s, each once no pipeline has been made or loaded for {} s",
            times().0 / 1000,
            times().1 / 1000,
            QUIET / 1000
        );
        return;
    }
    if now < next
        || now < PIPELINE_AT.load(Ordering::Relaxed) + QUIET
        || BUSY.swap(true, Ordering::Relaxed)
    {
        return;
    }
    NEXT.store(now + times().1, Ordering::Relaxed);
    let spawned = std::thread::Builder::new().name("victory-cache-files".into()).spawn(|| {
        let began = std::time::Instant::now();
        let before = working_set();
        let (files, bytes) = pass(HOST_FROM, usize::MAX);
        let after = working_set();
        let gave = before.saturating_sub(after);
        PASSES[0].fetch_add(1, Ordering::Relaxed);
        PASSES[1].fetch_add(gave, Ordering::Relaxed);
        PASSES[2].store(bytes, Ordering::Relaxed);
        let first = PASSES[0].load(Ordering::Relaxed) == 1;
        // The first pass, a pass that found none, and those that gave back 256 MB or more.
        if first || files == 0 || gave >= 256 << 20 {
            tracing::info!(
                target: "victory_gpu::memory",
                "the display driver's shader cache files ({files} mapped, {} MB) taken out of the process's memory in {} ms \
                 (VICTORY_CACHE_FILES=1): {} -> {} MB in the working set; {} passes gave back {} MB",
                bytes >> 20,
                began.elapsed().as_millis(),
                before >> 20,
                after >> 20,
                PASSES[0].load(Ordering::Relaxed),
                PASSES[1].load(Ordering::Relaxed) >> 20
            );
        }
        BUSY.store(false, Ordering::Relaxed);
    });
    if spawned.is_err() {
        BUSY.store(false, Ordering::Relaxed);
    }
}

/// For the memory line: passes, MB given back in them, MB of cache files mapped.
pub(crate) fn line() -> Option<String> {
    if !on() {
        return None;
    }
    Some(format!(
        "the display driver's cache files: {} passes gave back {} MB of the working set; {} MB of them mapped",
        PASSES[0].load(Ordering::Relaxed),
        PASSES[1].load(Ordering::Relaxed) >> 20,
        PASSES[2].load(Ordering::Relaxed) >> 20
    ))
}

fn working_set() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    c.WorkingSetSize as u64
}

/// One pass over `[from, to)`: the mappings of cache files found and their bytes, whose pages
/// were taken out of the working set.
fn pass(from: usize, to: usize) -> (u32, u64) {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_MAPPED, MEMORY_BASIC_INFORMATION, VirtualQuery, VirtualUnlock,
    };
    use windows_sys::Win32::System::ProcessStatus::K32GetMappedFileNameW;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let (mut files, mut bytes) = (0u32, 0u64);
    let mut at = from;
    // SAFETY (the whole loop): questions about our own address space, and for a mapping of a
    // cache file the call that takes pages which are not locked out of the working set (it
    // changes nothing they hold; a page read again comes back).
    unsafe {
        let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
        while at < to && VirtualQuery(at as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) != 0 {
            let (base, size) = (info.BaseAddress as usize, info.RegionSize);
            if info.State == MEM_COMMIT && info.Type == MEM_MAPPED && size >= SMALLEST {
                let mut name = [0u16; 520];
                let n = K32GetMappedFileNameW(GetCurrentProcess(), base as *const _, name.as_mut_ptr(), name.len() as u32)
                    as usize;
                if n > 0 && is_cache(&String::from_utf16_lossy(&name[..n.min(name.len())])) {
                    files += 1;
                    bytes += size as u64;
                    // In pieces, so that no other thread's memory call waits long behind one.
                    let mut piece = base;
                    while piece < base + size {
                        let len = (base + size - piece).min(64 << 20);
                        VirtualUnlock(piece as *mut _, len);
                        piece += len;
                    }
                }
            }
            let Some(next) = base.checked_add(size.max(0x1000)) else { break };
            at = next;
        }
    }
    (files, bytes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_drivers_cache_files_are_named_caches() {
        assert!(super::is_cache(r"\Device\HarddiskVolume3\Users\u\AppData\Local\NVIDIA\DXCache\0002a91a28e78120.nvph"));
        assert!(super::is_cache("C:/x/ABC.NVPH"));
        assert!(!super::is_cache(r"C:\x\.nvph"));
        assert!(!super::is_cache(r"C:\x\library.bin"));
        assert!(!super::is_cache(r"C:\x.nvph\library.bin"));
    }

    #[test]
    fn the_schedule_is_a_minute_unless_named() {
        assert_eq!(super::schedule(None), (60_000, 60_000));
        assert_eq!(super::schedule(Some("5,30")), (5_000, 30_000));
        assert_eq!(super::schedule(Some("5,0")), (60_000, 60_000));
        assert_eq!(super::schedule(Some("x")), (60_000, 60_000));
    }

    /// A mapped `.nvph` file read through is taken out of the working set by a pass; a mapped
    /// file of another name beside it is left there.
    #[test]
    fn a_pass_takes_cache_files_out_of_the_working_set_and_leaves_others() {
        use windows_sys::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE};
        use windows_sys::Win32::Storage::FileSystem::{
            CREATE_ALWAYS, CreateFileW, FILE_ATTRIBUTE_TEMPORARY, FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_DELETE,
            FILE_SHARE_READ, SetEndOfFile, SetFilePointerEx,
        };
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READONLY, UnmapViewOfFile,
        };
        const LEN: usize = 32 << 20;
        let dir = std::env::temp_dir();
        let map = |name: &str| {
            let path: Vec<u16> = dir.join(name).as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
            // SAFETY: a temporary file of our own, mapped read-only; handles closed below.
            unsafe {
                let file = CreateFileW(
                    path.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_DELETE,
                    std::ptr::null(),
                    CREATE_ALWAYS,
                    FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE,
                    std::ptr::null_mut(),
                );
                assert!(!file.is_null() && file as isize != -1);
                assert!(SetFilePointerEx(file, LEN as i64, std::ptr::null_mut(), 0) != 0);
                assert!(SetEndOfFile(file) != 0);
                let mapping = CreateFileMappingW(file, std::ptr::null(), PAGE_READONLY, 0, 0, std::ptr::null());
                assert!(!mapping.is_null());
                let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
                assert!(!view.Value.is_null());
                // Read through, as the driver reads what it loads.
                let bytes = std::slice::from_raw_parts(view.Value as *const u8, LEN);
                let sum: u64 = bytes.iter().step_by(4096).map(|&b| u64::from(b)).sum();
                assert_eq!(sum, 0);
                (file, mapping, view.Value as usize)
            }
        };
        let tag = std::process::id();
        let cache = map(&format!("victory-test-{tag}.nvph"));
        let other = map(&format!("victory-test-{tag}.bin"));
        let samples = |at: usize| -> Vec<_> { crate::residency::samples(at, LEN as u64, 1 << 20).collect() };
        let (cache_samples, other_samples) = (samples(cache.2), samples(other.2));
        let held = |s: &[(usize, u64)]| crate::residency::resident_bytes(s).unwrap();
        assert!(held(&cache_samples) > LEN as u64 / 2);
        assert!(held(&other_samples) > LEN as u64 / 2);
        let low = cache.2.min(other.2);
        let high = cache.2.max(other.2) + LEN;
        let (files, bytes) = super::pass(low, high);
        assert_eq!((files, bytes), (1, LEN as u64));
        assert!(held(&cache_samples) < LEN as u64 / 4, "the cache file is still held: {}", held(&cache_samples));
        assert!(held(&other_samples) > LEN as u64 / 2, "the other file was let go too");
        for (file, mapping, view) in [cache, other] {
            // SAFETY: mapped and opened above, no longer used.
            unsafe {
                UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: view as *mut _ });
                CloseHandle(mapping);
                CloseHandle(file);
            }
        }
    }
}
