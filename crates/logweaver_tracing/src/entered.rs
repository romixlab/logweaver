//! The spans the calling thread has entered and not left, innermost last, each with its open mark.

use std::cell::RefCell;
use std::num::NonZeroU64;

use logweaver_marks::{Callsite, MarkId, Span};
use tracing_core::Metadata;

use crate::ENTERED_MAX;

/// An entered span and the mark that records it until it is left.
struct Entry {
    id: NonZeroU64,
    meta: &'static Metadata<'static>,
    mark: Span,
}

// spirit-level: allow(thread-local-state) the calling thread's entered spans: their guards stay on the thread that opened them, and only that thread's enters and exits change the stack
thread_local! {
    static ENTERED: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
}

/// Enters span `id`: opens a mark of `callsite` on the stack, then `finish` sets it up in place, given the mark of
/// the span entered before.
///
/// `false` when the calling thread has entered [`ENTERED_MAX`] spans or is torn down. `finish` must not enter or
/// leave spans: the stack stays borrowed while it runs.
#[inline]
pub(crate) fn push(
    id: NonZeroU64,
    meta: &'static Metadata<'static>,
    callsite: &'static Callsite,
    finish: impl FnOnce(&mut Span, Option<MarkId>),
) -> bool {
    ENTERED
        .try_with(|e| {
            let Ok(mut entered) = e.try_borrow_mut() else {
                return false;
            };
            if entered.len() >= ENTERED_MAX {
                return false;
            }
            let enclosing = entered.last().and_then(|top| top.mark.id());
            // Opened in its place on the stack: the guard is not moved after.
            entered.push(Entry {
                id,
                meta,
                mark: logweaver_marks::span(callsite),
            });
            if let Some(top) = entered.last_mut() {
                finish(&mut top.mark, enclosing);
            }
            true
        })
        .unwrap_or(false)
}

/// Leaves span `id`: drops its innermost entry, whose mark records as it drops.
pub(crate) fn pop(id: NonZeroU64) {
    let _left = ENTERED.try_with(|e| {
        let Ok(mut entered) = e.try_borrow_mut() else { return };
        let len = entered.len();
        if entered.last().is_some_and(|top| top.id == id) {
            // Dropped in place: the common exit, of the innermost span, moves no entry.
            entered.truncate(len.saturating_sub(1));
        } else if let Some(at) = entered.iter().rposition(|entry| entry.id == id) {
            drop(entered.remove(at));
        }
    });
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
