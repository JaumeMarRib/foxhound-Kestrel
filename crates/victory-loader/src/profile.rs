//! Where the process's time goes: `VICTORY_PROFILE=<from>,<to>,<ms>,<file>`
//! samples the stacks of the busiest threads every `<ms>` milliseconds
//! between two times (seconds, as `VICTORY_STACKS`), and writes them counted
//! to `<file>` at the end (several of them, one after another, with `;`
//! between). A thread that waits is sampled like one that
//! runs: its top frame says which (`ntdll`'s system calls).
//!
//! The file: `thread <id> <start> <cpu ms> <samples> <name>`, then
//! `stack <thread> <phase> <count> <frame>;<frame>;...` (innermost first, as
//! `module+rva`), where the phase is what the caller's function says of the
//! frame at that moment. A frame is named by its function: ours and the
//! system's by their symbols (`dbghelp`), the title's as `title+<rva>` of the
//! function's start (its unwind data), anything else as `module+rva`.
//!
//! Not only in the diagnostics build: the published build is the one whose
//! time matters, and this costs nothing unless `VICTORY_PROFILE` asks.

use std::collections::HashMap;
use std::io::Write;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows_sys::Win32::System::Threading::{
    GetThreadTimes, OpenThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
};

use crate::crash::locate;
use crate::stacks::{frames_of, name_of, other_threads, start_of};

/// The title image, `[base, base + size)`, for naming its frames.
static TITLE: std::sync::OnceLock<(usize, usize)> = std::sync::OnceLock::new();

/// Tells the profile where the title's image is, so that its frames are
/// named `title+<rva>` (the loader maps it itself: Windows does not list it
/// as a module).
pub fn profile_title(base: usize, size: usize) {
    let _ = TITLE.set((base, size));
    // And names its threads by where they start (`crate::naming`).
    crate::naming::start((base, size));
}

/// The threads sampled: those that ran most since they were last chosen.
const BUSIEST: usize = 28;
/// How often they are chosen anew.
const CHOOSE: Duration = Duration::from_secs(1);

/// What `VICTORY_PROFILE` says: from, to, every, the file.
fn asked(list: &str) -> Option<(Duration, Duration, Duration, String)> {
    let mut parts = list.splitn(4, ',');
    let mut seconds = || parts.next()?.trim().parse::<f64>().ok();
    let (from, to, ms) = (seconds()?, seconds()?, seconds()?);
    let of = |s: f64| Duration::try_from_secs_f64(s).ok();
    let file = parts.next()?.trim().to_string();
    Some((of(from)?, of(to)?, of(ms / 1000.0)?, file)).filter(|(a, b, ms, f)| a < b && !ms.is_zero() && !f.is_empty())
}

struct Thread {
    handle: HANDLE,
    start: String,
    name: String,
    /// Its processor time, 100 ns: at first, when last chosen, now.
    first: u64,
    last: u64,
    now: u64,
    samples: u64,
}

fn cpu(thread: HANDLE) -> u64 {
    // SAFETY: zeroed is a valid FILETIME, and the calls write them.
    let mut t: [FILETIME; 4] = unsafe { std::mem::zeroed() };
    let [a, b, c, d] = &mut t;
    // SAFETY: an open thread; the pointers are to the structures above.
    unsafe { GetThreadTimes(thread, a, b, c, d) };
    let of = |f: &FILETIME| u64::from(f.dwHighDateTime) << 32 | u64::from(f.dwLowDateTime);
    of(&t[2]) + of(&t[3])
}

/// Reads `VICTORY_PROFILE` and, if set, starts the thread that samples.
/// `phase` is asked at each round.
pub fn profile_on_schedule(phase: fn() -> u32) {
    let Ok(list) = std::env::var("VICTORY_PROFILE") else {
        return;
    };
    let start = Instant::now();
    let all: Vec<_> = list.split(';').filter_map(asked).collect();
    std::thread::spawn(move || {
        for one in all {
            profile(one, start, phase);
        }
    });
}

fn profile((from, to, every, file): (Duration, Duration, Duration, String), start: Instant, phase: fn() -> u32) {
    std::thread::sleep(from.saturating_sub(start.elapsed()));
    eprintln!("VIctory: the profile begins");
    let mut threads: HashMap<u32, Thread> = HashMap::new();
    let mut chosen: Vec<u32> = Vec::new();
    let mut counts: HashMap<(u32, u32, Vec<u64>), u64> = HashMap::new();
    let mut phases: HashMap<u32, u64> = HashMap::new();
    let mut choose_at = Instant::now();
    let mut rounds = 0u64;
    while start.elapsed() < to {
        let round = Instant::now();
        if round >= choose_at {
            choose_at = round + CHOOSE;
            choose(&mut threads, &mut chosen);
        }
        let phase = phase();
        *phases.entry(phase).or_default() += 1;
        for id in &chosen {
            if let Some(t) = threads.get_mut(id) {
                let (frames, _) = frames_of(t.handle);
                t.samples += 1;
                if !frames.is_empty() {
                    *counts.entry((*id, phase, frames)).or_default() += 1;
                }
            }
        }
        rounds += 1;
        std::thread::sleep(every.saturating_sub(round.elapsed()));
    }
    choose(&mut threads, &mut chosen);
    if let Err(e) = write(&file, &threads, &counts, &phases, rounds) {
        eprintln!("VIctory: the profile was not written: {e}");
    } else {
        eprintln!("VIctory: the profile is in {file}");
    }
}

/// Opens the threads that are new, and chooses the ones to sample.
fn choose(threads: &mut HashMap<u32, Thread>, chosen: &mut Vec<u32>) {
    for id in other_threads() {
        threads.entry(id).or_insert_with(|| {
            // SAFETY: opens a thread of our own process; kept open for the
            // profile's life, so the id stays its own.
            let handle =
                unsafe { OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, id) };
            let first = if handle.is_null() { 0 } else { cpu(handle) };
            Thread {
                handle,
                start: if handle.is_null() { String::new() } else { locate(start_of(handle)) },
                name: if handle.is_null() { String::new() } else { name_of(handle) },
                first,
                last: first,
                now: first,
                samples: 0,
            }
        });
    }
    let mut ran: Vec<(u64, u32)> = Vec::new();
    for (&id, t) in threads.iter_mut().filter(|(_, t)| !t.handle.is_null()) {
        t.now = cpu(t.handle);
        ran.push((t.now - t.last, id));
        t.last = t.now;
    }
    ran.sort_unstable_by(|a, b| b.cmp(a));
    *chosen = ran.into_iter().take(BUSIEST).map(|(_, id)| id).collect();
}

fn write(
    file: &str,
    threads: &HashMap<u32, Thread>,
    counts: &HashMap<(u32, u32, Vec<u64>), u64>,
    phases: &HashMap<u32, u64>,
    rounds: u64,
) -> std::io::Result<()> {
    let mut out = std::io::BufWriter::new(std::fs::File::create(file)?);
    writeln!(out, "rounds {rounds}")?;
    for (phase, n) in phases {
        writeln!(out, "phase {phase} {n}")?;
    }
    let mut namer = Namer::new(TITLE.get().copied());
    let mut names: HashMap<u64, String> = HashMap::new();
    for (id, t) in threads {
        writeln!(out, "thread {id} {} {} {} {}", t.start, (t.now - t.first) / 10_000, t.samples, t.name)?;
        if !t.handle.is_null() {
            // SAFETY: opened by `choose`.
            unsafe { CloseHandle(t.handle) };
        }
    }
    for ((id, phase, frames), n) in counts {
        write!(out, "stack {id} {phase} {n} ")?;
        for f in frames {
            let name = names.entry(*f).or_insert_with(|| namer.name(*f));
            write!(out, "{name};")?;
        }
        writeln!(out)?;
    }
    out.flush()
}

/// Names code addresses by the function they are in (see the module).
struct Namer {
    title: Option<(usize, usize)>,
    /// Whether `dbghelp` took the process; it is not used otherwise.
    symbols: bool,
    by_function: HashMap<u64, String>,
}

impl Namer {
    fn new(title: Option<(usize, usize)>) -> Namer {
        // Set up once a process: a second `SymInitializeW` fails while the
        // first holds (several profiles one after another).
        static SYMBOLS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let symbols = *SYMBOLS.get_or_init(|| {
            use windows_sys::Win32::System::Diagnostics::Debug::{
                SYMOPT_DEFERRED_LOADS, SYMOPT_UNDNAME, SymInitializeW, SymSetOptions,
            };
            use windows_sys::Win32::System::Threading::GetCurrentProcess;
            // Our images name their symbol file without a folder (rustc links
            // with `/PDBALTPATH:%_PDB%`): it is looked for beside the executable.
            let beside: Vec<u16> = std::env::current_exe()
                .ok()
                .and_then(|exe| Some(exe.parent()?.as_os_str().to_owned()))
                .map(|dir| {
                    std::os::windows::ffi::OsStrExt::encode_wide(dir.as_os_str())
                        .chain([0])
                        .collect()
                })
                .unwrap_or_else(|| vec![0]);
            // SAFETY: dbghelp's own setup for this process, from this one thread
            // (nothing else of ours calls dbghelp); it reads the modules' symbol
            // files lazily. `beside` is NUL-terminated.
            unsafe {
                SymSetOptions(SYMOPT_UNDNAME | SYMOPT_DEFERRED_LOADS);
                SymInitializeW(GetCurrentProcess(), beside.as_ptr(), 1) != 0
            }
        });
        Namer {
            title,
            symbols,
            by_function: HashMap::new(),
        }
    }

    fn name(&mut self, address: u64) -> String {
        let function = function_of(address);
        if let Some(name) = self.by_function.get(&function) {
            return name.clone();
        }
        let name = self.name_function(function);
        self.by_function.insert(function, name.clone());
        name
    }

    fn name_function(&self, function: u64) -> String {
        if let Some((base, size)) = self.title
            && (base..base + size).contains(&(function as usize))
        {
            return format!("title+{:#x}", function as usize - base);
        }
        let place = locate(function as usize);
        let module = place.split_once('+').map_or("?", |(m, _)| m);
        match self.symbol(function) {
            Some((name, 0)) => clean(&format!("{module}!{name}")),
            Some((name, off)) => clean(&format!("{module}!{name}+{off:#x}")),
            None => place,
        }
    }

    /// The symbol at or before `address`, and how far past it.
    fn symbol(&self, address: u64) -> Option<(String, u64)> {
        use windows_sys::Win32::System::Diagnostics::Debug::{SYMBOL_INFOW, SymFromAddrW};
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        if !self.symbols {
            return None;
        }
        const MAX: usize = 512;
        #[repr(C)]
        struct Info {
            info: SYMBOL_INFOW,
            rest: [u16; MAX],
        }
        // SAFETY: zeroed is a valid SYMBOL_INFOW with room after it.
        let mut info: Info = unsafe { std::mem::zeroed() };
        info.info.SizeOfStruct = size_of::<SYMBOL_INFOW>() as u32;
        info.info.MaxNameLen = MAX as u32;
        let mut displacement = 0u64;
        // SAFETY: the structure is sized as told; dbghelp was set up.
        let mut found = unsafe {
            SymFromAddrW(
                GetCurrentProcess(),
                address,
                &mut displacement,
                &mut info.info,
            )
        } != 0;
        if !found && load_module_of(address) {
            // SAFETY: as above.
            found = unsafe {
                SymFromAddrW(
                    GetCurrentProcess(),
                    address,
                    &mut displacement,
                    &mut info.info,
                )
            } != 0;
        }
        if !found {
            return None;
        }
        let len = (info.info.NameLen as usize).min(MAX);
        // SAFETY: `Name` begins a buffer of 1 + MAX u16s inside `info`.
        let name = unsafe { std::slice::from_raw_parts(info.info.Name.as_ptr(), len) };
        Some((String::from_utf16_lossy(name), displacement))
    }
}

/// Tells dbghelp of the module `address` is in (taking the process at its
/// setup does not always list them all); whether it took it.
fn load_module_of(address: u64) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::SymLoadModuleExW;
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleFileNameW, GetModuleHandleExW,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut module = std::ptr::null_mut();
    // SAFETY: looks up the module holding `address`; no reference taken.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            address as usize as *const u16,
            &mut module,
        )
    };
    if found == 0 {
        return false;
    }
    let mut path = [0u16; 1024];
    // SAFETY: a loaded module; the buffer's length is passed.
    let len =
        unsafe { GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32 - 1) } as usize;
    if len == 0 {
        return false;
    }
    path[len] = 0;
    // SAFETY: a NUL-terminated path of a module loaded at `module`; size 0
    // has dbghelp read it from the image.
    let base = unsafe {
        SymLoadModuleExW(
            GetCurrentProcess(),
            std::ptr::null_mut(),
            path.as_ptr(),
            std::ptr::null(),
            module as u64,
            0,
            std::ptr::null(),
            0,
        )
    };
    base != 0
}

/// The start of the function `address` is in, by its image's unwind data
/// (also the title's, which the loader registers), or `address` itself.
fn function_of(address: u64) -> u64 {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlLookupFunctionEntry;
    let mut image = 0u64;
    // SAFETY: a lookup in the function tables; nothing is written but `image`.
    let entry = unsafe { RtlLookupFunctionEntry(address, &mut image, std::ptr::null_mut()) };
    if entry.is_null() {
        return address;
    }
    // SAFETY: a live entry of a loaded image's table.
    image + u64::from(unsafe { (*entry).BeginAddress })
}

/// A name the file's format can hold: frames are split at `;`.
fn clean(name: &str) -> String {
    name.replace(';', ",").replace(['\n', '\r'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// dbghelp is for one thread at a time: its tests take turns.
    static DBGHELP: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[inline(never)]
    fn a_function_of_ours() -> u64 {
        std::hint::black_box(a_function_of_ours as fn() -> u64 as usize as u64)
    }

    #[test]
    fn our_functions_and_the_titles_are_named_by_function() {
        let _turn = DBGHELP.lock().unwrap_or_else(|e| e.into_inner());
        let at = a_function_of_ours() + 3;
        let mut namer = Namer::new(None);
        let name = namer.name(at);
        assert!(
            name.contains("a_function_of_ours"),
            "{name} (dbghelp {}, error {})",
            namer.symbols,
            std::io::Error::last_os_error()
        );
        // Another address of the same function, the same name.
        assert_eq!(namer.name(function_of(at)), name);
        // As the title's: the image range wins over the symbols.
        let start = function_of(at) as usize;
        let mut namer = Namer::new(Some((start - 0x1000, 0x10_0000)));
        assert_eq!(namer.name(at), "title+0x1000");
        assert_eq!(clean("a;b\nc"), "a,b c");
    }

    #[inline(never)]
    fn spin_until(stop: &std::sync::atomic::AtomicBool) {
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            std::hint::spin_loop();
        }
    }

    #[test]
    fn a_busy_thread_is_found_in_its_function() {
        let _turn = DBGHELP.lock().unwrap_or_else(|e| e.into_inner());
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let spinner = {
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("spinner".into())
                .spawn(move || spin_until(&stop))
                .unwrap()
        };
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("profile.txt");
        let start = Instant::now();
        profile(
            (
                Duration::ZERO,
                Duration::from_millis(400),
                Duration::from_millis(2),
                file.to_string_lossy().into_owned(),
            ),
            start,
            || 7,
        );
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        spinner.join().unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        let id = text
            .lines()
            .find(|l| l.starts_with("thread ") && l.ends_with(" spinner"))
            .and_then(|l| l.split(' ').nth(1))
            .expect("the spinner's thread line")
            .to_string();
        let in_spin: u64 = text
            .lines()
            .filter_map(|l| l.strip_prefix("stack "))
            .filter(|l| l.starts_with(&format!("{id} 7 ")))
            .filter(|l| l.contains("spin_until"))
            .map(|l| l.split(' ').nth(2).unwrap().parse::<u64>().unwrap())
            .sum();
        assert!(
            in_spin > 20,
            "samples in spin_until: {in_spin}
{text}"
        );
    }

    #[test]
    fn what_is_asked_is_read_whole_or_not_at_all() {
        assert_eq!(
            asked("150, 160.5,5,D:\\a b,c.txt"),
            Some((
                Duration::from_secs(150),
                Duration::from_millis(160_500),
                Duration::from_millis(5),
                "D:\\a b,c.txt".to_string()
            ))
        );
        assert_eq!(asked("150,160,5"), None);
        assert_eq!(asked("160,150,5,x"), None);
        assert_eq!(asked("a,160,5,x"), None);
        assert_eq!(asked("-1,160,5,x"), None);
        assert_eq!(asked("1,160,0,x"), None);
    }
}
