//! Marks: span and instant guards, the values their fields take, and the suppress guard.

use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};

use exact_units::{Nanos, Seq, units};

use crate::args::ArgBuf;
use crate::callsite::{ArgKind, Callsite, CallsiteId, FIELDS_MAX, Interest, MarkKind};
use crate::clock::now;
use crate::counts::count_unregistered;
use crate::id::{MarkId, ThreadId};
use crate::record::{EndedAsync, Header};
use crate::text::{LongText, Text};
use crate::thread;
use crate::trace::{self, SpanTrace, TraceContext};
use logweaver_core::Level;

/// Whether marks of `callsite` may be recorded: one relaxed load and a comparison.
#[inline(always)]
pub(crate) fn enabled(callsite: &Callsite) -> bool {
    callsite.maybe_on()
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
    /// It brought its thread into a trace ([`trace::begin`]), which it records and takes the thread out of as it ends.
    pub(crate) traced: bool,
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
        Self::begun(callsite, nest, now)
    }

    /// The same with its start read by `start`, called last.
    #[inline]
    pub(crate) fn begun(callsite: &'static Callsite, nest: Nest, start: impl FnOnce() -> Nanos<u64>) -> Option<Self> {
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
            // Before `start` is read, as it registers the thread
            seq: thread::next_seq(),
            cause: None,
            args: ArgBuf::new(nest != Nest::Async && matches!(callsite.level(), Level::Error | Level::Warn)),
            opener: None,
            traced: false,
            start: start(),
        })
    }

    /// Its id: the thread that opened it and its number there; `None` on a thread that has no number left.
    #[inline]
    pub(crate) fn mark_id(&self) -> Option<MarkId> {
        Some(MarkId {
            thread: match self.opener {
                Some(opener) => opener,
                None => thread::current_id()?,
            },
            seq: self.seq,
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

    /// Appends the mark of one thread, ended at `end`, to the calling thread's buffer.
    ///
    /// Out of line: a span's end and an instant share it.
    #[inline(never)]
    fn record(&self, end: Nanos<u64>) {
        self.record_with::<false, false>(end, None, None);
    }

    /// Appends the async span, ended at `end`, to the calling thread's buffer; `asynchronous` is its own part.
    #[inline]
    pub(crate) fn record_async(&self, end: Nanos<u64>, asynchronous: EndedAsync) {
        self.record_with::<true, false>(end, Some(asynchronous), None);
    }

    /// Appends the mark, ended at `end`, that names `trace` to the calling thread's buffer.
    #[cold]
    #[inline(never)]
    pub(crate) fn record_traced(&self, end: Nanos<u64>, asynchronous: Option<EndedAsync>, trace: &SpanTrace) {
        self.record_with::<true, true>(end, asynchronous, Some(trace));
    }

    /// Appends the mark to the calling thread's buffer, with its async part only when `ASYNC` and its trace only
    /// when `TRACED`.
    ///
    /// One instance per caller above, so that each inlines the buffer's push and keeps only the parts it may write.
    #[inline]
    fn record_with<const ASYNC: bool, const TRACED: bool>(
        &self,
        end: Nanos<u64>,
        asynchronous: Option<EndedAsync>,
        trace: Option<&SpanTrace>,
    ) {
        match self.args.in_place() {
            Some(args) => self.push::<ASYNC, TRACED>(end, (asynchronous, trace), args),
            None => self.record_spilled(end, asynchronous, trace),
        }
    }

    /// Appends a mark whose arguments spilled, from a copy of them: out of line, so the marks that did not keep no
    /// code for it.
    #[cold]
    #[inline(never)]
    fn record_spilled(&self, end: Nanos<u64>, asynchronous: Option<EndedAsync>, trace: Option<&SpanTrace>) {
        self.push::<true, true>(end, (asynchronous, trace), &self.args.spilled());
    }

    /// Appends the mark with `args` to the calling thread's buffer.
    ///
    /// Generic over the parts, not only over their values: the closure it hands on is then a type of its own for each
    /// caller. With one closure type for all, the compiler shares one copy of the append, out of line and with every
    /// part's code.
    #[inline(always)]
    fn push<const ASYNC: bool, const TRACED: bool>(
        &self,
        end: Nanos<u64>,
        (asynchronous, trace): (Option<EndedAsync>, Option<&SpanTrace>),
        args: &[u8],
    ) {
        let asynchronous = if ASYNC { asynchronous } else { None };
        let trace = if TRACED { trace } else { None };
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
            trace,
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
///
/// A setter by index does not look at the field's mark: a secret value set so is in the mark, for its [`crate::Sink`]
/// to leave out. The macros and [`Self::field`] never put one there.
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

    /// Sets field `field` to `value` formatted as text; whether it was cut.
    ///
    /// For values that come as `Debug` or `Display`. A mark holds at most [`crate::TEXT_MAX`] bytes of it, formatted
    /// on the stack; a warn or error mark up to [`crate::ARGS_WIDE_MAX`], so an error's cause stays whole. Nothing is
    /// formatted while the mark is not recorded.
    ///
    /// ```
    /// # use logweaver_marks::{ArgKind, Callsite, Field, Filter, Level};
    /// # logweaver_marks::set_filter(Filter::up_to(Level::Info));
    /// static FAILED: Callsite = Callsite::instant("store.failed")
    ///     .with_level(Level::Error)
    ///     .with_fields(&[Field::new("cause", ArgKind::Str)]);
    ///
    /// let cut = logweaver_marks::instant(&FAILED).text(0, format_args!("{:?}", vec![7_u8; 200]));
    /// assert!(!cut);
    /// ```
    pub fn text(&mut self, field: u8, value: std::fmt::Arguments<'_>) -> bool {
        let Some(open) = &mut self.open else {
            return false;
        };
        if open.args.is_wide() {
            let text = LongText::format(value);
            open.args.str(field, text.as_str());
            text.is_cut()
        } else {
            let text = Text::format(value);
            open.args.str(field, text.as_str());
            text.is_cut()
        }
    }

    /// Sets field `field` to bytes.
    #[inline]
    pub fn bytes(&mut self, field: u8, value: &[u8]) -> &mut Self {
        if let Some(open) = &mut self.open {
            open.args.bytes(field, value);
        }
        self
    }

    /// Takes `value`, which fits kind `K`, of a field marked `secret`, and leaves it out.
    ///
    /// What the macros expand to for such a field: its value is evaluated as any other's and never copied.
    #[inline(always)]
    pub fn secret<K, V: FieldValue<K> + ?Sized>(&mut self, _value: &V) -> &mut Self {
        self
    }

    /// Sets the field named `name` of its callsite to `value`, which fits kind `K`: a field the span declares as `_`.
    ///
    /// What `end_span!` expands to, for each of its fields. It does nothing while the mark is not recorded. A name the
    /// callsite does not declare is counted as a lost argument ([`crate::Counts::args_lost`]). A field set twice is
    /// recorded twice. The value of a field declared `secret` is left out, whatever its kind, and not counted as lost.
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
        if declared.is_some_and(|(f, _)| f.privacy.is_secret()) {
            return self;
        }
        let (kind, number) = declared.map_or((ArgKind::Any, FIELDS_MAX), |(f, number)| (f.kind, number));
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
        self.open.as_ref()?.mark_id()
    }

    /// Continues the trace of `parent`, a context another process or thread handed on: the mark records it, and the
    /// spans nested in it belong to it. `None` leaves the mark as it is, as does a context with an id of all zeros.
    ///
    /// It does nothing while the mark is not recorded. A span that continues a trace should not outlive the spans
    /// opened before it on its thread.
    ///
    /// ```
    /// use logweaver_marks::trace::{TraceContext, parse_traceparent};
    ///
    /// # logweaver_marks::set_filter(logweaver_marks::Filter::up_to(logweaver_marks::Level::Info));
    /// let header = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    /// let parent = parse_traceparent(header).ok();
    /// let mut request = logweaver_marks::span!("request");
    /// request.trace_parent(parent.as_ref());
    /// let child = request.context().unwrap();
    /// assert_eq!(Some(child.trace_id), parent.map(|p| p.trace_id));
    /// ```
    pub fn trace_parent(&mut self, parent: Option<&TraceContext>) -> &mut Self {
        if let Some(parent) = parent.filter(|p| p.is_valid()) {
            self.begin_trace(trace::continuing(*parent));
        }
        self
    }

    /// Starts a new trace at the mark: the mark records it, and the spans nested in it belong to it.
    ///
    /// It does nothing while the mark is not recorded.
    pub fn new_trace(&mut self) -> &mut Self {
        self.begin_trace(trace::fresh());
        self
    }

    /// The context the mark hands on to the work it calls in another process or thread, which names the mark as
    /// its parent.
    ///
    /// A mark in no trace starts one ([`Marker::new_trace`]); one nested in a trace continues it from the span that
    /// brought its thread there. While the mark is not recorded it is [`trace::current`]: the work it calls joins
    /// the trace around it, if there is one.
    pub fn context(&mut self) -> Option<TraceContext> {
        let Some(id) = self.id() else {
            return trace::current();
        };
        let traced = self.open.as_ref().is_some_and(|open| open.traced);
        if !traced {
            self.begin_trace(trace::current().map_or_else(trace::fresh, trace::continuing));
        }
        Some(trace::of(id)?.context(trace::span_id(id)?))
    }

    /// Brings the thread into `trace` from this mark on, if it is recorded.
    fn begin_trace(&mut self, trace: SpanTrace) {
        let Some(id) = self.id() else { return };
        if let Some(open) = &mut self.open {
            open.traced |= trace::begin(id, trace);
        }
    }

    /// Whether the mark will be recorded.
    pub const fn is_on(&self) -> bool {
        self.open.is_some()
    }
}

/// A value that fits a field of kind `K`: it writes itself into a mark as that kind.
///
/// The macros call it for each field while the mark is recorded. An application's own type (an id, a newtype)
/// implements it for the kinds it fits, [`kind::Any`](crate::kind::Any) among them.
///
/// ```
/// use logweaver_marks::{FieldValue, Marker, kind};
///
/// struct Piece(u32);
///
/// impl FieldValue<kind::U64> for Piece {
///     fn set(&self, marker: &mut Marker, field: u8) {
///         marker.u64(field, u64::from(self.0));
///     }
/// }
///
/// impl FieldValue<kind::Any> for Piece {
///     fn set(&self, marker: &mut Marker, field: u8) {
///         FieldValue::<kind::U64>::set(self, marker, field);
///     }
/// }
///
/// let piece = Piece(7);
/// logweaver_marks::info!("read {piece}");
/// logweaver_marks::info!("read {piece}", piece: u64);
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not fit a field of kind `{K}`",
    label = "this value",
    note = "a field holds u64, i64, f64, bool, str or bytes, as `logweaver_marks::kind` lists them",
    note = "convert the value, declare another kind (`name: str = value`), or implement `FieldValue` for its type"
)]
pub trait FieldValue<K> {
    /// Writes the value into `marker` as field `field`.
    fn set(&self, marker: &mut Marker, field: u8);
}

impl<K, T: FieldValue<K> + ?Sized> FieldValue<K> for &T {
    #[inline]
    fn set(&self, marker: &mut Marker, field: u8) {
        T::set(self, marker, field);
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
    debug_assert!(callsite.kind() == MarkKind::Span, "span() takes a span's callsite");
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
    debug_assert!(callsite.kind() == MarkKind::Span, "span_with() takes a span's callsite");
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
    close_span_at(open, now());
}

/// Records an open span ended at `end`, read just before.
#[inline]
pub(crate) fn close_span_at(open: &Open, end: Nanos<u64>) {
    thread::leave(open.depth);
    if let Some(before) = open.boosts_before {
        thread::leave_boosts(before);
    }
    if open.traced {
        close_traced(open, end);
    } else {
        open.record(end);
    }
}

/// Records a mark of one thread that brought it into a trace, and takes it out of the trace.
#[cold]
#[inline(never)]
fn close_traced(open: &Open, end: Nanos<u64>) {
    match open.mark_id().and_then(trace::end) {
        Some(trace) => open.record_traced(end, None, &trace),
        None => open.record(end),
    }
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
        callsite.kind() == MarkKind::Instant,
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
    if open.traced {
        close_traced(open, open.start);
    } else {
        open.record(open.start);
    }
}

impl InstantMark {
    /// Gives it the room of a warn or error mark, [`crate::ARGS_WIDE_MAX`] bytes of arguments, whatever its level.
    ///
    /// Call it before the first field is set. A mark whose arguments fit into [`crate::ARGS_MAX`] bytes costs nothing
    /// more; one past them takes a lock and copies them to the heap.
    ///
    /// ```
    /// # use logweaver_marks::{ArgKind, Callsite, Field, Filter, Level};
    /// # logweaver_marks::set_filter(Filter::up_to(Level::Info));
    /// static ENDED: Callsite = Callsite::instant("turn.ended").with_fields(&[Field::new("why", ArgKind::Str)]);
    ///
    /// let mut ended = logweaver_marks::instant(&ENDED);
    /// ended.long_args();
    /// let cut = ended.text(0, format_args!("{:?}", vec![7_u8; 200]));
    /// assert!(!cut);
    /// ```
    pub fn long_args(&mut self) -> &mut Self {
        if let Some(open) = &mut self.marker.open {
            open.args.widen();
        }
        self
    }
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
