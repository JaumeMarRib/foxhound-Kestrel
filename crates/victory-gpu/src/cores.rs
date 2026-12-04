//! Which processors our own threads run on, where a processor has two kinds
//! of cores. `cpu_sets` and `keep_on_fast_cores` are fxceless/victory-fork's
//! (`framelog.rs`, commit 0b0074e0, GPL-3.0-or-later, as this).

/// The system's processor sets of group 0: each one's id, its efficiency
/// class (higher is faster) and which last level cache it is on.
fn cpu_sets() -> Vec<(u32, u8, u8)> {
    use windows_sys::Win32::System::SystemInformation::{GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut bytes = 0u32;
    // SAFETY: a size query, then the call into a buffer of that size.
    unsafe { GetSystemCpuSetInformation(std::ptr::null_mut(), 0, &mut bytes, GetCurrentProcess(), 0) };
    let mut buffer = vec![0u64; (bytes as usize).div_ceil(8).max(1)];
    // SAFETY: as above; the buffer holds `bytes` bytes, aligned for the records.
    let ok = unsafe { GetSystemCpuSetInformation(buffer.as_mut_ptr().cast(), bytes, &mut bytes, GetCurrentProcess(), 0) };
    let mut sets = Vec::new();
    let mut at = 0usize;
    while ok != 0 && at + size_of::<SYSTEM_CPU_SET_INFORMATION>() <= bytes as usize {
        // SAFETY: a record inside the buffer; each says its own size.
        let info = unsafe { &*(buffer.as_ptr().cast::<u8>().add(at).cast::<SYSTEM_CPU_SET_INFORMATION>()) };
        if info.Size == 0 {
            break;
        }
        // SAFETY: the record's type is CpuSet (the only one there is).
        let set = unsafe { &info.Anonymous.CpuSet };
        if set.Group == 0 {
            sets.push((set.Id, set.EfficiencyClass, set.LastLevelCacheIndex));
        }
        at += info.Size as usize;
    }
    sets
}

/// The sets of the fastest class, if there are slower ones too.
fn fast_of(sets: &[(u32, u8, u8)]) -> Vec<u32> {
    let best = sets.iter().map(|c| c.1).max().unwrap_or(0);
    let fast: Vec<u32> = sets.iter().filter(|c| c.1 == best).map(|c| c.0).collect();
    if fast.len() == sets.len() { Vec::new() } else { fast }
}

/// The sets of the first two last level caches, where the processor's cores
/// are all of one class and there are two or more such caches (the two dies of
/// a Ryzen 9 5900X): the one asked for the threads a frame waits for, then the
/// other. `second`: those threads get the second.
fn dies_of(sets: &[(u32, u8, u8)], second: bool) -> Option<(Vec<u32>, Vec<u32>)> {
    if !fast_of(sets).is_empty() {
        return None;
    }
    let mut caches: Vec<u8> = sets.iter().map(|c| c.2).collect();
    caches.sort_unstable();
    caches.dedup();
    let &[first, other, ..] = caches.as_slice() else { return None };
    let on = |cache: u8| sets.iter().filter(|c| c.2 == cache).map(|c| c.0).collect::<Vec<u32>>();
    let (first, other) = (on(first), on(other));
    Some(if second { (other, first) } else { (first, other) })
}

/// `VICTORY_DUAL_CCD` (local tuning, off unless asked): the threads a frame
/// waits for, and those they share their work with, are asked onto one die,
/// beside the cache lines they hand each other. `1` or `ccd1`: the second die;
/// `ccd0`: the first. `split` or `split0`: the same, and the threads ahead of
/// the frame (lists translated, textures) onto the other die. A preference of
/// the scheduler's, not an affinity: Windows does not promise to keep them there, nor says what it
/// does with them when the die is full.
struct Dies {
    lane: Vec<u32>,
    other: Vec<u32>,
    split: bool,
}

fn dies() -> Option<&'static Dies> {
    static DIES: std::sync::OnceLock<Option<Dies>> = std::sync::OnceLock::new();
    DIES.get_or_init(|| {
        let asked = std::env::var("VICTORY_DUAL_CCD").ok()?;
        let (second, split) = match asked.trim() {
            "1" | "ccd1" => (true, false),
            "ccd0" => (false, false),
            "split" | "split1" => (true, true),
            "split0" => (false, true),
            _ => return None,
        };
        let Some((lane, other)) = dies_of(&cpu_sets(), second) else {
            tracing::warn!("VICTORY_DUAL_CCD: no two last level caches of cores of one class");
            return None;
        };
        Some(Dies { lane, other, split })
    })
    .as_ref()
}

/// `VICTORY_FAST_CORES`: 0: no thread asks; 1: the threads a frame waits for
/// one by one; 2 (the default): the threads they share their work with too;
/// 3: those that work beside the rest as well (lists translated, descriptors
/// made): more threads by then than the fast cores run at a time, while the
/// slow ones stood idle.
fn stage() -> u32 {
    static STAGE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *STAGE.get_or_init(|| std::env::var("VICTORY_FAST_CORES").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(2))
}

/// Asks the system to run the calling thread, which a frame waits for, on
/// the fast cores only, where the processor has two kinds. That fork's submit
/// thread was found on a slow one in 1,529 looks of 24,021. (A selection of
/// processors is a preference the scheduler keeps unless nothing of it is
/// free.) The title's threads are not asked for.
pub(crate) fn keep_on_fast_cores(what: &str) {
    ask(what, 1);
}

/// [`keep_on_fast_cores`] for one of the threads a submission's preparing or
/// a landing shares its work with.
pub(crate) fn keep_helper_on_fast_cores(what: &str) {
    ask(what, 2);
}

/// [`keep_on_fast_cores`] for one of many threads whose work is ahead of what
/// a frame waits for.
pub(crate) fn keep_many_on_fast_cores(what: &str) {
    ask(what, 3);
}

/// The priority our own threads that a frame waits for, and those they share
/// their work with, run at (`VICTORY_HELPER_PRIORITY=<n>`, a thread priority
/// from -2 to 2; not given: as made, normal, the submitting thread above
/// normal). A frame's timeline in the first gameplay area (run timeline,
/// 2026-11-26) had such threads woken and not running yet for 4-11 ms of its
/// chain: the listing threads up to 5.4 ms at a time, while the title's own
/// workers held every processor.
fn helper_priority() -> Option<i32> {
    static PRIORITY: std::sync::OnceLock<Option<i32>> = std::sync::OnceLock::new();
    *PRIORITY.get_or_init(|| {
        std::env::var("VICTORY_HELPER_PRIORITY").ok().and_then(|v| v.trim().parse::<i32>().ok()).map(|p| p.clamp(-2, 2))
    })
}

/// `VICTORY_PRIORITY_TIERS=<submit>,<helpers>,<many>` (local tuning; each -2 to 2): the submitting
/// thread, the threads that work for it or that a frame waits for one by one (`from` 1 and 2), and
/// those whose work is ahead of the frame (`from` 3: lists translated, some landing threads). With
/// `VICTORY_HELPER_PRIORITY` all of them ran at one priority, the eight list translators beside the
/// submitting thread and its helpers, and those were woken and not running yet while holding the
/// write watch's journal. Takes the place of `VICTORY_HELPER_PRIORITY` where given.
fn priority_tiers() -> Option<[i32; 3]> {
    static TIERS: std::sync::OnceLock<Option<[i32; 3]>> = std::sync::OnceLock::new();
    *TIERS.get_or_init(|| {
        let v = std::env::var("VICTORY_PRIORITY_TIERS").ok()?;
        parse_tiers(&v)
    })
}

/// Three numbers and nothing else, each held to -2..2.
fn parse_tiers(v: &str) -> Option<[i32; 3]> {
    let p: Vec<i32> = v.split(',').map(|s| s.trim().parse::<i32>().ok().map(|p| p.clamp(-2, 2))).collect::<Option<_>>()?;
    p.try_into().ok()
}

fn ask(what: &str, from: u32) {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, SetThreadSelectedCpuSets};
    if let Some(tiers) = priority_tiers() {
        let priority = if what == "victory-submit" { tiers[0] } else if from <= 2 { tiers[1] } else { tiers[2] };
        // SAFETY: this thread's own priority.
        let set = unsafe { SetThreadPriority(GetCurrentThread(), priority) } != 0;
        tracing::info!(what, priority, set, "the thread's priority (VICTORY_PRIORITY_TIERS)");
    } else if let Some(priority) = helper_priority() {
        // SAFETY: this thread's own priority.
        let set = unsafe { SetThreadPriority(GetCurrentThread(), priority) } != 0;
        tracing::debug!(what, priority, set, "the thread's priority (VICTORY_HELPER_PRIORITY)");
    }
    if let Some(dies) = dies() {
        let ahead = from > 2 || what == "victory-textures";
        if ahead && !dies.split {
            return;
        }
        let sets = if ahead { &dies.other } else { &dies.lane };
        // SAFETY: our own thread and a list of the system's own set ids.
        let ok = unsafe { SetThreadSelectedCpuSets(GetCurrentThread(), sets.as_ptr(), sets.len() as u32) };
        tracing::info!(what, ahead, sets = sets.len(), ok = ok != 0, "the thread is asked onto a die (VICTORY_DUAL_CCD)");
        return;
    }
    if stage() < from {
        return;
    }
    static FAST: std::sync::OnceLock<(Vec<u32>, usize)> = std::sync::OnceLock::new();
    let (fast, of) = FAST.get_or_init(|| {
        let sets = cpu_sets();
        (fast_of(&sets), sets.len())
    });
    // All alike (or nothing known): nothing to ask for.
    if fast.is_empty() {
        return;
    }
    // SAFETY: our own thread and a list of the system's own set ids.
    let ok = unsafe { SetThreadSelectedCpuSets(GetCurrentThread(), fast.as_ptr(), fast.len() as u32) };
    if ok == 0 {
        tracing::warn!(what, error = %std::io::Error::last_os_error(), "the thread could not be kept on the fast cores");
    } else {
        tracing::info!(what, fast = fast.len(), of, "the thread is kept on the fast cores (VICTORY_FAST_CORES=0: not)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priority_tiers_are_three_numbers_and_nothing_else() {
        assert_eq!(parse_tiers("2, 1,0"), Some([2, 1, 0]));
        assert_eq!(parse_tiers("9,-9,1"), Some([2, -2, 1]));
        assert_eq!(parse_tiers("0,x,1,2"), None);
        assert_eq!(parse_tiers("1,2"), None);
    }

    #[test]
    fn the_fast_cores_are_those_of_the_best_class_if_there_is_a_worse_one() {
        assert_eq!(fast_of(&[(256, 1, 0), (257, 1, 0), (258, 0, 0)]), [256, 257]);
        assert!(fast_of(&[(256, 0, 0), (257, 0, 0)]).is_empty());
        assert!(fast_of(&[]).is_empty());
        assert!(!cpu_sets().is_empty());
        std::thread::spawn(|| keep_on_fast_cores("test")).join().unwrap();
    }

    #[test]
    fn two_dies_are_two_last_level_caches_of_cores_of_one_class() {
        let two = [(256, 0, 12), (257, 0, 0), (258, 0, 12), (259, 0, 0)];
        assert_eq!(dies_of(&two, false), Some((vec![257, 259], vec![256, 258])));
        assert_eq!(dies_of(&two, true), Some((vec![256, 258], vec![257, 259])));
        assert!(dies_of(&[(256, 0, 0), (257, 0, 0)], true).is_none());
        // Cores of two classes are [`fast_of`]'s case, not this one.
        assert!(dies_of(&[(256, 1, 0), (257, 0, 4)], true).is_none());
    }
}
