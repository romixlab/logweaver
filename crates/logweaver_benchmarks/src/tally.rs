//! A sink that counts records and watches the drains that hand them: how long they were away, and the buffers they
//! found full.

use exact_units::{Count, Nanos, units};
use logweaver_marks::{Callsite, CallsiteId, Records, Sink, ThreadInfo, now};

/// Counts the records it is handed and watches the drains, allocating nothing.
#[derive(Default)]
pub struct Tally {
    /// Records handed to it.
    pub records: u64,
    /// What the drains that handed them found.
    pub drains: Drains,
    /// When the last drain ended.
    last: Option<Nanos<u64>>,
}

/// What the drains into one sink found: how long they were away, and the buffers that filled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Drains {
    /// Drains that ended.
    pub drains: u64,
    /// The longest time between the ends of two drains: how long a thread's records waited for a drain at most.
    pub away_max: Nanos<u64>,
    /// The buffers that filled and dropped records; `None` when none did.
    pub full: Option<Full>,
}

/// Buffers that filled before a drain took them, and dropped the records that did not fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Full {
    /// Records the threads dropped.
    pub dropped: Count<units::Record, u64>,
    /// The fewest records one of these buffers held when the drain took it.
    pub held_min: Count<units::Record, u64>,
}

impl Sink for Tally {
    fn callsite(&mut self, _id: CallsiteId, _callsite: &'static Callsite) {}

    fn records(&mut self, thread: ThreadInfo<'_>, records: Records<'_>) {
        let handed = u64::try_from(records.count()).unwrap_or(u64::MAX);
        self.records = self.records.saturating_add(handed);
        if thread.dropped.get() != 0 {
            let full = self.drains.full.get_or_insert(Full {
                dropped: Count::new(0),
                held_min: Count::new(handed),
            });
            full.dropped = Count::new(full.dropped.get().saturating_add(thread.dropped.get()));
            full.held_min = full.held_min.min(Count::new(handed));
        }
    }

    fn gauge(&mut self, _at: Nanos<u64>, _name: &'static str, _value: i64) {}

    fn drained(&mut self) {
        let at = now();
        if let Some(last) = self.last {
            let away = Nanos::new(at.get().saturating_sub(last.get()));
            self.drains.away_max = self.drains.away_max.max(away);
        }
        self.drains.drains = self.drains.drains.saturating_add(1);
        self.last = Some(at);
    }
}

/// A thread's buffer filled by one workload with no drain: the records it holds, and how fast the workload fills it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Buffer {
    /// Records a full buffer holds at least: those it held at its first drop, less one call's records, as where a
    /// call's records meet the buffer's end varies.
    pub full_min: Count<units::Record, u64>,
    /// How long the workload took to fill it: a drain away longer drops records.
    pub fills_in: Nanos<u64>,
}
