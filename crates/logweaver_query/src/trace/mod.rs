//! A trace read across runs: its spans as a tree, each with the time it took and the time it worked itself, its
//! critical path, and the time summed per callsite and field (QRY-1).
//!
//! [`Trace::read`] takes a trace id and the runs of every process the trace went through, as [`Runs`] joins them. A
//! mark belongs to the trace when it records the trace's id, or when it is reached from such a mark:
//!
//! - [`Joined::Nested`]: a mark nested in a thread span of the trace, on its thread, unless it records another trace;
//! - [`Joined::Continued`]: a mark that continues the trace from a span of it, in another process, on another thread
//!   or from the span around it;
//! - [`Joined::Caused`]: a mark another thread made for a span of the trace (`Marker::caused_by`), unless it records
//!   another trace.
//!
//! The marks that record the trace are found by a scan of every lane of every run, as no index holds trace ids. The
//! same scan indexes the marks that name a cause, at most [`CAUSED_MAX`].
//!
//! # Clocks
//!
//! The trace is put on the host clock of its first root's run ([`Trace::clock`]). The marks of runs on other hosts
//! are moved there through the runs' maps ([`Clocks`]): exact within half a round trip where the runs hold maps
//! between their hosts, within the wall clocks' error through UTC otherwise. Each node carries its bound.
//!
//! A node's [`Node::total`] is its end less its start on its own clock. Its [`Node::self_time`] is the time on the
//! trace's clock when none of its children ran, within its own start and end. A host clock counts nanoseconds.
//!
//! # Not found
//!
//! A span inside a poll of an async span records nothing of the async span: a reader cannot place it. It joins the
//! trace when it names the async span as its cause.

mod path;
mod sums;

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::sync::Arc;

use eventfull_core::TrackId;
use eventfull_store::{PieceSources, Placed, Relations, StoreError};
use eventfull_time::{At, ClockKey, Tick};
use exact_units::{Count, Nanos, units};
use logweaver_core::{AsyncMarkItem, CallsiteDefOwned, MarkId, MarkItem, SpanId, SpanTrace, TraceId, Value};
use shrink_wrap::prelude::*;

pub use self::path::Step;
pub use self::sums::Sum;
use crate::align::{AlignError, Clocks};
use crate::join::{JoinError, Lane, Mark, Run, Runs};
use crate::sites::{self, Sites};

/// Marks a trace holds at most: a trace past it is refused ([`TraceError::Nodes`]).
pub const TRACE_NODES_MAX: Count<units::Item, u32> = Count::new(1 << 20);

/// Marks naming a cause the scan of the runs indexes at most: runs past it are refused ([`TraceError::Causes`]).
pub const CAUSED_MAX: Count<units::Item, u32> = Count::new(1 << 22);

/// A node's place in [`Trace::nodes`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(pub usize);

/// How a node joined its parent in the trace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joined {
    /// It has no parent: it starts the trace, or continues it from a span none of the runs holds.
    Root {
        /// The span it continues the trace from, which none of the runs holds; `None` when it starts the trace.
        remote_parent: Option<SpanId>,
    },
    /// It is nested in its parent, on its parent's thread.
    Nested,
    /// It continues the trace from its parent: in another process, on another thread or from the span around it.
    Continued,
    /// Its parent, on another thread of its process, caused it.
    Caused,
}

/// A mark of the trace, its place in the tree and its times.
#[derive(Clone, Debug)]
pub struct Node {
    /// The mark, as its run holds it.
    pub mark: Mark,
    /// Its callsite's definition; `None` when its run holds none that decodes.
    pub site: Option<Arc<CallsiteDefOwned>>,
    /// The node it joined; `None` for a root.
    pub parent: Option<NodeId>,
    /// How it joined its parent.
    pub joined: Joined,
    /// The nodes that joined it, in the order they were found: nested, continued, caused.
    pub children: Vec<NodeId>,
    /// Its start on the trace's clock.
    pub start: Tick,
    /// Its end on the trace's clock.
    pub end: Tick,
    /// How far its start and end may lie from where they are on the trace's clock.
    pub error: Nanos<u64>,
    /// Its end less its start, on its own clock.
    pub total: Nanos<u64>,
    /// The time between its start and end when none of its children ran, on the trace's clock.
    pub self_time: Nanos<u64>,
}

impl Node {
    /// Its callsite's name; `None` when its definition is missing.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.site.as_ref().map(|s| s.name.as_str())
    }

    /// The value of its field `name`; `None` when its callsite has no such field or the mark did not set it.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<Value<'_>> {
        sites::field(self.site.as_ref()?, &self.mark.item.args, name)
    }

    /// Whether it is an instant: it has no duration.
    #[must_use]
    pub fn is_instant(&self) -> bool {
        self.mark.start == self.mark.end
    }
}

/// A trace read across runs, see the [module docs](self).
#[derive(Clone, Debug)]
pub struct Trace {
    /// Its id.
    pub id: TraceId,
    /// The clock its nodes' [`Node::start`] and [`Node::end`] count: the host clock of its first root.
    pub clock: ClockKey,
    /// Its marks; a parent comes before its children.
    pub nodes: Vec<Node>,
    /// The nodes with no parent, the one that starts the trace first.
    pub roots: Vec<NodeId>,
}

/// Why a trace could not be read.
#[derive(Debug)]
pub enum TraceError {
    /// A run could not be read, or a mark not joined.
    Join(JoinError),
    /// A mark could not be put on the trace's clock.
    Align(AlignError),
    /// A mark ends before it starts.
    Reversed {
        /// The mark's run.
        run: usize,
        /// Its lane.
        track: TrackId,
        /// Its number in its lane.
        ordinal: u64,
    },
    /// The trace holds more than [`TRACE_NODES_MAX`] marks.
    Nodes,
    /// The runs hold more than [`CAUSED_MAX`] marks that name a cause.
    Causes,
}

impl fmt::Display for TraceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Join(e) => write!(f, "{e}"),
            Self::Align(e) => write!(f, "{e}"),
            Self::Reversed { run, track, ordinal } => {
                write!(f, "mark {ordinal} of lane {track:?} of run {run} ends before it starts")
            }
            Self::Nodes => write!(f, "the trace holds more than {} marks", TRACE_NODES_MAX.get()),
            Self::Causes => write!(
                f,
                "the runs hold more than {} marks that name a cause",
                CAUSED_MAX.get()
            ),
        }
    }
}

impl std::error::Error for TraceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Join(e) => Some(e),
            Self::Align(e) => Some(e),
            Self::Reversed { .. } | Self::Nodes | Self::Causes => None,
        }
    }
}

impl From<JoinError> for TraceError {
    fn from(e: JoinError) -> Self {
        Self::Join(e)
    }
}

impl From<StoreError> for TraceError {
    fn from(e: StoreError) -> Self {
        Self::Join(JoinError::Store(e))
    }
}

impl From<shrink_wrap::Error> for TraceError {
    fn from(e: shrink_wrap::Error) -> Self {
        Self::Join(JoinError::Decode(e))
    }
}

impl From<AlignError> for TraceError {
    fn from(e: AlignError) -> Self {
        Self::Align(e)
    }
}

impl Trace {
    /// The trace `id` in `runs`; `None` when no mark of them records it.
    ///
    /// # Errors
    ///
    /// When a run could not be read, a mark not joined or not put on the trace's clock, or a limit is passed.
    pub fn read<P: PieceSources + Sync>(runs: &Runs<P>, id: TraceId) -> Result<Option<Self>, TraceError> {
        let scan = Scan::of(runs, id)?;
        let Some(first) = scan.traced.first() else {
            return Ok(None);
        };
        let clock = first.clock;
        let lanes = runs.runs.iter().flat_map(|r| r.lanes.iter().map(|l| l.clock));
        let clocks = Clocks::of_chains(runs.chains(), lanes, clock)?;
        let sites = runs
            .runs
            .iter()
            .map(|r| Sites::read(&r.chain))
            .collect::<Result<Vec<_>, _>>()?;
        let mut tree = Tree {
            runs,
            id,
            scan: &scan,
            relations: BTreeMap::new(),
            found: Vec::new(),
            seen: BTreeSet::new(),
        };
        tree.grow()?;
        let mut trace = Self {
            id,
            clock,
            nodes: Vec::with_capacity(tree.found.len()),
            roots: Vec::new(),
        };
        for found in tree.found {
            trace.push(found, &sites, &clocks)?;
        }
        trace.self_times();
        Ok(Some(trace))
    }

    /// Node `id`.
    #[must_use]
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id.0)
    }

    /// Appends the node `found` and names it as its parent's child or a root.
    fn push(&mut self, found: Found, sites: &[Sites], clocks: &Clocks) -> Result<(), TraceError> {
        let Found { mark, parent, joined } = found;
        let total = mark
            .end
            .0
            .checked_sub(mark.start.0)
            .and_then(|d| u64::try_from(d).ok())
            .ok_or_else(|| reversed_of(&mark))?;
        let start = clocks.align(At::new(mark.clock, mark.start))?;
        let end = clocks.align(At::new(mark.clock, mark.end))?;
        let site = sites.get(mark.run).and_then(|s| s.get(mark.item.callsite)).cloned();
        let id = NodeId(self.nodes.len());
        match parent.and_then(|p| self.nodes.get_mut(p.0)) {
            Some(parent) => parent.children.push(id),
            None => self.roots.push(id),
        }
        self.nodes.push(Node {
            mark,
            site,
            parent,
            joined,
            children: Vec::new(),
            start: start.at.tick,
            end: end.at.tick,
            error: Nanos::new(start.error.max(end.error)),
            total: Nanos::new(total),
            self_time: Nanos::new(0),
        });
        Ok(())
    }

    /// Sets each node's [`Node::self_time`]: its time less the union of its children's, within its own.
    fn self_times(&mut self) {
        for at in 0..self.nodes.len() {
            let Some(node) = self.nodes.get(at) else {
                continue;
            };
            let (start, end) = (node.start.0, node.end.0);
            let mut spans: Vec<(i64, i64)> = node
                .children
                .iter()
                .filter_map(|c| self.nodes.get(c.0))
                .map(|c| (c.start.0.max(start), c.end.0.min(end)))
                .filter(|(s, e)| s < e)
                .collect();
            spans.sort_unstable();
            let mut covered: u64 = 0;
            let mut reach = start;
            for (s, e) in spans {
                let from = s.max(reach);
                if e > from {
                    covered = covered.saturating_add(e.abs_diff(from));
                    reach = e;
                }
            }
            let own = end.abs_diff(start).saturating_sub(covered);
            if let Some(node) = self.nodes.get_mut(at) {
                node.self_time = Nanos::new(own);
            }
        }
    }
}

/// The error of a mark that ends before it starts.
fn reversed_of(mark: &Mark) -> TraceError {
    TraceError::Reversed {
        run: mark.run,
        track: mark.track,
        ordinal: mark.ordinal,
    }
}

/// Where a mark lies: its run, its lane, its number in the lane.
type Place = (usize, Lane, u64);

/// What a scan of every lane of the runs found: the marks that record the trace and the marks that name a cause.
struct Scan {
    /// The marks that record the trace: first those that start it, then those that continue it from a span no run
    /// holds, then the rest; each by run and start.
    traced: Vec<Mark>,
    /// The places of the marks of the trace that continue it, by the span they continue it from.
    continuing: BTreeMap<[u8; 8], Vec<usize>>,
    /// The places of the marks that name a cause, by run and the cause's thread and number.
    caused: BTreeMap<(usize, u32, u64), Vec<Place>>,
}

impl Scan {
    fn of<P: PieceSources + Sync>(runs: &Runs<P>, id: TraceId) -> Result<Self, TraceError> {
        let mut traced = Vec::new();
        let mut caused: BTreeMap<_, Vec<Place>> = BTreeMap::new();
        let mut causes: u32 = 0;
        for (index, run) in runs.runs.iter().enumerate() {
            for lane in &run.lanes {
                let reads = run.chain.event_reads(lane.track)?;
                let relations = Relations::of_chain(&run.chain, None, lane.track)?;
                for item in reads.iter_items(reads.lower_bound(i64::MIN)?..reads.end_ordinal()) {
                    let item = item?;
                    let (trace, cause) = head(lane, &item.payload)?;
                    if trace.is_some_and(|t| t.trace_id == id) {
                        traced.push(run.read((index, lane), &relations, Placed::Run(item.ordinal))?);
                    }
                    if let Some(cause) = cause {
                        causes = causes.checked_add(1).ok_or(TraceError::Causes)?;
                        if causes > CAUSED_MAX.get() {
                            return Err(TraceError::Causes);
                        }
                        let key = (index, cause.thread.get(), cause.seq.get());
                        caused.entry(key).or_default().push((index, *lane, item.ordinal));
                    }
                }
            }
        }
        let spans: BTreeSet<[u8; 8]> = traced.iter().map(|m| m.span.0).collect();
        // the roots first: marks that start the trace, then marks continuing it from a span no run holds
        traced.sort_by_key(|m| {
            let parent = m.item.trace.and_then(|t| t.parent);
            let held = parent.is_some_and(|p| spans.contains(&p.0));
            (held, parent.is_some(), m.run, m.start)
        });
        let mut continuing: BTreeMap<_, Vec<usize>> = BTreeMap::new();
        for (at, mark) in traced.iter().enumerate() {
            if let Some(parent) = mark.item.trace.and_then(|t| t.parent) {
                continuing.entry(parent.0).or_default().push(at);
            }
        }
        Ok(Self {
            traced,
            continuing,
            caused,
        })
    }
}

/// The trace a mark of `lane` records and the cause it names, from its payload.
fn head(lane: &Lane, payload: &[u8]) -> Result<(Option<SpanTrace>, Option<MarkId>), shrink_wrap::Error> {
    let item = if lane.asynchronous {
        AsyncMarkItem::from_ww_bytes(payload)?.mark
    } else {
        MarkItem::from_ww_bytes(payload)?
    };
    Ok((item.trace, item.cause))
}

/// A mark joined to the trace, before it is put on the trace's clock.
struct Found {
    mark: Mark,
    parent: Option<NodeId>,
    joined: Joined,
}

/// The trace's marks found so far, grown from its roots.
struct Tree<'a, P: PieceSources> {
    runs: &'a Runs<P>,
    id: TraceId,
    scan: &'a Scan,
    /// The relations of each lane read, by run and lane.
    relations: BTreeMap<(usize, TrackId), Relations<'a>>,
    found: Vec<Found>,
    /// The marks found, by run, lane and number.
    seen: BTreeSet<(usize, TrackId, u64)>,
}

impl<'a, P: PieceSources + Sync> Tree<'a, P> {
    /// Finds every mark of the trace: from each mark that records it and is not found yet, as a root, every mark
    /// reached from it.
    fn grow(&mut self) -> Result<(), TraceError> {
        for mark in &self.scan.traced {
            if self.seen.contains(&(mark.run, mark.track, mark.ordinal)) {
                continue;
            }
            let remote_parent = mark.item.trace.and_then(|t| t.parent);
            let mut queue: VecDeque<usize> = self
                .add(mark.clone(), None, Joined::Root { remote_parent })?
                .into_iter()
                .collect();
            while let Some(at) = queue.pop_front() {
                for (mark, joined) in self.children(at)? {
                    if let Some(added) = self.add(mark, Some(NodeId(at)), joined)? {
                        queue.push_back(added);
                    }
                }
            }
        }
        Ok(())
    }

    /// Adds `mark` unless it was found already; its place in [`Self::found`].
    fn add(&mut self, mark: Mark, parent: Option<NodeId>, joined: Joined) -> Result<Option<usize>, TraceError> {
        if !self.seen.insert((mark.run, mark.track, mark.ordinal)) {
            return Ok(None);
        }
        if u32::try_from(self.found.len()).map_or(true, |n| n >= TRACE_NODES_MAX.get()) {
            return Err(TraceError::Nodes);
        }
        self.found.push(Found { mark, parent, joined });
        Ok(Some(self.found.len().saturating_sub(1)))
    }

    /// The marks that join node `at`: nested in it, continuing it, caused by it.
    fn children(&mut self, at: usize) -> Result<Vec<(Mark, Joined)>, TraceError> {
        let Some(node) = self.found.get(at).map(|f| f.mark.clone()) else {
            return Ok(Vec::new());
        };
        let nested = if node.start == node.end {
            Vec::new()
        } else {
            self.runs.nested(&node)?
        };
        let mut children: Vec<(Mark, Joined)> = nested
            .into_iter()
            .filter(|m| self.belongs(m))
            .map(|m| (m, Joined::Nested))
            .collect();
        let continuing = self.scan.continuing.get(&node.span.0).into_iter().flatten();
        children.extend(
            continuing
                .filter_map(|&i| self.scan.traced.get(i))
                .map(|m| (m.clone(), Joined::Continued)),
        );
        let key = (node.run, node.id.thread.get(), node.id.seq.get());
        for &place in self.scan.caused.get(&key).into_iter().flatten() {
            let mark = self.read(place)?;
            if self.belongs(&mark) {
                children.push((mark, Joined::Caused));
            }
        }
        Ok(children)
    }

    /// Whether `mark`, reached from a mark of the trace, belongs to it: it records no other trace.
    fn belongs(&self, mark: &Mark) -> bool {
        mark.item.trace.is_none_or(|t| t.trace_id == self.id)
    }

    /// The mark at `place`, which the scan of these runs found.
    fn read(&mut self, (index, lane, ordinal): Place) -> Result<Mark, TraceError> {
        let runs = self.runs;
        let gone = JoinError::Gone {
            track: lane.track,
            ordinal,
        };
        let run = runs.runs.get(index).ok_or(gone)?;
        let relations = self.relations(run, (index, lane.track))?;
        Ok(run.read((index, &lane), relations, Placed::Run(ordinal))?)
    }

    /// The relations of lane `track` of `run`, number `index`, read once.
    fn relations(&mut self, run: &'a Run<P>, (index, track): (usize, TrackId)) -> Result<&Relations<'a>, TraceError> {
        Ok(match self.relations.entry((index, track)) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => e.insert(Relations::of_chain(&run.chain, None, track)?),
        })
    }
}

#[cfg(test)]
mod tests;
