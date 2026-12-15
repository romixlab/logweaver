//! The callsite definitions of a run: what names its marks and their fields.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_store::describe::track_def_id;
use eventfull_store::{ChainReader, PieceSources, StoreError};
use eventfull_time::Tick;
use logweaver::tracks;
use logweaver_core::{Args, CallsiteDefOwned, CallsiteId, Piece, Value, pieces};
use shrink_wrap::prelude::*;

/// Callsite definitions read from one run at most: a run past it names its other marks by number only.
pub(crate) const CALLSITES_MAX: usize = 1 << 16;

/// The callsite definitions of one run, by number.
#[derive(Clone, Debug, Default)]
pub(crate) struct Sites {
    by_id: BTreeMap<u32, Arc<CallsiteDefOwned>>,
}

impl Sites {
    /// The definitions in force at the end of `chain`'s callsite track, up to [`CALLSITES_MAX`]; none when it has no
    /// such track.
    ///
    /// Each piece of a run carries every definition put before it, so pieces whose earlier pieces are gone still
    /// name their marks. A definition that does not decode is left out: its marks have no definition.
    pub(crate) fn read<P: PieceSources>(chain: &ChainReader<P>) -> Result<Self, StoreError> {
        let described = chain.described();
        let def = described.tracks.values().find(|d| d.label == tracks::CALLSITES);
        let Some(track) = def.map(track_def_id) else {
            return Ok(Self::default());
        };
        let Some(keys) = chain.keys_at(track, Tick(i64::MAX), b"")? else {
            return Ok(Self::default());
        };
        let by_id = keys
            .keys
            .values()
            .take(CALLSITES_MAX)
            .filter_map(|put| CallsiteDefOwned::from_ww_bytes_owned(&put.value).ok())
            .map(|def| (def.id.get(), Arc::new(def)))
            .collect();
        Ok(Self { by_id })
    }

    /// The definition of callsite `id`.
    pub(crate) fn get(&self, id: CallsiteId) -> Option<&Arc<CallsiteDefOwned>> {
        self.by_id.get(&id.get())
    }
}

/// The value of field `name` among `args`, the arguments of a mark of callsite `def`; `None` when the callsite has no
/// such field or the mark no such argument.
pub(crate) fn field<'a>(def: &CallsiteDefOwned, args: &'a [u8], name: &str) -> Option<Value<'a>> {
    let index = def.fields.iter().position(|f| f.name == name)?;
    let index = u8::try_from(index).ok()?;
    Args::new(args)
        .map_while(Result::ok)
        .find(|a| a.field == index)
        .map(|a| a.value)
}

/// The message of callsite `def` put together with `args`, the arguments of one of its marks: a field the mark has no
/// argument for stays in braces.
pub(crate) fn message(def: &CallsiteDefOwned, args: &[u8]) -> String {
    let mut text = String::new();
    for piece in pieces(&def.message) {
        match piece {
            Piece::Text(t) => text.push_str(t),
            Piece::Field(name) => {
                if let Some(value) = field(def, args, name) {
                    text.push_str(&value.to_string());
                } else {
                    text.push('{');
                    text.push_str(name);
                    text.push('}');
                }
            }
        }
    }
    text
}
