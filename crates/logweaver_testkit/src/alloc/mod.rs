//! A global allocator over the system's that counts each thread's allocations.
//!
//! A thread reads its own count ([`allocations`]), so tests side by side in one binary see only their own.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use exact_units::{Count, units};

// spirit-level: allow(thread-local-state) owned by the allocator below, which counts each thread's allocations apart
thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

/// The system allocator, counting each thread's allocations: a test binary's `#[global_allocator]`.
// spirit-level: allow(dead-pub) a test or bench binary of another crate installs it, and dead-pub reads no test code
#[derive(Clone, Copy, Debug, Default)]
pub struct Counting;

fn add() {
    // A thread whose thread-locals are gone allocates uncounted.
    let _gone = ALLOCATIONS.try_with(|c| c.set(c.get().wrapping_add(1)));
}

// SAFETY: every call goes to the system allocator with the caller's arguments unchanged; only the counters are added.
#[expect(unsafe_code, reason = "a GlobalAlloc impl is unsafe by definition")]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        add();
        // SAFETY: the caller's layout, passed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        add();
        // SAFETY: `ptr` and `layout` came from this allocator, which is the system's; the caller upholds the rest.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: allocated by this allocator, which is the system's, with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

/// Allocations this thread made so far; a `realloc` counts as one.
// spirit-level: allow(dead-pub) read by the tests and benches of other crates, and dead-pub reads no test code
pub fn allocations() -> Count<units::Item, u64> {
    Count::new(ALLOCATIONS.with(Cell::get))
}
