//! The sampler: the process's CPU, memory, disk, GPU and network, a series track each, sampled at the end of a drain.

mod system;

use eventfull_store::{RunWriter, SeriesChain, SeriesWriter};
use eventfull_time::Tick;
use exact_units::{Bytes, Millis, Nanos, Percent, Ratio64};

use crate::{WriteError, tracks};

pub use system::SystemProbe;

/// The flag of a sample whose value is not known: the first rate, or a quantity the probe cannot read here.
pub const UNKNOWN: u32 = 1;

/// What a probe reads of the process and its machine at one moment; `None` where it is not known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// CPU time the process has used since it started, in user and system mode.
    pub cpu: Option<Nanos<u64>>,
    /// The process's resident memory.
    pub resident: Option<Bytes<u64>>,
    /// Bytes the process has read from storage since it started.
    pub disk_read: Option<Bytes<u64>>,
    /// Bytes the process has written to storage since it started.
    pub disk_written: Option<Bytes<u64>>,
    /// How busy the machine's GPU is.
    pub gpu_busy: Option<Percent<u8>>,
    /// Bytes the network interfaces the process sees have received, loopback left out.
    pub net_received: Option<Bytes<u64>>,
    /// Bytes the network interfaces the process sees have sent, loopback left out.
    pub net_sent: Option<Bytes<u64>>,
}

/// Reads the quantities the sampler writes.
pub trait Probe: Send {
    /// What the process and its machine show now.
    fn read(&mut self) -> Reading;
}

/// A probe chosen at run time, as [`crate::Setup::sample`] keeps it.
impl Probe for Box<dyn Probe> {
    fn read(&mut self) -> Reading {
        (**self).read()
    }
}

/// A sampled quantity: its series track and how its sample comes from two readings.
#[derive(Clone, Copy, Debug)]
enum Quantity {
    Cpu,
    Resident,
    DiskRead,
    DiskWritten,
    GpuBusy,
    NetReceived,
    NetSent,
}

/// Every sampled quantity, in the order of their tracks.
const QUANTITIES: [Quantity; 7] = [
    Quantity::Cpu,
    Quantity::Resident,
    Quantity::DiskRead,
    Quantity::DiskWritten,
    Quantity::GpuBusy,
    Quantity::NetReceived,
    Quantity::NetSent,
];

/// Nanoseconds in a second.
const NANOS_PER_SECOND: u64 = 1_000_000_000;

impl Quantity {
    /// The group and the label of its track; the label names the unit.
    fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::Cpu => ("cpu", "cpu_percent"),
            Self::Resident => ("memory", "resident_bytes"),
            Self::DiskRead => ("disk", "disk_read_bytes_per_s"),
            Self::DiskWritten => ("disk", "disk_written_bytes_per_s"),
            Self::GpuBusy => ("gpu", "gpu_busy_percent"),
            Self::NetReceived => ("network", "net_received_bytes_per_s"),
            Self::NetSent => ("network", "net_sent_bytes_per_s"),
        }
    }

    /// Its sample from `now`, and the reading before it `elapsed` earlier for a rate.
    fn value(self, now: &Reading, before: Option<(&Reading, Nanos<u64>)>) -> Option<u64> {
        let rate = |of: fn(&Reading) -> Option<Bytes<u64>>| {
            let (before, elapsed) = before?;
            let grown = of(now)?.get().checked_sub(of(before)?.get())?;
            per_second(grown, elapsed)
        };
        match self {
            Self::Cpu => {
                let (before, elapsed) = before?;
                let used = now.cpu?.get().checked_sub(before.cpu?.get())?;
                u64::try_from(
                    u128::from(used)
                        .checked_mul(100)?
                        .checked_div(u128::from(elapsed.get()))?,
                )
                .ok()
            }
            Self::Resident => now.resident.map(Bytes::get),
            Self::DiskRead => rate(|r| r.disk_read),
            Self::DiskWritten => rate(|r| r.disk_written),
            Self::GpuBusy => now.gpu_busy.map(|p| u64::from(p.get())),
            Self::NetReceived => rate(|r| r.net_received),
            Self::NetSent => rate(|r| r.net_sent),
        }
    }
}

/// `grown` over `elapsed`, a second's worth; `None` over no time.
fn per_second(grown: u64, elapsed: Nanos<u64>) -> Option<u64> {
    let scaled = u128::from(grown).checked_mul(u128::from(NANOS_PER_SECOND))?;
    u64::try_from(scaled.checked_div(u128::from(elapsed.get()))?).ok()
}

/// The series tracks, made at the first sample, and where the next sample goes.
struct Series {
    writers: Vec<SeriesWriter>,
    /// The host tick of the next grid point.
    next: i64,
    /// The reading before and its host tick.
    before: Option<(Reading, i64)>,
}

/// Samples a probe into series tracks of a run, a sample every period.
pub(crate) struct Sampler {
    probe: Box<dyn Probe>,
    /// Ticks of the host clock, ns, between samples.
    period: i64,
    /// [`Self::period`] as the tracks' grid states it.
    grid: Ratio64,
    series: Option<Series>,
}

impl Sampler {
    /// A sampler of `probe` every `every`; refused when `every` is 0 or past `i64::MAX` ns.
    pub(crate) fn new(probe: Box<dyn Probe>, every: Millis<u64>) -> Result<Self, WriteError> {
        let nanos = every.get().checked_mul(1_000_000).filter(|ns| *ns > 0);
        let period = nanos.and_then(|ns| i64::try_from(ns).ok());
        let grid = nanos.and_then(|ns| Ratio64::new(ns, 1));
        let (Some(period), Some(grid)) = (period, grid) else {
            return Err(WriteError::SampleEvery { every });
        };
        Ok(Self {
            probe,
            period,
            grid,
            series: None,
        })
    }

    /// Samples the probe if host tick `now` reached the next grid point; a sample past its point by a period or
    /// more starts a new grid at `now`.
    pub(crate) fn sample(&mut self, run: &mut RunWriter, (host, now): (u32, Tick)) -> Result<(), WriteError> {
        let series = match &mut self.series {
            Some(series) => series,
            None => self.series.insert(Series {
                writers: add_tracks(run, host, now, self.grid)?,
                next: now.0,
                before: None,
            }),
        };
        let Some(late) = now.0.checked_sub(series.next).filter(|late| *late >= 0) else {
            return Ok(());
        };
        if late >= self.period {
            for writer in &mut series.writers {
                writer.gap(now)?;
            }
            series.next = now.0;
        }
        let reading = self.probe.read();
        let before = series.before.as_ref().and_then(|(before, at)| {
            let elapsed = u64::try_from(now.0.checked_sub(*at)?).ok().filter(|e| *e > 0)?;
            Some((before, Nanos::new(elapsed)))
        });
        for (writer, quantity) in series.writers.iter_mut().zip(QUANTITIES) {
            match quantity.value(&reading, before) {
                Some(value) => writer.push_samples(&[value])?,
                None => writer.push_flagged(&[0_u64], UNKNOWN)?,
            }
        }
        series.before = Some((reading, now.0));
        series.next = series.next.saturating_add(self.period);
        Ok(())
    }

    /// Seals the open chunks of the series tracks.
    pub(crate) fn seal(&mut self) -> Result<(), WriteError> {
        for writer in self.series.iter_mut().flat_map(|s| s.writers.iter_mut()) {
            writer.seal()?;
        }
        Ok(())
    }
}

impl std::fmt::Debug for Sampler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sampler")
            .field("period", &self.period)
            .field("next", &self.series.as_ref().map(|s| s.next))
            .finish_non_exhaustive()
    }
}

/// The series tracks of every quantity on clock `host`, their first sample at `first`.
fn add_tracks(run: &mut RunWriter, host: u32, first: Tick, period: Ratio64) -> Result<Vec<SeriesWriter>, WriteError> {
    QUANTITIES
        .iter()
        .map(|quantity| {
            let number = run.next_track_number()?;
            let def = tracks::series((number, host), quantity.names(), period);
            Ok(run.add_series_track(&def, first, None, SeriesChain::Shared)?)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use eventfull_store::{ChainReader, MemoryBound, ReadMode};
    use logweaver_testkit::run::{self, memory_run};

    use super::*;
    use crate::clock;

    /// Ticks of 1 ms on the host clock.
    const MS: i64 = 1_000_000;

    /// A probe that counts its readings as resident bytes.
    struct Counting(u64);

    impl Probe for Counting {
        fn read(&mut self) -> Reading {
            self.0 = self.0.saturating_add(1);
            Reading {
                resident: Some(Bytes::new(self.0)),
                ..Reading::default()
            }
        }
    }

    #[test]
    fn a_sample_waits_for_its_grid_point_and_a_late_one_starts_a_new_grid() {
        let mut run = memory_run(MemoryBound::default(), crate::run_options(run::options())).unwrap();
        let host = run.add_clock(&clock::host_clock().unwrap()).unwrap();
        let mut sampler = Sampler::new(Box::new(Counting(0)), Millis::new(100)).unwrap();
        let start = 5_000 * MS;
        for at in [0, 50, 100, 199, 350, 450] {
            sampler.sample(&mut run, (host, Tick(start + at * MS))).unwrap();
        }
        sampler.seal().unwrap();
        drop(sampler);
        let reader = ChainReader::open_as(run.memory_chain().unwrap().unwrap(), ReadMode::Prefix, run.owner()).unwrap();
        let (id, _) = reader
            .tracks()
            .find(|(_, d)| d.is_some_and(|d| d.label == "resident_bytes"))
            .unwrap();
        let values: Vec<u64> = reader
            .samples::<u64>(id, None)
            .unwrap()
            .runs
            .into_iter()
            .flat_map(|r| r.values)
            .collect();
        assert_eq!(
            values,
            [1, 2, 3, 4],
            "at 0, 100, then 350 on a new grid, 450; 50 and 199 are early"
        );
        let (timeline, _) = reader.series_timeline(id).unwrap();
        let starts: Vec<i64> = timeline.stretches().iter().map(|s| s.grid.grid_tick).collect();
        assert_eq!(starts, [start, start + 350 * MS], "a new grid at the late sample");
        run.close(eventfull_store::CloseAs::Closed).unwrap();
    }

    fn reading(cpu: u64, bytes: u64) -> Reading {
        Reading {
            cpu: Some(Nanos::new(cpu)),
            resident: Some(Bytes::new(bytes)),
            disk_read: Some(Bytes::new(bytes)),
            disk_written: None,
            gpu_busy: Some(Percent::new(40)),
            net_received: Some(Bytes::new(bytes)),
            net_sent: Some(Bytes::new(bytes)),
        }
    }

    #[test]
    fn a_rate_is_per_second_of_the_time_between_readings() {
        let before = reading(0, 1_000);
        let now = reading(50_000_000, 6_000);
        let elapsed = Nanos::new(100_000_000);
        assert_eq!(
            Quantity::Cpu.value(&now, Some((&before, elapsed))),
            Some(50),
            "half a core"
        );
        assert_eq!(
            Quantity::DiskRead.value(&now, Some((&before, elapsed))),
            Some(50_000),
            "5 kB in 0.1 s"
        );
        assert_eq!(
            Quantity::Resident.value(&now, Some((&before, elapsed))),
            Some(6_000),
            "a level, not a rate"
        );
        assert_eq!(
            Quantity::GpuBusy.value(&now, None),
            Some(40),
            "a level needs no reading before"
        );
    }

    #[test]
    fn a_rate_without_a_reading_before_or_a_value_is_unknown() {
        let now = reading(50, 6_000);
        assert_eq!(Quantity::Cpu.value(&now, None), None, "the first sample");
        assert_eq!(
            Quantity::DiskWritten.value(&now, Some((&now, Nanos::new(1)))),
            None,
            "not read here"
        );
    }

    #[test]
    fn a_counter_that_went_back_gives_no_rate() {
        let before = reading(100, 6_000);
        let now = reading(50, 1_000);
        assert_eq!(
            Quantity::NetSent.value(&now, Some((&before, Nanos::new(1)))),
            None,
            "a counter reset"
        );
    }
}
