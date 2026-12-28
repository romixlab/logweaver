//! The writer's async spans: lanes of their own for those that ended, and the state track of those still open.

use std::collections::BTreeSet;

use eventfull_store::{EventsWriter, RunWriter};
use eventfull_time::Tick;
use exact_units::Nanos;
use logweaver_core::{AsyncEnd, AsyncMarkItem, OpenSpanItem};
use logweaver_marks::{Mark, OpenSpan};
use shrink_wrap::prelude::*;

use crate::clock::Epoch;
use crate::privacy::Privacies;
use crate::writer::{Settings, core_mark, mark_item, span_relations};
use crate::{WriteError, tracks};

/// A lane of async spans: none of them overlaps another, unless it is the last one allowed.
struct Lane {
    track: EventsWriter,
    /// When its last span ended.
    end: Tick,
}

/// The async lanes, and the open spans put on the track [`tracks::OPEN_SPANS`].
#[derive(Default)]
pub(crate) struct AsyncSpans {
    lanes: Vec<Lane>,
    /// The keys in force on the track.
    listed: BTreeSet<[u8; 12]>,
    /// The open spans as last read from the marks; kept for its memory.
    open: Vec<OpenSpan>,
}

/// What the writer lends to write into a lane: its run, its buffer for an item and its count of lanes.
pub(crate) struct Into<'a> {
    pub(crate) run: &'a mut RunWriter,
    pub(crate) item: &'a mut [u8],
    pub(crate) lanes: &'a mut u32,
    /// The number of the host clock, which the lanes are on.
    pub(crate) host: u32,
    pub(crate) epoch: Epoch,
    pub(crate) settings: Settings,
    pub(crate) privacy: &'a mut Privacies,
}

impl AsyncSpans {
    /// Writes the ended span `mark`, off the track `open` if it was listed there.
    pub(crate) fn write_ended(
        &mut self,
        into: &mut Into<'_>,
        open: &mut EventsWriter,
        (mark, end): (&Mark<'_>, logweaver_marks::AsyncEnd),
    ) -> Result<(), WriteError> {
        let key = tracks::open_span_key(mark.id);
        if self.listed.remove(&key) {
            open.delete_key(Epoch::marks_now()?, &key)?;
        }
        let args = into.privacy.written(mark.callsite, (mark.args_lost, &mark.args))?;
        let item = AsyncMarkItem {
            thread: core_mark(mark.id)?.thread,
            end: match end {
                logweaver_marks::AsyncEnd::Ended => AsyncEnd::Ended,
                logweaver_marks::AsyncEnd::Dropped => AsyncEnd::Dropped,
            },
            mark: mark_item((mark.callsite, mark.id, mark.cause), &args, mark.trace)?,
        };
        let ids = span_relations(mark.id, mark.trace);
        self.push(into, (mark.start, mark.end), (&item, ids))
    }

    /// Writes `item`, a span over `times` with the relation values `ids`, into the first lane whose last span ended before it started.
    ///
    /// Spans come in the order they end, so one that took minutes starts long before the newest written. On a lane
    /// free since its start it is still the newest, which keeps each lane in order. A lane is added when none is
    /// free; past [`Settings::depth_max`] of them or [`Settings::lanes_max`] in the run, the last takes it and
    /// overlaps.
    fn push(
        &mut self,
        into: &mut Into<'_>,
        (start, end): (Nanos<u64>, Nanos<u64>),
        (item, ids): (&AsyncMarkItem<'_>, [u64; 2]),
    ) -> Result<(), WriteError> {
        let (start, end) = (into.epoch.tick(start)?, into.epoch.tick(end)?);
        let free = self.lanes.iter().position(|lane| lane.end <= start);
        let room = self.lanes.len() < usize::from(into.settings.depth_max) && *into.lanes < into.settings.lanes_max;
        if free.is_none() && room {
            self.add_lane(into)?;
        }
        let lane = match free {
            Some(at) => self.lanes.get_mut(at),
            None => self.lanes.last_mut(),
        };
        let lane = lane.ok_or(WriteError::TooManyLanes)?;
        let bytes = item.to_ww_bytes(&mut *into.item)?;
        lane.track.push_related(start, end, 0, bytes, &ids)?;
        lane.end = lane.end.max(end);
        Ok(())
    }

    fn add_lane(&mut self, into: &mut Into<'_>) -> Result<(), WriteError> {
        let index = u16::try_from(self.lanes.len()).map_err(|_too_many| WriteError::TooManyLanes)?;
        let number = into.run.next_track_number()?;
        let def = tracks::async_lane((number, into.host), index);
        self.lanes.push(Lane {
            track: into.run.add_events_track(&def)?,
            end: Tick(i64::MIN),
        });
        *into.lanes = into.lanes.saturating_add(1);
        Ok(())
    }

    /// Reads the spans open now from the marks; the caller gives them back to [`Self::list`] or
    /// [`Self::write_open`].
    pub(crate) fn read_open(&mut self) -> Vec<OpenSpan> {
        let mut open = std::mem::take(&mut self.open);
        open.clear();
        logweaver_marks::open_spans(&mut open);
        open
    }

    /// Puts each of `open` on the track `track` unless it is there, and deletes those no longer open: their record
    /// was lost, or comes with the next drain.
    pub(crate) fn list(
        &mut self,
        (epoch, item, privacy): (Epoch, &mut [u8], &mut Privacies),
        track: &mut EventsWriter,
        open: Vec<OpenSpan>,
    ) -> Result<(), WriteError> {
        let at = Epoch::marks_now()?;
        let keys: BTreeSet<[u8; 12]> = open.iter().map(|span| tracks::open_span_key(span.id)).collect();
        for gone in self.listed.difference(&keys) {
            track.delete_key(at, gone)?;
        }
        self.listed.retain(|key| keys.contains(key));
        for span in &open {
            let key = tracks::open_span_key(span.id);
            if self.listed.contains(&key) {
                continue;
            }
            let start =
                u64::try_from(epoch.tick(span.start)?.0).map_err(|_negative| WriteError::Time { at: span.start })?;
            let args = privacy.written(span.callsite, (span.args_lost(), &span.args()))?;
            let value = OpenSpanItem {
                start: logweaver_core::Tick(start),
                thread: core_mark(span.id)?.thread,
                mark: mark_item((span.callsite, span.id, span.cause), &args, span.trace)?,
            };
            track.put_key(at, &key, value.to_ww_bytes(&mut *item)?)?;
            self.listed.insert(key);
        }
        self.open = open;
        Ok(())
    }

    /// Writes each of `open` into a lane as [`AsyncEnd::Open`], over until now, and clears the track `track`: the
    /// run is finished.
    pub(crate) fn write_open(
        &mut self,
        into: &mut Into<'_>,
        track: &mut EventsWriter,
        open: &[OpenSpan],
    ) -> Result<(), WriteError> {
        let now = logweaver_marks::now();
        for span in open {
            let args = into.privacy.written(span.callsite, (span.args_lost(), &span.args()))?;
            let item = AsyncMarkItem {
                thread: core_mark(span.id)?.thread,
                end: AsyncEnd::Open,
                mark: mark_item((span.callsite, span.id, span.cause), &args, span.trace)?,
            };
            self.push(into, (span.start, now), (&item, span_relations(span.id, span.trace)))?;
        }
        let at = Epoch::marks_now()?;
        for key in std::mem::take(&mut self.listed) {
            track.delete_key(at, &key)?;
        }
        Ok(())
    }

    /// Seals every open chunk of the lanes.
    pub(crate) fn seal(&mut self) -> Result<(), WriteError> {
        for lane in &mut self.lanes {
            lane.track.seal()?;
        }
        Ok(())
    }
}
