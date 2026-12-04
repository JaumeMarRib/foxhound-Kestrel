//! The CPU sides of copies refreshed often kept in the working set (`VICTORY_LOCK_SIDES=<MB>`;
//! off unless given).
//!
//! In the 51-minute session (2026-12-04) the PC had about 1 GB free, 0.77 of the 2.18 GB of the
//! two-sided copies' CPU sides were in the working set, and a refresh cost some 36 us besides its
//! asking. The refresh bench (`host::refresh_tests::game_like`) costs 7.6 us so with its pages
//! where they are and 33 us with the working set emptied before every submission (`VICTORY_BENCH_TRIM=1`),
//! 19.5 us with the CPU sides locked: a page taken out of the working set comes back through a
//! fault, under the process's memory lock that every protection change and every guard's fault
//! take as well.
//!
//! A copy's side is locked ([`VirtualLock`]) at its [`HOT`]th refresh while the locked bytes stay
//! under the MB given, with the process's least working set raised by as much, so that Windows
//! takes from the rest of the process (the title's memory) what it must take. When the copy goes,
//! so does its lock ([`unlocked`]). If Windows refuses (no room), nothing more is locked.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The refreshes after which a copy's side is locked: one of the world's first frames is not.
pub(crate) const HOT: u32 = 8;

/// Bytes locked now, sides locked since the start, and refused.
pub(crate) static LOCKED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// Set once Windows refused: nothing more is tried.
static REFUSED: AtomicBool = AtomicBool::new(false);

/// The bytes that may be locked (`VICTORY_LOCK_SIDES`, MB; 0: off).
pub(crate) fn most() -> u64 {
    #[cfg(test)]
    if let Some(mb) = MOST_IN_TEST.with(std::cell::Cell::get) {
        return mb << 20;
    }
    static MOST: OnceLock<u64> = OnceLock::new();
    *MOST.get_or_init(|| {
        let mb = std::env::var("VICTORY_LOCK_SIDES").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0);
        if mb > 0 {
            tracing::info!(mb, "CPU sides of copies refreshed often kept in the working set (VICTORY_LOCK_SIDES)");
        }
        mb << 20
    })
}

/// Tests that lock or count locks, one at a time ([`LOCKED`] and the working set are the process's).
#[cfg(test)]
pub(crate) static TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
thread_local! {
    /// [`most`] for this thread, in MB, whatever the switch says.
    pub(crate) static MOST_IN_TEST: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    /// [`title_too`] for this thread, whatever the switch says.
    pub(crate) static TITLE_IN_TEST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether the title memory a locked side copies is locked with it, under the same [`most`]
/// (`VICTORY_LOCK_TITLE=1`; off unless set). The refresh bench, its working set emptied before
/// every submission: 19.5 us a refresh with the sides locked, 11 with the title's pages too. A
/// view the title unmaps takes its lock with it; unlocking it later is refused, which is all.
pub(crate) fn title_too() -> bool {
    #[cfg(test)]
    if let Some(on) = TITLE_IN_TEST.with(std::cell::Cell::get) {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_LOCK_TITLE"))
}

/// The process's least and most working set grown (or shrunk) by `delta` bytes, as soft limits.
fn grow_working_set(delta: i64) -> bool {
    use windows_sys::Win32::System::Memory::{GetProcessWorkingSetSizeEx, SetProcessWorkingSetSizeEx};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    const MIN_DISABLE: u32 = 0x2; // QUOTA_LIMITS_HARDWS_MIN_DISABLE
    const MAX_DISABLE: u32 = 0x8; // QUOTA_LIMITS_HARDWS_MAX_DISABLE
    // (Read, grown and set by one thread at a time: the refreshes lock from several.)
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (mut min, mut max, mut flags) = (0usize, 0usize, 0u32);
    // SAFETY: plain calls on this process with our out values.
    unsafe {
        if GetProcessWorkingSetSizeEx(GetCurrentProcess(), &mut min, &mut max, &mut flags) == 0 {
            return false;
        }
        let min = (min as i64 + delta).max(1 << 20) as usize;
        // The most never comes down to near the least: Windows trims toward it when memory is
        // short (in the refresh bench a most of the least and 64 MB cost 10 ms a frame), and the
        // process holds some 16 GB. The PC's memory, as a soft limit, is no limit.
        let all = crate::residency::system_memory().map_or(0, |m| m[0] as usize);
        let max = max.max(all).max(min + (64 << 20));
        SetProcessWorkingSetSizeEx(GetCurrentProcess(), min, max, MIN_DISABLE | MAX_DISABLE) != 0
    }
}

/// Locks `[at, at + len)`, a copy's CPU side, if there is room under [`most`]. Whether it did.
pub(crate) fn lock(at: *const u8, len: usize) -> bool {
    lock_as(at, len, true)
}

/// [`lock`] of the title memory a locked side copies ([`title_too`]): a refusal there (a view
/// not all mapped) stops nothing else.
pub(crate) fn lock_title(at: *const u8, len: usize) -> bool {
    lock_as(at, len, false)
}

fn lock_as(at: *const u8, len: usize, side: bool) -> bool {
    use windows_sys::Win32::System::Memory::VirtualLock;
    let most = most();
    if most == 0 || len == 0 || REFUSED.load(Ordering::Relaxed) {
        return false;
    }
    let len64 = len as u64;
    if LOCKED[0].fetch_add(len64, Ordering::Relaxed) + len64 > most {
        LOCKED[0].fetch_sub(len64, Ordering::Relaxed);
        return false;
    }
    let grown = grow_working_set(len as i64);
    // SAFETY: the caller's committed, mapped memory.
    let locked = grown && unsafe { VirtualLock(at.cast(), len) } != 0;
    if grown && !locked {
        grow_working_set(-(len as i64));
    }
    if locked {
        LOCKED[1].fetch_add(1, Ordering::Relaxed);
    } else {
        LOCKED[0].fetch_sub(len64, Ordering::Relaxed);
        LOCKED[2].fetch_add(1, Ordering::Relaxed);
        if side && !REFUSED.swap(true, Ordering::Relaxed) {
            tracing::warn!(len, "a copy's CPU side could not be locked in the working set: none more will be (VICTORY_LOCK_SIDES)");
        }
    }
    locked
}

/// A side [`lock`] locked goes (its copy is let go): its lock with it, while it is still mapped.
/// Whether Windows took the lock off (not when the memory went first).
pub(crate) fn unlocked(at: *const u8, len: usize) -> bool {
    use windows_sys::Win32::System::Memory::VirtualUnlock;
    // SAFETY: the side this module locked, still mapped.
    let done = unsafe { VirtualUnlock(at.cast(), len) } != 0;
    #[cfg(test)]
    if !done {
        eprintln!("VirtualUnlock {at:?} {len}: {}", std::io::Error::last_os_error());
    }
    LOCKED[0].fetch_sub(len as u64, Ordering::Relaxed);
    grow_working_set(-(len as i64));
    done
}

#[cfg(test)]
mod tests {
    use super::MOST_IN_TEST;

    fn held(at: usize, len: usize) -> u64 {
        let samples: Vec<_> = crate::residency::samples(at, len as u64, 4096).collect();
        crate::residency::resident_bytes(&samples).unwrap()
    }

    /// [`held`] after emptying the working set, the least of a few tries: another test emptying it
    /// at the same time (`texture`) can make one fail.
    fn held_after_emptying(at: usize, len: usize) -> u64 {
        use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        (0..5)
            .map(|_| {
                // SAFETY: a plain call on this process.
                unsafe { K32EmptyWorkingSet(GetCurrentProcess()) };
                held(at, len)
            })
            .min()
            .unwrap()
    }

    /// A locked side stays in the working set when it is emptied; one not locked leaves it; the
    /// lock goes with [`super::unlocked`], and nothing is locked past [`super::most`].
    #[test]
    fn a_locked_side_stays_in_the_working_set() {
        use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let _one = super::TESTS.lock().unwrap_or_else(|e| e.into_inner());
        const LEN: usize = 4 << 20;
        // (The test's own memory, apart from the allocator's, touched whole and kept.)
        let side = |n: u8| {
            use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
            // SAFETY: a plain allocation, then written whole.
            unsafe {
                let at = VirtualAlloc(std::ptr::null(), LEN, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as *mut u8;
                assert!(!at.is_null());
                std::ptr::write_bytes(at, n, LEN);
                at as usize
            }
        };
        let (a, b, c) = (side(1), side(2), side(3));
        MOST_IN_TEST.with(|m| m.set(Some(9)));
        assert!(super::lock(a as *const u8, LEN));
        assert!(super::lock(c as *const u8, LEN));
        // (9 MB: a third does not fit.)
        assert!(!super::lock(b as *const u8, LEN));
        // SAFETY: a plain call on this process.
        unsafe { K32EmptyWorkingSet(GetCurrentProcess()) };
        assert_eq!(held(a, LEN), LEN as u64, "locked");
        assert_eq!(held(c, LEN), LEN as u64, "locked");
        assert!(held_after_emptying(b, LEN) < LEN as u64 / 2, "not locked");
        assert!(super::unlocked(a as *const u8, LEN));
        assert!(super::unlocked(c as *const u8, LEN));
        assert!(held_after_emptying(a, LEN) < LEN as u64 / 2, "unlocked");
        // A D3D12 buffer in the PC's memory, as copies' sides are, locks the same way.
        if let Some((_buffer, data)) = crate::host::host().and_then(|h| h.shared_buffer_now(LEN as u64)) {
            // SAFETY: the mapping, `LEN` bytes.
            unsafe { std::ptr::write_bytes(data, 7, LEN) };
            assert!(super::lock(data, LEN));
            // SAFETY: as above.
            unsafe { K32EmptyWorkingSet(GetCurrentProcess()) };
            assert_eq!(held(data as usize, LEN), LEN as u64, "a locked D3D12 buffer");
            super::unlocked(data, LEN);
        }
        MOST_IN_TEST.with(|m| m.set(None));
        assert_eq!(super::LOCKED[0].load(std::sync::atomic::Ordering::Relaxed), 0);
    }
}
