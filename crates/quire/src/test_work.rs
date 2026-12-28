//! Measures work in tests by the memory a thread allocates. Allocations barely change from run to
//! run and do not depend on how busy the machine is, so a test can hold a keystroke to a budget
//! that a timing could not. In GPUI tests every task runs on the test's own thread, so this counts
//! analysis and other background work too, but not the storage and index threads.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
};

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

struct Counting;

// SAFETY: every call goes to the system allocator unchanged; counting touches only a thread-local
// `Cell` that needs no destructor.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.with(|count| count.set(count.get() + 1));
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        unsafe { System.realloc(pointer, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// How many allocations `run` makes on this thread.
pub fn allocations(run: impl FnOnce()) -> u64 {
    let before = ALLOCATIONS.get();
    run();
    ALLOCATIONS.get() - before
}

/// The least of `count` measurements: a cache that grows, or a reply that arrives meanwhile, can
/// only add to one.
pub fn least(count: usize, measure: impl FnMut(usize) -> u64) -> u64 {
    (0..count).map(measure).min().unwrap_or(0)
}
