//! The one wait loop of the store's tests.

use std::time::{Duration, Instant};

/// Only bounds a hang, so it is generous: full suites share the machine with other builds.
const PATIENCE: Duration = Duration::from_secs(60);

/// Yields until `done` holds, and panics naming `what` once [`PATIENCE`] passes.
pub fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::yield_now();
    }
}
