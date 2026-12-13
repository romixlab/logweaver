//! A run's spans, messages and fields named in eventfull's timeline.
//!
//! A lane of a logweaver run holds marks as `MarkItem`s, and a lane of async spans `AsyncMarkItem`s: a callsite's number, the arguments as the capture encoded
//! them, and links. Numbers are given per process, in the order callsites first mark, so the same number names other
//! callsites in runs of other processes. The decoder here is made per run (eventfull's `DecoderFactory`): it reads
//! the definitions in force on the run's keyed callsite track ([`logweaver::tracks::CALLSITES`]) once into a table,
//! and names each mark from that table. Each piece of a run carries every definition put before it, so a run whose
//! first pieces are gone still names its marks. A lane of several runs names each layer's marks from its own run.
//!
//! An application registers it with the timeline's decoders in one call, [`register`]. One that writes its own run
//! and shows it ([`register_with_own_run`]) names that run's marks from its live callsites instead: a decoder is made
//! once per run, and a callsite registered later is in the live table at once, before its definition is sealed.
//!
//! ```
//! use std::sync::Arc;
//! use eventfull_view::decode::Decoders;
//!
//! let mut decoders = Decoders::default();
//! logweaver_decoder::register(&mut decoders);
//! // timeline.set_decoders(Arc::new(decoders));
//! # let _ = Arc::new(decoders);
//! ```
//!
//! A mark's labels, longest first, are its message put together with its arguments and the fields it does not place
//! (`read 7 bytes lane=3`), the message alone, and the callsite's name. A span without a message is its name and its
//! fields. Its tooltip lists the callsite, the message, each field by name, the level, the place, the cause and
//! whether arguments were lost; an async span's also who opened it and how it came to its end. Its colour category is its level, 0 for an error to 4 for trace. Once the buffers
//! given have grown, a frame allocates nothing.

mod decoder;
mod table;

use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_view::decode::{Decoder, DecoderFactory, Decoders, ItemType, RunAt};

use crate::decoder::{AsyncMarks, Marks};
use crate::table::{Live, Saved};

/// Callsite definitions kept from a run at most, the lowest keys first: those past it are left out and their marks
/// show their number.
pub const CALLSITES_READ_MAX: usize = 1 << 16;

/// The item type of a lane of a logweaver run: `logweaver_core`'s `MarkItem`.
pub fn mark_type() -> ItemType {
    ItemType::new(logweaver_core::CRATE.crate_id, "MarkItem")
}

/// The item type of a lane of async spans: `logweaver_core`'s `AsyncMarkItem`.
pub fn async_mark_type() -> ItemType {
    ItemType::new(logweaver_core::CRATE.crate_id, "AsyncMarkItem")
}

/// Names the marks of every run from the run's own callsite definitions, registered in `decoders` for
/// [`mark_type`] and [`async_mark_type`].
pub fn register(decoders: &mut Decoders) {
    register_names(decoders, MarkNames::default());
}

/// [`register`], with the marks of run `own`, the one this process writes, named from its live callsites.
pub fn register_with_own_run(decoders: &mut Decoders, own: RunId) {
    register_names(decoders, MarkNames::with_own_run(own));
}

fn register_names(decoders: &mut Decoders, names: MarkNames) {
    decoders.register_per_run(mark_type(), Arc::new(names));
    decoders.register_per_run(async_mark_type(), Arc::new(AsyncNames(names)));
}

/// Makes the decoder of a run's marks: from the run's callsite track, read once, or for this process's own run from
/// its live callsites.
#[derive(Clone, Copy, Debug, Default)]
pub struct MarkNames {
    own: Option<RunId>,
}

impl MarkNames {
    /// Names the marks of run `own`, the one this process writes, from its live callsites; others as the default.
    pub fn with_own_run(own: RunId) -> Self {
        Self { own: Some(own) }
    }
}

impl DecoderFactory for MarkNames {
    /// The decoder of `run`'s marks; None for a run with no callsite track, whose marks fall back to their fields.
    fn for_run(&self, run: RunAt<'_>) -> Option<Arc<dyn Decoder>> {
        if self.own == Some(run.id()) {
            return Some(Arc::new(Marks { table: Live }));
        }
        Some(Arc::new(Marks {
            table: Saved::read(run)?,
        }))
    }
}

/// Makes the decoder of a run's async spans, from the callsites [`MarkNames`] reads.
struct AsyncNames(MarkNames);

impl DecoderFactory for AsyncNames {
    fn for_run(&self, run: RunAt<'_>) -> Option<Arc<dyn Decoder>> {
        if self.0.own == Some(run.id()) {
            let marks = Marks { table: Live };
            return Some(Arc::new(AsyncMarks { marks }));
        }
        let marks = Marks {
            table: Saved::read(run)?,
        };
        Some(Arc::new(AsyncMarks { marks }))
    }
}
