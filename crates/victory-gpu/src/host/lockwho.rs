//! Who stands waiting for whom at the submission lock: every taker goes through [`lock`], and the
//! waits are summed by the place that asked and the place that held it, said every few thousand
//! takes.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};

pub(super) const SUBMIT: usize = 0;
pub(super) const SETTLE: usize = 1;
pub(super) const HELPER: usize = 2;
pub(super) const OTHER: usize = 3;
const PLACES: [&str; 4] = ["submit", "settle", "helper", "other"];

static HOLDER: AtomicUsize = AtomicUsize::new(OTHER);
static WAITED_US: [[AtomicU64; 4]; 4] = [const { [const { AtomicU64::new(0) }; 4] }; 4];
static WAITS: [[AtomicU64; 4]; 4] = [const { [const { AtomicU64::new(0) }; 4] }; 4];
static TAKES: AtomicU64 = AtomicU64::new(0);

/// `m` locked by the place `who`.
pub(super) fn lock<'a, T>(m: &'a Mutex<T>, who: usize) -> MutexGuard<'a, T> {
    let guard = match m.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(e)) => e.into_inner(),
        Err(TryLockError::WouldBlock) => {
            let by = HOLDER.load(Ordering::Relaxed);
            let began = std::time::Instant::now();
            let guard = m.lock().unwrap_or_else(|e| e.into_inner());
            WAITED_US[who][by].fetch_add(began.elapsed().as_micros() as u64, Ordering::Relaxed);
            WAITS[who][by].fetch_add(1, Ordering::Relaxed);
            guard
        }
    };
    HOLDER.store(who, Ordering::Relaxed);
    if TAKES.fetch_add(1, Ordering::Relaxed) % 4096 == 4095 {
        say();
    }
    guard
}

fn say() {
    let mut said = String::new();
    for (who, row) in WAITED_US.iter().enumerate() {
        for (by, us) in row.iter().enumerate() {
            let (us, n) = (us.swap(0, Ordering::Relaxed), WAITS[who][by].swap(0, Ordering::Relaxed));
            if n > 0 {
                said.push_str(&format!(" {} behind {}: {} times, {:.1} ms;", PLACES[who], PLACES[by], n, us as f64 / 1000.0));
            }
        }
    }
    tracing::info!("the submission lock, over the last 4096 takes, at frame {}:{said}", crate::frame::current());
}
