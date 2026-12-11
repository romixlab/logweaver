//! The spans the calling thread has entered and not left, innermost last, each with its open mark.

use std::cell::RefCell;
use std::num::NonZeroU64;

use logweaver_marks::{MarkId, Span};
use tracing_core::Metadata;

use crate::ENTERED_MAX;

/// An entered span and the mark that records it until it is left.
pub(crate) struct Entry {
    pub(crate) id: NonZeroU64,
    pub(crate) meta: &'static Metadata<'static>,
    pub(crate) mark: Span,
}

// spirit-level: allow(thread-local-state) the calling thread's entered spans: their guards stay on the thread that opened them, and only that thread's enters and exits change the stack
thread_local! {
    static ENTERED: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
}

/// Whether the calling thread has entered fewer than [`ENTERED_MAX`] spans.
pub(crate) fn room() -> bool {
    ENTERED
        .try_with(|e| e.try_borrow().is_ok_and(|entered| entered.len() < ENTERED_MAX))
        .unwrap_or(false)
}

/// Pushes `entry`; drops it while the thread is torn down.
pub(crate) fn push(entry: Entry) {
    let _pushed = ENTERED.try_with(|e| {
        if let Ok(mut entered) = e.try_borrow_mut() {
            entered.push(entry);
        }
    });
}

/// Takes the innermost entry of span `id` off the stack; its mark records when dropped.
pub(crate) fn pop(id: NonZeroU64) -> Option<Entry> {
    ENTERED
        .try_with(|e| {
            let mut entered = e.try_borrow_mut().ok()?;
            let at = entered.iter().rposition(|entry| entry.id == id)?;
            Some(entered.remove(at))
        })
        .ok()
        .flatten()
}

/// Runs `f` on the open mark of span `id`'s innermost entry on this thread, if it is entered here.
pub(crate) fn with_mark(id: NonZeroU64, f: impl FnOnce(&mut Span)) {
    let _found = ENTERED.try_with(|e| {
        let Ok(mut entered) = e.try_borrow_mut() else { return };
        if let Some(entry) = entered.iter_mut().rev().find(|entry| entry.id == id) {
            f(&mut entry.mark);
        }
    });
}

/// The innermost entered span: its id, metadata and mark.
pub(crate) fn current() -> Option<(NonZeroU64, &'static Metadata<'static>, Option<MarkId>)> {
    ENTERED
        .try_with(|e| {
            let entered = e.try_borrow().ok()?;
            let top = entered.last()?;
            Some((top.id, top.meta, top.mark.id()))
        })
        .ok()
        .flatten()
}
