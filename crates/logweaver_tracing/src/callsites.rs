//! `tracing` callsites as marks callsites: each made once, then found through a cache of the calling thread.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::sync::{Mutex, MutexGuard, OnceLock};

use exact_units::{Index, units};
use logweaver_marks::{ArgKind, CALLSITES_MAX, Callsite, FIELDS_MAX, Field, Level};
use tracing_core::Metadata;
use tracing_core::callsite::Identifier;

use crate::traces;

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
    fn write_usize(&mut self, n: usize) {
        self.write_u64(u64::try_from(n).unwrap_or(u64::MAX));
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

/// A `tracing` callsite made into a marks callsite, and its index in the table of made callsites.
#[derive(Clone, Copy)]
pub(crate) struct Made {
    pub(crate) meta: &'static Metadata<'static>,
    pub(crate) callsite: &'static Callsite,
    pub(crate) index: At,
    /// The field that names the context a span continues ([`traces::FIELD`]), if it has one.
    pub(crate) remote: Option<u8>,
}

type Map = HashMap<Identifier, Made, Spread>;

// spirit-level: allow(static-interior-mutability) every tracing callsite is made into a marks callsite once, by whichever thread meets it first
static MADE: Mutex<Map> = Mutex::new(HashMap::with_hasher(Spread(0)));

/// Callsites in one page of [`TABLE`].
const PAGE_LEN: usize = 1 << 10;

/// The field `tracing` puts an event's formatted text into.
const MESSAGE: &str = "message";

/// Pages of [`TABLE`].
#[expect(clippy::integer_division, reason = "CALLSITES_MAX is a multiple of PAGE_LEN")]
const PAGES: usize = CALLSITES_MAX / PAGE_LEN;

/// A callsite's position in [`TABLE`].
pub(crate) type At = Index<units::Item, u32>;

type Page = Box<[OnceLock<Made>]>;

// The made callsites by index, so that a span's slot names its callsite in a u32 that any thread reads back without a
// lock; each entry is set once.
static TABLE: [OnceLock<Page>; PAGES] = [const { OnceLock::new() }; PAGES];

/// The calling thread's cache of [`MADE`], by the address of a callsite's metadata: one per callsite.
type Seen = HashMap<usize, Made, Spread>;

// spirit-level: allow(thread-local-state) the calling thread's cache of MADE, so that a span or event on a warm thread takes no shared lock
thread_local! {
    static SEEN: RefCell<Seen> = const { RefCell::new(HashMap::with_hasher(Spread(0))) };
}

/// The marks callsite of `meta`, made at the first call; `None` once [`CALLSITES_MAX`] are made.
#[inline]
pub(crate) fn of(meta: &'static Metadata<'static>) -> Option<Made> {
    if let Some(made) = cached(meta) {
        return Some(made);
    }
    let key = std::ptr::from_ref(meta).addr();
    let made = made(meta)?;
    // A thread being torn down, or a value's `Debug` that marks while the cache is borrowed, goes without the cache.
    let _cached = SEEN.try_with(|seen| {
        if let Ok(mut seen) = seen.try_borrow_mut() {
            seen.insert(key, made);
        }
    });
    Some(made)
}

/// The marks callsite of `meta` from the calling thread's cache; `None` when this thread has not met it yet.
#[inline]
pub(crate) fn cached(meta: &Metadata<'_>) -> Option<Made> {
    let key = std::ptr::from_ref(meta).addr();
    SEEN.try_with(|seen| seen.try_borrow().ok()?.get(&key).copied())
        .ok()
        .flatten()
}

/// The made callsite at `index` of the table.
#[inline]
pub(crate) fn at(index: At) -> Option<Made> {
    let index = usize::try_from(index.get()).ok()?;
    let page = TABLE.get(index.checked_div(PAGE_LEN)?)?.get()?;
    page.get(index.checked_rem(PAGE_LEN)?)?.get().copied()
}

/// The marks callsite of `meta` from the shared map, made there and put in the table at the first call.
#[cold]
fn made(meta: &'static Metadata<'static>) -> Option<Made> {
    let mut all = lock(&MADE);
    if let Some(made) = all.get(&meta.callsite()) {
        return Some(*made);
    }
    let len = all.len();
    let page = TABLE
        .get(len.checked_div(PAGE_LEN)?)?
        .get_or_init(|| (0..PAGE_LEN).map(|_| OnceLock::new()).collect());
    let made = Made {
        meta,
        callsite: Box::leak(Box::new(callsite(meta))),
        index: At::new(u32::try_from(len).ok()?),
        remote: (meta.fields().field(traces::FIELD))
            .filter(|_| meta.is_span())
            .and_then(|f| u8::try_from(f.index()).ok()),
    };
    page.get(len.checked_rem(PAGE_LEN)?)?.set(made).ok()?;
    all.insert(meta.callsite(), made);
    Some(made)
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
    } else if meta.fields().field(MESSAGE).is_some() {
        Callsite::instant(meta.name()).with_message("{message}")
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
