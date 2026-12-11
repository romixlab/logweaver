//! The drain: takes each thread's records by swapping its buffer for a spare, and hands them to a sink.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread::JoinHandle;
use std::time::Duration;

use exact_units::{Bytes, Count, Millis, Nanos, units};

use crate::boost::{self, BoostChange};
use crate::budget::OverBudget;
use crate::callsite::{self, Callsite, CallsiteId};
use crate::clock::now;
use crate::filter::{self, FilterChange};
use crate::gauge::{self, Gauge, PulledGauge};
use crate::mark::suppress;
use crate::record::Records;
use crate::thread::{self, ThreadBuf, ThreadInfo, lock};

static DROPPED: AtomicU64 = AtomicU64::new(0);
static ARGS_LOST: AtomicU64 = AtomicU64::new(0);
static UNREGISTERED: AtomicU64 = AtomicU64::new(0);

#[cold]
pub(crate) fn count_dropped() {
    DROPPED.fetch_add(1, Ordering::Relaxed);
}

#[cold]
pub(crate) fn count_args_lost() {
    ARGS_LOST.fetch_add(1, Ordering::Relaxed);
}

#[cold]
pub(crate) fn count_unregistered() {
    UNREGISTERED.fetch_add(1, Ordering::Relaxed);
}

/// What the marks of this process lost since it started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counts {
    /// Records dropped on a full thread buffer, or made after their thread's buffer was gone.
    pub dropped: Count<units::Record, u64>,
    /// Arguments left out of their mark: past [`crate::ARGS_MAX`] bytes or a field past [`crate::FIELDS_MAX`].
    pub args_lost: Count<units::Item, u64>,
    /// Marks not recorded because [`crate::CALLSITES_MAX`] callsites were registered before theirs.
    pub unregistered: Count<units::Record, u64>,
}

/// What the marks of this process lost since it started.
pub fn counts() -> Counts {
    Counts {
        dropped: Count::new(DROPPED.load(Ordering::Relaxed)),
        args_lost: Count::new(ARGS_LOST.load(Ordering::Relaxed)),
        unregistered: Count::new(UNREGISTERED.load(Ordering::Relaxed)),
    }
}

/// Where a drain hands what it took: a writer into a run, or a test's list.
pub trait Sink {
    /// A callsite registered since the last drain, handed before the first record of it.
    fn callsite(&mut self, id: CallsiteId, callsite: &'static Callsite);

    /// The records of one thread since the last drain, oldest first.
    fn records(&mut self, thread: ThreadInfo<'_>, records: Records<'_>);

    /// The value of a gauge at time `at`.
    fn gauge(&mut self, at: Nanos<u64>, name: &'static str, value: i64);

    /// The end of a drain: every thread's records and the gauges were handed on. A sink that writes in batches
    /// writes its batch here; the default does nothing.
    fn drained(&mut self) {}

    /// A replace of the filter since the last drain, handed before the drain's records; the first drain hands the
    /// filter in force, unless the filter was never set. A writer records it in the run, so that a reader sees
    /// which records were selected when. The default does nothing.
    fn filter(&mut self, _change: &FilterChange) {}

    /// What a target's records lost past its budget ([`crate::target_budget`]) since the drain before, on every
    /// thread; handed after the drain's records, once per target that lost any. A writer records it in the run. The
    /// default does nothing.
    fn over_budget(&mut self, _loss: OverBudget) {}

    /// A boost's start or end since the last drain ([`crate::boost`]), handed after the filter's changes and before
    /// the drain's records; the first drain hands the start of each boost in force. A writer records it in the run.
    /// The default does nothing.
    fn boost(&mut self, _change: &BoostChange) {}
}

/// Takes the records of every marking thread and hands them to a [`Sink`], with the callsites and gauges.
///
/// Records are taken by swapping a thread's buffer for an empty spare: a thread waits for its buffer only during
/// the swap. A drain allocates nothing once it has seen every thread, callsite and gauge it hands on. Callsites are
/// handed on from the first one, once per drain: a process runs one drain at a time, or each sink gets a share of
/// the records.
#[derive(Debug, Default)]
pub struct Drain {
    spare: Vec<u8>,
    threads: Vec<Arc<ThreadBuf>>,
    callsites_seen: usize,
    callsites: Vec<(CallsiteId, &'static Callsite)>,
    gauges: Vec<&'static Gauge>,
    pulled: Vec<Arc<PulledGauge>>,
    /// The number of the last filter change handed on; `None` before the first.
    filter_seen: Option<u64>,
    filter_changes: Vec<FilterChange>,
    /// The number of the last boost change handed on; `None` before the first.
    boost_seen: Option<u64>,
    boost_changes: Vec<BoostChange>,
    /// Records and bytes each target slot dropped over its budget, gathered from the threads in this drain.
    over: Vec<(u64, u64)>,
}

impl Drain {
    /// A drain with a spare buffer of [`crate::thread_buffer`] bytes.
    pub fn new() -> Self {
        Self {
            spare: Vec::with_capacity(thread::buffer_capacity()),
            ..Self::default()
        }
    }

    /// Ends the boosts due ([`boost::end_boosts_due`]), hands the filter's and the boosts' changes since the last
    /// drain to `sink`, then every thread's records, then the gauges, then tells it the drain ended
    /// ([`Sink::drained`]); the calling thread's own marks are suppressed meanwhile.
    pub fn drain(&mut self, sink: &mut impl Sink) {
        let _quiet = suppress();
        boost::end_boosts_due(now());
        self.filter_changes(sink);
        self.boost_changes(sink);
        self.threads.clear();
        thread::threads(&mut self.threads);
        for buf in &self.threads {
            let ended = buf.ended.load(Ordering::Acquire);
            let dropped = {
                let mut buffer = lock(&buf.buffer);
                if buffer.records.capacity() > self.spare.capacity() {
                    self.spare.reserve_exact(buffer.records.capacity());
                }
                std::mem::swap(&mut buffer.records, &mut self.spare);
                let over = &mut self.over;
                buffer.credits.take_dropped(&mut |slot, records, bytes| {
                    if over.len() <= slot {
                        over.resize(slot.saturating_add(1), (0, 0));
                    }
                    if let Some((r, b)) = over.get_mut(slot) {
                        *r = r.saturating_add(records);
                        *b = b.saturating_add(bytes);
                    }
                });
                // Under the lock: the drops of the buffer taken, none of the next one's.
                Count::new(buf.dropped.swap(0, Ordering::Relaxed))
            };
            self.callsites.clear();
            callsite::registered_since(self.callsites_seen, &mut self.callsites);
            self.callsites_seen = self.callsites_seen.saturating_add(self.callsites.len());
            for &(id, callsite) in &self.callsites {
                sink.callsite(id, callsite);
            }
            if !self.spare.is_empty() || dropped.get() != 0 {
                let info = ThreadInfo {
                    id: buf.id,
                    name: &buf.name,
                    dropped,
                };
                sink.records(info, Records::new(&self.spare, buf.id));
            }
            self.spare.clear();
            if ended {
                buf.released.store(true, Ordering::Relaxed);
            }
        }
        self.over_budget(sink);
        self.gauges(sink);
        sink.drained();
    }

    /// The threads the last drain visited: those marking, and those ended whose records it took.
    pub fn threads(&self) -> usize {
        self.threads.len()
    }

    fn filter_changes(&mut self, sink: &mut impl Sink) {
        let latest = filter::latest_change();
        if self.filter_seen == Some(latest) {
            return;
        }
        if latest == 0 {
            // Never set: every change from the first is news.
            self.filter_seen = Some(0);
            return;
        }
        self.filter_changes.clear();
        filter::changes_since(self.filter_seen, &mut self.filter_changes);
        for change in &self.filter_changes {
            sink.filter(change);
            self.filter_seen = Some(change.seq.get());
        }
        self.filter_changes.clear();
    }

    fn boost_changes(&mut self, sink: &mut impl Sink) {
        let latest = boost::latest_change();
        if self.boost_seen == Some(latest) {
            return;
        }
        self.boost_changes.clear();
        let latest = boost::changes_since(self.boost_seen, &mut self.boost_changes);
        for change in &self.boost_changes {
            sink.boost(change);
        }
        self.boost_seen = Some(latest);
        self.boost_changes.clear();
    }

    fn over_budget(&mut self, sink: &mut impl Sink) {
        for (slot, (records, bytes)) in self.over.iter_mut().enumerate() {
            if *records != 0 {
                sink.over_budget(OverBudget {
                    target: callsite::target_of(slot),
                    dropped: Count::new(*records),
                    bytes: Bytes::new(*bytes),
                });
                *records = 0;
                *bytes = 0;
            }
        }
    }

    fn gauges(&mut self, sink: &mut impl Sink) {
        self.gauges.clear();
        self.pulled.clear();
        gauge::registered(&mut self.gauges, &mut self.pulled);
        let at = now();
        for g in &self.gauges {
            sink.gauge(at, g.name(), g.get());
        }
        for p in &self.pulled {
            sink.gauge(at, p.name, (p.read)());
        }
    }
}

/// A thread that drains every so often into a sink, until stopped.
#[derive(Debug)]
pub struct Draining<S> {
    stop: SyncSender<()>,
    thread: JoinHandle<S>,
}

impl<S: Sink + Send + 'static> Draining<S> {
    /// Starts a thread named `logweaver drain` that drains into `sink` every `every`.
    ///
    /// # Errors
    ///
    /// When the thread cannot be started.
    pub fn start(mut sink: S, every: Millis<u64>) -> std::io::Result<Self> {
        let (stop, stopped) = mpsc::sync_channel(1);
        let pause = Duration::from_millis(every.get());
        let thread = std::thread::Builder::new()
            .name("logweaver drain".to_owned())
            .spawn(move || {
                let mut drain = Drain::new();
                loop {
                    drain.drain(&mut sink);
                    match stopped.recv_timeout(pause) {
                        Err(RecvTimeoutError::Timeout) => {}
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                drain.drain(&mut sink);
                sink
            })?;
        Ok(Self { stop, thread })
    }

    /// Stops the thread after a last drain and gives the sink back.
    ///
    /// # Errors
    ///
    /// The panic of the sink, when it panicked.
    pub fn stop(self) -> std::thread::Result<S> {
        // A full channel already holds a stop; a closed one means the thread ended.
        let _sent = self.stop.try_send(());
        self.thread.join()
    }
}
