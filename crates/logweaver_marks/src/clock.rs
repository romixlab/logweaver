//! The marks' clock: ns since an epoch read once per process.

use std::sync::OnceLock;
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
use std::time::Instant;

use exact_units::Nanos;
// a browser page, where std has no clock
#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
use web_time::Instant;

/// The instant the marks' times count from: read at the first call, which turning marks on makes.
///
/// A writer reads the host's monotonic clock next to this instant to map the marks' times onto it.
pub fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// The time now on the marks' clock.
#[inline]
pub fn now() -> Nanos<u64> {
    since_epoch(Instant::now())
}

/// The time of `at` on the marks' clock; 0 before the epoch, and `u64::MAX` ns (584 years) at most.
#[inline]
pub(crate) fn since_epoch(at: Instant) -> Nanos<u64> {
    let elapsed = at.saturating_duration_since(epoch());
    Nanos::try_from(elapsed).unwrap_or(Nanos::new(u64::MAX))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn counts_from_the_epoch() {
        let at = epoch();
        assert_eq!(since_epoch(at), Nanos::new(0), "the epoch is 0");
        let later = at.checked_add(Duration::from_micros(3)).unwrap();
        assert_eq!(since_epoch(later), Nanos::new(3_000), "3 us later");
        assert!(now() >= Nanos::new(0), "now is not before the epoch");
    }
}
