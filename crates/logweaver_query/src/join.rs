//! Runs of several processes read together: a span found by its id in any of them, its remote parent, the spans that
//! continue it in other processes, and the links of a span that fans in (PROP-2).
//!
//! Every mark of a lane carries its W3C span id and, when it continues a trace handed on from another thread or
//! process, its remote parent's span id: the lane's relations `trace.span` and `trace.parent`. A span is found by its
//! id among the lanes added for its thread, which the run's key ([`SpanIds`]) gives, and the async lanes, then among the
//! others: a thread may have taken the lanes of one that ended before it. The spans that
//! continue a span are found by their `trace.parent` among every lane of every run.
//!
//! The values are kept beside the items, with no index. A lookup scans the chunks of each lane it searches, at most
//! [`RELATION_SCAN_CHUNKS_MAX`](eventfull_store::RELATION_SCAN_CHUNKS_MAX) chunks a lane: a lane past it, about 16 M marks of one thread at one depth in chunks
//! of 4096, refuses the lookup ([`JoinError::Store`]) rather than answer in part.
//!
//! # Links
//!
//! A span that serves several requests at once (a batch, a merge) continues at most one of their traces. It names
//! the others by marks nested in it, one for each, that continue them: an instant or a span whose `trace_parent` is
//! the request's context. [`Runs::links`] lists them; from the request's side, [`Runs::continued_by`] finds the
//! nested mark and [`Runs::enclosing`] the span it is in.
//!
//! ```ignore
//! static LINK: Callsite = Callsite::instant("batch.link");
//! let mut batch = span!("batch");
//! batch.trace_parent(Some(&first));
//! for request in &rest {
//!     logweaver_marks::instant(&LINK).trace_parent(Some(request));
//! }
//! ```

use std::collections::BTreeMap;
use std::fmt;

use eventfull_core::TrackId;
use eventfull_store::{ChainReader, Described, ItemName, PieceSources, Placed, Relations, StoreError};
use eventfull_time::{ClockKey, Tick, TickSpan};
use logweaver::tracks;
use logweaver_core::{AsyncMarkItemOwned, MarkId, MarkItemOwned, SpanId, SpanIds};
use shrink_wrap::prelude::*;
use ww_tape::{TrackDefOwned, TrackKey};

/// Runs of several processes, read together.
///
/// Each run is a chain of a project file or of memory: one process's run, or its pieces copied from another PC.
pub struct Runs<P: PieceSources> {
    pub(crate) runs: Vec<Run<P>>,
}

/// A run, its keys and its lanes.
pub(crate) struct Run<P: PieceSources> {
    pub(crate) chain: ChainReader<P>,
    /// The keys its process gave span ids with: one, unless pieces of several runs were chained.
    pub(crate) keys: Vec<SpanIds>,
    pub(crate) lanes: Vec<Lane>,
}

/// A lane of marks: a thread's at a depth, or one of async spans.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Lane {
    pub(crate) track: TrackId,
    key: TrackKey,
    /// The place of its thread's name among the names of the run's lanes: the lanes of one thread have one.
    thread: usize,
    /// The clock its items' times count: its run's host clock.
    pub(crate) clock: ClockKey,
    pub(crate) depth: u16,
    pub(crate) asynchronous: bool,
}

/// A mark of one of the runs, as found: where it lies and what it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    /// Its run: the index of its chain among those [`Runs::new`] took.
    pub run: usize,
    /// Its lane.
    pub track: TrackId,
    /// Its number in its lane.
    pub ordinal: u64,
    /// Its W3C span id.
    pub span: SpanId,
    /// Its thread and its number there, in its process.
    pub id: MarkId,
    /// How many spans of its thread were open around it; an async span's lane number.
    pub depth: u16,
    /// It is an async span, on a lane of its own.
    pub asynchronous: bool,
    /// The clock its start and end count: its run's host clock.
    pub clock: ClockKey,
    /// Its start, in ticks of its lane's clock.
    pub start: Tick,
    /// Its end; an instant's start.
    pub end: Tick,
    /// Its callsite, arguments, cause and trace, as saved.
    pub item: MarkItemOwned,
}

/// The span a mark continues a trace from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parent {
    /// Found in one of the runs.
    Found(Box<Mark>),
    /// Its id, found in none of the runs: its process's run was not given.
    Absent(SpanId),
}

/// Why runs could not be read together, or a lookup could not answer.
#[derive(Debug)]
pub enum JoinError {
    /// A run's chain could not be read, or a lookup scanned past [`RELATION_SCAN_CHUNKS_MAX`](eventfull_store::RELATION_SCAN_CHUNKS_MAX) chunks of a lane.
    Store(StoreError),
    /// A mark or a run's key did not decode.
    Decode(shrink_wrap::Error),
    /// A lane's depth is not a number.
    Depth {
        /// The lane.
        track: TrackId,
        /// Why it is not.
        cause: std::num::ParseIntError,
    },
    /// A lane lost the item a lookup found in it.
    Gone {
        /// The lane.
        track: TrackId,
        /// The item's number.
        ordinal: u64,
    },
    /// A mark has no span id of its run's keys: its run was written before span ids were.
    Unnamed {
        /// The lane.
        track: TrackId,
        /// The mark's number.
        ordinal: u64,
    },
    /// A lane names a clock its run does not define.
    Unclocked {
        /// The lane.
        track: TrackId,
    },
    /// Two marks of the runs hold the span id: runs of one process given twice, or ids that collide.
    Ambiguous {
        /// The id.
        span: SpanId,
        /// The marks that hold it.
        marks: Vec<Mark>,
    },
}

impl fmt::Display for JoinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(e) => write!(f, "a run could not be read: {e}"),
            Self::Decode(e) => write!(f, "a mark did not decode: {e:?}"),
            Self::Depth { track, .. } => write!(f, "lane {track:?} has a depth that is not a number"),
            Self::Gone { track, ordinal } => write!(f, "lane {track:?} lost item {ordinal}"),
            Self::Unnamed { track, ordinal } => write!(f, "mark {ordinal} of lane {track:?} has no span id"),
            Self::Unclocked { track } => write!(f, "lane {track:?} names a clock its run does not define"),
            Self::Ambiguous { span, marks } => write!(f, "{} marks hold span id {:02x?}", marks.len(), span.0),
        }
    }
}

impl std::error::Error for JoinError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Depth { cause, .. } => Some(cause),
            _ => None,
        }
    }
}

impl From<StoreError> for JoinError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<shrink_wrap::Error> for JoinError {
    fn from(e: shrink_wrap::Error) -> Self {
        Self::Decode(e)
    }
}

impl<P: PieceSources + Sync> Runs<P> {
    /// Reads `chains` together: their keys and their lanes.
    ///
    /// # Errors
    ///
    /// When a run's key does not decode or a lane's depth is not a number.
    pub fn new(chains: impl IntoIterator<Item = ChainReader<P>>) -> Result<Self, JoinError> {
        let runs = chains.into_iter().map(Run::new).collect::<Result<_, _>>()?;
        Ok(Self { runs })
    }

    /// The runs' chains, in the order [`Runs::new`] took them: [`Mark::run`] indexes it.
    pub fn chains(&self) -> impl Iterator<Item = &ChainReader<P>> {
        self.runs.iter().map(|r| &r.chain)
    }

    /// The runs' chains, given back in the order [`Runs::new`] took them.
    pub fn into_chains(self) -> impl Iterator<Item = ChainReader<P>> {
        self.runs.into_iter().map(|r| r.chain)
    }

    /// The mark whose span id is `span`, in any of the runs; `None` when none holds it.
    ///
    /// # Errors
    ///
    /// When a lane could not be read or scanned, or two marks hold the id ([`JoinError::Ambiguous`]).
    pub fn span(&self, span: SpanId) -> Result<Option<Mark>, JoinError> {
        let mut found = Vec::new();
        for (index, run) in self.runs.iter().enumerate() {
            for mark in run.keys.iter().filter_map(|k| k.mark_id(span)) {
                // Its thread took the lanes of an earlier one, unless a lane was added for it: those are looked at first
                let own = |l: &&Lane| l.asynchronous || l.key == tracks::lane_key(mark.thread, l.depth);
                let (first, rest): (Vec<_>, Vec<_>) = run.lanes.iter().partition(own);
                for lanes in [first, rest] {
                    let before = found.len();
                    for lane in lanes {
                        let marks = run.find((index, lane), tracks::TRACE_SPAN, span)?;
                        found.extend(marks.into_iter().filter(|m| m.id == mark));
                    }
                    if found.len() != before {
                        break;
                    }
                }
            }
        }
        found.dedup_by(|a, b| (a.run, a.track, a.ordinal) == (b.run, b.track, b.ordinal));
        match found.len() {
            0 | 1 => Ok(found.pop()),
            _ => Err(JoinError::Ambiguous { span, marks: found }),
        }
    }

    /// The span `mark` continues a trace from, in another process or on another thread; `None` when it continues
    /// none: it starts a trace, or its thread and depth place it in a span of its own run.
    ///
    /// # Errors
    ///
    /// As [`Runs::span`].
    pub fn remote_parent(&self, mark: &Mark) -> Result<Option<Parent>, JoinError> {
        let Some(parent) = mark.item.trace.and_then(|t| t.parent) else {
            return Ok(None);
        };
        Ok(Some(match self.span(parent)? {
            Some(found) => Parent::Found(Box::new(found)),
            None => Parent::Absent(parent),
        }))
    }

    /// The marks of every run that continue a trace from `mark`: the spans it handed its context to, and the marks
    /// that link spans fanning in to it.
    ///
    /// # Errors
    ///
    /// When a lane could not be read or scanned.
    pub fn continued_by(&self, mark: &Mark) -> Result<Vec<Mark>, JoinError> {
        let mut found = Vec::new();
        for (index, run) in self.runs.iter().enumerate() {
            for lane in &run.lanes {
                found.extend(run.find((index, lane), tracks::TRACE_PARENT, mark.span)?);
            }
        }
        Ok(found)
    }

    /// The span `mark` is nested in on its thread: one less deep, around its time; `None` for a mark at depth 0 and
    /// for an async span.
    ///
    /// # Errors
    ///
    /// When the lane could not be read.
    pub fn enclosing(&self, mark: &Mark) -> Result<Option<Mark>, JoinError> {
        let Some(depth) = mark.depth.checked_sub(1).filter(|_| !mark.asynchronous) else {
            return Ok(None);
        };
        let Some((run, lane)) = self.lane_of(mark, depth) else {
            return Ok(None);
        };
        let Some(span) = TickSpan::new(mark.start, mark.end) else {
            return Ok(None);
        };
        let Some(ordinal) = run.chain.event_reads(lane.track)?.enclosing(span)? else {
            return Ok(None);
        };
        let relations = Relations::of_chain(&run.chain, None, lane.track)?;
        let around = run.read((mark.run, lane), &relations, Placed::Run(ordinal))?;
        // The lane holds the marks of earlier and later threads too
        Ok(Some(around).filter(|m| m.id.thread == mark.id.thread))
    }

    /// The marks nested in span `mark`, one deeper on its thread, that continue a trace from another span: the
    /// requests a span fanning in serves beside the one it continues.
    ///
    /// # Errors
    ///
    /// When the lane could not be read.
    pub fn links(&self, mark: &Mark) -> Result<Vec<Mark>, JoinError> {
        let mut links = self.nested(mark)?;
        links.retain(|m| m.item.trace.is_some_and(|t| t.parent.is_some()));
        Ok(links)
    }

    /// The marks nested in span `mark`, one deeper on its thread and within its start and end; none for an async span.
    pub(crate) fn nested(&self, mark: &Mark) -> Result<Vec<Mark>, JoinError> {
        if mark.asynchronous {
            return Ok(Vec::new());
        }
        let Some((run, lane)) = mark.depth.checked_add(1).and_then(|d| self.lane_of(mark, d)) else {
            return Ok(Vec::new());
        };
        let reads = run.chain.event_reads(lane.track)?;
        let relations = Relations::of_chain(&run.chain, None, lane.track)?;
        let mut nested = Vec::new();
        for ordinal in reads.lower_bound(mark.start.0)?..reads.end_ordinal() {
            let Some(times) = reads.times(ordinal)? else {
                continue;
            };
            if times.start > mark.end.0 {
                break;
            }
            if times.end > mark.end.0 {
                continue;
            }
            let inside = run.read((mark.run, lane), &relations, Placed::Run(ordinal))?;
            if inside.id.thread == mark.id.thread {
                nested.push(inside);
            }
        }
        Ok(nested)
    }

    /// The run of `mark` and its thread's lane at `depth`.
    pub(crate) fn lane_of(&self, mark: &Mark, depth: u16) -> Option<(&Run<P>, &Lane)> {
        let run = self.runs.get(mark.run)?;
        let own = run.lanes.iter().find(|l| l.track == mark.track)?;
        let mut at_depth = run.lanes.iter().filter(|l| !l.asynchronous && l.depth == depth);
        let lane = at_depth.find(|l| l.thread == own.thread)?;
        Some((run, lane))
    }
}

impl<P: PieceSources + Sync> Run<P> {
    fn new(chain: ChainReader<P>) -> Result<Self, JoinError> {
        let mut keys = Vec::new();
        let described = chain.described();
        if let Some(def) = described.tracks.values().find(|d| d.label == tracks::SPAN_IDS) {
            for (_, value) in chain.state_records(def.number.get())? {
                let ids = SpanIds::from_ww_bytes(&value)?;
                if !keys.contains(&ids) {
                    keys.push(ids);
                }
            }
        }
        let mut names: BTreeMap<&str, usize> = BTreeMap::new();
        let lanes = chain
            .tracks()
            .filter_map(|(track, def)| Some((track, def?)))
            .filter_map(|(track, def)| Lane::of(track, def, (described, &mut names)).transpose())
            .collect::<Result<_, _>>()?;
        Ok(Self { chain, keys, lanes })
    }

    /// The marks of `lane`, of run number `index`, whose value of relation `relation` is `span`.
    fn find(&self, (index, lane): (usize, &Lane), relation: &str, span: SpanId) -> Result<Vec<Mark>, JoinError> {
        let relations = Relations::of_chain(&self.chain, None, lane.track)?;
        let Some(number) = relations.relation(relation) else {
            return Ok(Vec::new());
        };
        let value = u64::from_be_bytes(span.0);
        let related = relations.find(number, value, value)?;
        let ordinals = related.items.iter().map(|name| match name {
            ItemName::Sealed(r) => r.ordinal,
            ItemName::Provisional(p) => p.seen_ordinal(),
        });
        ordinals
            .map(|o| self.read((index, lane), &relations, Placed::Run(o)))
            .collect()
    }

    /// Item `at` of `lane`, of run number `index`, with its span id among the lane's `relations`.
    pub(crate) fn read(
        &self,
        (index, lane): (usize, &Lane),
        relations: &Relations<'_>,
        at: Placed,
    ) -> Result<Mark, JoinError> {
        let (Placed::Run(ordinal) | Placed::Late(ordinal)) = at;
        let gone = JoinError::Gone {
            track: lane.track,
            ordinal,
        };
        let item = self.chain.event_reads(lane.track)?.get(ordinal)?.ok_or(gone)?;
        let span = match (relations.relation(tracks::TRACE_SPAN), relations.name(at)) {
            (Some(relation), Some(name)) => relations.value(&name, relation)?.unwrap_or(0),
            _ => 0,
        };
        let span = SpanId(span.to_be_bytes());
        let (thread, item_of) = if lane.asynchronous {
            let item = AsyncMarkItemOwned::from_ww_bytes_owned(&item.payload)?;
            (Some(item.thread), item.mark)
        } else {
            (None, MarkItemOwned::from_ww_bytes_owned(&item.payload)?)
        };
        let id = self
            .keys
            .iter()
            .filter_map(|k| k.mark_id(span))
            .find(|m| m.seq == item_of.seq && thread.is_none_or(|t| t == m.thread))
            .ok_or(JoinError::Unnamed {
                track: lane.track,
                ordinal,
            })?;
        Ok(Mark {
            run: index,
            track: lane.track,
            ordinal,
            span,
            id,
            depth: lane.depth,
            asynchronous: lane.asynchronous,
            clock: lane.clock,
            start: Tick(item.start),
            end: Tick(item.end),
            item: item_of,
        })
    }
}

impl Lane {
    /// The lane `track`, defined as `def`, its thread numbered in `names`; `None` for a track that is not a lane of marks.
    fn of<'a>(
        track: TrackId,
        def: &'a TrackDefOwned,
        (described, names): (&Described, &mut BTreeMap<&'a str, usize>),
    ) -> Result<Option<Self>, JoinError> {
        let dimension = |name: &str| def.dimensions.iter().find(|d| d.name == name).map(|d| d.value.as_str());
        let (Some(thread), Some(depth)) = (dimension(tracks::THREAD), dimension(tracks::DEPTH)) else {
            return Ok(None);
        };
        let depth = depth.parse().map_err(|cause| JoinError::Depth { track, cause })?;
        let clock = described
            .clocks
            .get(&def.clock.get())
            .ok_or(JoinError::Unclocked { track })?;
        let next = names.len();
        Ok(Some(Self {
            track,
            key: def.key,
            thread: *names.entry(thread).or_insert(next),
            clock: clock.key(),
            depth,
            asynchronous: thread == tracks::ASYNC,
        }))
    }
}
