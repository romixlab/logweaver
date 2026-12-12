//! The values in force on a run's keyed state tracks, as a reader of its pieces finds them.

use eventfull_core::Tick;
use eventfull_store::{ChainReader, PieceSources, StoreError};

/// The values in force at the end of chain `r` on its keyed state track labelled `label`.
///
/// They come in the order of their keys, with whether every record that may change them was read. Empty when the
/// chain has no such track.
pub fn values<P: PieceSources>(r: &ChainReader<P>, label: &str) -> Result<(Vec<Vec<u8>>, bool), StoreError> {
    // the chain's tracks list only those with items: a keyed track's puts are not
    let Some(track) = r
        .described()
        .tracks
        .values()
        .find(|d| d.label == label)
        .map(eventfull_store::describe::track_def_id)
    else {
        return Ok((Vec::new(), true));
    };
    let Some(keys) = r.keys_at(track, Tick(i64::MAX), b"")? else {
        return Ok((Vec::new(), true));
    };
    Ok((keys.keys.into_values().map(|v| v.value).collect(), keys.whole))
}
