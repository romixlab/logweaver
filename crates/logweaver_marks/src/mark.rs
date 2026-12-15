//! Marks: span and instant guards and the suppress guard.

use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};

use exact_units::{Fixed, Nanos, Seq, prefix, units};

use crate::args::ArgBuf;
use crate::callsite::{ArgKind, Callsite, CallsiteId, Interest};
use crate::clock::now;
use crate::drain::count_unregistered;
use crate::fit::FieldValue;
use crate::record::{EndedAsync, Header};
use crate::thread::{self, ThreadId};
use logweaver_core::Level;

/// Whether marks of `callsite` may be recorded: one relaxed load and a comparison.
#[inline(always)]
pub(crate) fn enabled(callsite: &Callsite) -> bool {
    callsite.maybe_on()
}

/// A mark's id: its thread and its number there, to name it as the cause of a mark on another thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MarkId {
    /// The thread that made it.
    pub thread: ThreadId,
    /// Its number among its thread's marks, from 1.
    pub seq: Seq<units::Event, u64>,
}

/// Width of a [`MarkId`]'s thread number in [`MarkId::to_bits`]: the high bits.
pub const MARK_ID_THREAD_WIDTH: Fixed<units::Bit, prefix::One, u32> = Fixed::new(20);

/// Width of a [`MarkId`]'s seq in [`MarkId::to_bits`]: the low bits.
pub const MARK_ID_SEQ_WIDTH: Fixed<units::Bit, prefix::One, u32> = Fixed::new(u64::BITS - MARK_ID_THREAD_WIDTH.get());

impl MarkId {
    /// It packed in one `u64`, to keep in an atomic: the thread number above [`MARK_ID_SEQ_WIDTH`] of seq; `None`
    /// when the thread number is wider than [`MARK_ID_THREAD_WIDTH`] or the seq wider than [`MARK_ID_SEQ_WIDTH`].
    // spirit-level: allow(exact-units-quantity) `to_bits` is std's name for a value's raw form (`f64::to_bits`); the u64 is a packed id, not a count of bits
    pub fn to_bits(self) -> Option<u64> {
        let thread = u64::from(self.thread.get());
        let seq = self.seq.get();
        if thread >> MARK_ID_THREAD_WIDTH.get() != 0 || seq >> MARK_ID_SEQ_WIDTH.get() != 0 {
            return None;
        }
        Some(thread << MARK_ID_SEQ_WIDTH.get() | seq)
    }

    /// The id that [`MarkId::to_bits`] packed in `packed`; `None` for a thread number of 0.
    pub fn from_bits(packed: u64) -> Option<Self> {
        let thread = u32::try_from(packed >> MARK_ID_SEQ_WIDTH.get()).ok()?;
        Some(Self {
            thread: ThreadId::new(thread)?,
            seq: Seq::new(packed & (u64::MAX >> MARK_ID_THREAD_WIDTH.get())),
        })
    }
}

/// How a mark lies among the spans of the thread that opens it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Nest {
    /// A span: the spans opened after it nest in it, inside the boosts it opens.
    Enter,
    /// An instant: at the depth of a span, with none nested in it.
    At,
    /// An async span: outside the thread's spans.
    Async,
}

/// An open mark: its callsite, start and arguments so far.
#[derive(Debug)]
pub(crate) struct Open {
    /// Its callsite: its id and target's budget slot are read from it, and a field is found by its name.
    callsite: &'static Callsite,
    pub(crate) start: Nanos<u64>,
    pub(crate) seq: Seq<units::Event, u64>,
    depth: u16,
    pub(crate) cause: Option<MarkId>,
    pub(crate) args: ArgBuf,
    /// The thread that opened an async span; `None` for a mark that stays on its thread.
    pub(crate) opener: Option<ThreadId>,
    /// The boosts its thread had entered before it, when it entered more: set back as it ends.
    boosts_before: Option<thread::Entered>,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(
    size_of::<Open>() <= size_of::<ArgBuf>() + 54,
    "a mark's guard is built and moved on every call: keep its fields within 54 bytes beside its arguments"
);

impl Open {
    /// Opens a mark of `callsite` on this thread; `None` while neither the filter nor a boost the thread is inside
    /// selects it, while the thread holds a suppress guard, or once [`crate::CALLSITES_MAX`] callsites are
    /// registered. A span that opens boosts is recorded, and enters them on the thread unless it is an async span.
    #[inline]
    pub(crate) fn new(callsite: &'static Callsite, nest: Nest) -> Option<Self> {
        let interest = callsite.interest();
        match interest {
            Interest::On | Interest::Boosted => {}
            Interest::Off => return None,
            Interest::Lost => {
                count_unregistered();
                return None;
            }
        }
        if thread::suppressed() {
            return None;
        }
        let (inside, opens) = callsite.boost_slots();
        let opens = if nest == Nest::At { 0 } else { opens };
        if interest == Interest::Boosted && opens == 0 && !thread::boosted(inside) {
            return None;
        }
        if callsite.registered().is_none() {
            count_unregistered();
            return None;
        }
        Some(Self {
            boosts_before: (opens != 0 && nest == Nest::Enter).then(|| thread::enter_boosts(opens)),
            callsite,
            depth: match nest {
                Nest::Enter => thread::depth(true),
                Nest::At => thread::depth(false),
                Nest::Async => 0,
            },
            seq: thread::next_seq(),
            cause: None,
            args: ArgBuf::new(nest != Nest::Async && matches!(callsite.level(), Level::Error | Level::Warn)),
            opener: None,
            start: now(),
        })
    }

    /// Its callsite's id and its target's budget slot.
    #[inline]
    fn registration(&self) -> (CallsiteId, u16) {
        #[expect(
            clippy::expect_used,
            reason = "`Open::new` opens a mark only once its callsite is registered, and an id is never taken back"
        )]
        self.callsite
            .registration()
            .expect("a mark opens only once its callsite is registered, and an id is never taken back")
    }

    /// Its callsite's id.
    #[inline]
    pub(crate) fn id(&self) -> CallsiteId {
        self.registration().0
    }

    /// Appends the mark, ended at `end`, to the calling thread's buffer; `asynchronous` is an async span's own part.
    #[inline]
    pub(crate) fn record(&self, end: Nanos<u64>, asynchronous: Option<EndedAsync>) {
        let spilled;
        let args = if let Some(args) = self.args.in_place() {
            args
        } else {
            spilled = self.args.spilled();
            spilled.encoded()
        };
        let (id, target) = self.registration();
        let header = Header {
            start: self.start,
            end,
            seq: self.seq,
            callsite: id,
            depth: self.depth,
            args_lost: self.args.lost(),
            cause: self.cause,
            asynchronous,
        };
        thread::push((target, end), header.len(args.len()), |out| {
            header.write(args, out);
        });
    }
}

/// The arguments and the cause of an open span or instant, set by field index.
///
/// A setter does nothing while the mark is not recorded. Text or bytes that do not fit into [`crate::ARGS_MAX`] bytes,
/// [`crate::ARGS_WIDE_MAX`] for a warn or error mark, are cut to fit; another argument that does not, or one that
/// names a field past [`crate::FIELDS_MAX`], is left out. Either is counted.
#[derive(Debug)]
pub struct Marker {
    pub(crate) open: Option<Open>,
}

impl Marker {
    /// Sets field `field` to an unsigned integer.
    #[inline]
    pub fn u64(&mut self, field: u8, value: u64) -> &mut Self {
        if let Some(open) = &mut self.open {
            open.args.u64(field, value);
        }
        self
    }

    /// Sets field `field` to a signed integer.
    #[inline]
    pub fn i64(&mut self, field: u8, value: i64) -> &mut Self {
        if let Some(open) = &mut self.open {
            open.args.i64(field, value);
        }
        self
    }

    /// Sets field `field` to a floating-point number.
    #[inline]
    pub fn f64(&mut self, field: u8, value: f64) -> &mut Self {
        if let Some(open) = &mut self.open {
            open.args.f64(field, value);
        }
        self
    }

    /// Sets field `field` to true or false.
    #[inline]
    pub fn bool(&mut self, field: u8, value: bool) -> &mut Self {
        if let Some(open) = &mut self.open {
            open.args.bool(field, value);
        }
        self
    }

    /// Sets field `field` to text.
    #[inline]
    pub fn str(&mut self, field: u8, value: &str) -> &mut Self {
        if let Some(open) = &mut self.open {
            open.args.str(field, value);
        }
        self
    }

    /// Sets field `field` to bytes.
    #[inline]
    pub fn bytes(&mut self, field: u8, value: &[u8]) -> &mut Self {
        if let Some(open) = &mut self.open {
            open.args.bytes(field, value);
        }
        self
    }

    /// Sets the field named `name` of its callsite to `value`, which fits kind `K`: a field the span declares as `_`.
    ///
    /// What `end_span!` expands to, for each of its fields. It does nothing while the mark is not recorded. A name the
    /// callsite does not declare is counted as a lost argument ([`crate::Counts::args_lost`]). A field set twice is
    /// recorded twice.
    ///
    /// ```
    /// use logweaver_marks::kind;
    ///
    /// let mut chunk = logweaver_marks::span!("chunk", decode_ns: u64 = _);
    /// // ... the decode ...
    /// chunk.field::<kind::U64, _>("decode_ns", &1_250_u64);
    /// ```
    ///
    /// # Panics
    ///
    /// When the callsite declares no field `name`, or declares it with another kind than the value's, in debug
    /// builds.
    #[inline]
    pub fn field<K, V: FieldValue<K> + ?Sized>(&mut self, name: &str, value: &V) -> &mut Self {
        let Some(open) = &self.open else {
            return self;
        };
        let def = open.callsite;
        let declared = def.fields().iter().zip(0_u8..).find(|(f, _)| f.name == name);
        debug_assert!(
            declared.is_some(),
            "span {} declares no field `{name}`: declare it as `{name} = _`",
            def.name()
        );
        let (kind, number) = declared.map_or((ArgKind::Any, crate::FIELDS_MAX), |(f, number)| (f.kind, number));
        value.set(self, number);
        debug_assert!(
            self.last_fits(number, kind),
            "field `{name}` of span {} is declared {kind:?}: name the kind at the end too",
            def.name()
        );
        self
    }

    /// Whether its last argument is of the kind field `number` declares; true when the argument was lost.
    fn last_fits(&self, number: u8, declared: ArgKind) -> bool {
        use logweaver_core::Value;
        let Some(open) = &self.open else {
            return true;
        };
        let encoded = open.args.encoded();
        let last = crate::record::Args::new(&encoded).last().filter(|a| a.field == number);
        last.is_none_or(|arg| {
            declared == ArgKind::Any
                || declared
                    == match arg.value {
                        Value::U64(_) => ArgKind::U64,
                        Value::I64(_) => ArgKind::I64,
                        Value::F64(_) => ArgKind::F64,
                        Value::Bool(_) => ArgKind::Bool,
                        Value::Str(_) => ArgKind::Str,
                        Value::Bytes(_) => ArgKind::Bytes,
                    }
        })
    }

    /// Names the mark of another thread that caused this one: the work it handed over.
    #[inline]
    pub fn caused_by(&mut self, cause: Option<MarkId>) -> &mut Self {
        if let Some(open) = &mut self.open {
            open.cause = cause;
        }
        self
    }

    /// Its id, to name it as a cause on another thread; `None` while it is not recorded.
    pub fn id(&self) -> Option<MarkId> {
        let open = self.open.as_ref()?;
        Some(MarkId {
            thread: match open.opener {
                Some(opener) => opener,
                None => thread::current_id()?,
            },
            seq: open.seq,
        })
    }

    /// Whether the mark will be recorded.
    pub const fn is_on(&self) -> bool {
        self.open.is_some()
    }
}

/// A span: a stretch of one thread's work, from [`span`](fn@span) until the guard drops.
///
/// Spans opened while it is open nest in it: their depth is one more. The guard stays on its thread.
#[derive(Debug)]
#[must_use = "a span ends when its guard drops"]
pub struct Span {
    marker: Marker,
    _not_send: PhantomData<*const ()>,
}

/// Opens a span of `callsite`; it ends when the guard drops.
///
/// While the filter does not select `callsite` this costs one relaxed load and a comparison, and the guard does nothing.
///
/// # Panics
///
/// When `callsite` is an instant's callsite, in debug builds.
#[inline]
pub fn span(callsite: &'static Callsite) -> Span {
    debug_assert!(
        callsite.kind() == crate::MarkKind::Span,
        "span() takes a span's callsite"
    );
    if enabled(callsite) {
        open_span(callsite)
    } else {
        Span {
            marker: Marker { open: None },
            _not_send: PhantomData,
        }
    }
}

/// Opens a span of `callsite` and sets its arguments and cause with `set`, called only while the span is recorded.
///
/// What `span!` expands to. Off, it costs what [`span`](fn@span) costs: the guard is built in place, and `set` and the values
/// it computes stay out of the caller's code.
///
/// ```
/// use logweaver_marks::{ArgKind, Callsite, Field};
///
/// static READ: Callsite = Callsite::span("store.read").with_fields(&[Field::new("piece", ArgKind::U64)]);
///
/// let _read = logweaver_marks::span_with(&READ, |read| {
///     read.u64(0, 7);
/// });
/// ```
///
/// # Panics
///
/// When `callsite` is an instant's callsite, in debug builds.
#[inline]
pub fn span_with(callsite: &'static Callsite, set: impl FnOnce(&mut Marker)) -> Span {
    debug_assert!(
        callsite.kind() == crate::MarkKind::Span,
        "span_with() takes a span's callsite"
    );
    if enabled(callsite) {
        open_span_with(callsite, set)
    } else {
        Span {
            marker: Marker { open: None },
            _not_send: PhantomData,
        }
    }
}

/// Opens a span and sets its arguments while marks of `callsite` are on, out of line as [`open_span`] is.
#[inline(never)]
fn open_span_with(callsite: &'static Callsite, set: impl FnOnce(&mut Marker)) -> Span {
    let mut span = open_span(callsite);
    if span.marker.is_on() {
        set(&mut span.marker);
    }
    span
}

/// Opens a span while marks of `callsite` are on: out of line, so a mark that is off stays a load and a branch.
#[inline(never)]
fn open_span(callsite: &'static Callsite) -> Span {
    Span {
        marker: Marker {
            open: Open::new(callsite, Nest::Enter),
        },
        _not_send: PhantomData,
    }
}

/// Ends and records an open span.
#[inline(never)]
fn close_span(open: &Open) {
    let end = now();
    thread::leave(open.depth);
    if let Some(before) = open.boosts_before {
        thread::leave_boosts(before);
    }
    open.record(end, None);
}

impl Deref for Span {
    type Target = Marker;

    fn deref(&self) -> &Marker {
        &self.marker
    }
}

impl DerefMut for Span {
    fn deref_mut(&mut self) -> &mut Marker {
        &mut self.marker
    }
}

impl Drop for Span {
    #[inline]
    fn drop(&mut self) {
        if let Some(open) = &mut self.marker.open {
            close_span(open);
            open.args.free();
        }
    }
}

impl Span {
    /// Ends the span now and records it, with the fields set so far: what dropping the guard does.
    #[inline]
    pub fn end(self) {
        drop(self);
    }
}

/// Keeps [`EndSpan`] to the guards of this crate.
pub trait Sealed {}

/// A span guard that `end_span!` ends: a thread span ([`Span`]) or an async span ([`crate::AsyncSpan`]).
///
/// What `end_span!` expands to calls it; code names the guards' own methods.
#[diagnostic::on_unimplemented(
    message = "`end_span!` ends a span, and `{Self}` is not one",
    label = "a guard of `span!` or `async_span!`, taken by value"
)]
pub trait EndSpan: Sealed {
    /// Whether the span will be recorded.
    fn is_on(&self) -> bool;

    /// Sets the field named `name` to `value`, which fits kind `K` ([`Marker::field`]).
    fn field<K, V: FieldValue<K> + ?Sized>(&mut self, name: &str, value: &V);

    /// Ends the span now and records it.
    fn end(self);
}

impl Sealed for Span {}

impl EndSpan for Span {
    #[inline]
    fn is_on(&self) -> bool {
        self.marker.is_on()
    }

    #[inline]
    fn field<K, V: FieldValue<K> + ?Sized>(&mut self, name: &str, value: &V) {
        self.marker.field(name, value);
    }

    #[inline]
    fn end(self) {
        Self::end(self);
    }
}

/// An instant: one point of one thread's work, recorded when the guard drops.
///
/// Its time is when [`instant`] made it; setting its arguments takes no time on the record. The guard of a statement
/// such as `instant(&HIT).u64(0, key);` drops at its end.
#[derive(Debug)]
pub struct InstantMark {
    marker: Marker,
    _not_send: PhantomData<*const ()>,
}

/// Marks an instant of `callsite`, recorded when the guard drops.
///
/// # Panics
///
/// When `callsite` is a span's callsite, in debug builds.
#[inline]
pub fn instant(callsite: &'static Callsite) -> InstantMark {
    debug_assert!(
        callsite.kind() == crate::MarkKind::Instant,
        "instant() takes an instant's callsite"
    );
    if enabled(callsite) {
        open_instant(callsite)
    } else {
        InstantMark {
            marker: Marker { open: None },
            _not_send: PhantomData,
        }
    }
}

/// Opens an instant while marks of `callsite` are on, out of line as [`open_span`] is.
#[inline(never)]
fn open_instant(callsite: &'static Callsite) -> InstantMark {
    InstantMark {
        marker: Marker {
            open: Open::new(callsite, Nest::At),
        },
        _not_send: PhantomData,
    }
}

/// Records an instant.
#[inline(never)]
fn close_instant(open: &Open) {
    open.record(open.start, None);
}

impl Deref for InstantMark {
    type Target = Marker;

    fn deref(&self) -> &Marker {
        &self.marker
    }
}

impl DerefMut for InstantMark {
    fn deref_mut(&mut self) -> &mut Marker {
        &mut self.marker
    }
}

impl Drop for InstantMark {
    #[inline]
    fn drop(&mut self) {
        if let Some(open) = &mut self.marker.open {
            close_instant(open);
            open.args.free();
        }
    }
}

/// While held, the calling thread records no marks: for a writer whose marks would feed its own writes.
#[derive(Debug)]
#[must_use = "marks are suppressed while the guard is held"]
pub struct Suppressed {
    _not_send: PhantomData<*const ()>,
}

/// Suppresses the calling thread's marks until the guard drops; guards nest.
pub fn suppress() -> Suppressed {
    thread::suppress(true);
    Suppressed { _not_send: PhantomData }
}

impl Drop for Suppressed {
    fn drop(&mut self) {
        thread::suppress(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(thread: u32, seq: u64) -> MarkId {
        MarkId {
            thread: ThreadId::new(thread).unwrap(),
            seq: Seq::new(seq),
        }
    }

    #[test]
    fn a_mark_id_round_trips_through_its_bits_at_the_edges() {
        let thread_max = (1 << MARK_ID_THREAD_WIDTH.get()) - 1;
        let seq_max = (1 << MARK_ID_SEQ_WIDTH.get()) - 1;
        for mark in [
            id(1, 0),
            id(1, 1),
            id(thread_max, 0),
            id(1, seq_max),
            id(thread_max, seq_max),
        ] {
            let bits = mark.to_bits().unwrap();
            assert_eq!(MarkId::from_bits(bits), Some(mark));
        }
        assert_eq!(id(thread_max, seq_max).to_bits(), Some(u64::MAX));
    }

    #[test]
    fn a_mark_id_past_its_bits_has_none() {
        assert_eq!(id(1 << MARK_ID_THREAD_WIDTH.get(), 1).to_bits(), None);
        assert_eq!(id(u32::MAX, 1).to_bits(), None);
        assert_eq!(id(1, 1 << MARK_ID_SEQ_WIDTH.get()).to_bits(), None);
        assert_eq!(id(1, u64::MAX).to_bits(), None);
    }

    #[test]
    fn bits_without_a_thread_are_no_mark_id() {
        assert_eq!(MarkId::from_bits(0), None);
        assert_eq!(MarkId::from_bits(1 << MARK_ID_SEQ_WIDTH.get().saturating_sub(1)), None);
    }
}
