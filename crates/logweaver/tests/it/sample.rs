//! What a trace panel reads of the sampler: a series track per quantity, grouped, on the host clock.

use std::collections::BTreeMap;

use exact_units::{Bytes, Millis, Percent};
use logweaver::sample::{Probe, Reading};
use logweaver::{Settings, WriteError, host_clock_key};
use logweaver_marks::{Drain, Filter, Level, info, set_filter};
use ww_tape::TrackKindOwned;

use crate::common::{dimension, finish, memory_writer};

/// A probe that reads the same each time.
struct Fixed(Reading);

impl Probe for Fixed {
    fn read(&mut self) -> Reading {
        self.0
    }
}

fn known() -> Reading {
    Reading {
        resident: Some(Bytes::new(4096)),
        gpu_busy: Some(Percent::new(25)),
        ..Reading::default()
    }
}

#[test]
fn a_drain_samples_each_quantity_into_its_grouped_series() {
    set_filter(Filter::up_to(Level::Trace));
    info!("before the drain");
    let settings = Settings::default();
    let mut writer = memory_writer(settings).sample(Fixed(known())).unwrap();
    Drain::new().drain(&mut writer);
    assert!(writer.failure().is_none(), "{:?}", writer.failure());
    let read = finish(writer);
    let host = read
        .r
        .described()
        .clocks
        .iter()
        .find(|(_, c)| c.key() == host_clock_key())
        .unwrap();
    let host = *host.0;
    let series: Vec<_> = read
        .tracks()
        .into_iter()
        .filter(|(_, d)| matches!(d.kind, TrackKindOwned::Series(_)))
        .collect();
    let groups: BTreeMap<String, String> = series
        .iter()
        .map(|(_, d)| (d.label.clone(), dimension(d, logweaver::tracks::GROUP).unwrap()))
        .collect();
    let want = [
        ("cpu_percent", "cpu"),
        ("resident_bytes", "memory"),
        ("disk_read_bytes_per_s", "disk"),
        ("disk_written_bytes_per_s", "disk"),
        ("gpu_busy_percent", "gpu"),
        ("net_received_bytes_per_s", "network"),
        ("net_sent_bytes_per_s", "network"),
    ];
    let want: BTreeMap<String, String> = want.iter().map(|(l, g)| ((*l).to_owned(), (*g).to_owned())).collect();
    assert_eq!(groups, want, "a series per quantity, with its group");
    let mut values = BTreeMap::new();
    for (id, def) in &series {
        assert_eq!(def.clock.get(), host, "{}: on the host clock", def.label);
        let period = match &def.kind {
            TrackKindOwned::Series(grid) => Some(grid.period.parts()),
            _ => None,
        };
        assert_eq!(period, Some((100_000_000, 1)), "{}: every 100 ms in ns", def.label);
        let samples = read.r.samples::<u64>(*id, None).unwrap();
        let got: Vec<u64> = samples.runs.iter().flat_map(|r| r.values.iter().copied()).collect();
        values.insert(def.label.clone(), got);
    }
    let value = |label: &str| values.get(label).cloned().unwrap_or_default();
    assert_eq!(value("resident_bytes"), [4096], "a level is known at the first sample");
    assert_eq!(value("gpu_busy_percent"), [25]);
    assert_eq!(
        value("cpu_percent"),
        [0],
        "a rate is unknown at the first sample: flagged, 0 stored"
    );
}

#[test]
fn a_zero_sample_period_is_refused() {
    let settings = Settings {
        sample_every: Millis::new(0),
        ..Settings::default()
    };
    let refused = memory_writer(settings).sample(Fixed(known())).unwrap_err();
    assert!(matches!(refused, WriteError::SampleEvery { .. }), "{refused}");
}

#[test]
fn a_writer_without_a_probe_has_no_series() {
    let mut writer = memory_writer(Settings::default());
    Drain::new().drain(&mut writer);
    let read = finish(writer);
    let series = read
        .tracks()
        .into_iter()
        .filter(|(_, d)| matches!(d.kind, TrackKindOwned::Series(_)));
    assert_eq!(series.count(), 0);
}
