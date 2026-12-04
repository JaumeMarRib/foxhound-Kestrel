//! A frame of guard faults as the user's 51-minute session of 2026-12-04 had them, on this
//! machine: what the title's threads spend in write faults and what the refresh's askings
//! spend, with the page-by-page faults (`VICTORY_GUARD_PAGES`) and what goes with them on and
//! off. Run with `cargo test -p victory-gpu --release guard_frame -- --ignored --nocapture`,
//! alone on an idle PC (it is timing).
//!
//! In that session, late on, a frame had 3,357 pages opened one by one and 486 blocks opened
//! whole by faults, and the askings told of 1,171 blocks (`log play_1204_115721`). Here: 1,170
//! blocks of view memory, the same ones written every frame by eight threads, half of them in
//! one page, three in ten in three pages and two in ten in twelve (past `PAGES_MOST`): some
//! 3.0 pages opened alone a block and 234 blocks opened whole, with faults one by one. One
//! thread asks about each block once a frame (`VICTORY_BENCH_ASKS=<n>`: n times), while the
//! writers write, as the refresh does. `VICTORY_BENCH_SET` names one setting of the switches.
//!
//! What it found on the 5900X (2026-12-04, means of a run, per frame): the played package
//! (pages, `PAGES_HOT_MS=50`, rest 3 ms) 32 ms of the writers' threads in faults; `PAGES_HOT_MS`
//! 500, 12 ms; with `VICTORY_GUARD_REST` 20/100/300 ms besides, 15/8/3 ms, but with 4 askings a
//! frame 61/73/82 MB told against 50 (each resting page is told at every asking). Concurrent
//! changes of protection go one at a time in the process: a fault 2.7 us alone, 22 us with eight
//! threads doing the same, 4 KiB or 64 KiB alike (`scratchpad vp5.rs`).

use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Barrier, atomic::AtomicU64};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
};

use super::{KERNEL_PAGE, PAGE, writes};

const BLOCKS: usize = 1170;
const WRITERS: usize = 8;
const FRAMES: usize = 60;
/// Frames not counted, while the guards settle.
const FIRST: usize = 10;
/// Writes over 1 us (faults) and over 20 us: how many, and their ns.
static SLOW: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

const FRAME: Duration = Duration::from_millis(33);

/// The 4 KiB pages of `block` the title writes every frame.
fn pages_of(block: usize) -> &'static [usize] {
    match block % 10 {
        0..=4 => &[5],
        5..=7 => &[1, 7, 13],
        _ => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
    }
}

/// What one setting cost a frame, in the mean over the frames counted.
#[derive(Debug, Default)]
struct Cost {
    /// Of all the writers' threads together, ms (the faults, nearly all of it).
    writers_ms: f64,
    /// The asking thread, ms.
    asking_ms: f64,
    /// The pages the askings told, and of them the 4 KiB parts to copy again.
    blocks_told: f64,
    parts_told: f64,
    /// Pages opened alone, and blocks opened whole, by faults.
    pages_opened: f64,
    whole_opened: f64,
}

struct Setting {
    name: &'static str,
    pages: bool,
    pages_hot_ms: u32,
    learn: u32,
    hot: Duration,
    rest: Duration,
    unlocked: bool,
    /// `VICTORY_PAGE_KEEP`, ms.
    keep: u32,
    /// `VICTORY_KNOWN_OPEN`.
    known: bool,
}

fn run(view: usize, s: &Setting) -> Cost {
    super::LEARN_IN_TEST.store(s.learn, Relaxed);
    super::PAGES_HOT_MS_IN_TEST.store(s.pages_hot_ms, Relaxed);
    super::PAGE_KEEP_IN_TEST.store(s.keep, Relaxed);
    super::KNOWN_OPEN_IN_TEST.store(s.known, Relaxed);
    super::PAGE_KEPT_UNTIL.iter().for_each(|l| l.store(0, Relaxed));
    super::LEARNED.iter().for_each(|l| l.store(0, Relaxed));
    super::PAGES_HOT.iter().for_each(|l| l.store(0, Relaxed));
    let writing = AtomicU64::new(0);
    SLOW.iter().for_each(|a| a.store(0, Relaxed));
    let (asking, told, parts) = (AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0));
    let start = Barrier::new(WRITERS + 1);
    let end = Barrier::new(WRITERS + 1);
    let counted = |frame: usize| frame >= FIRST;
    let opened_before = [super::GUARD_PAGES[0].load(Relaxed), super::GUARD_PAGES[1].load(Relaxed)];
    let mut opened_at_first = opened_before;
    std::thread::scope(|scope| {
        for t in 0..WRITERS {
            let (writing, start, end) = (&writing, &start, &end);
            scope.spawn(move || {
                super::HOT_IN_TEST.set(s.hot);
                super::UNLOCKED_IN_TEST.set(s.unlocked);
                super::PAGES_IN_TEST.set(s.pages);
                for frame in 0..FRAMES {
                    start.wait();
                    let began = Instant::now();
                    // `VICTORY_BENCH_SHARED=1`: every writer writes every block, each its own word.
                    let shared = std::env::var_os("VICTORY_BENCH_SHARED").is_some_and(|v| v == "1");
                    let (from, step) = if shared { (0, 1) } else { (t, WRITERS) };
                    for block in (from..BLOCKS).step_by(step) {
                        for &page in pages_of(block) {
                            let at = view + block * PAGE + page * KERNEL_PAGE + 64 + if shared { t * 8 } else { 0 };
                            let one = Instant::now();
                            // SAFETY: the view of our own section, this word this thread's alone.
                            unsafe { (at as *mut u64).write_volatile(frame as u64) };
                            let ns = one.elapsed().as_nanos() as u64;
                            if counted(frame) && ns > 1_000 {
                                SLOW[usize::from(ns > 20_000)].fetch_add(1, Relaxed);
                                SLOW[2 + usize::from(ns > 20_000)].fetch_add(ns, Relaxed);
                            }
                        }
                    }
                    if counted(frame) {
                        writing.fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
                    }
                    end.wait();
                }
            });
        }
        super::REST_IN_TEST.set(s.rest);
        super::PAGES_IN_TEST.set(s.pages);
        super::UNLOCKED_IN_TEST.set(s.unlocked);
        super::HOT_IN_TEST.set(s.hot);
        let mut taken = vec![0u64; BLOCKS];
        for frame in 0..FRAMES {
            if frame == FIRST {
                opened_at_first = [super::GUARD_PAGES[0].load(Relaxed), super::GUARD_PAGES[1].load(Relaxed)];
            }
            let frame_began = Instant::now();
            start.wait();
            let began = Instant::now();
            let (mut n_told, mut n_parts) = (0u64, 0u64);
            // `VICTORY_BENCH_ASKS=<n>`: each block asked about n times a frame (the game's refreshes
            // take the same ranges many times a frame).
            let asks: usize = std::env::var("VICTORY_BENCH_ASKS").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
            for block in (0..asks).flat_map(|_| 0..BLOCKS) {
                let last = &mut taken[block];
                let at = view + block * PAGE;
                let Some((now, written)) = writes(at, at + PAGE, true) else { panic!("a view") };
                if let Some(&(page, _)) = written.iter().find(|w| w.1 > *last) {
                    n_told += 1;
                    n_parts += u64::from(super::parts_written(&[(page, *last)])[0].count_ones());
                }
                *last = now.max(*last);
            }
            if counted(frame) {
                asking.fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
                told.fetch_add(n_told, Relaxed);
                parts.fetch_add(n_parts, Relaxed);
            }
            end.wait();
            if let Some(rest) = FRAME.checked_sub(frame_began.elapsed()) {
                std::thread::sleep(rest);
            }
        }
    });
    super::LEARN_IN_TEST.store(0, Relaxed);
    super::PAGES_HOT_MS_IN_TEST.store(0, Relaxed);
    super::PAGE_KEEP_IN_TEST.store(0, Relaxed);
    super::KNOWN_OPEN_IN_TEST.store(false, Relaxed);
    super::REST_IN_TEST.set(Duration::ZERO);
    super::PAGES_IN_TEST.set(false);
    super::UNLOCKED_IN_TEST.set(false);
    super::HOT_IN_TEST.set(Duration::ZERO);
    let n = (FRAMES - FIRST) as f64;
    let ms = |a: &AtomicU64| a.load(Relaxed) as f64 / 1e6 / n;
    Cost {
        writers_ms: ms(&writing),
        asking_ms: ms(&asking),
        blocks_told: told.load(Relaxed) as f64 / n,
        parts_told: parts.load(Relaxed) as f64 / n,
        pages_opened: (super::GUARD_PAGES[0].load(Relaxed) - opened_at_first[0]) as f64 / n,
        whole_opened: (super::GUARD_PAGES[1].load(Relaxed) - opened_at_first[1]) as f64 / n,
    }
}

/// A section of our own, mapped once as the title's view memory.
fn view() -> usize {
    // SAFETY: a section and a view of our own, kept for the test's run.
    unsafe {
        let len = BLOCKS * PAGE;
        let section =
            CreateFileMappingW(-1isize as _, std::ptr::null(), PAGE_READWRITE, 0, len as u32, std::ptr::null());
        assert!(!section.is_null());
        crate::title_memory_section(section as usize, len as u64, true);
        let at = MapViewOfFile(section, FILE_MAP_WRITE, 0, 0, len).Value as usize;
        assert!(at != 0 && at.is_multiple_of(PAGE));
        super::title_memory_remapped(at, len);
        crate::title_memory_view(at, len, section as usize, 0);
        at
    }
}

/// Last of the handlers: a write fault the watch let through, said with what its block is.
fn tell_lost_faults() {
    use windows_sys::Win32::System::Diagnostics::Debug::{AddVectoredExceptionHandler, EXCEPTION_POINTERS};
    use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
    unsafe extern "system" fn lost(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the record the system passes.
        let r = unsafe { &*(*info).ExceptionRecord };
        if r.ExceptionCode as u32 == 0xC000_0005 && r.NumberParameters >= 2 {
            let at = r.ExceptionInformation[1];
            let block = at / PAGE;
            let mut m: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            // SAFETY: a query of our own address space.
            unsafe { VirtualQuery(at as *const _, &mut m, std::mem::size_of_val(&m)) };
            let bit = |b: &super::Bits| b.any(block, block + 1);
            eprintln!(
                "LOST FAULT write={} at {at:#x} (block {block:#x}, part {}): protect {:#x} region {:#x}+{:#x}; protected {} partly {} opening {} open_done {} published {} aliased {} told {} beside {}; learned {} hot {}; thread {:?}",
                r.ExceptionInformation[0],
                at % PAGE / KERNEL_PAGE,
                m.Protect,
                m.BaseAddress as usize,
                m.RegionSize,
                bit(&super::PROTECTED),
                bit(&super::PARTLY),
                bit(&super::OPENING),
                bit(&super::OPEN_DONE),
                bit(&super::PUBLISHED),
                bit(&super::ALIASED),
                bit(&super::TOLD),
                bit(&super::BESIDE),
                super::learned(block, super::pages_clock()),
                super::is_hot(block),
                std::thread::current().name(),
            );
        }
        0
    }
    // SAFETY: a handler that only reads.
    unsafe { AddVectoredExceptionHandler(0, Some(lost)) };
}

#[test]
#[ignore]
fn guard_frame() {
    let _one = super::test_books::one_at_a_time();
    super::install();
    tell_lost_faults();
    let view = view();
    let ms = Duration::from_millis;
    // The package the user plays (`jugar-pulido.ps1`, tanda A of `concurso.ps1`): GUARD_HOT=50,
    // FAULT_UNLOCKED=1, the rest of 3 ms, GUARD_PAGES=1 with GUARD_PAGES_HOT_MS=50.
    let base = |name, pages, pages_hot_ms, learn| Setting { name, pages, pages_hot_ms, learn, hot: ms(50), rest: ms(3), unlocked: true, keep: 0, known: false };
    let settings = [
        base("whole blocks (GUARD_PAGES off)", false, 0, 0),
        base("pages", true, 0, 0),
        base("pages, PAGES_HOT_MS=50 (played)", true, 50, 0),
        base("pages, PAGES_HOT_MS=50, LEARN=2", true, 50, 2),
        base("pages, PAGES_HOT_MS=50, LEARN=1", true, 50, 1),
        Setting { name: "whole blocks, no GUARD_HOT", hot: Duration::ZERO, ..base("", false, 0, 0) },
        Setting { name: "played, GUARD_HOT=200", hot: ms(200), ..base("", true, 50, 0) },
        Setting { name: "played, GUARD_HOT=500", hot: ms(500), ..base("", true, 50, 0) },
        Setting { name: "pages, PAGES_HOT_MS=500, GUARD_HOT=500", hot: ms(500), ..base("", true, 500, 0) },
        Setting { name: "whole blocks, GUARD_HOT=500", hot: ms(500), ..base("", false, 0, 0) },
        Setting { name: "pages, no GUARD_HOT, no rest", hot: Duration::ZERO, rest: Duration::ZERO, ..base("", true, 0, 0) },
    ];
    // `VICTORY_BENCH_SET=<pages 0|1>,<pages_hot_ms>,<learn>,<hot ms>,<rest us>[,<page keep ms>[,<known open 0|1>]]`: that setting alone.
    let custom: Option<Setting> = std::env::var("VICTORY_BENCH_SET").ok().map(|v| {
        let n: Vec<u64> = v.split(',').map(|x| x.trim().parse().unwrap()).collect();
        Setting {
            name: "VICTORY_BENCH_SET",
            pages: n[0] != 0,
            pages_hot_ms: n[1] as u32,
            learn: n[2] as u32,
            hot: ms(n[3]),
            rest: Duration::from_micros(n[4]),
            unlocked: true,
            keep: n.get(5).map_or(0, |&k| k as u32),
            known: n.get(6).is_some_and(|&k| k != 0),
        }
    });
    let settings: Vec<Setting> = match custom {
        Some(s) => vec![s],
        None => settings.into_iter().collect(),
    };
    // `VICTORY_BENCH_ONLY=<i>`: that setting alone.
    let only: Option<usize> = std::env::var("VICTORY_BENCH_ONLY").ok().and_then(|v| v.trim().parse().ok());
    for s in settings.iter().enumerate().filter(|(i, _)| only.is_none_or(|o| o == *i)).map(|(_, s)| s) {
        // Twice, the first to settle what the setting before left.
        run(view, s);
        #[cfg(feature = "diagnostics")]
        super::FAULTS.iter().for_each(|f| f.store(0, Relaxed));
        super::WATCH_SPLIT.iter().for_each(|f| f.store(0, Relaxed));
        super::SITE_STATS.iter().flatten().flatten().for_each(|f| f.store(0, Relaxed));
        super::IS_VIEW_IN_TEST.iter().for_each(|f| f.store(0, Relaxed));
        let c = run(view, s);
        {
            let f = (FRAMES - FIRST) as f64;
            let [n, ns] = [0, 1].map(|k| super::IS_VIEW_IN_TEST[k].load(Relaxed) as f64 / f);
            println!("    is_view a frame: {n:.0} calls, {:.2} ms", ns / 1e6);
        }
        if super::guards_top() {
            // The guards' lock by where it was taken (`VICTORY_GUARDS_TOP=1`), per frame: taken,
            // waited and held ms, the costliest first.
            let mut rows: Vec<(u64, String)> = Vec::new();
            for (slot, at) in super::SITE_LINES.iter().enumerate() {
                let line = at.load(Relaxed);
                let mut cost = 0;
                let mut parts = Vec::new();
                for who in 0..3 {
                    let [n, wait, held, _] = [0, 1, 2, 3].map(|k| super::SITE_STATS[slot][who][k].swap(0, Relaxed));
                    if n > 0 {
                        cost += wait + held;
                        let f = (FRAMES - FIRST) as f64;
                        parts.push(format!("{who}: {:.0}x wait {:.2} held {:.2}", n as f64 / f, wait as f64 / 1e6 / f, held as f64 / 1e6 / f));
                    }
                }
                if cost > 0 {
                    rows.push((cost, format!("watch.rs:{line} [{}]", parts.join(", "))));
                }
            }
            rows.sort_by_key(|r| std::cmp::Reverse(r.0));
            for r in rows.iter().take(6) {
                println!("    lock at {}", r.1);
            }
        }
        if crate::shadow::refresh_top() {
            let w: [f64; 16] = std::array::from_fn(|i| super::WATCH_SPLIT[i].load(Relaxed) as f64 / (FRAMES - FIRST) as f64);
            println!(
                "    asking a frame: {:.0} calls {:.2} ms; hold {:.2} ms; kernel {:.2} ms; guards {:.2} ms in {:.0}; journal {:.2} ms; guarding again {:.2} ms in {:.0} calls, {:.0} blocks; guards' lock {:.2} ms",
                w[0], w[9] / 1e6, w[3] / 1e6, w[4] / 1e6, w[6] / 1e6, w[7], w[8] / 1e6, w[12] / 1e6, w[13], w[14], w[15] / 1e6
            );
        }
        #[cfg(feature = "diagnostics")]
        {
            let f: [f64; 6] = std::array::from_fn(|i| super::FAULTS[i].load(Relaxed) as f64 / (FRAMES - FIRST) as f64);
            println!(
                "    faults a frame: under the lock {:.0} (waited {:.2} ms, held {:.2} ms); without it {:.0} ({:.2} ms); the locked way after all {:.0}",
                f[0], f[1] / 1e6, f[2] / 1e6, f[3], f[4] / 1e6, f[5]
            );
        }
        let n = (FRAMES - FIRST) as f64;
        let slow: [f64; 4] = std::array::from_fn(|i| SLOW[i].load(Relaxed) as f64 / n);
        println!(
            "{:<40} writers {:6.2} ms  asking {:6.2} ms  told {:5.0} blocks, {:6.0} parts ({:5.1} MB)  opened {:5.0} pages, {:4.0} whole; faults {:5.0} of {:5.1} us, {:4.0} over 20 us of {:6.1} us",
            s.name,
            c.writers_ms,
            c.asking_ms,
            c.blocks_told,
            c.parts_told,
            c.parts_told * 4096.0 / 1e6,
            c.pages_opened,
            c.whole_opened,
            slow[0],
            slow[2] / slow[0].max(1.0) / 1e3,
            slow[1],
            slow[3] / slow[1].max(1.0) / 1e3,
        );
    }
    // SAFETY: mapped above; nothing reads it after.
    unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: view as *mut _ }) };
}
