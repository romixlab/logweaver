//! Buffers per thread: each marking thread appends to its own, a drain swaps it for a spare.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use exact_units::{Bytes, Count, Seq, units};

use exact_units::Nanos;

use crate::boost::{BOOSTS_MAX, SLOT_BOOST};
use crate::budget::Credits;
use crate::counts::count_dropped;
use crate::id::ThreadId;
use crate::open::Table;
use crate::sync::lock;

/// Bytes a thread's buffer holds between two drains unless [`set_thread_buffer`] says otherwise: about 6 000 spans
/// with a few numbers each.
pub const THREAD_BUFFER_DEFAULT: Bytes<u32> = Bytes::new(256 << 10);

/// A marking thread as a drain hands it on, with what it lost since the last drain.
#[derive(Clone, Copy, Debug)]
pub struct ThreadInfo<'a> {
    /// Its number.
    pub id: ThreadId,
    /// Its name, or `thread N` for a thread without one.
    pub name: &'a str,
    /// It was given a name.
    pub named: bool,
    /// Records it dropped on a full buffer since the last drain: the gap is between the last record handed on before
    /// and the first one now.
    pub dropped: Count<units::Record, u64>,
}

static BUFFER_SIZE: AtomicU32 = AtomicU32::new(THREAD_BUFFER_DEFAULT.get());

/// Sets the bytes the buffer of each thread that marks from now on holds between two drains.
///
/// Threads that marked before keep their buffers. [`crate::Drain`]s grow their spare to the largest buffer they meet.
pub fn set_thread_buffer(size: Bytes<u32>) {
    BUFFER_SIZE.store(size.get(), Ordering::Relaxed);
}

/// The bytes the buffer of a thread that marks from now on holds: [`THREAD_BUFFER_DEFAULT`] unless set.
pub fn thread_buffer() -> Bytes<u32> {
    Bytes::new(BUFFER_SIZE.load(Ordering::Relaxed))
}

/// [`thread_buffer`] in bytes of memory.
pub(crate) fn buffer_capacity() -> usize {
    usize::try_from(thread_buffer().get()).unwrap_or(usize::MAX)
}

/// A thread that ended, every record it made handed on: see [`crate::Sink::ended`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadEnded {
    /// Its number.
    pub id: ThreadId,
    /// The first number of the threads whose every record starts after its last one ended. A thread numbered lower
    /// marked while it still ran, or may have.
    pub later: u32,
}

/// What a thread hands the drains: its records and its grants of the targets' budgets.
pub(crate) struct Buffer {
    /// Records since the last drain; its capacity is the limit and never grows.
    pub(crate) records: Vec<u8>,
    /// The thread's grants, and the records each target dropped over its budget since the last drain.
    pub(crate) credits: Credits,
}

/// Shows how many bytes of records it holds, not the bytes: they may hold a secret value.
impl std::fmt::Debug for Buffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Buffer")
            .field("records", &self.records.len())
            .field("credits", &self.credits)
            .finish()
    }
}

/// One thread's buffer, shared between the thread and the drains.
#[derive(Debug)]
pub(crate) struct ThreadBuf {
    pub(crate) id: ThreadId,
    pub(crate) name: String,
    /// It was given its name; without one the name is its number.
    pub(crate) named: bool,
    /// Its records and grants.
    pub(crate) buffer: Mutex<Buffer>,
    /// Records dropped on the full buffer since the last drain; changed and read only under the buffer's lock.
    pub(crate) dropped: AtomicU64,
    /// The async spans it opened that have not ended, on any thread.
    pub(crate) open: Mutex<Table>,
    /// Set when the thread ended: no record is added after.
    pub(crate) ended: AtomicBool,
    /// Read once it ended: the first number of the threads that registered after it did.
    pub(crate) later: AtomicU32,
    /// Set by the drain that told its sink of the end.
    pub(crate) told: AtomicBool,
    /// Set by the drain that took the records left after the thread and the async spans it opened ended: the list
    /// lets it go.
    pub(crate) released: AtomicBool,
}

// spirit-level: allow(static-interior-mutability) every marking thread registers here once; drains read the list to visit each thread's buffer
static THREADS: Mutex<Vec<Arc<ThreadBuf>>> = Mutex::new(Vec::new());

static NEXT_THREAD: AtomicU32 = AtomicU32::new(1);

/// A thread's own handle on its buffer: dropped when the thread ends.
struct Local(Arc<ThreadBuf>);

impl Drop for Local {
    fn drop(&mut self) {
        // An exchange with the one in `register`: a thread that reads this number or a later one started after this
        // point, and its clock reads no earlier than this thread's did
        let later = NEXT_THREAD.fetch_add(0, Ordering::AcqRel);
        self.0.later.store(later, Ordering::Relaxed);
        self.0.ended.store(true, Ordering::Release);
    }
}

fn register() -> Option<Local> {
    let id = ThreadId::new(NEXT_THREAD.fetch_add(1, Ordering::AcqRel))?;
    let thread = std::thread::current();
    let name = thread
        .name()
        .map_or_else(|| format!("thread {}", id.get()), str::to_owned);
    let buf = Arc::new(ThreadBuf {
        id,
        name,
        named: thread.name().is_some(),
        buffer: Mutex::new(Buffer {
            records: Vec::with_capacity(buffer_capacity()),
            credits: Credits::default(),
        }),
        dropped: AtomicU64::new(0),
        open: Mutex::default(),
        ended: AtomicBool::new(false),
        later: AtomicU32::new(0),
        told: AtomicBool::new(false),
        released: AtomicBool::new(false),
    });
    lock(&THREADS).push(Arc::clone(&buf));
    Some(Local(buf))
}

thread_local! {
    static LOCAL: Option<Local> = register();
}

/// The calling thread's id, registering the thread; `None` once its thread-locals are gone or ids ran out.
pub(crate) fn current_id() -> Option<ThreadId> {
    LOCAL.try_with(|l| l.as_ref().map(|l| l.0.id)).ok().flatten()
}

/// Registers the calling thread, unless it is.
#[cold]
fn enter() {
    // A thread whose thread-locals are gone stays unregistered: its marks are counted dropped as they end
    let _registered = LOCAL.try_with(|_| ());
}

/// The calling thread's buffer, registering the thread; `None` as [`current_id`] gives it.
pub(crate) fn current() -> Option<Arc<ThreadBuf>> {
    LOCAL.try_with(|l| l.as_ref().map(|l| Arc::clone(&l.0))).ok().flatten()
}

/// Appends a record of `len` bytes of target slot `target`, ended at `end` and written by `write`, to the calling
/// thread's buffer. Drops and counts it when the buffer has no room until the next drain, when its target's budget is
/// spent, or when the thread's buffer is gone.
#[inline]
pub(crate) fn push((target, end): (u16, Nanos<u64>), len: usize, write: impl FnOnce(&mut Vec<u8>)) {
    let pushed = LOCAL.try_with(|l| {
        let Some(Local(buf)) = l else { return false };
        let mut buffer = lock(&buf.buffer);
        let Buffer { records, credits } = &mut *buffer;
        let room = records.capacity().saturating_sub(records.len());
        if len > room {
            drop_full(buf, buffer, || ());
            count_dropped();
            return true;
        }
        if !credits.spend(target, len, end) {
            return true;
        }
        let capacity = records.capacity();
        write(records);
        debug_assert!(records.capacity() == capacity, "a thread's buffer never grows");
        true
    });
    if !matches!(pushed, Ok(true)) {
        count_dropped();
    }
}

/// Drops a record that does not fit in `buffer`, the locked buffer of `buf`, and lets the buffer go.
///
/// The drop is counted under the lock, so the drain that takes this buffer takes its drops with it. `unlocked` runs
/// once the lock is let go, where a drain may take it; [`push`] passes nothing.
pub(crate) fn drop_full(buf: &ThreadBuf, buffer: MutexGuard<'_, Buffer>, unlocked: impl FnOnce()) {
    buf.dropped.fetch_add(1, Ordering::Relaxed);
    drop(buffer);
    unlocked();
}

/// Copies the registered threads into `out`, letting go of those a drain released.
pub(crate) fn threads(out: &mut Vec<Arc<ThreadBuf>>) {
    let mut all = lock(&THREADS);
    all.retain(|t| !t.released.load(Ordering::Relaxed));
    out.extend(all.iter().cloned());
}

/// The calling thread's marking state: only its own marks and guards change it.
struct State {
    /// Spans open on the thread.
    depth: Cell<u16>,
    /// The number of its last mark.
    seq: Cell<Seq<units::Event, u64>>,
    /// Suppress guards held.
    suppressed: Cell<u32>,
    /// The slots of the boosts inside spans that spans open on the thread entered.
    boosted: Cell<u16>,
    /// The boost each slot held when a span entered it: one that ended since, its slot taken by another, is not
    /// the thread's.
    entered: [Cell<u64>; BOOSTS_MAX],
}

thread_local! {
    static STATE: State = const {
        State {
            depth: Cell::new(0),
            seq: Cell::new(Seq::new(0)),
            suppressed: Cell::new(0),
            boosted: Cell::new(0),
            entered: [const { Cell::new(0) }; BOOSTS_MAX],
        }
    };
}

/// The depth of the next span on this thread; counts it in when `enter`.
#[inline]
pub(crate) fn depth(enter: bool) -> u16 {
    STATE.with(|s| {
        let now = s.depth.get();
        if enter {
            s.depth.set(now.saturating_add(1));
        }
        now
    })
}

/// Sets this thread's depth back to `depth`, as a span that started there ends.
#[inline]
pub(crate) fn leave(depth: u16) {
    STATE.with(|s| s.depth.set(depth));
}

/// The number of the calling thread's next mark, from 1. The first registers the thread, so it is taken before the mark
/// reads its start: a thread that registered after another ended then has no mark that starts before that end.
#[inline]
pub(crate) fn next_seq() -> Seq<units::Event, u64> {
    STATE.with(|s| {
        let last = s.seq.get();
        if last.get() == 0 {
            enter();
        }
        let next = last.next();
        s.seq.set(next);
        next
    })
}

/// Where a thread stands among its marks: another place after each mark it makes and each span it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    /// The number of its last mark.
    seq: Seq<units::Event, u64>,
    /// Spans open on it.
    depth: u16,
}

/// The calling thread's place. A thread without a mark is registered, for the reason [`next_seq`] gives.
#[inline]
pub(crate) fn place() -> Place {
    STATE.with(|s| {
        let seq = s.seq.get();
        if seq.get() == 0 {
            enter();
        }
        Place {
            seq,
            depth: s.depth.get(),
        }
    })
}

/// Whether the calling thread holds a suppress guard.
#[inline]
pub(crate) fn suppressed() -> bool {
    STATE.with(|s| s.suppressed.get() != 0)
}

/// Counts a suppress guard in (`hold`) or out on the calling thread.
pub(crate) fn suppress(hold: bool) {
    STATE.with(|s| {
        let held = s.suppressed.get();
        s.suppressed.set(if hold {
            held.saturating_add(1)
        } else {
            held.saturating_sub(1)
        });
    });
}

/// What a span that enters boosts sets back as it ends ([`leave_boosts`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Entered {
    /// The slots entered before it.
    before: u16,
    /// Slots of `before` it entered again: their boost had ended and another took the slot.
    stale: u16,
}

/// Enters the boosts of slots `opens` on the calling thread, as a span that opens them starts.
pub(crate) fn enter_boosts(opens: u16) -> Entered {
    STATE.with(|s| {
        let before = s.boosted.get();
        let mut stale = 0;
        for (slot, (entered, boost)) in s.entered.iter().zip(&SLOT_BOOST).enumerate() {
            let bit = 1 << slot;
            if opens & bit == 0 {
                continue;
            }
            let current = boost.load(Ordering::Relaxed);
            if before & bit != 0 && entered.get() != current {
                stale |= bit;
            }
            entered.set(current);
        }
        s.boosted.set(before | opens);
        Entered { before, stale }
    })
}

/// Sets the slots the calling thread entered back to those before `entered`, as the span that entered more ends.
/// An outer span's slot entered again stays out of the boost that took the slot since.
pub(crate) fn leave_boosts(entered: Entered) {
    STATE.with(|s| {
        for (slot, held) in s.entered.iter().enumerate() {
            if entered.stale & 1 << slot != 0 {
                held.set(0);
            }
        }
        s.boosted.set(entered.before);
    });
}

/// Whether the calling thread is inside a span of a boost of slots `inside` that is still in force.
pub(crate) fn boosted(inside: u16) -> bool {
    STATE.with(|s| {
        let slots = s.boosted.get() & inside;
        slots != 0
            && s.entered
                .iter()
                .zip(&SLOT_BOOST)
                .enumerate()
                .any(|(slot, (entered, boost))| {
                    slots & 1 << slot != 0 && entered.get() != 0 && entered.get() == boost.load(Ordering::Relaxed)
                })
    })
}
