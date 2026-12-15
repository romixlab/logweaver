//! Callsites: a kind of mark declared once as a `static`, numbered at its first recorded mark.

use std::num::NonZeroU32;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};

use logweaver_core::Level;

use crate::budget::Targets;
use crate::filter;
use crate::sync::lock;

/// Fields a callsite declares at most; an argument of a field past it is lost and counted.
///
/// It is [`logweaver_core::FIELDS_MAX`], as many as an argument's tag can name.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "the assert proves the value fits a u8, and `u8::try_from` is not const"
)]
pub const FIELDS_MAX: u8 = {
    assert!(
        logweaver_core::FIELDS_MAX <= u8::MAX as usize,
        "a field index fits a u8"
    );
    logweaver_core::FIELDS_MAX as u8
};

/// Callsites registered at most; marks of a callsite past it are lost and counted ([`crate::Counts::unregistered`]).
pub const CALLSITES_MAX: usize = 1 << 16;

/// Whether a callsite's marks have a duration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MarkKind {
    /// From a start to an end on one thread ([`span`](fn@crate::span)).
    Span,
    /// One point in time ([`crate::instant`]).
    Instant,
}

/// The kind of value a field holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArgKind {
    /// An unsigned integer.
    U64,
    /// A signed integer.
    I64,
    /// A floating-point number.
    F64,
    /// True or false.
    Bool,
    /// Text.
    Str,
    /// Bytes.
    Bytes,
    /// Any of the above, known only when the mark is made: a field of a `tracing` callsite.
    Any,
}

/// A field of a callsite: the name of one argument and the kind of its value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Field {
    /// Its name, a Rust identifier as the code writes it.
    pub name: &'static str,
    /// The kind of its values.
    pub kind: ArgKind,
}

impl Field {
    /// A field named `name` holding values of `kind`.
    pub const fn new(name: &'static str, kind: ArgKind) -> Self {
        Self { name, kind }
    }
}

/// A callsite's number in this process, from 1 in the order of first recorded marks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CallsiteId(NonZeroU32);

impl CallsiteId {
    /// Its number.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The id numbered `id`; `None` for 0. [`callsite`] says whether a callsite has it.
    pub const fn new(id: u32) -> Option<Self> {
        match NonZeroU32::new(id) {
            Some(id) => Some(Self(id)),
            None => None,
        }
    }
}

/// A kind of mark: what a span or an instant is, declared once as a `static`.
///
/// ```
/// use logweaver_marks::{ArgKind, Callsite, Field, Level};
///
/// static SEAL: Callsite = Callsite::span("store.seal")
///     .with_fields(&[Field::new("items", ArgKind::U64)])
///     .with_level(Level::Debug)
///     .at(module_path!(), file!(), line!());
/// ```
#[derive(Debug)]
pub struct Callsite {
    name: &'static str,
    kind: MarkKind,
    level: Level,
    target: &'static str,
    file: &'static str,
    line: u32,
    message: &'static str,
    fields: &'static [Field],
    /// 0 until the first recorded mark, then its [`CallsiteId`] in the low 32 bits and its target's budget slot
    /// above.
    id: AtomicU64,
    /// Whether the filter selects it: [`UNSEEN`] until its first mark, then an [`Interest`].
    interest: AtomicU8,
    /// The slots of the boosts inside spans that select it in the low 16 bits, of those it opens above.
    boosts: AtomicU32,
}

/// A callsite's interest before its first mark: no filter decided it yet.
const UNSEEN: u8 = 0;
/// [`Interest::Off`] as a callsite keeps it.
const OFF: u8 = 1;
/// [`Interest::On`] as a callsite keeps it.
const ON: u8 = 2;
/// [`Interest::Lost`] as a callsite keeps it.
const LOST: u8 = 3;
/// [`Interest::Boosted`] as a callsite keeps it.
const BOOSTED: u8 = 4;

/// Whether a callsite's marks are recorded, as the filter in force decided it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Interest {
    /// The filter does not select it.
    Off,
    /// The filter selects it.
    On,
    /// It came past [`CALLSITES_MAX`] callsites: its marks are lost and counted.
    Lost,
    /// The filter does not select it, but a boost inside spans does, or it opens such a boost: its masks say which
    /// ([`Callsite::boost_slots`]).
    Boosted,
}

impl Callsite {
    /// A span named `name`, at [`Level::Info`] with no fields and no place.
    pub const fn span(name: &'static str) -> Self {
        Self::new(name, MarkKind::Span)
    }

    /// An instant named `name`, at [`Level::Info`] with no fields and no place.
    pub const fn instant(name: &'static str) -> Self {
        Self::new(name, MarkKind::Instant)
    }

    const fn new(name: &'static str, kind: MarkKind) -> Self {
        Self {
            name,
            kind,
            level: Level::Info,
            target: "",
            file: "",
            line: 0,
            message: "",
            fields: &[],
            id: AtomicU64::new(0),
            interest: AtomicU8::new(UNSEEN),
            boosts: AtomicU32::new(0),
        }
    }

    /// The same with its fields, at most [`FIELDS_MAX`].
    ///
    /// # Panics
    ///
    /// Past [`FIELDS_MAX`] fields: at compile time where the callsite is a `static`.
    #[must_use]
    #[expect(
        clippy::as_conversions,
        reason = "a u8 widens to usize, and `usize::from` is not const"
    )]
    pub const fn with_fields(mut self, fields: &'static [Field]) -> Self {
        assert!(
            fields.len() <= FIELDS_MAX as usize,
            "a callsite declares at most FIELDS_MAX fields"
        );
        self.fields = fields;
        self
    }

    /// The same at `level`.
    #[must_use]
    pub const fn with_level(mut self, level: Level) -> Self {
        self.level = level;
        self
    }

    /// The same with its place: the module path, the file and the line, as `module_path!()`, `file!()` and `line!()`
    /// give them.
    #[must_use]
    pub const fn at(mut self, target: &'static str, file: &'static str, line: u32) -> Self {
        self.target = target;
        self.file = file;
        self.line = line;
        self
    }

    /// The same with a message: text with the fields' names in braces, put together when the record is read.
    #[must_use]
    pub const fn with_message(mut self, message: &'static str) -> Self {
        self.message = message;
        self
    }

    /// Its name, dotted with the area first: `store.read`.
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Whether its marks are spans or instants.
    #[inline]
    pub const fn kind(&self) -> MarkKind {
        self.kind
    }

    /// Its level.
    #[inline]
    pub const fn level(&self) -> Level {
        self.level
    }

    /// The module it is declared in; empty when not given.
    pub const fn target(&self) -> &'static str {
        self.target
    }

    /// The file it is declared in; empty when not given.
    pub const fn file(&self) -> &'static str {
        self.file
    }

    /// The line it is declared at; 0 when not given.
    pub const fn line(&self) -> u32 {
        self.line
    }

    /// Its message; empty when it has none.
    pub const fn message(&self) -> &'static str {
        self.message
    }

    /// Its fields, in the order of their indices.
    pub const fn fields(&self) -> &'static [Field] {
        self.fields
    }

    /// Whether its marks may be on: one relaxed load and a comparison. `false` means off; `true` means on, or not
    /// decided yet ([`Callsite::interest`] says which).
    #[inline(always)]
    pub(crate) fn maybe_on(&self) -> bool {
        self.interest.load(Ordering::Relaxed) != OFF
    }

    /// Whether the filter in force selects it, decided at the first call and again at each [`crate::set_filter`].
    #[inline]
    pub fn is_on(&'static self) -> bool {
        self.interest() == Interest::On
    }

    /// Its interest, decided at the first call.
    #[inline]
    pub(crate) fn interest(&'static self) -> Interest {
        self.interest_seen().unwrap_or_else(|| filter::see(self))
    }

    /// Its interest; `None` before its first mark.
    #[inline]
    pub(crate) fn interest_seen(&self) -> Option<Interest> {
        match self.interest.load(Ordering::Relaxed) {
            OFF => Some(Interest::Off),
            ON => Some(Interest::On),
            LOST => Some(Interest::Lost),
            BOOSTED => Some(Interest::Boosted),
            _ => None,
        }
    }

    /// Keeps the filter's decision.
    pub(crate) fn set_interest(&self, interest: Interest) {
        let value = match interest {
            Interest::Off => OFF,
            Interest::On => ON,
            Interest::Lost => LOST,
            Interest::Boosted => BOOSTED,
        };
        self.interest.store(value, Ordering::Relaxed);
    }

    /// The slots of the boosts inside spans that select it while the filter in force does not, and of those it
    /// opens.
    #[inline]
    pub(crate) fn boost_slots(&self) -> (u16, u16) {
        let [a, b, c, d] = self.boosts.load(Ordering::Relaxed).to_le_bytes();
        (u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d]))
    }

    /// Keeps the slots of the boosts inside spans that select it, and of those it opens.
    pub(crate) fn set_boosts(&self, inside: u16, opens: u16) {
        self.boosts
            .store(u32::from(opens) << 16 | u32::from(inside), Ordering::Relaxed);
    }

    /// Its number, registering it at the first call; `None` once [`CALLSITES_MAX`] are registered.
    #[inline]
    pub fn id(&'static self) -> Option<CallsiteId> {
        self.registered().map(|(id, _)| id)
    }

    /// Its number and its target's budget slot; `None` before it is registered.
    #[inline]
    pub(crate) fn registration(&self) -> Option<(CallsiteId, u16)> {
        unpack(self.id.load(Ordering::Relaxed))
    }

    /// Its number and its target's budget slot, registering it at the first call; `None` once [`CALLSITES_MAX`]
    /// are registered.
    #[inline]
    pub(crate) fn registered(&'static self) -> Option<(CallsiteId, u16)> {
        self.registration().or_else(|| register(self))
    }
}

/// A callsite's id and its target's slot, as [`Callsite`] keeps them in one atomic; `None` before it registered.
#[inline]
fn unpack(packed: u64) -> Option<(CallsiteId, u16)> {
    let id = CallsiteId::new(u32::try_from(packed & u64::from(u32::MAX)).ok()?)?;
    Some((id, u16::try_from(packed >> 32).ok()?))
}

/// The callsites registered, in the order of their ids, and their targets.
struct Registry {
    callsites: Vec<&'static Callsite>,
    targets: Targets,
}

// spirit-level: allow(static-interior-mutability) K: callsites register at their first mark, drains read them
static CALLSITES: Mutex<Registry> = Mutex::new(Registry {
    callsites: Vec::new(),
    targets: Targets::new(),
});

#[cold]
fn register(callsite: &'static Callsite) -> Option<(CallsiteId, u16)> {
    let mut registry = lock(&CALLSITES);
    if let Some(known) = unpack(callsite.id.load(Ordering::Relaxed)) {
        return Some(known);
    }
    if registry.callsites.len() >= CALLSITES_MAX {
        return None;
    }
    registry.callsites.push(callsite);
    let id = CallsiteId::new(u32::try_from(registry.callsites.len()).ok()?)?;
    let slot = registry.targets.slot(callsite.target);
    callsite
        .id
        .store(u64::from(slot) << 32 | u64::from(id.get()), Ordering::Relaxed);
    Some((id, slot))
}

/// The callsite numbered `id`; `None` for a number not given yet.
pub fn callsite(id: CallsiteId) -> Option<&'static Callsite> {
    let index = usize::try_from(id.get()).ok()?.checked_sub(1)?;
    lock(&CALLSITES).callsites.get(index).copied()
}

/// The target of budget slot `slot`.
pub(crate) fn target_of(slot: usize) -> &'static str {
    lock(&CALLSITES).targets.name(slot)
}

/// Copies the callsites registered past the first `seen` into `out`, with their ids.
pub(crate) fn registered_since(seen: usize, out: &mut Vec<(CallsiteId, &'static Callsite)>) {
    let registry = lock(&CALLSITES);
    let new = registry.callsites.get(seen..).unwrap_or_default();
    out.extend(new.iter().zip(seen..).filter_map(|(c, index)| {
        let id = CallsiteId::new(u32::try_from(index.checked_add(1)?).ok()?)?;
        Some((id, *c))
    }));
}
