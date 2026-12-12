//! The tables marks are named from: a run's keyed callsite track, read once, or this process's live callsites.

use std::collections::BTreeMap;

use eventfull_core::Tick;
use eventfull_view::decode::RunAt;
use logweaver_core::{CallsiteDefOwned, MarkKind};
use shrink_wrap::prelude::*;

use crate::CALLSITES_READ_MAX;
use crate::decoder::{Fields, Site, Table};

/// The callsite definitions a run holds, by number, read from its keyed callsite track once.
pub(crate) struct Saved {
    sites: BTreeMap<u32, CallsiteDefOwned>,
}

impl Saved {
    /// The definitions in force at the end of `run`'s callsite track, up to [`CALLSITES_READ_MAX`]; None when the run
    /// has no such track or it does not read.
    ///
    /// Each piece of the run carries every definition put before it, so a run whose first pieces are gone names its
    /// marks from the pieces left. A definition that does not decode is left out: its marks show their callsite's
    /// number.
    pub(crate) fn read(run: RunAt<'_>) -> Option<Self> {
        let track = run.track(logweaver::tracks::CALLSITES)?;
        let keys = run
            .reader()
            .chain_of(track)
            .keys_at(track, Tick(i64::MAX), b"")
            .ok()??;
        let sites = keys
            .keys
            .values()
            .take(CALLSITES_READ_MAX)
            .filter_map(|put| CallsiteDefOwned::from_ww_bytes_owned(&put.value).ok())
            .map(|def| (def.id.get(), def))
            .collect();
        Some(Self { sites })
    }
}

impl Table for Saved {
    fn site(&self, id: u32) -> Option<Site<'_>> {
        let def = self.sites.get(&id)?;
        Some(Site {
            name: &def.name,
            kind: def.kind,
            level: def.level,
            target: &def.target,
            file: &def.file,
            line: def.line,
            message: &def.message,
            fields: Fields::Saved(&def.fields),
        })
    }
}

/// This process's callsites as they register: they name the marks of the run this process writes, also those whose
/// definition is not sealed yet.
pub(crate) struct Live;

impl Table for Live {
    fn site(&self, id: u32) -> Option<Site<'_>> {
        let callsite = logweaver_marks::callsite(logweaver_marks::CallsiteId::new(id)?)?;
        Some(Site {
            name: callsite.name(),
            kind: match callsite.kind() {
                logweaver_marks::MarkKind::Span => MarkKind::Span,
                logweaver_marks::MarkKind::Instant => MarkKind::Instant,
            },
            level: callsite.level(),
            target: callsite.target(),
            file: callsite.file(),
            line: callsite.line(),
            message: callsite.message(),
            fields: Fields::Live(callsite.fields()),
        })
    }
}
