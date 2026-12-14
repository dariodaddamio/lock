//! `LOCK_TRACE=1` prints, to stderr, how long each step of a hook event took and how
//! long the event waited for and held the repository's snapshot lock. It is for
//! measuring Lock on a real repository; nothing else reads it.

use std::sync::OnceLock;
use std::time::Instant;

fn start() -> Option<Instant> {
    static START: OnceLock<Option<Instant>> = OnceLock::new();
    *START.get_or_init(|| std::env::var_os("LOCK_TRACE").map(|_| Instant::now()))
}

/// Starts the clock. Call once, first thing in the process.
pub fn begin() {
    let _ = start();
}

pub fn step(name: &str) {
    if let Some(start) = start() {
        eprintln!(
            "lock trace: {:>9.1} ms  {name}",
            start.elapsed().as_secs_f64() * 1000.0
        );
    }
}
