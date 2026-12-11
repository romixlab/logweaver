//! `tracing` callsites as marks callsites: each made once, then found through a cache of the calling thread.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::sync::{Mutex, MutexGuard};

use logweaver_marks::{ArgKind, CALLSITES_MAX, Callsite, FIELDS_MAX, Field, Level};
use tracing_core::Metadata;
use tracing_core::callsite::Identifier;

/// A hasher for addresses and span ids: one multiplication spreads them over the high bits a table probes with.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Spread(u64);

/// An odd constant near 2^64 over the golden ratio.
const SPREAD: u64 = 0x9E37_79B9_7F4A_7C15;

impl Hasher for Spread {
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0_u8; 8];
            word.iter_mut().zip(chunk).for_each(|(w, b)| *w = *b);
            self.write_u64(u64::from_ne_bytes(word));
        }
    }

    #[inline]
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0 ^ n).wrapping_mul(SPREAD);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

impl BuildHasher for Spread {
    type Hasher = Self;

    #[inline]
    fn build_hasher(&self) -> Self {
        Self(0)
    }
}

/// Locks `m`.
///
/// # Panics
///
/// When a thread panicked while holding it. No code under the subscriber's locks panics, so that means a broken
/// invariant.
// spirit-level: allow(near-duplicate-fns) the same idiom as the lock helper of logweaver_marks; sharing it would make a lock function part of that crate's API
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    #[expect(
        clippy::expect_used,
        reason = "a poisoned lock panics: no code under the subscriber's locks can panic"
    )]
    m.lock()
        .expect("no thread panics while it holds a lock of the subscriber")
}

type Made = HashMap<Identifier, &'static Callsite, Spread>;

// spirit-level: allow(static-interior-mutability) every tracing callsite is made into a marks callsite once, by whichever thread meets it first
static MADE: Mutex<Made> = Mutex::new(HashMap::with_hasher(Spread(0)));

// spirit-level: allow(thread-local-state) the calling thread's cache of MADE, so that a span or event on a warm thread takes no shared lock
thread_local! {
    static SEEN: RefCell<Made> = const { RefCell::new(HashMap::with_hasher(Spread(0))) };
}

/// The marks callsite of `meta`, made at the first call; `None` once [`CALLSITES_MAX`] are made.
#[inline]
pub(crate) fn of(meta: &'static Metadata<'static>) -> Option<&'static Callsite> {
    let key = meta.callsite();
    let seen = SEEN.try_with(|seen| seen.try_borrow().ok()?.get(&key).copied());
    if let Ok(Some(callsite)) = seen {
        return Some(callsite);
    }
    let callsite = made(meta)?;
    // A thread being torn down, or a value's `Debug` that marks while the cache is borrowed, goes without the cache.
    let _cached = SEEN.try_with(|seen| {
        if let Ok(mut seen) = seen.try_borrow_mut() {
            seen.insert(key, callsite);
        }
    });
    Some(callsite)
}

/// The marks callsite of `meta` from the shared map, made there at the first call.
#[cold]
fn made(meta: &'static Metadata<'static>) -> Option<&'static Callsite> {
    let mut all = lock(&MADE);
    if let Some(callsite) = all.get(&meta.callsite()) {
        return Some(*callsite);
    }
    if all.len() >= CALLSITES_MAX {
        return None;
    }
    let callsite: &'static Callsite = Box::leak(Box::new(callsite(meta)));
    all.insert(meta.callsite(), callsite);
    Some(callsite)
}

/// A marks callsite with the name, level, place and fields of `meta`.
fn callsite(meta: &'static Metadata<'static>) -> Callsite {
    let fields: Vec<Field> = meta
        .fields()
        .iter()
        .take(usize::from(FIELDS_MAX))
        .map(|f| Field::new(f.name(), ArgKind::Any))
        .collect();
    let base = if meta.is_span() {
        Callsite::span(meta.name())
    } else {
        Callsite::instant(meta.name())
    };
    base.with_fields(fields.leak()).with_level(level(*meta.level())).at(
        meta.target(),
        meta.file().unwrap_or_default(),
        meta.line().unwrap_or_default(),
    )
}

/// The marks level of a `tracing` level.
pub(crate) fn level(level: tracing_core::Level) -> Level {
    match level {
        tracing_core::Level::ERROR => Level::Error,
        tracing_core::Level::WARN => Level::Warn,
        tracing_core::Level::INFO => Level::Info,
        tracing_core::Level::DEBUG => Level::Debug,
        _ => Level::Trace,
    }
}

/// Whether marks of `meta`'s level are recorded now.
#[inline]
pub(crate) fn on(meta: &Metadata<'_>) -> bool {
    logweaver_marks::level().is_some_and(|set| level(*meta.level()) <= set)
}
