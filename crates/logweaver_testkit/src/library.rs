//! A library that logs through the `log` facade, as an application's dependencies do.

use exact_units::Bytes;

/// Logs the read of `piece`: its key-value at info, then the bytes read at debug, formatted.
pub fn read_piece(piece: u64, read: Bytes<u64>) {
    log::info!(piece; "read a piece");
    log::debug!("read {} bytes", read.get());
}
