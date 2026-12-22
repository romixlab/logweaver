//! A sink that keeps everything it is handed, for tests.

use exact_units::{Count, Nanos, units};
use logweaver_core::SpanTrace;

use crate::{
    AsyncEnd, BoostChange, Callsite, CallsiteId, FilterChange, MarkId, OverBudget, Records, Sink, ThreadEnded,
    ThreadId, ThreadInfo, Value,
};

/// An argument's value, copied out of the drain.
#[derive(Clone, Debug, PartialEq)]
pub enum Owned {
    /// An unsigned integer.
    U64(u64),
    /// A signed integer.
    I64(i64),
    /// A floating-point number.
    F64(f64),
    /// True or false.
    Bool(bool),
    /// Text.
    Str(String),
    /// Bytes.
    Bytes(Vec<u8>),
}

impl From<Value<'_>> for Owned {
    fn from(value: Value<'_>) -> Self {
        match value {
            Value::U64(v) => Self::U64(v),
            Value::I64(v) => Self::I64(v),
            Value::F64(v) => Self::F64(v),
            Value::Bool(v) => Self::Bool(v),
            Value::Str(v) => Self::Str(v.to_owned()),
            Value::Bytes(v) => Self::Bytes(v.to_vec()),
        }
    }
}

/// A recorded mark, copied out of the drain.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    /// Its callsite.
    pub callsite: CallsiteId,
    /// When it started.
    pub start: Nanos<u64>,
    /// When it ended.
    pub end: Nanos<u64>,
    /// Its id.
    pub id: MarkId,
    /// Its depth.
    pub depth: u16,
    /// Its cause.
    pub cause: Option<MarkId>,
    /// How it ended, for an async span.
    pub async_end: Option<AsyncEnd>,
    /// Whether an argument was left out.
    pub args_lost: bool,
    /// Its arguments: field index and value.
    pub args: Vec<(u8, Owned)>,
    /// The trace it names.
    pub trace: Option<SpanTrace>,
}

/// A sink that keeps what it is handed, in order.
#[derive(Debug, Default)]
pub struct Collect {
    /// The callsites, in the order handed.
    pub callsites: Vec<(CallsiteId, &'static Callsite)>,
    /// The marks of every thread, in the order handed.
    pub marks: Vec<Kept>,
    /// Each hand-over of a thread's records: its id, name and the records it dropped.
    pub threads: Vec<(ThreadId, String, Count<units::Record, u64>)>,
    /// The gauges: time, name and value.
    pub gauges: Vec<(Nanos<u64>, &'static str, i64)>,
    /// The changes of the filter, in the order handed.
    pub filters: Vec<FilterChange>,
    /// What targets lost past their budgets, in the order handed.
    pub over_budget: Vec<OverBudget>,
    /// The boosts' starts and ends, in the order handed.
    pub boosts: Vec<BoostChange>,
    /// Hand-overs whose records did not all read back.
    pub broken: usize,
    /// Each callsite handed or record taken, in order: `Ok` a callsite, `Err` a record's callsite.
    pub order: Vec<Result<CallsiteId, CallsiteId>>,
    /// The threads that ended ([`Sink::ended`]), each with how many marks were handed on before.
    pub ended: Vec<(ThreadEnded, usize)>,
    /// Drains ended ([`Sink::drained`]), and how many records and gauges were handed before the last one ended.
    pub drained: Vec<(usize, usize)>,
}

impl Collect {
    /// The marks of thread `thread`.
    pub fn of(&self, thread: ThreadId) -> impl Iterator<Item = &Kept> {
        self.marks.iter().filter(move |m| m.id.thread == thread)
    }

    /// The marks of callsite `callsite`, once it was handed.
    pub fn of_callsite(&self, callsite: &'static Callsite) -> impl Iterator<Item = &Kept> {
        let id = self
            .callsites
            .iter()
            .find(|(_, c)| std::ptr::eq(*c, callsite))
            .map(|(id, _)| *id);
        self.marks.iter().filter(move |m| Some(m.callsite) == id)
    }
}

impl Sink for Collect {
    fn callsite(&mut self, id: CallsiteId, callsite: &'static Callsite) {
        self.callsites.push((id, callsite));
        self.order.push(Ok(id));
    }

    fn records(&mut self, thread: ThreadInfo<'_>, mut records: Records<'_>) {
        self.threads.push((thread.id, thread.name.to_owned(), thread.dropped));
        for mark in records.by_ref() {
            self.order.push(Err(mark.callsite));
            self.marks.push(Kept {
                callsite: mark.callsite,
                start: mark.start,
                end: mark.end,
                id: mark.id,
                depth: mark.depth,
                cause: mark.cause,
                async_end: mark.async_end,
                args_lost: mark.args_lost,
                args: mark.args.map(|a| (a.field, a.value.into())).collect(),
                trace: mark.trace,
            });
        }
        if records.broken() {
            self.broken = self.broken.saturating_add(1);
        }
    }

    fn ended(&mut self, thread: ThreadEnded) {
        self.ended.push((thread, self.marks.len()));
    }

    fn gauge(&mut self, at: Nanos<u64>, name: &'static str, value: i64) {
        self.gauges.push((at, name, value));
    }

    fn drained(&mut self) {
        self.drained.push((self.marks.len(), self.gauges.len()));
    }

    fn filter(&mut self, change: &FilterChange) {
        self.filters.push(change.clone());
    }

    fn over_budget(&mut self, loss: OverBudget) {
        self.over_budget.push(loss);
    }

    fn boost(&mut self, change: &BoostChange) {
        self.boosts.push(change.clone());
    }
}
