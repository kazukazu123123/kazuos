use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
static MONOTONIC: AtomicU64 = AtomicU64::new(0);

pub fn advance(ns: u64) {
    MONOTONIC.update(Relaxed, Relaxed, |t| t.saturating_add(ns));
}
pub fn now_ns() -> u64 {
    MONOTONIC.load(Relaxed)
}
