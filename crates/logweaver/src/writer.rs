//! The in-process writer: drained records into a run of an eventfull store.

use std::collections::BTreeSet;
use std::sync::Arc;

use eventfull_core::RunRecordOwned;
use eventfull_store::{EventsWriter, RunFile, RunOptions, RunWriter, Store};
use eventfull_time::MapSegment;
use exact_units::{Bytes, Count, Millis, Nanos, Seq, units};
use logweaver_core::{BoostEnd, CallsiteDef, FieldDef, FilterOrigin, Loss, MarkItem, SpanId, SpanTrace};
use logweaver_marks::{
    BoostChange, Callsite, CallsiteId, FilterChange, Level, Mark, MarkId, OverBudget, Records, Sink, ThreadEnded,
    ThreadInfo,
};
use shrink_wrap::prelude::*;
use ww_tape::TrackRepeat;

use crate::async_spans::{AsyncSpans, Into};
use crate::clock::{self, Epoch, Wall};
use crate::cutting::{Cuts, Cutting, Trimmer};
use crate::echo::{Echo, Echoing};
use crate::lanes::{Set, ThreadLanes};
use crate::peers::Peers;
use crate::place::{Place, StoreRun};
use crate::privacy::{Privacies, PrivacyRules, Unmatched, WrittenArgs};
use crate::sample::{Probe, Sampler};
use crate::{WriteError, tracks};

/// Lanes are named after their threads until the run holds one in this many of [`Settings::lanes_max`].
const NAMED_PART: u32 = 2;
/// Bytes a record's item takes at most: its fixed fields and a cause in 64, and its arguments.
const ITEM_MAX: Bytes<u16> = Bytes::new(64 + logweaver_marks::ARGS_WIDE_MAX.get());

/// Bytes of a callsite definition's fixed fields and each field's, past their text.
const DEF_BYTES_FIXED: usize = 64;
const FIELD_BYTES_FIXED: usize = 8;
/// Bytes of a filter change's fixed fields, past its directives.
const FILTER_BYTES_FIXED: usize = 32;
/// Bytes of a boost change's fixed fields, past its directives and its spans' name.
const BOOST_BYTES_FIXED: usize = 48;
/// Bytes of a loss's fixed fields, past a target's name.
const LOSS_BYTES_FIXED: usize = 64;

/// How the writer writes; [`Settings::default`] for the usual values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// How often the open chunks are sealed into the run: readers see records once sealed, and a crash of the
    /// process loses only what was not. Checked at the end of each drain.
    pub seal_every: Millis<u64>,
    /// Depths a thread's lanes go to: a record deeper than this is counted lost ([`Loss::Writer`]). Also the lanes of
    /// async spans: past it, the last one takes spans that overlap.
    pub depth_max: u16,
    /// Lanes, of all threads and depths, the run holds at most: a record that would need one more is counted lost.
    /// A thread that ended gives its lanes to a later one, so it bounds the threads that mark at once, not those of the
    /// run's life. Past half of it, threads of new names share lanes ([`tracks::SHARED`]).
    pub lanes_max: u32,
    /// How often a probe given to [`Writer::sample`] is sampled. Checked at the end of each drain, so a sample
    /// comes at most this often, and late by up to a drain's period.
    pub sample_every: Millis<u64>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            seal_every: Millis::new(1000),
            depth_max: 64,
            lanes_max: 4096,
            sample_every: Millis::new(100),
        }
    }
}

/// `options` for a run the writer writes: with the API bundle of `logweaver_core` embedded, so the run decodes without
/// logweaver's crates.
pub fn run_options(mut options: RunOptions) -> RunOptions {
    options.embed_bundles = true;
    options.bundles.push((
        logweaver_core::SOURCE_API_HASH.to_vec(),
        logweaver_core::SOURCE_BUNDLE.to_vec(),
    ));
    options
}

/// Writes drained records into a run: a [`Sink`] of the marks, for [`logweaver_marks::Draining`] or a
/// [`logweaver_marks::Drain`] of the application's own.
///
/// The run gets:
/// - the host clock ([`clock::host_clock_key`]), which the lanes are on, and the marks' clock with its map to it;
/// - a map track from the host clock to UTC ([`clock::UTC_CLOCK`]), its first segment read when the writer began,
///   from the marks' epoch on;
/// - an events track per thread and depth (a lane), spans and instants as `MarkItem`s, with the dimensions
///   [`tracks::THREAD`] and [`tracks::DEPTH`]. Once a thread ended and its last record was written, a thread that
///   started after its end takes its lanes: one of its name, or any for lanes named [`tracks::SHARED`]. Marks of two
///   threads never overlap on a lane;
/// - lanes of async spans ([`logweaver_marks::AsyncSpan`]) as `AsyncMarkItem`s, their thread [`tracks::ASYNC`]: each
///   span on the first lane that was free when it started, so those of one lane do not overlap;
/// - the keyed state track [`tracks::OPEN_SPANS`] on the marks' clock: an `OpenSpanItem` for each async span open at a
///   seal, under [`tracks::open_span_key`], deleted once it ended. [`Self::finish`] writes those still open into the
///   lanes as `AsyncEnd::Open`, so keys in force at a run's end name the spans open when its process was killed;
/// - the keyed state track [`tracks::CALLSITES`] on the marks' clock: each callsite's `CallsiteDef` put once, at the
///   drain that first handed it, under [`tracks::callsite_key`];
/// - the track [`tracks::LOSSES`] on the marks' clock: a `Loss` at the drain that saw records lost, and one per target
///   whose records a drain found dropped past its byte budget ([`logweaver_marks::set_target_budget`]);
/// - the track [`tracks::FILTERS`] on the marks' clock: a `FilterChange` at each replace of the filter, the first the
///   filter in force when the writer's first drain ran; the same `FilterChange` put on the state track
///   [`tracks::FILTER_IN_FORCE`];
/// - the state track [`tracks::SPAN_IDS`] on the marks' clock: the `SpanIds` of the process, put once. The lanes
///   carry the relations [`tracks::TRACE_SPAN`] and [`tracks::TRACE_PARENT`]: each mark's span id and its remote parent's;
/// - the state track [`tracks::LIMITS`] on the marks' clock: the `WriterLimits` it keeps to, put once;
/// - a map track from the host clock to each peer's that round trips were handed for ([`crate::peers`]);
/// - the track [`tracks::BOOSTS`] on the marks' clock: a `BoostChange` at each start and end of a level boost
///   ([`logweaver_marks::boost`]), the first the boosts in force when the writer's first drain ran; each start put on
///   the keyed state track [`tracks::BOOSTS_IN_FORCE`] under [`tracks::boost_key`], deleted at its end.
///
/// The state tracks are carried into each piece of the run's project, so a piece read alone names every mark and
/// knows the filter and boosts in force at its start.
///
/// Given a [`Cutting`] ([`Writer::cutting`]), the writer cuts its project, kept in piece files, at the first drain at
/// which the cut rule is due: it seals every track, cuts with the rule's label, writes a segment of the map to UTC
/// into the new piece and trims the oldest pieces the keep rule lets go. It trims when a [`Trimmer`] asks
/// too. A trim that fails never fails the writer: it is counted ([`Trimmer::failures`]).
///
/// Written into a run of an open store ([`Writer::in_store`]), the marks are read there while the writer goes on.
///
/// What a crash loses:
/// - of the process: the records not drained yet, and those in chunks not sealed yet ([`Settings::seal_every`])
///   unless the run's live log wrote them. What was sealed was handed to the system;
/// - of the machine: in a file run, also what the system had not written to disk ([`RunOptions::sync`]); a run in
///   memory is gone.
///
/// A record the writer cannot write is counted ([`Loss::Writer`]) and the first error kept ([`Self::failure`]).
pub struct Writer<R: Place = RunFile> {
    settings: Settings,
    epoch: Epoch,
    host: u32,
    threads: ThreadLanes,
    defined: BTreeSet<u32>,
    lanes: u32,
    async_spans: AsyncSpans,
    privacy: Privacies,
    own: Own,
    item: Vec<u8>,
    def: Vec<u8>,
    marks_lost: (u64, u64, u64),
    lost: u64,
    lost_written: u64,
    sealed: Nanos<u64>,
    sampler: Option<Sampler>,
    cuts: Option<Cuts>,
    echo: Option<Echoing>,
    echo_lost_written: u64,
    peers: Peers,
    trips_lost_written: u64,
    failure: Option<WriteError>,
    /// The error callsites, whose records the disk must hold: `None` when a close waits for the disk anyway.
    errors: Option<BTreeSet<CallsiteId>>,
    /// A record of an error was written that the disk may not hold yet.
    error_unsynced: bool,
    /// The piece of a project in memory that holds the losses last written.
    losses_piece: Option<u64>,
    /// Last, as fields drop in order: a run closes only once its tracks' handles are gone.
    run: R,
}

impl<R: Place> std::fmt::Debug for Writer<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Writer")
            .field("settings", &self.settings)
            .field("epoch", &self.epoch)
            .field("threads", &self.threads.threads())
            .field("lanes", &self.lanes)
            .field("lost", &self.lost)
            .field("echo", &self.echo)
            .field("failure", &self.failure)
            .finish_non_exhaustive()
    }
}

/// The writer's own tracks on the marks' clock, and the map track from the host clock to UTC.
struct Own {
    callsites: EventsWriter,
    losses: EventsWriter,
    filters: EventsWriter,
    filter_in_force: EventsWriter,
    boosts: EventsWriter,
    boosts_in_force: EventsWriter,
    open_spans: EventsWriter,
    span_ids: EventsWriter,
    limits: EventsWriter,
    wall: EventsWriter,
}

impl Own {
    /// The tracks added to `run` in one step, whose host and marks' clocks are numbered `host` and `marks`; the map to
    /// UTC gets its first segment from `epoch`'s host tick on. The limits saved are those of `settings`.
    fn new(
        run: &mut RunWriter,
        (host, marks): (u32, u32),
        (epoch, settings): (Epoch, Settings),
    ) -> Result<Self, WriteError> {
        const STREAM: TrackRepeat = TrackRepeat::Stream;
        let first = run.next_track_number()?;
        let mut defs = vec![eventfull_store::map_track_def(
            first,
            host,
            clock::host_clock_key(),
            clock::UTC_CLOCK,
        )];
        for (number, (label, repeat, path)) in (first.saturating_add(1)..).zip([
            (tracks::CALLSITES, TrackRepeat::KEYED, "CallsiteDef"),
            (tracks::LOSSES, STREAM, "Loss"),
            (tracks::FILTERS, STREAM, "FilterChange"),
            (tracks::FILTER_IN_FORCE, TrackRepeat::STATE, "FilterChange"),
            (tracks::BOOSTS, STREAM, "BoostChange"),
            (tracks::BOOSTS_IN_FORCE, TrackRepeat::KEYED, "BoostChange"),
            (tracks::OPEN_SPANS, TrackRepeat::KEYED, "OpenSpanItem"),
            (tracks::SPAN_IDS, TrackRepeat::STATE, "SpanIds"),
            (tracks::LIMITS, TrackRepeat::STATE, "WriterLimits"),
        ]) {
            defs.push(tracks::instants((number, marks), (label, repeat), path));
        }
        let added: [EventsWriter; 10] = run
            .add_events_tracks(&defs)?
            .try_into()
            .map_err(|_other_count| WriteError::Broken)?;
        let [
            mut wall,
            callsites,
            losses,
            filters,
            filter_in_force,
            boosts,
            boosts_in_force,
            open_spans,
            mut span_ids,
            mut limits,
        ] = added;
        push_segment(&mut wall, &Wall::read()?.segment(epoch.host)?)?;
        push_span_ids(&mut span_ids)?;
        push_limits(&mut limits, settings)?;
        Ok(Self {
            callsites,
            losses,
            filters,
            filter_in_force,
            boosts,
            boosts_in_force,
            open_spans,
            span_ids,
            limits,
            wall,
        })
    }

    /// Seals every open chunk of the tracks.
    fn seal(&mut self) -> Result<(), WriteError> {
        for track in [
            &mut self.callsites,
            &mut self.losses,
            &mut self.filters,
            &mut self.filter_in_force,
            &mut self.boosts,
            &mut self.boosts_in_force,
            &mut self.open_spans,
            &mut self.span_ids,
            &mut self.limits,
            &mut self.wall,
        ] {
            track.seal()?;
        }
        Ok(())
    }
}

impl Writer {
    /// A writer into `run`, begun with [`run_options`]: it adds the clocks, the map between them and its tracks.
    pub fn new(run: RunFile, settings: Settings) -> Result<Self, WriteError> {
        Self::begin(run, settings)
    }

    /// Cuts the run's project into pieces and trims the oldest as `rules` say, from the next drain on. The project must be kept in piece files ([`eventfull_store::ProjectLayout::Pieces`]).
    ///
    /// # Errors
    ///
    /// When the project's pieces cannot be listed: it is in one file or in memory.
    pub fn cutting(mut self, rules: Cutting) -> Result<Self, WriteError> {
        self.cuts = Some(Cuts::new(rules, self.run.project())?);
        Ok(self)
    }
}

impl Writer<StoreRun> {
    /// A writer into a new run of `record` in `store`, which others read while it is written: a timeline over the
    /// store shows the marks of the process that draws it.
    ///
    /// The run begins with `options` as [`run_options`] completes them. Readers see records once sealed
    /// ([`Settings::seal_every`]). A store in memory drops its oldest pieces at its bound
    /// ([`eventfull_store::MemoryBound::dropping`]); a reader's `dropped` tells how many records of a lane went.
    ///
    /// The project is the store's, and its other runs share the pieces: such a writer cuts and trims nothing, and has
    /// no [`Writer::cutting`]. [`Self::finish`] gives the run back to close; dropped, the writer closes it.
    pub fn in_store(
        store: Arc<Store>,
        record: &RunRecordOwned,
        options: RunOptions,
        settings: Settings,
    ) -> Result<Self, WriteError> {
        let run = store.begin_run(record, run_options(options))?;
        Self::begin(StoreRun::new(store, run), settings)
    }
}

impl<R: Place> Writer<R> {
    fn begin(mut run: R, settings: Settings) -> Result<Self, WriteError> {
        let host = clock_number(&mut run, &clock::host_clock()?)?;
        let epoch = Epoch::read()?;
        let marks = clock_number(&mut run, &clock::marks_clock()?)?;
        run.add_map(&epoch.map()?)?;
        let own = Own::new(&mut run, (host, marks), (epoch, settings))?;
        Ok(Self {
            settings,
            epoch,
            host,
            threads: ThreadLanes::new(),
            defined: BTreeSet::new(),
            lanes: 0,
            async_spans: AsyncSpans::default(),
            privacy: Privacies::default(),
            own,
            item: vec![0; usize::from(ITEM_MAX.get())],
            def: Vec::new(),
            marks_lost: (0, 0, 0),
            lost: 0,
            lost_written: 0,
            sealed: logweaver_marks::now(),
            sampler: None,
            cuts: None,
            echo: None,
            echo_lost_written: 0,
            peers: Peers::default(),
            trips_lost_written: 0,
            failure: None,
            errors: None,
            error_unsynced: false,
            losses_piece: None,
            run,
        })
    }

    /// Waits for the disk at the next seal after a record at the error level, and at the end: for a run that
    /// [outlasts the process](eventfull_store::Outlasts::Process) alone, so a power failure takes no error. Call it
    /// before the first drain.
    pub fn sync_errors(mut self) -> Self {
        self.errors = Some(BTreeSet::new());
        self
    }

    /// A handle that asks for trims from another thread and counts their failures; `None` without
    /// [`Writer::cutting`].
    pub fn trimmer(&self) -> Option<Trimmer> {
        self.cuts.as_ref().map(Cuts::trimmer)
    }

    /// Samples `probe` every [`Settings::sample_every`] from the next drain on, each quantity into a series track on
    /// the host clock with the dimension [`tracks::GROUP`]. A value the probe does not know is flagged
    /// [`sample::UNKNOWN`](crate::sample::UNKNOWN).
    pub fn sample(mut self, probe: impl Probe + 'static) -> Result<Self, WriteError> {
        self.sampler = Some(Sampler::new(Box::new(probe), self.settings.sample_every)?);
        Ok(self)
    }

    /// Marks the fields `rules` name, in the callsites that carry no mark of their own; the echo follows them too.
    ///
    /// Call it before the first drain; `Setup::privacy` always does. After one, the values already written stay in the
    /// run, those of a now secret field too, and the definitions already written keep their old marks: a reader of the
    /// run goes by those.
    ///
    /// The value of a field marked [`logweaver_core::Privacy::Secret`], by its callsite or a rule, is never written:
    /// not into a record, not of a span still open, not into the echo.
    pub fn privacy(mut self, rules: PrivacyRules) -> Self {
        self.privacy = Privacies::new(rules);
        self
    }

    /// The names of the [`Self::privacy`] rules that matched no field of a callsite drained so far, in order: a
    /// misspelt name, a field renamed since, or a callsite not reached yet.
    pub fn unmatched_rules(&self) -> Vec<String> {
        self.privacy.unmatched().names()
    }

    /// The names [`Self::unmatched_rules`] gives, readable while the writer is drained on another thread.
    pub(crate) fn unmatched(&self) -> Unmatched {
        self.privacy.unmatched()
    }

    /// Echoes the records `echo` selects as text lines into its output, from the next drain on, and counts the lines
    /// lost into the run's [`tracks::LOSSES`] ([`Loss::Echo`]).
    ///
    /// # Errors
    ///
    /// When the echo's thread cannot be started.
    pub fn echo(mut self, echo: Echo) -> Result<Self, WriteError> {
        self.echo = Some(Echoing::start(echo).map_err(WriteError::Echo)?);
        Ok(self)
    }

    /// Lines the echo lost since it started: past its queue, refused by its output, or still queued at the end.
    pub fn echo_lost(&self) -> Count<units::Line, u64> {
        self.echo.as_ref().map_or(Count::new(0), Echoing::lost)
    }

    /// The run written into.
    pub fn run(&self) -> &R {
        &self.run
    }

    /// The first error met while writing, if any: its record and those after it that failed are counted lost.
    pub fn failure(&self) -> Option<&WriteError> {
        self.failure.as_ref()
    }

    /// Takes the first error met while writing, if any; [`Self::failure`] is `None` after.
    pub fn take_failure(&mut self) -> Option<WriteError> {
        self.failure.take()
    }

    /// Records the writer took but could not write, since it started.
    pub fn lost(&self) -> Count<units::Record, u64> {
        Count::new(self.lost)
    }

    /// Lists the async spans open now, then seals every open chunk into the run, where its readers see them.
    pub fn seal(&mut self) -> Result<(), WriteError> {
        let open = self.open_spans()?;
        self.async_spans.list(
            (self.epoch, &mut self.item, &mut self.privacy),
            &mut self.own.open_spans,
            open,
        )?;
        self.seal_tracks()
    }

    /// The async spans open now, the callsite of each defined in the run.
    fn open_spans(&mut self) -> Result<Vec<logweaver_marks::OpenSpan>, WriteError> {
        let open = self.async_spans.read_open();
        for span in &open {
            // Opened since the last drain, a callsite may not have been handed on yet
            if let Some(callsite) = logweaver_marks::callsite(span.callsite) {
                self.write_callsite(span.callsite, callsite)?;
            }
        }
        Ok(open)
    }

    fn seal_tracks(&mut self) -> Result<(), WriteError> {
        self.threads.seal()?;
        self.async_spans.seal()?;
        self.own.seal()?;
        self.peers.seal()?;
        if let Some(sampler) = &mut self.sampler {
            sampler.seal()?;
        }
        if self.error_unsynced {
            self.run.project().sync()?;
            self.error_unsynced = false;
        } else {
            self.run.project().flush()?;
        }
        if let Some(cuts) = &mut self.cuts {
            cuts.measure()?;
        }
        self.sealed = logweaver_marks::now();
        Ok(())
    }

    /// Answers the trims asked for, and cuts the project when the cut rule is due: sealed first, so the piece
    /// closed holds every record drained before.
    fn cut_due(&mut self) -> Result<(), WriteError> {
        let Some(cuts) = &mut self.cuts else {
            return Ok(());
        };
        cuts.answer_asks(self.run.project());
        let now = cuts.now();
        if !cuts.due(&now) {
            return Ok(());
        }
        self.seal()?;
        let Some(cuts) = &mut self.cuts else {
            return Ok(());
        };
        cuts.cut(self.run.project(), &now)?;
        let wall = Wall::read()?;
        push_segment(&mut self.own.wall, &wall.segment(wall.host)?)?;
        cuts.trim(self.run.project(), &now);
        Ok(())
    }

    /// Writes the async spans still open and the losses not written yet, seals and gives the run back, its tracks'
    /// handles let go: the caller closes it. An error here is of the finish; those before are in [`Self::failure`] and the loss track.
    pub fn finish(mut self) -> Result<R, WriteError> {
        let open = self.open_spans()?;
        let mut into = Into {
            run: &mut self.run,
            item: &mut self.item,
            lanes: &mut self.lanes,
            host: self.host,
            epoch: self.epoch,
            settings: self.settings,
            privacy: &mut self.privacy,
        };
        self.async_spans
            .write_open(&mut into, &mut self.own.open_spans, &open)?;
        if let Some(echo) = &mut self.echo {
            echo.end();
        }
        self.peers.write(&mut self.run, self.host)?;
        self.peers.finish()?;
        self.write_losses()?;
        self.seal_tracks()?;
        Ok(self.run)
    }

    fn fail(&mut self, e: WriteError, records: u64) {
        self.lost = self.lost.saturating_add(records);
        self.failure.get_or_insert(e);
    }

    fn push_loss(&mut self, loss: Loss<'_>) -> Result<(), WriteError> {
        let at = Epoch::marks_now()?;
        let text = match loss {
            Loss::Target { target, .. } => target.len(),
            _ => 0,
        };
        let size = text.saturating_add(LOSS_BYTES_FIXED);
        if self.def.len() < size {
            self.def.resize(size, 0);
        }
        let bytes = loss.to_ww_bytes(&mut self.def)?;
        self.own.losses.push(at, at, 0, bytes)?;
        Ok(())
    }

    /// Samples the probe, if one was given and a sample is due.
    fn sample_due(&mut self) -> Result<(), WriteError> {
        let Some(sampler) = &mut self.sampler else {
            return Ok(());
        };
        let now = self.epoch.tick(logweaver_marks::now())?;
        sampler.sample(&mut self.run, (self.host, now))
    }

    /// Writes the marks' counts and the writer's own where they changed, and all of them again in each new piece of a
    /// project in memory, whose bound drops the piece they were in.
    fn write_losses(&mut self) -> Result<(), WriteError> {
        let piece = self.run.memory_newest_piece();
        if piece != self.losses_piece {
            self.losses_piece = piece;
            self.marks_lost = (0, 0, 0);
            self.lost_written = 0;
            self.echo_lost_written = 0;
            self.trips_lost_written = 0;
        }
        let c = logweaver_marks::counts();
        let marks = (c.dropped.get(), c.args_lost.get(), c.unregistered.get());
        if marks != self.marks_lost {
            self.push_loss(Loss::Marks {
                dropped: c.dropped,
                args_lost: c.args_lost,
                unregistered: c.unregistered,
            })?;
            self.marks_lost = marks;
        }
        let lost = self.lost;
        if lost != self.lost_written {
            self.push_loss(Loss::Writer {
                records: Count::new(lost),
            })?;
            self.lost_written = lost;
        }
        let echo_lost = self.echo_lost();
        if echo_lost.get() != self.echo_lost_written {
            self.push_loss(Loss::Echo { lines: echo_lost })?;
            self.echo_lost_written = echo_lost.get();
        }
        let trips = self.peers.lost();
        if trips.get() != self.trips_lost_written {
            self.push_loss(Loss::RoundTrips { trips })?;
            self.trips_lost_written = trips.get();
        }
        Ok(())
    }

    /// Writes the definition of callsite `id`, unless written before: each new [`logweaver_marks::Drain`] hands every
    /// callsite again.
    fn write_callsite(&mut self, id: CallsiteId, callsite: &'static Callsite) -> Result<(), WriteError> {
        if self.defined.contains(&id.get()) {
            return Ok(());
        }
        let privacy = self.privacy.of(id).ok_or(WriteError::Broken)?;
        let fields: Vec<FieldDef<'static>> = callsite
            .fields()
            .iter()
            .enumerate()
            .map(|(index, f)| FieldDef {
                name: f.name,
                kind: arg_kind(f.kind),
                privacy: privacy.field(index),
            })
            .collect();
        let def = CallsiteDef {
            id: core_callsite(id)?,
            name: callsite.name(),
            kind: match callsite.kind() {
                logweaver_marks::MarkKind::Span => logweaver_core::MarkKind::Span,
                logweaver_marks::MarkKind::Instant => logweaver_core::MarkKind::Instant,
            },
            level: callsite.level(),
            target: callsite.target(),
            file: callsite.file(),
            line: callsite.line(),
            message: callsite.message(),
            fields: MaxLen::new(RefVec::Slice { slice: &fields })?,
        };
        let text: usize = [def.name, def.target, def.file, def.message]
            .iter()
            .chain(fields.iter().map(|f| &f.name))
            .map(|s| s.len())
            .sum();
        let size = text
            .saturating_add(DEF_BYTES_FIXED)
            .saturating_add(fields.len().saturating_mul(FIELD_BYTES_FIXED));
        if self.def.len() < size {
            self.def.resize(size, 0);
        }
        let at = Epoch::marks_now()?;
        let bytes = def.to_ww_bytes(&mut self.def)?;
        self.own.callsites.put_key(at, &tracks::callsite_key(id), bytes)?;
        self.defined.insert(id.get());
        Ok(())
    }

    /// Writes `change` at the time it was put in force, its filter as directives.
    fn write_filter(&mut self, change: &FilterChange) -> Result<(), WriteError> {
        let at = tick(change.at)?;
        let filter = change.filter.to_string();
        let item = logweaver_core::FilterChange {
            seq: change.seq,
            filter: &filter,
            origin: core_origin(change.origin),
        };
        let size = filter.len().saturating_add(FILTER_BYTES_FIXED);
        if self.def.len() < size {
            self.def.resize(size, 0);
        }
        let bytes = item.to_ww_bytes(&mut self.def)?;
        self.own.filters.push(at, at, 0, bytes)?;
        self.own.filter_in_force.push(at, at, 0, bytes)?;
        Ok(())
    }

    /// Writes `change` at the time it took effect: a start with its raise as directives and how long it lasts.
    fn write_boost(&mut self, change: &BoostChange) -> Result<(), WriteError> {
        let filter = match change {
            BoostChange::Start(active) => active.filter.to_string(),
            BoostChange::End { .. } => String::new(),
        };
        let (at, item) = match change {
            BoostChange::Start(active) => (
                active.since,
                logweaver_core::BoostChange::Start {
                    seq: Seq::new(active.id.get()),
                    filter: &filter,
                    span: active.span.as_deref().unwrap_or(""),
                    lasting: Nanos::new(active.until.get().saturating_sub(active.since.get())),
                    origin: core_origin(active.origin),
                },
            ),
            BoostChange::End {
                seq,
                at,
                boost,
                ended_by,
            } => (
                *at,
                logweaver_core::BoostChange::End {
                    seq: *seq,
                    boost: Seq::new(boost.get()),
                    why: ended_by.map_or(BoostEnd::Lapsed, |origin| BoostEnd::Ended {
                        origin: core_origin(origin),
                    }),
                },
            ),
        };
        let span = match change {
            BoostChange::Start(active) => active.span.as_deref().map_or(0, str::len),
            BoostChange::End { .. } => 0,
        };
        let size = filter.len().saturating_add(span).saturating_add(BOOST_BYTES_FIXED);
        if self.def.len() < size {
            self.def.resize(size, 0);
        }
        let bytes = item.to_ww_bytes(&mut self.def)?;
        let at = tick(at)?;
        self.own.boosts.push(at, at, 0, bytes)?;
        let in_force = &mut self.own.boosts_in_force;
        match change {
            BoostChange::Start(active) => in_force.put_key(at, &tracks::boost_key(active.id), bytes)?,
            BoostChange::End { boost, .. } => in_force.delete_key(at, &tracks::boost_key(*boost))?,
        }
        Ok(())
    }

    fn write_records(&mut self, info: &ThreadInfo<'_>, records: &mut Records<'_>) {
        let (host, epoch, settings) = (self.host, self.epoch, self.settings);
        let Self {
            run,
            threads,
            lanes,
            async_spans,
            privacy,
            own,
            item,
            lost,
            failure,
            errors,
            error_unsynced,
            ..
        } = self;
        let names_kept = *lanes < settings.lanes_max.div_ceil(NAMED_PART);
        let set = match threads.of(info, names_kept) {
            Ok(set) => set,
            Err(e) => {
                failure.get_or_insert(e);
                return;
            }
        };
        for mark in records.by_ref() {
            *error_unsynced |= errors.as_ref().is_some_and(|of| of.contains(&mark.callsite));
            let written = match mark.async_end {
                None => write_mark(
                    (run, &mut *item, &mut *privacy),
                    (set, &mut *lanes),
                    (host, epoch, settings),
                    &mark,
                ),
                Some(end) => {
                    let mut into = Into {
                        run: &mut *run,
                        item: &mut *item,
                        lanes: &mut *lanes,
                        host,
                        epoch,
                        settings,
                        privacy: &mut *privacy,
                    };
                    async_spans.write_ended(&mut into, &mut own.open_spans, (&mark, end))
                }
            };
            if let Err(e) = written {
                *lost = lost.saturating_add(1);
                failure.get_or_insert(e);
            }
        }
    }
}

/// Writes `mark` into its lane of `set`, its thread's, the lane added at its first record.
fn write_mark(
    (run, item, privacy): (&mut RunWriter, &mut [u8], &mut Privacies),
    (set, lanes): (&mut Set, &mut u32),
    (host, epoch, settings): (u32, Epoch, Settings),
    mark: &Mark<'_>,
) -> Result<(), WriteError> {
    let depth = mark.depth;
    if depth >= settings.depth_max {
        return Err(WriteError::TooDeep { depth });
    }
    let slot = usize::from(depth);
    if set.by_depth.len() <= slot {
        set.by_depth.resize_with(slot.saturating_add(1), || None);
    }
    let Some(lane) = set.by_depth.get_mut(slot) else {
        return Err(WriteError::Broken);
    };
    if lane.is_none() {
        if *lanes >= settings.lanes_max {
            return Err(WriteError::TooManyLanes);
        }
        let number = run.next_track_number()?;
        let def = tracks::lane((number, host), (set.first, &set.name), depth);
        *lane = Some(run.add_events_track(&def)?);
        *lanes = lanes.saturating_add(1);
    }
    let Some(lane) = lane else {
        return Err(WriteError::Broken);
    };
    let args = privacy.written(mark.callsite, (mark.args_lost, &mark.args))?;
    let payload = mark_item((mark.callsite, mark.id, mark.cause), &args, mark.trace)?;
    let bytes = payload.to_ww_bytes(&mut item[..])?;
    let ids = span_relations(mark.id, mark.trace);
    lane.push_related(epoch.tick(mark.start)?, epoch.tick(mark.end)?, 0, bytes, &ids)?;
    Ok(())
}

/// A mark of `callsite` numbered `id`, caused by `cause` and naming `trace`, as the run saves it.
pub(crate) fn mark_item<'a>(
    (callsite, id, cause): (CallsiteId, MarkId, Option<MarkId>),
    args: &'a WrittenArgs<'_>,
    trace: Option<SpanTrace>,
) -> Result<MarkItem<'a>, WriteError> {
    Ok(MarkItem {
        callsite: core_callsite(callsite)?,
        seq: id.seq,
        cause: cause.map(core_mark).transpose()?,
        args_lost: args.lost(),
        args: args.encoded(),
        trace,
    })
}

/// The values of a lane's relations [`tracks::TRACE_SPAN`] and [`tracks::TRACE_PARENT`] for mark `id` naming `trace`.
pub(crate) fn span_relations(id: MarkId, trace: Option<SpanTrace>) -> [u64; 2] {
    let value = |span: Option<SpanId>| span.map_or(0, |span| u64::from_be_bytes(span.0));
    [
        value(logweaver_marks::trace::span_id(id)),
        value(trace.and_then(|t| t.parent)),
    ]
}

/// Puts the process's span ids on `track`, the state track [`tracks::SPAN_IDS`].
fn push_span_ids(track: &mut EventsWriter) -> Result<(), WriteError> {
    let at = Epoch::marks_now()?;
    track.push(at, at, 0, &logweaver_marks::trace::span_ids().to_ww_bytes_owned()?)?;
    Ok(())
}

/// Puts the limits of `settings` on `track`, the state track [`tracks::LIMITS`].
fn push_limits(track: &mut EventsWriter, settings: Settings) -> Result<(), WriteError> {
    let at = Epoch::marks_now()?;
    let limits = logweaver_core::WriterLimits {
        lanes_max: Count::new(settings.lanes_max),
    };
    track.push(at, at, 0, &limits.to_ww_bytes_owned()?)?;
    Ok(())
}

/// `at`, ns of the marks' clock, as a tick of it.
fn tick(at: Nanos<u64>) -> Result<eventfull_time::Tick, WriteError> {
    i64::try_from(at.get())
        .ok()
        .map(eventfull_time::Tick)
        .ok_or(WriteError::Time { at })
}

/// Who changed the filter, as the run saves it.
fn core_origin(origin: logweaver_marks::FilterOrigin) -> FilterOrigin {
    match origin {
        logweaver_marks::FilterOrigin::Call => FilterOrigin::Call,
        logweaver_marks::FilterOrigin::Remote => FilterOrigin::Remote,
        _ => FilterOrigin::Other,
    }
}

fn core_callsite(id: CallsiteId) -> Result<logweaver_core::CallsiteId, WriteError> {
    logweaver_core::CallsiteId::new(id.get()).ok_or(WriteError::Broken)
}

pub(crate) fn core_mark(id: MarkId) -> Result<logweaver_core::MarkId, WriteError> {
    Ok(logweaver_core::MarkId {
        thread: logweaver_core::ThreadId::new(id.thread.get()).ok_or(WriteError::Broken)?,
        seq: id.seq,
    })
}

/// Appends `segment` of the one-way map from the host clock to UTC to its map track `wall`.
fn push_segment(wall: &mut EventsWriter, segment: &MapSegment) -> Result<(), WriteError> {
    let (start, end, item) = eventfull_core::MapItem::of_segment(segment, true);
    wall.push(start, end, 0, &item.to_ww_bytes_owned()?)?;
    Ok(())
}

/// The number of `clock` in `run`, added if the run lacks it.
fn clock_number(run: &mut RunWriter, clock: &eventfull_time::Clock) -> Result<u32, WriteError> {
    match run.clock_number(clock) {
        Some(n) => Ok(n),
        None => Ok(run.add_clock(clock)?),
    }
}

fn arg_kind(kind: logweaver_marks::ArgKind) -> logweaver_core::ArgKind {
    use logweaver_core::ArgKind as K;
    use logweaver_marks::ArgKind as M;
    match kind {
        M::U64 => K::U64,
        M::I64 => K::I64,
        M::F64 => K::F64,
        M::Bool => K::Bool,
        M::Str => K::Str,
        M::Bytes => K::Bytes,
        M::Any => K::Any,
    }
}

impl<R: Place> Sink for Writer<R> {
    fn callsite(&mut self, id: CallsiteId, callsite: &'static Callsite) {
        if let Some(echo) = &mut self.echo {
            echo.callsite(id, callsite);
        }
        if callsite.level() == Level::Error
            && let Some(errors) = &mut self.errors
        {
            errors.insert(id);
        }
        if let Err(e) = self.write_callsite(id, callsite) {
            self.fail(e, 0);
        }
    }

    fn records(&mut self, thread: ThreadInfo<'_>, mut records: Records<'_>) {
        if thread.dropped.get() != 0 {
            let loss = logweaver_core::ThreadId::new(thread.id.get())
                .ok_or(WriteError::Broken)
                .and_then(|t| {
                    self.push_loss(Loss::Thread {
                        thread: t,
                        dropped: thread.dropped,
                    })
                });
            if let Err(e) = loss {
                self.fail(e, 0);
            }
        }
        if let Some(echo) = &mut self.echo {
            echo.records(records.clone(), &mut self.privacy);
        }
        self.write_records(&thread, &mut records);
        if records.broken() {
            self.fail(WriteError::Broken, 0);
        }
    }

    fn ended(&mut self, thread: ThreadEnded) {
        self.threads.ended(thread);
    }

    fn filter(&mut self, change: &FilterChange) {
        if let Err(e) = self.write_filter(change) {
            self.fail(e, 0);
        }
    }

    fn boost(&mut self, change: &BoostChange) {
        if let Err(e) = self.write_boost(change) {
            self.fail(e, 0);
        }
    }

    fn over_budget(&mut self, loss: OverBudget) {
        let loss = Loss::Target {
            target: loss.target,
            dropped: loss.dropped,
            bytes: loss.bytes,
        };
        if let Err(e) = self.push_loss(loss) {
            self.fail(e, 0);
        }
    }

    fn gauge(&mut self, _at: Nanos<u64>, _name: &'static str, _value: i64) {
        // TODO(CAP-6): a gauge's values as a series track of the run.
    }

    fn drained(&mut self) {
        if let Some(echo) = &mut self.echo {
            echo.repeated(Some(logweaver_marks::now()));
        }
        if let Err(e) = self.peers.write(&mut self.run, self.host) {
            self.fail(e, 0);
        }
        if let Err(e) = self.write_losses() {
            self.fail(e, 0);
        }
        if let Err(e) = self.sample_due() {
            self.fail(e, 0);
        }
        if let Err(e) = self.run.tick() {
            self.fail(e.into(), 0);
        }
        let since = logweaver_marks::now().get().saturating_sub(self.sealed.get());
        if since >= self.settings.seal_every.get().saturating_mul(1_000_000)
            && let Err(e) = self.seal()
        {
            self.fail(e, 0);
        }
        if let Err(e) = self.cut_due() {
            self.fail(e, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use eventfull_store::MemoryBound;
    use logweaver_marks::{Drain, Filter, error, info, set_filter};

    use super::*;

    #[test]
    fn an_error_waits_for_the_disk_at_the_next_seal_and_no_other_line_does() {
        set_filter(Filter::up_to(Level::Info));
        let run =
            logweaver_testkit::run::memory_run(MemoryBound::default(), run_options(logweaver_testkit::run::options()))
                .unwrap();
        let mut writer = Writer::new(run, Settings::default()).unwrap().sync_errors();
        let mut drain = Drain::new();
        info!("sync.info");
        drain.drain(&mut writer);
        assert!(!writer.error_unsynced, "an info waits for nothing");
        for _ in 0..2 {
            error!("sync.error");
            drain.drain(&mut writer);
            assert!(writer.error_unsynced, "the disk does not hold it yet");
            writer.seal().unwrap();
            assert!(!writer.error_unsynced, "the seal waited for the disk");
        }
        assert!(writer.failure().is_none(), "{:?}", writer.failure());
    }
}
