//! CPU limit: how much of the processor Motionsmith may use (80 % by default).
//!
//! The limit becomes a thread count. The shared rayon pool is sized at start
//! (everything that runs in parallel), and the heavy renderers (Monitor,
//! timeline cache, library previews, export) run inside [`pool`], which is
//! rebuilt when the limit changes, so a new limit applies at once. FFmpeg
//! encodes, AI models and plug-ins are given the same thread count.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

static LIMIT: AtomicU8 = AtomicU8::new(DEFAULT_LIMIT);

pub const DEFAULT_LIMIT: u8 = 80;

fn cores() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4)
}

/// Set the limit in percent (10–100).
pub fn set_limit(pct: u8) {
    LIMIT.store(pct.clamp(10, 100), Ordering::Relaxed);
}

pub fn limit() -> u8 {
    LIMIT.load(Ordering::Relaxed)
}

/// Threads allowed by the limit (at least one).
pub fn threads() -> usize {
    threads_for(cores(), limit())
}

pub fn threads_for(cores: usize, pct: u8) -> usize {
    ((cores as f64 * pct as f64 / 100.0).round() as usize).clamp(1, cores.max(1))
}

/// Size the shared rayon pool (call once, before anything runs in parallel).
pub fn init_global() {
    let _ = rayon::ThreadPoolBuilder::new().num_threads(threads()).thread_name(|i| format!("work-{i}")).build_global();
}

/// The pool heavy rendering runs in (follows the current limit).
pub fn pool() -> Arc<rayon::ThreadPool> {
    static POOL: parking_lot::Mutex<Option<(usize, Arc<rayon::ThreadPool>)>> = parking_lot::Mutex::new(None);
    let n = threads();
    let mut g = POOL.lock();
    match &*g {
        Some((m, p)) if *m == n => p.clone(),
        _ => {
            let p = Arc::new(rayon::ThreadPoolBuilder::new().num_threads(n).thread_name(|i| format!("render-{i}")).build().expect("thread pool"));
            *g = Some((n, p.clone()));
            p
        }
    }
}

/// Run `f` with its parallel work limited to the CPU limit.
pub fn limited<R: Send>(f: impl FnOnce() -> R + Send) -> R {
    pool().install(f)
}

/// Number of logical processors.
pub fn core_count() -> usize {
    cores()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_turns_into_threads() {
        assert_eq!(threads_for(32, 80), 26);
        assert_eq!(threads_for(32, 50), 16);
        assert_eq!(threads_for(4, 10), 1);
        assert_eq!(threads_for(8, 100), 8);
    }
}
