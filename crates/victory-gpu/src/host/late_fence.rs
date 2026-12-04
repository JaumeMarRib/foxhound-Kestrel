//! A wait on a fence whose signal is already in the line of flights ([`super::late_signal`]):
//! met for a submission that goes to the card behind those flights (`VICTORY_LATE_FENCE=1`).
//!
//! Ported from Darner (git.gtahub.st/TrustNo1/Darner, PR #93, `late_fence_met`), itself from
//! lobomfz/VIctory-xmem 9d72949c. With one host queue the card runs what is sent in the order it
//! is sent, so a wait on a value a flight in the air will signal holds once that flight has run,
//! which is before anything sent after it: the queue that waits may send behind the flight
//! instead of its thread standing until the card drains. Not with two host queues
//! ([`super::two_queues`]), where a submission does not wait for the other queue's flights. Darner
//! gives 1.9 ms (median) and 3.0 ms (p95) less a frame at 7,900 draws [their figures].

use std::sync::atomic::{AtomicU64, Ordering};

use super::Late;

/// Waits found met this way, since the start.
pub(crate) static MET: AtomicU64 = AtomicU64::new(0);

fn on() -> bool {
    #[cfg(test)]
    if let Some(on) = ON_IN_TEST.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("VICTORY_LATE_FENCE").is_some_and(|v| v == "1");
        if on {
            tracing::info!("a wait on a fence signalled behind the flights in the air goes behind them (VICTORY_LATE_FENCE=1)");
        }
        on
    })
}

#[cfg(test)]
thread_local! {
    static ON_IN_TEST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether `fence` will reach `value` once the flights already in the line have run, so that a
/// submission sent now, behind them on the one host queue, sees it reached.
pub(crate) fn met(fence: usize, value: u64) -> bool {
    if !on() || super::two_queues::on() {
        return false;
    }
    let found = super::line()
        .line
        .iter()
        .any(|item| matches!(item, &Late::Signal(f, v) if f == fence && v >= value));
    if found {
        let n = MET.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_power_of_two() && n >= 64 {
            tracing::info!(so_far = n, "waits on fences met by a signal in the line of flights (VICTORY_LATE_FENCE)");
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_is_met_by_a_signal_in_the_line_only_when_asked() {
        // A fence address no other test signals.
        let fence = 0x7fff_0000_1230usize;
        super::super::line().line.push(Late::Signal(fence, 5));
        ON_IN_TEST.set(Some(false));
        assert!(!met(fence, 5), "off: never");
        ON_IN_TEST.set(Some(true));
        let two = super::super::two_queues::on();
        assert_eq!(met(fence, 5), !two, "the value signalled");
        assert_eq!(met(fence, 4), !two, "a value below it");
        assert!(!met(fence, 6), "a value above it is not met");
        assert!(!met(fence + 8, 1), "another fence is not met");
        let mut line = super::super::line();
        line.line.retain(|item| !matches!(item, &Late::Signal(f, _) if f == fence));
        drop(line);
        ON_IN_TEST.set(None);
    }
}
