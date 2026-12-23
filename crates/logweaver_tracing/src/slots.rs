//! Span state in slabs, one per thread that makes spans: atomics that any thread reads without a lock.
//!
//! A thread claims a slab of [`SLAB_LEN`] slots at its first span and gives it back when it ends; only the thread
//! that holds a slab takes slots of it, so making a span takes no lock and no read-modify-write. Any thread enters,
//! clones and closes a span through its slot: a span made on one thread and entered on another, as an instrumented
//! future is, needs no lock either. Only [`Slot::extend`], `tracing`'s `record`, serializes on one lock.
//!
//! A span's id is one more than its slab's number times [`SLAB_LEN`] plus its slot, at most [`SLAB_IDS_MAX`]; the
//! ids above it belong to the spans of [`crate::spans`], made when a thread's slab is full or it has none.

use std::cell::RefCell;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering, fence};
use std::sync::{Mutex, OnceLock};

use logweaver_marks::Marker;

use crate::callsites::{At, lock};
use crate::traces::{self, Trace};
use crate::values::{KEPT_WORDS, Kept};

/// Slots of one thread's slab: spans it holds open at once before its new spans go to [`crate::spans`].
pub(crate) const SLAB_LEN: usize = 256;

/// Slabs at most: threads that hold one at once; the spans of the threads past it go to [`crate::spans`].
pub(crate) const SLABS_MAX: usize = 1024;

#[expect(
    clippy::as_conversions,
    reason = "a usize constant widens to u64, and `u64::from` is not const"
)]
/// The highest id of a span in a slot.
pub(crate) const SLAB_IDS_MAX: u64 = (SLABS_MAX * SLAB_LEN) as u64;

/// Reads of a span's values without a lock that [`Slot::values`] tries while `record`s write them, before it takes
/// the writers' lock.
const READS_MAX: usize = 16;

/// One span's state: its id while it is open, 0 while the slot is free.
pub(crate) struct Slot {
    id: AtomicU64,
    /// Handles to it: one from its creation, one more per clone.
    refs: AtomicU64,
    /// Its callsite's index in [`crate::callsites::at`].
    callsite: AtomicU32,
    /// Its parent's latest mark when it was made, as [`logweaver_marks::MarkId::to_bits`]; 0 for none.
    cause: AtomicU64,
    /// Its own latest mark, as `to_bits`; 0 for none.
    last: AtomicU64,
    /// The trace it belongs to.
    pub(crate) trace: traces::Cell,
    /// Odd while a `record` writes its values.
    version: AtomicU64,
    /// Its values' [`Kept::head`] and [`Kept::words`].
    head: AtomicU64,
    words: [AtomicU64; KEPT_WORDS],
}

impl Slot {
    fn new() -> Self {
        Self {
            id: AtomicU64::new(0),
            refs: AtomicU64::new(0),
            callsite: AtomicU32::new(0),
            cause: AtomicU64::new(0),
            last: AtomicU64::new(0),
            trace: traces::Cell::default(),
            version: AtomicU64::new(0),
            head: AtomicU64::new(0),
            words: [const { AtomicU64::new(0) }; KEPT_WORDS],
        }
    }

    /// Its callsite's index.
    #[inline]
    pub(crate) fn callsite(&self) -> At {
        At::new(self.callsite.load(Ordering::Relaxed))
    }

    /// Its parent's mark when it was made, as `to_bits`; 0 for none.
    #[inline]
    pub(crate) fn cause(&self) -> u64 {
        self.cause.load(Ordering::Relaxed)
    }

    /// Its latest mark, as `to_bits`; 0 for none.
    #[inline]
    pub(crate) fn last(&self) -> u64 {
        self.last.load(Ordering::Relaxed)
    }

    /// Sets its latest mark, as `to_bits`.
    #[inline]
    pub(crate) fn set_last(&self, packed: u64) {
        self.last.store(packed, Ordering::Relaxed);
    }

    /// Puts its values onto `mark`; a span without values reads one word.
    #[inline]
    pub(crate) fn replay(&self, mark: &mut Marker) {
        if self.head.load(Ordering::Acquire) != 0 {
            self.values().replay(mark);
        }
    }

    /// Its values: read without a lock, or under the writers' lock after [`READS_MAX`] reads raced a `record`.
    pub(crate) fn values(&self) -> Kept {
        for _ in 0..READS_MAX {
            let before = self.version.load(Ordering::Acquire);
            if before & 1 == 0 {
                let kept = self.read();
                fence(Ordering::Acquire);
                if self.version.load(Ordering::Relaxed) == before {
                    return kept;
                }
            }
            std::hint::spin_loop();
        }
        let _writing = lock(&WRITING);
        self.read()
    }

    /// Its values as they are now: whole only while no `record` writes them.
    fn read(&self) -> Kept {
        let head = self.head.load(Ordering::Relaxed);
        Kept::from_words(
            head,
            self.words
                .iter()
                .take(Kept::words_of(head))
                .map(|w| w.load(Ordering::Relaxed)),
        )
    }

    /// Writes `kept` as its values; the caller is the only writer.
    fn write(&self, kept: &Kept) {
        self.head.store(kept.head(), Ordering::Relaxed);
        for (slot, word) in self.words.iter().zip(kept.words()) {
            slot.store(word, Ordering::Relaxed);
        }
    }

    /// Appends `more` to its values, for `tracing`'s `record`: the only path that takes a lock.
    pub(crate) fn extend(&self, more: &Kept) {
        let _writing = lock(&WRITING);
        let mut kept = self.read();
        kept.extend(more);
        let version = self.version.load(Ordering::Relaxed);
        self.version.store(version.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        self.write(&kept);
        self.version.store(version.wrapping_add(2), Ordering::Release);
    }

    /// One more handle to it.
    pub(crate) fn clone_ref(&self) {
        self.refs.fetch_add(1, Ordering::Relaxed);
    }

    /// Lets go of one handle; `true` when it was the last and the slot is free again.
    pub(crate) fn release(&self) -> bool {
        // The only handle cannot be cloned while it is dropped: no other thread changes the count now.
        let last = self.refs.load(Ordering::Acquire) == 1 || self.refs.fetch_sub(1, Ordering::AcqRel) == 1;
        if last {
            self.refs.store(0, Ordering::Relaxed);
            self.id.store(0, Ordering::Release);
        }
        last
    }
}

// spirit-level: allow(static-interior-mutability) serializes `record` on the slots, the one write to a slot that another thread may make while it is open
static WRITING: Mutex<()> = Mutex::new(());

type Slab = Box<[Slot]>;

/// The slabs by number: each made once, read by any thread that holds an id of one of its spans.
static SLABS: [OnceLock<Slab>; SLABS_MAX] = [const { OnceLock::new() }; SLABS_MAX];

/// The next slab never claimed.
static NEXT_SLAB: AtomicUsize = AtomicUsize::new(0);

// spirit-level: allow(static-interior-mutability) the slabs of threads that ended, for the next threads to claim
static FREE_SLABS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// The calling thread's slab, if it claimed one.
enum Owner {
    /// It made no span yet.
    Unclaimed,
    /// It holds slab number `slab`, `slots`, and took slot `hint` last.
    Slab {
        slab: usize,
        slots: &'static [Slot],
        hint: usize,
    },
    /// Every slab was held when it made its first span.
    Without,
}

/// The calling thread's [`Owner`], which gives its slab back when the thread ends.
struct Held(Owner);

impl Drop for Held {
    fn drop(&mut self) {
        if let Owner::Slab { slab, .. } = self.0 {
            lock(&FREE_SLABS).push(slab);
        }
    }
}

// spirit-level: allow(thread-local-state) the calling thread's slab: only that thread takes slots of it, so a new span takes no lock
thread_local! {
    static OWNER: RefCell<Held> = const { RefCell::new(Held(Owner::Unclaimed)) };
}

/// A slab for the calling thread: one an ended thread gave back, or one never claimed.
#[cold]
fn claim() -> Option<usize> {
    if let Some(slab) = lock(&FREE_SLABS).pop() {
        return Some(slab);
    }
    let slab = NEXT_SLAB.fetch_add(1, Ordering::Relaxed);
    (slab < SLABS_MAX).then_some(slab)
}

/// Slab `slab`, made at its first use.
fn slab(slab: usize) -> Option<&'static Slab> {
    Some(
        SLABS
            .get(slab)?
            .get_or_init(|| (0..SLAB_LEN).map(|_| Slot::new()).collect()),
    )
}

/// The id of slot `slot` of slab `slab`.
fn id_of(slab: usize, slot: usize) -> Option<NonZeroU64> {
    let n = slab.checked_mul(SLAB_LEN)?.checked_add(slot)?.checked_add(1)?;
    NonZeroU64::new(u64::try_from(n).ok()?)
}

/// Opens a span in a free slot of the calling thread's slab; `None` when the slab is full, every slab is held, or the
/// thread is torn down.
#[inline]
pub(crate) fn insert(callsite: At, cause: u64, values: &Kept) -> Option<NonZeroU64> {
    OWNER
        .try_with(|owner| {
            let mut held = owner.try_borrow_mut().ok()?;
            let owner = &mut held.0;
            let (number, slots, hint) = match *owner {
                Owner::Slab { slab, slots, hint } => (slab, slots, hint),
                Owner::Without => return None,
                Owner::Unclaimed => {
                    let Some((slab, slots)) = claim().and_then(|n| Some((n, self::slab(n)?))) else {
                        *owner = Owner::Without;
                        return None;
                    };
                    // Held from now on, even when a slab given back has no free slot yet.
                    *owner = Owner::Slab { slab, slots, hint: 0 };
                    (slab, &**slots, 0)
                }
            };
            // From the slot taken last, which the span closed since is likely to have freed, around the slab.
            let (after, before) = (slots.get(hint..)?, slots.get(..hint)?);
            let (at, slot) = (hint..)
                .zip(after)
                .chain((0..).zip(before))
                .find(|(_, slot)| slot.id.load(Ordering::Acquire) == 0)?;
            let id = id_of(number, at)?;
            slot.refs.store(1, Ordering::Relaxed);
            slot.callsite.store(callsite.get(), Ordering::Relaxed);
            slot.cause.store(cause, Ordering::Relaxed);
            slot.last.store(0, Ordering::Relaxed);
            slot.trace.set(Trace::Without);
            slot.write(values);
            slot.id.store(id.get(), Ordering::Release);
            *owner = Owner::Slab {
                slab: number,
                slots,
                hint: at,
            };
            Some(id)
        })
        .ok()
        .flatten()
}

/// Whether `id` names a span in a slot rather than one of [`crate::spans`].
#[inline]
pub(crate) fn holds(id: NonZeroU64) -> bool {
    id.get() <= SLAB_IDS_MAX
}

/// The slot of open span `id`; `None` when it is not one or closed.
#[inline]
pub(crate) fn get(id: NonZeroU64) -> Option<&'static Slot> {
    let n = usize::try_from(id.get().checked_sub(1)?).ok()?;
    let slot = SLABS
        .get(n.checked_div(SLAB_LEN)?)?
        .get()?
        .get(n.checked_rem(SLAB_LEN)?)?;
    (slot.id.load(Ordering::Acquire) == id.get()).then_some(slot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_is_taken_again_once_its_span_closes() {
        let first = insert(At::new(0), 0, &Kept::new()).unwrap();
        assert!(holds(first));
        let slot = get(first).unwrap();
        assert!(slot.release());
        assert!(get(first).is_none(), "a closed span has no slot");
        let again = insert(At::new(0), 0, &Kept::new()).unwrap();
        assert_eq!(again, first, "the free slot at the hint is taken first");
        assert!(get(again).unwrap().release());
    }

    #[test]
    fn a_full_slab_gives_no_slot() {
        let ids: Vec<NonZeroU64> = std::iter::from_fn(|| insert(At::new(0), 0, &Kept::new())).collect();
        assert_eq!(ids.len(), SLAB_LEN);
        for id in ids {
            assert!(get(id).unwrap().release());
        }
    }

    #[test]
    fn a_clone_keeps_the_slot_until_both_handles_go() {
        let id = insert(At::new(0), 0, &Kept::new()).unwrap();
        let slot = get(id).unwrap();
        slot.clone_ref();
        assert!(!slot.release());
        assert!(get(id).is_some());
        assert!(slot.release());
        assert!(get(id).is_none());
    }

    fn slab_number(id: NonZeroU64) -> u64 {
        id.get()
            .saturating_sub(1)
            .checked_div(u64::try_from(SLAB_LEN).unwrap())
            .unwrap()
    }

    #[test]
    fn a_live_thread_keeps_its_slab_across_spans() {
        let ids: Vec<NonZeroU64> = (0..3).map(|_| insert(At::new(0), 0, &Kept::new()).unwrap()).collect();
        let first = slab_number(*ids.first().unwrap());
        let other = std::thread::spawn(|| insert(At::new(0), 0, &Kept::new()).unwrap())
            .join()
            .unwrap();
        assert_ne!(slab_number(other), first, "a slab in use is not handed out");
        assert!(ids.iter().all(|id| slab_number(*id) == first));
        for id in ids {
            assert!(get(id).unwrap().release());
        }
    }

    #[test]
    fn a_thread_keeps_a_full_slab_it_claimed_until_slots_free() {
        let full: Vec<NonZeroU64> =
            std::thread::spawn(|| std::iter::from_fn(|| insert(At::new(0), 0, &Kept::new())).collect())
                .join()
                .unwrap();
        assert_eq!(full.len(), SLAB_LEN);
        let slab = slab_number(*full.first().unwrap());
        assert!(
            insert(At::new(0), 0, &Kept::new()).is_none(),
            "the slab claimed has no free slot"
        );
        assert!(
            insert(At::new(0), 0, &Kept::new()).is_none(),
            "and no other slab is claimed"
        );
        for id in full {
            assert!(get(id).unwrap().release());
        }
        let id = insert(At::new(0), 0, &Kept::new()).unwrap();
        assert_eq!(slab_number(id), slab, "a slot freed by another thread is taken");
        assert!(get(id).unwrap().release());
    }

    #[test]
    fn an_ended_thread_gives_its_slab_back() {
        let id = std::thread::spawn(|| insert(At::new(0), 0, &Kept::new()).unwrap())
            .join()
            .unwrap();
        let other = std::thread::spawn(|| insert(At::new(0), 0, &Kept::new()).unwrap())
            .join()
            .unwrap();
        assert_ne!(id, other, "the open span keeps its slot in the slab given back");
        assert_eq!(
            slab_number(id),
            slab_number(other),
            "the second thread claims the slab the first gave back"
        );
        assert!(get(id).unwrap().release());
        assert!(get(other).unwrap().release());
    }
}
