//! Waiting on background work in tests. Tests poll for state rather than sleeping, so
//! [`PATIENCE`] only bounds a hang; it is generous because full suites share the machine with
//! other builds.

use gpui::TestAppContext;
use std::time::{Duration, Instant};

pub const PATIENCE: Duration = Duration::from_secs(60);

/// Runs `step`, then checks `done`, until it holds, sleeping `pause` of real time between looks
/// so storage, index, and process threads can answer. `cx` is the app under test, or `()` for
/// work outside one. Panics with `describe` once [`PATIENCE`]
/// passes, so a hang names what never arrived.
pub fn until<C>(
    cx: &mut C,
    pause: Duration,
    mut step: impl FnMut(&mut C),
    mut done: impl FnMut(&mut C) -> bool,
    describe: impl FnOnce(&mut C) -> String,
) {
    let deadline = Instant::now() + PATIENCE;
    loop {
        step(cx);
        if done(cx) {
            return;
        }
        if Instant::now() >= deadline {
            panic!("timed out waiting for {}", describe(cx));
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "the one wait loop: it looks again rather than trusting the pause"
        )]
        std::thread::sleep(pause);
    }
}

/// A step that lets the app's executor finish its ready work without moving the fake clock.
pub fn park(cx: &mut TestAppContext) {
    cx.run_until_parked();
}

/// A step that also moves the fake clock by `by` first, so debounces and timers fire.
pub fn advance(by: Duration) -> impl FnMut(&mut TestAppContext) {
    let mut tick = paced(by);
    move |cx| {
        tick(cx);
        cx.run_until_parked();
    }
}

/// Moves the fake clock by `by` at each call, but never more than [`HEAD_START`] plus [`PACE`]
/// times the real time since the first. Storage, index, and process threads answer in real time, so
/// a clock that ran on without them reached timeouts and schedules a running app is far from.
pub fn paced(by: Duration) -> impl FnMut(&mut TestAppContext) {
    let mut started = None;
    let mut moved = Duration::ZERO;
    move |cx| {
        let started = *started.get_or_insert_with(Instant::now);
        if moved <= HEAD_START + started.elapsed() * PACE {
            moved += by;
            cx.executor().advance_clock(by);
        }
    }
}

/// Enough for every debounce to pass at once.
const HEAD_START: Duration = Duration::from_secs(2);
const PACE: u32 = 10;

/// Ends the test process when work on this thread never returns, such as two views that keep
/// answering each other, which would otherwise hang the run without a word. Each [`Self::step`]
/// says what starts now and has [`PATIENCE`] to finish.
pub struct Watchdog(std::sync::mpsc::Sender<String>);

impl Watchdog {
    pub fn new() -> Self {
        let (steps, started) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            let Ok(mut step) = started.recv() else { return };
            loop {
                match started.recv_timeout(PATIENCE) {
                    Ok(next) => step = next,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        eprintln!(
                            "{step} did not finish within {PATIENCE:?}. Look for work that starts \
                             itself again: run this test alone under a profiler."
                        );
                        std::process::exit(101);
                    }
                }
            }
        });
        Self(steps)
    }

    pub fn step(&self, what: impl Into<String>) {
        self.0.send(what.into()).ok();
    }
}
