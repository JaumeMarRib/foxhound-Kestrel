//! Names the title's threads by where they start: `title+<rva>` (`VICTORY_NAME_THREADS=0`: not).
//!
//! The title makes its threads with the host's `CreateThread` and names none of them, so a
//! monitor of the process (`herramientas\partidas\monitor.py`, Process Explorer) shows only
//! numbers, which change from run to run: in the user's 51-minute session of 2026-12-04 the
//! busiest thread of all, at 86 % of a core, was «sin nombre 34344», and no run could say which
//! of the title's threads it was. A thread's description is read by tools alone; the title's
//! code does not see it. Threads that have a description, or that start outside the title, are
//! left as they are.

use std::collections::HashSet;
use std::time::Duration;

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::System::Threading::{OpenThread, SetThreadDescription, THREAD_QUERY_INFORMATION, THREAD_SET_LIMITED_INFORMATION};

use crate::stacks::{name_of, other_threads, start_of};

/// How often new threads are looked for.
const EVERY: Duration = Duration::from_secs(5);

/// The name of a thread that starts at `start`, if that is in the title's image `[base, base + size)`.
fn title_name(start: usize, (base, size): (usize, usize)) -> Option<String> {
    (start >= base && start - base < size).then(|| format!("title+{:#x}", start - base))
}

/// Names the threads not looked at before (`seen`) that start in the title and have no name;
/// returns how many it named.
fn name_new(title: (usize, usize), seen: &mut HashSet<u32>) -> usize {
    let mut named = 0;
    for id in other_threads() {
        if !seen.insert(id) {
            continue;
        }
        // SAFETY: a thread of our own process, closed below.
        let handle = unsafe { OpenThread(THREAD_QUERY_INFORMATION | THREAD_SET_LIMITED_INFORMATION, 0, id) };
        if handle.is_null() {
            continue;
        }
        if let Some(name) = title_name(start_of(handle), title)
            && name_of(handle).is_empty()
        {
            let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
            // SAFETY: an open thread handle and a terminated string.
            if unsafe { SetThreadDescription(handle, wide.as_ptr()) } >= 0 {
                named += 1;
            }
        }
        // SAFETY: opened above.
        unsafe { CloseHandle(handle) };
    }
    named
}

/// Starts the thread that names the title's threads, once.
pub(crate) fn start(title: (usize, usize)) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    if std::env::var_os("VICTORY_NAME_THREADS").is_some_and(|v| v == "0") {
        return;
    }
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new().name("victory-thread-names".into()).spawn(move || {
            let mut seen = HashSet::new();
            let mut total = 0usize;
            loop {
                let named = name_new(title, &mut seen);
                if named > 0 {
                    total += named;
                    tracing::debug!(named, total, "title threads named by their start (VICTORY_NAME_THREADS=0: not)");
                }
                std::thread::sleep(EVERY);
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "no thread to name the title's threads");
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_start_in_the_title_is_named_by_its_offset() {
        assert_eq!(super::title_name(0x1_4000_1230, (0x1_4000_0000, 0x10_0000)).as_deref(), Some("title+0x1230"));
        assert_eq!(super::title_name(0x1_4010_0000, (0x1_4000_0000, 0x10_0000)), None);
        assert_eq!(super::title_name(0x1_3fff_ffff, (0x1_4000_0000, 0x10_0000)), None);
    }

    /// A thread that starts in the "title" (here: a range around our own spinner's start) and has
    /// no name gets one, once.
    #[test]
    fn an_unnamed_thread_of_the_title_is_named() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use windows_sys::Win32::System::Threading::{CreateThread, WaitForSingleObject};
        static STOP: AtomicBool = AtomicBool::new(false);
        unsafe extern "system" fn spin(_: *mut core::ffi::c_void) -> u32 {
            while !STOP.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            0
        }
        // SAFETY: a plain thread of our own, waited for below.
        let unnamed = unsafe { CreateThread(std::ptr::null(), 0, Some(spin), std::ptr::null(), 0, std::ptr::null_mut()) };
        assert!(!unnamed.is_null());
        let start = spin as *const () as usize;
        let title = (start - 0x100, 0x1000);
        let mut seen = std::collections::HashSet::new();
        assert!(super::name_new(title, &mut seen) >= 1);
        assert_eq!(super::name_of(unnamed), "title+0x100");
        // Looked at once: not again.
        assert_eq!(super::name_new(title, &mut seen), 0);
        STOP.store(true, Ordering::Relaxed);
        // SAFETY: made above.
        unsafe {
            WaitForSingleObject(unnamed, 5000);
            super::CloseHandle(unnamed);
        }
    }
}
