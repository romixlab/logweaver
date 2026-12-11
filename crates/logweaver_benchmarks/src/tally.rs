//! A sink that counts records.

use exact_units::Nanos;
use logweaver_marks::{Callsite, CallsiteId, Records, Sink, ThreadInfo};

/// Counts the records it is handed, allocating nothing.
#[derive(Default)]
pub struct Tally {
    /// Records handed to it.
    pub records: u64,
}

impl Sink for Tally {
    fn callsite(&mut self, _id: CallsiteId, _callsite: &'static Callsite) {}

    fn records(&mut self, _thread: ThreadInfo<'_>, records: Records<'_>) {
        let handed = u64::try_from(records.count()).unwrap_or(u64::MAX);
        self.records = self.records.saturating_add(handed);
    }

    fn gauge(&mut self, _at: Nanos<u64>, _name: &'static str, _value: i64) {}
}
