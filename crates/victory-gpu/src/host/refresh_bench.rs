//! A frame of refreshes with the numbers of the 51-minute session (2026-12-04, from its 2,500th
//! second on, `herramientas\logs\lineas.py`): some 700 refreshes a frame of copies in the card's
//! memory, ranges of about 2.7 MB, some 4,800 pages of 4 KiB written a frame in some 600 blocks of
//! 64 KiB, in some 43 submissions. There: 44 ms of all threads, 18 of them asking, for 32 MB
//! copied, which leaves some 36 us a refresh that neither the asking nor the copying explains.
//!
//! `cargo test -p victory-gpu --release --lib refresh_like_the_game -- --ignored --nocapture`;
//! `VICTORY_BENCH_FRAMES=<n>` (12) for more frames, as for a profiler; `VICTORY_BENCH_TRIM=1` takes
//! the process's pages out of its working set before every submission (as a PC short of memory
//! does: the session had 0.77 of the 2.18 GB of the copies' CPU sides in memory);
//! `VICTORY_BENCH_WRITERS=<n>` adds threads writing into the copies' title memory all along. Four
//! of them give the session's cost with no trimming (2026-12-04: asking 6 -> 46 ms a frame, 7 -> 21 us
//! a refresh besides); a PC short of memory, with another process holding all but 0.4 GB, gives
//! none: Windows keeps the pages used every frame.

use super::{Random, Shadow, memory, submission, title};
use std::sync::Arc;

/// Copies, and the bytes of each.
const COPIES: usize = 320;
const EACH: usize = 44 * super::PAGE;
/// Submissions a frame, refreshes in each, pages of 4 KiB written between two.
const SUBMISSIONS: usize = 43;
const REFRESHES: usize = 16;
const WRITTEN: usize = 112;

#[test]
#[ignore]
fn refresh_like_the_game() {
    let _one = crate::watch::test_books::one_at_a_time();
    let frames: usize = std::env::var("VICTORY_BENCH_FRAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(12).max(3);
    use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let trim = std::env::var_os("VICTORY_BENCH_TRIM").is_some_and(|v| v == "1");
    crate::watch::bench_switches(true);
    let mut random = Random(0x5151_2026_1204_0001);
    let views = title(COPIES * EACH, true);
    // SAFETY: the test's own memory.
    unsafe { std::ptr::write_bytes(views as *mut u8, 1, COPIES * EACH) };
    // `VICTORY_BENCH_LOCK=sides|title|both`: those pages locked in the working set.
    let lock = std::env::var("VICTORY_BENCH_LOCK").unwrap_or_default();
    if !lock.is_empty() && lock != "late2" {
        use windows_sys::Win32::System::Threading::SetProcessWorkingSetSize;
        // SAFETY: a plain call on this process: room for what is locked.
        assert!(unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), 3 * COPIES * EACH, 4 * COPIES * EACH) } != 0);
    }
    let locked = |at: usize, what: &str| {
        if lock == what || lock == "both" {
            use windows_sys::Win32::System::Memory::VirtualLock;
            // SAFETY: the test's own memory, committed.
            assert!(unsafe { VirtualLock(at as *const _, EACH) } != 0, "VirtualLock {what}");
        }
    };
    let copies: Vec<(Arc<Shadow>, usize, usize)> = (0..COPIES)
        .map(|i| {
            let at = views + i * EACH;
            let side = memory(EACH);
            // SAFETY: the test's own memory.
            unsafe { std::ptr::write_bytes(side, 0, EACH) };
            locked(side as usize, "sides");
            locked(at, "title");
            (Shadow::unbacked(at as u64, side, EACH as u64, true), at, EACH)
        })
        .collect();
    // Every copy taken once, as the world's first frames do.
    for part in copies.chunks(64) {
        submission(part, 2);
    }
    if lock == "late2" {
        crate::keep::MOST_IN_TEST.with(|m| m.set(Some(4096)));
        for (copy, ..) in &copies {
            assert!(crate::keep::lock(copy.card_data(), EACH));
        }
    }
    if lock == "late" {
        use windows_sys::Win32::System::Memory::VirtualLock;
        for (copy, ..) in &copies {
            // SAFETY: the copies' own sides, committed.
            assert!(unsafe { VirtualLock(copy.card_data().cast(), EACH) } != 0);
        }
    }
    let paths = &crate::shadow::REFRESH_PATHS;
    let asked = &crate::shadow::WATCH_ASKED;
    let load = |a: &std::sync::atomic::AtomicU64| a.load(std::sync::atomic::Ordering::Relaxed) as f64;
    let (mut wall, mut cpu, mut asking, mut copied, mut count) = (0f64, 0f64, 0f64, 0f64, 0f64);
    // `VICTORY_BENCH_WRITERS=<n>`: as many threads writing a u64 into a random page of the copies'
    // title memory every 20 us all along, as the game's threads do while we refresh.
    let writers: usize = std::env::var("VICTORY_BENCH_WRITERS").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let written = std::sync::atomic::AtomicU64::new(0);
    std::thread::scope(|scope| {
    for w in 0..writers {
        let (stop, written) = (&stop, &written);
        scope.spawn(move || {
            let mut random = Random(0x7777_0000_0000_0001 + w as u64 * 0x1_0000_0001);
            let mut n = 0u64;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let at = views + random.below(COPIES * EACH / 4096) * 4096 + random.below(512) * 8;
                // SAFETY: the test's own memory.
                unsafe { (at as *mut u64).write_volatile(n) };
                n += 1;
                let until = std::time::Instant::now() + std::time::Duration::from_micros(20);
                while std::time::Instant::now() < until {
                    std::hint::spin_loop();
                }
            }
            written.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
        });
    }
    for frame in 0..frames {
        let before = [load(&paths[0][0]), load(&paths[0][2]), load(&paths[0][3]), load(&asked[1])];
        let mut took = 0f64;
        for s in 0..SUBMISSIONS {
            for _ in 0..WRITTEN {
                // A u64 in a random 4 KiB page of the copies' title memory.
                let page = random.below(COPIES * EACH / 4096);
                let at = views + page * 4096 + random.below(512) * 8;
                // SAFETY: the test's own memory.
                unsafe { (at as *mut u64).write_volatile((frame * SUBMISSIONS + s) as u64) };
            }
            let ranges: Vec<_> = (0..REFRESHES).map(|_| copies[random.below(COPIES)].clone()).collect();
            if trim {
                // SAFETY: plain calls on this process.
                unsafe { K32EmptyWorkingSet(GetCurrentProcess()) };
            }
            let started = std::time::Instant::now();
            submission(&ranges, 2);
            took += started.elapsed().as_secs_f64() * 1e3;
            for (copy, ..) in &ranges {
                copy.take_dirty();
            }
        }
        if frame >= 2 {
            wall += took;
            count += load(&paths[0][0]) - before[0];
            copied += load(&paths[0][2]) - before[1];
            cpu += (load(&paths[0][3]) - before[2]) / 1e3;
            asking += (load(&asked[1]) - before[3]) / 1e3;
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    if writers > 0 {
        println!("{writers} writers: {} writes in all", written.load(std::sync::atomic::Ordering::Relaxed));
    }
    crate::watch::bench_switches(false);
    let n = (frames - 2) as f64;
    if crate::shadow::refresh_top() {
        // (All frames: the first two are a small part of many.)
        let s = crate::watch::split_taken().map(|v| v as f64 / frames as f64);
        let ms = |ns: f64| ns / 1e6;
        println!(
            "asking a frame: {:.0} calls, {:.2} ms; {:.0} by the asking ahead, {:.0} by the published bits; holding {:.2} ms; kernel {:.2} ms in {:.0}; guards {:.2} ms in {:.0};              journal {:.2} ms; {:.0} pages written; guarding again {:.2} ms in {:.0}; guards' lock {:.2} ms",
            s[0], ms(s[9]), s[1], s[2], ms(s[3]), ms(s[4]), s[5], ms(s[6]), s[7], ms(s[8]), s[10], ms(s[12]), s[13], ms(s[15]),
        );
    }
    let locked = crate::keep::LOCKED.each_ref().map(|a| a.load(std::sync::atomic::Ordering::Relaxed));
    println!("VICTORY_LOCK_SIDES: {} MB locked now, {} sides locked, {} refused", locked[0] >> 20, locked[1], locked[2]);
    // SAFETY: a plain call on this process.
    unsafe { K32EmptyWorkingSet(GetCurrentProcess()) };
    let samples: Vec<_> =
        copies.iter().flat_map(|(copy, ..)| crate::residency::samples(copy.card_data() as usize, EACH as u64, 4096)).collect();
    println!("sides in the working set after emptying it: {} of {} MB", crate::residency::resident_bytes(&samples).unwrap_or(0) >> 20, (COPIES * EACH) >> 20);
    println!(
        "VICTORY_BENCH_TRIM {trim}, VICTORY_BENCH_LOCK {lock:?}, VICTORY_DIRTY_BATCH {}: a frame {:.2} ms of the submitting thread; refreshes by the watch {:.0}, {:.1} MB copied, {:.2} ms of all \
         threads, {:.2} of them asking; {:.1} us a refresh besides the asking",
        std::env::var("VICTORY_DIRTY_BATCH").unwrap_or_default(),
        wall / n,
        count / n,
        copied / n / (1 << 20) as f64,
        cpu / n,
        asking / n,
        (cpu - asking) * 1e3 / count.max(1.0),
    );
}
