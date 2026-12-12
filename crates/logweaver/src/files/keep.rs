//! Which of the oldest pieces a trim removes.

use std::num::NonZeroU32;

use exact_units::{Bytes, Secs};

use super::{Now, Piece, host_elapsed_ns, secs_ns, wall_elapsed_ns};

/// [`Keep::age_max`] unless the application sets one: none, a piece is kept at any age.
pub const KEEP_AGE_MAX_DEFAULT: Option<Secs<u64>> = None;

/// [`Keep::bytes_max`] unless the application sets one: none, the pieces may take any size.
pub const KEEP_BYTES_MAX_DEFAULT: Option<Bytes<u64>> = None;

/// [`Keep::pieces_max`] unless the application sets one: none, any number of pieces is kept.
pub const KEEP_PIECES_MAX_DEFAULT: Option<NonZeroU32> = None;

/// A policy that says how many of a project's oldest pieces a trim removes.
pub trait KeepRule: Send {
    /// How many pieces from the front of `pieces` go at `now`.
    ///
    /// `pieces` are the project's pieces, oldest first; the last is the one being written. [`pieces_to_trim`] never
    /// removes that one, whatever the count.
    fn expired(&self, pieces: &[Piece], now: &Now) -> usize;
}

/// How many of the oldest `pieces` a trim by `rule` removes at `now`: the rule's count, the piece being written
/// always kept.
pub fn pieces_to_trim<R: KeepRule + ?Sized>(rule: &R, pieces: &[Piece], now: &Now) -> usize {
    rule.expired(pieces, now).min(pieces.len().saturating_sub(1))
}

/// Keep pieces up to an age, a total size and a count: each limit set trims the oldest pieces until it holds.
///
/// [`Keep::default`] keeps everything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keep {
    /// The keep time: a piece goes once its last record is older than this.
    ///
    /// When the piece was closed since boot, this long must also have passed on the host clock since, so a wall
    /// clock stepped forward removes nothing early. Only the pieces at the front go: an old piece behind a newer one
    /// waits for it.
    pub age_max: Option<Secs<u64>>,
    /// The bytes of all pieces together, the one being written included.
    pub bytes_max: Option<Bytes<u64>>,
    /// The number of pieces, the one being written included.
    pub pieces_max: Option<NonZeroU32>,
}

impl Keep {
    /// Keep every piece: no limit set.
    pub const EVERYTHING: Self = Self {
        age_max: None,
        bytes_max: None,
        pieces_max: None,
    };
}

impl Default for Keep {
    fn default() -> Self {
        Self {
            age_max: KEEP_AGE_MAX_DEFAULT,
            bytes_max: KEEP_BYTES_MAX_DEFAULT,
            pieces_max: KEEP_PIECES_MAX_DEFAULT,
        }
    }
}

impl KeepRule for Keep {
    fn expired(&self, pieces: &[Piece], now: &Now) -> usize {
        let by_age = self.age_max.map_or(0, |max| {
            let max_ns = secs_ns(max);
            pieces
                .iter()
                .take_while(|piece| {
                    let wall_old = wall_elapsed_ns(piece.wall_last, now.wall) > max_ns;
                    let host_old = piece
                        .host_closed
                        .is_none_or(|closed| host_elapsed_ns(closed, now.host) > max_ns);
                    wall_old && host_old
                })
                .count()
        });
        let by_bytes = self.bytes_max.map_or(0, |max| {
            let max = u128::from(max.get());
            let mut total: u128 = pieces.iter().map(|piece| u128::from(piece.bytes.get())).sum();
            pieces
                .iter()
                .take_while(|piece| {
                    let over = total > max;
                    // Exact: the total is the sum of these pieces' bytes.
                    total = total.saturating_sub(u128::from(piece.bytes.get()));
                    over
                })
                .count()
        });
        let by_count = self.pieces_max.map_or(0, |max| {
            // A count past usize::MAX keeps every slice whole.
            let max = usize::try_from(max.get()).unwrap_or(usize::MAX);
            pieces.len().saturating_sub(max)
        });
        by_age.max(by_bytes).max(by_count)
    }
}
