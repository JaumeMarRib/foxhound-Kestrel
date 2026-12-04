//! Sharded deferred retirement of host D3D12 objects.
//!
//! Host objects the title let go of while a submission may still use them
//! (a texture its descriptors name, a descriptor slot's old resource) wait by
//! the submission count they may still be referenced by. The title's
//! descriptor writes and releases reach the host at once, from its own
//! threads, while the host runs a submission: freeing there is a GPU page
//! fault on the freed texture (a device hang).
//!
//! Retired items are spread across 64 cache-line-aligned shards assigned per
//! thread, each carrying an atomic watermark of its front item's submission
//! number so [`bury`] skips empty or unready shards without taking a lock
//! (`VICTORY_LOCK_TRIM=0` takes every shard's lock, as before). After
//! procotos-art's RFC #413 patch 09, part 2 (MIT-0).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use super::{FINISHED, STARTED};

/// Number of retirement shards (power of two).
const SHARDS: usize = 64;

/// A retired object, dropped once every submission that may name it has
/// finished.
#[allow(dead_code)]
enum Retired {
    Any(Box<dyn std::any::Any>),
    /// What a descriptor slot showed: 20,000 a frame, without a box each.
    Resource(ID3D12Resource),
}

// SAFETY: what is retired is D3D12 objects (free-threaded) and the
// reference-counted wrappers holding them, dropped once.
unsafe impl Send for Retired {}

/// One cache-line-aligned shard of retired objects.
#[repr(align(64))]
struct Shard {
    /// Submission number of the front item in `queue`, or `u64::MAX` when
    /// `queue` is empty. Updated under `queue`'s lock whenever the front
    /// changes so [`bury`] can skip empty or unready shards without locking.
    oldest: AtomicU64,
    queue: Mutex<VecDeque<(u64, Retired)>>,
}

impl Shard {
    const fn new() -> Self {
        Self {
            oldest: AtomicU64::new(u64::MAX),
            queue: Mutex::new(VecDeque::new()),
        }
    }

    fn push(&self, at: u64, item: Retired) {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        let was_empty = q.is_empty();
        q.push_back((at, item));
        if was_empty {
            self.oldest.store(at, Ordering::Release);
        }
    }

    fn push_resources(&self, at: u64, objects: &mut Vec<ID3D12Resource>) {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        let was_empty = q.is_empty();
        q.reserve(objects.len());
        for object in objects.drain(..) {
            q.push_back((at, Retired::Resource(object)));
        }
        if was_empty {
            self.oldest.store(at, Ordering::Release);
        }
    }

    fn drain_up_to(&self, finished: u64, out: &mut Vec<(u64, Retired)>) {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        let n = q.iter().take_while(|(at, _)| *at <= finished).count();
        if n > 0 {
            out.extend(q.drain(..n));
        }
        let next = q.front().map_or(u64::MAX, |(at, _)| *at);
        self.oldest.store(next, Ordering::Release);
    }
}

static RETIRED: [Shard; SHARDS] = [const { Shard::new() }; SHARDS];

fn shard() -> &'static Shard {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    thread_local! {
        static INDEX: usize = NEXT.fetch_add(1, Ordering::Relaxed) & (SHARDS - 1);
    }
    &RETIRED[INDEX.with(|&i| i)]
}

/// Whether [`bury`] skips shards whose atomic front watermark is past
/// `finished` (`VICTORY_LOCK_TRIM`, on; `=0` checks every shard under its
/// lock).
fn watermark_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_LOCK_TRIM").is_none_or(|v| v != "0"))
}

/// Objects [`retire`] dropped at once (no submission was running) and
/// kept until a running submission finished, since the start.
static RETIREMENTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Counts of objects dropped immediately vs. deferred since the start.
pub(super) fn counts() -> (u64, u64) {
    (RETIREMENTS[0].load(Ordering::Relaxed), RETIREMENTS[1].load(Ordering::Relaxed))
}

/// Drops `object` once every submission running now has finished: at once
/// if none is.
pub(crate) fn retire<T: 'static>(object: T) {
    // (Those the title made and the host has not begun get the next numbers.)
    let queued = crate::queue::queued();
    let started = STARTED.load(Ordering::Acquire) + queued;
    if bury_lag() == 0 && started <= FINISHED.load(Ordering::Acquire) {
        RETIREMENTS[0].fetch_add(1, Ordering::Relaxed);
        drop(object);
        return;
    }
    RETIREMENTS[1].fetch_add(1, Ordering::Relaxed);
    shard().push(started, Retired::Any(Box::new(object)));
}

/// [`retire`] for a resource.
pub(crate) fn retire_resource(object: ID3D12Resource) {
    let queued = crate::queue::queued();
    let started = STARTED.load(Ordering::Acquire) + queued;
    if bury_lag() == 0 && started <= FINISHED.load(Ordering::Acquire) {
        RETIREMENTS[0].fetch_add(1, Ordering::Relaxed);
        drop(object);
        return;
    }
    RETIREMENTS[1].fetch_add(1, Ordering::Relaxed);
    shard().push(started, Retired::Resource(object));
}

/// Batched [`retire_resource`]: acquires the thread's shard once for the
/// whole batch.
pub(crate) fn retire_resources(mut objects: Vec<ID3D12Resource>) {
    if objects.is_empty() {
        return;
    }
    let queued = crate::queue::queued();
    let started = STARTED.load(Ordering::Acquire) + queued;
    if bury_lag() == 0 && started <= FINISHED.load(Ordering::Acquire) {
        RETIREMENTS[0].fetch_add(objects.len() as u64, Ordering::Relaxed);
        drop(objects);
        return;
    }
    RETIREMENTS[1].fetch_add(objects.len() as u64, Ordering::Relaxed);
    shard().push_resources(started, &mut objects);
}

/// How many submissions later than it could (the last one that may use it
/// has finished) an object let go is dropped, and a host list that has run
/// is reset, about two frames: the device losses of the night of 2026-11-25
/// were page faults in memory nothing of ours named any more, at no command
/// in particular. Objects let go while nothing runs wait as well: lists
/// recorded and not yet sent may name them. `VICTORY_BURY_LAG=0`: not.
pub(super) fn bury_lag() -> u64 {
    static LAG: OnceLock<u64> = OnceLock::new();
    *LAG.get_or_init(|| {
        let default = if crate::residency::limited_host_ram() { 16 } else { 64 };
        std::env::var("VICTORY_BURY_LAG").ok().and_then(|v| v.parse().ok()).unwrap_or(default)
    })
}

/// Drops what waited for submissions up to `finished` ([`bury_lag`]). The
/// numbers come in order, but for threads that overtake each other: one of
/// those is dropped a little later than it could be.
pub(super) fn bury(finished: u64) {
    let finished = finished.saturating_sub(bury_lag());
    let use_watermark = watermark_on();
    let mut done: Vec<(u64, Retired)> = Vec::new();
    for shard in &RETIRED {
        if use_watermark {
            let oldest = shard.oldest.load(Ordering::Acquire);
            if oldest == u64::MAX || oldest > finished {
                continue;
            }
        }
        shard.drain_up_to(finished, &mut done);
    }
    if done.is_empty() {
        return;
    }
    // Dropped by a thread of their own (`VICTORY_BURY_ASIDE=0`: here, as
    // before). The caller is the thread that lands flights and tells the
    // title the card is done: in one timeline its stage "read-backs,
    // telling the title" took 15 to 27 ms ten times in 2.4 s with nothing of
    // its own parts inside (some 20,000 slot references a frame released
    // here, and host copies whose release frees their memory), and the
    // title's blocking waits for the next landing stood behind it. Dropped
    // later is as safe as dropped now: nothing names these objects any more.
    //
    // But not much later: what waits to be dropped holds the card's memory.
    // In that timeline the thread was busy 1.75 s of 2.3 s at a scene's
    // start, and in the first play with it (2026-11-28, a long heavy scene) the
    // card stood at its budget with 12,000 textures waiting. So while more
    // than [`BURY_MOST`] objects wait for it the caller drops its own, as
    // before. (At the helpers' priority and with a bound of 40,000 the
    // caller's stalls were back, three or four of 17 to 25 ms in the same
    // 60 frames, and the frame's threads stood "woken, not running" longer:
    // two runs. The bound is far now, the priority normal.)
    static ASIDE: OnceLock<Option<Mutex<std::sync::mpsc::Sender<Vec<(u64, Retired)>>>>> = OnceLock::new();
    let aside = ASIDE.get_or_init(|| {
        if std::env::var_os("VICTORY_BURY_ASIDE").is_some_and(|v| v == "0") {
            return None;
        }
        let (sender, receiver) = std::sync::mpsc::channel::<Vec<(u64, Retired)>>();
        std::thread::Builder::new()
            .name("victory-bury".into())
            .spawn(move || {
                for gone in receiver {
                    let _dropping = crate::timeline::span("retired objects dropped");
                    let n = gone.len() as u64;
                    #[cfg(feature = "diagnostics")]
                    bury_timed(gone);
                    #[cfg(not(feature = "diagnostics"))]
                    drop(gone);
                    BURY_WAITING.fetch_sub(n, Ordering::Relaxed);
                }
            })
            .ok()
            .map(|_| Mutex::new(sender))
    });
    match aside {
        Some(sender) if BURY_WAITING.load(Ordering::Relaxed) < BURY_MOST => {
            let n = done.len() as u64;
            let waiting = BURY_WAITING.fetch_add(n, Ordering::Relaxed) + n;
            BURY_SEEN[0].fetch_max(waiting, Ordering::Relaxed);
            // (The thread gone, which it never is: here.)
            if let Err(back) = sender.lock().unwrap_or_else(|e| e.into_inner()).send(done) {
                BURY_WAITING.fetch_sub(n, Ordering::Relaxed);
                drop(back.0);
            }
        }
        _ => {
            if aside.is_some() {
                let n = BURY_SEEN[1].fetch_add(1, Ordering::Relaxed) + 1;
                if n == 1 || n.is_multiple_of(1000) {
                    tracing::info!(
                        times = n,
                        waiting = BURY_WAITING.load(Ordering::Relaxed),
                        most_waiting = BURY_SEEN[0].load(Ordering::Relaxed),
                        "retired objects dropped by the caller: the thread that drops them is behind (VICTORY_BURY_ASIDE)"
                    );
                }
            }
            drop(done);
        }
    }
}

/// Retired objects handed to the thread that drops them and not dropped yet
/// ([`bury`]); the most there were, and how often the caller dropped its own
/// because more than [`BURY_MOST`] waited.
static BURY_WAITING: AtomicU64 = AtomicU64::new(0);
static BURY_SEEN: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Some fifty frames' worth of what a frame retires (some 20,000 slot
/// references).
const BURY_MOST: u64 = 1_000_000;

/// Diagnostics: drops `gone` one by one and counts them by what they are (a
/// slot's reference, anything else) and by how long each took (under 1 us,
/// 10 us, 100 us, 1 ms, more), with the time of each class; a line every
/// five seconds. The thread was busy 1.7 s of 2.4 s at a scene's start, and
/// nothing said whether that is 600,000 cheap releases a second or a few
/// thousand objects whose release frees their memory.
#[cfg(feature = "diagnostics")]
fn bury_timed(gone: Vec<(u64, Retired)>) {
    // [kind][band]: count, nanoseconds.
    static SEEN: [[[AtomicU64; 2]; 5]; 2] = [const { [const { [const { AtomicU64::new(0) }; 2] }; 5] }; 2];
    static SINCE: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    for (_, object) in gone {
        let kind = usize::from(matches!(object, Retired::Any(_)));
        let began = std::time::Instant::now();
        drop(object);
        let ns = began.elapsed().as_nanos() as u64;
        let band = match ns {
            0..1_000 => 0,
            1_000..10_000 => 1,
            10_000..100_000 => 2,
            100_000..1_000_000 => 3,
            _ => 4,
        };
        SEEN[kind][band][0].fetch_add(1, Ordering::Relaxed);
        SEEN[kind][band][1].fetch_add(ns, Ordering::Relaxed);
    }
    let mut since = SINCE.lock().unwrap_or_else(|e| e.into_inner());
    let began = *since.get_or_insert_with(std::time::Instant::now);
    if began.elapsed().as_secs() >= 5 {
        *since = Some(std::time::Instant::now());
        let line = |kind: usize| {
            (0..5)
                .map(|band| {
                    let [n, ns] = [0, 1].map(|i| SEEN[kind][band][i].swap(0, Ordering::Relaxed));
                    format!("{n} in {:.1} ms", ns as f64 / 1e6)
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        tracing::info!(
            "retired objects dropped in the last 5 s, by how long each took (under 1 us, 10 us, 100 us, 1 ms, more): slots' references {}; others {}; {} waiting now, {} at most",
            line(0),
            line(1),
            BURY_WAITING.load(Ordering::Relaxed),
            BURY_SEEN[0].load(Ordering::Relaxed)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    struct Flag(Arc<AtomicBool>);
    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[test]
    fn shard_watermark_tracks_front_through_pushes_and_drains() {
        let shard = Shard::new();
        assert_eq!(shard.oldest.load(Ordering::Acquire), u64::MAX);

        let f1 = Arc::new(AtomicBool::new(false));
        let f2 = Arc::new(AtomicBool::new(false));
        let f3 = Arc::new(AtomicBool::new(false));
        shard.push(10, Retired::Any(Box::new(Flag(f1.clone()))));
        assert_eq!(shard.oldest.load(Ordering::Acquire), 10);
        // Pushing a later fence keeps the front watermark unchanged.
        shard.push(20, Retired::Any(Box::new(Flag(f2.clone()))));
        assert_eq!(shard.oldest.load(Ordering::Acquire), 10);
        // An overtaking thread pushing an earlier fence behind 10 leaves front at 10.
        shard.push(8, Retired::Any(Box::new(Flag(f3.clone()))));
        assert_eq!(shard.oldest.load(Ordering::Acquire), 10);

        // Draining below front drops nothing and keeps watermark at 10.
        let mut out = Vec::new();
        shard.drain_up_to(9, &mut out);
        assert!(out.is_empty());
        assert_eq!(shard.oldest.load(Ordering::Acquire), 10);

        // Draining at 10 takes the 10, leaves 20 and 8 behind it, and advances watermark to 20.
        shard.drain_up_to(10, &mut out);
        assert_eq!(out.len(), 1);
        drop(out.drain(..));
        assert!(f1.load(Ordering::Acquire));
        assert!(!f2.load(Ordering::Acquire));
        assert!(!f3.load(Ordering::Acquire));
        assert_eq!(shard.oldest.load(Ordering::Acquire), 20);

        // Draining at 20 takes both 20 and the overtaken 8, resetting watermark to u64::MAX.
        shard.drain_up_to(20, &mut out);
        assert_eq!(out.len(), 2);
        drop(out.drain(..));
        assert!(f2.load(Ordering::Acquire));
        assert!(f3.load(Ordering::Acquire));
        assert_eq!(shard.oldest.load(Ordering::Acquire), u64::MAX);
    }

    #[test]
    fn shard_alignment_prevents_false_sharing() {
        assert!(std::mem::align_of::<Shard>() >= 64);
        assert!(std::mem::size_of::<Shard>().is_multiple_of(64));
    }

    #[test]
    fn bury_drains_across_multiple_threads_and_shards() {
        const THREADS: usize = 8;
        const PER_THREAD: usize = 16;
        let lag = bury_lag();
        let base = 10_000u64;
        let flags: Vec<Arc<AtomicBool>> = (0..THREADS * PER_THREAD)
            .map(|_| Arc::new(AtomicBool::new(false)))
            .collect();

        let mut handles = Vec::with_capacity(THREADS);
        for t in 0..THREADS {
            let slice: Vec<Arc<AtomicBool>> = flags[t * PER_THREAD..(t + 1) * PER_THREAD].to_vec();
            handles.push(std::thread::spawn(move || {
                let s = shard();
                for (i, flag) in slice.into_iter().enumerate() {
                    s.push(base + i as u64, Retired::Any(Box::new(Flag(flag))));
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        // Before `base + lag`, none of the newly pushed items may be buried.
        bury(base + lag - 1);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(flags.iter().all(|f| !f.load(Ordering::Acquire)));

        // Burying through `base + PER_THREAD + lag` drops every item across every shard.
        bury(base + PER_THREAD as u64 + lag);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !flags.iter().all(|f| f.load(Ordering::Acquire)) {
            assert!(
                std::time::Instant::now() < deadline,
                "retired objects across shards were not dropped"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}
