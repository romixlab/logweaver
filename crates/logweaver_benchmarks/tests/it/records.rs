//! The records of a measurement: each one handed on or dropped on a full buffer, also when the drain is late.

use std::num::NonZeroU32;
use std::thread;

use exact_units::{Bytes, Count, Millis, Nanos};
use logweaver_benchmarks::latency::{Latency, Picos};
use logweaver_benchmarks::report::{Spans, records_lost};
use logweaver_benchmarks::tally::{Drains, Full, Tally};
use logweaver_benchmarks::workload::{Settings, fill, on};
use logweaver_marks::{ArgKind, Callsite, Drain, Field, counts, instant, span};

static FRAME: Callsite = Callsite::span("test.frame").with_fields(&[Field::new("n", ArgKind::U64)]);
static PIXEL: Callsite = Callsite::instant("test.pixel").with_fields(&[Field::new("name", ArgKind::Str)]);

/// Records one [`frame`] makes: its span and ten instants.
const RECORDS_A_FRAME: NonZeroU32 = NonZeroU32::new(11).expect("a span and ten instants");

/// A frame as the benches mark one: a span with a number and ten instants with text.
fn frame() {
    let mut frame = span(&FRAME);
    frame.u64(0, 7);
    for _ in 0..10 {
        instant(&PIXEL).str(0, "lit");
    }
}

/// A short measurement with buffers of 64 KiB, which hold about 150 frames.
fn settings() -> Settings {
    Settings {
        batches: NonZeroU32::new(20).unwrap(),
        calls_on: NonZeroU32::new(100).unwrap(),
        drain_every: Millis::new(1),
        thread_buffer: Bytes::new(64 << 10),
        ..Settings::default()
    }
}

const LATENCY: Latency = Latency {
    p50: Picos::new(1_000),
    p99: Picos::new(1_000),
    p999: Picos::new(1_000),
};

/// A drain away longer than a buffer holds: the thread fills its buffer and goes on marking before any drain.
#[test]
fn a_late_drain_drops_on_a_full_buffer_and_counts_every_drop() {
    let settings = settings();
    let buffer = fill(&settings, RECORDS_A_FRAME, frame).unwrap().unwrap();
    let frames = 1_000_u64;
    let dropped_before = counts().dropped;
    thread::spawn(move || (0..frames).for_each(|_| frame())).join().unwrap();
    let mut tally = Tally::default();
    Drain::new().drain(&mut tally);
    let dropped = counts().dropped.get() - dropped_before.get();
    assert!(dropped > 0, "1000 frames do not fit a buffer of 64 KiB");
    let full = tally.drains.full.unwrap();
    assert_eq!(full.dropped.get(), dropped, "the thread told the drain each drop");
    assert!(
        full.held_min.get() >= buffer.full_min.get(),
        "the buffer held {} records, a full one {} at least",
        full.held_min.get(),
        buffer.full_min.get()
    );
    let measured = Spans {
        latency: LATENCY,
        made: Count::new(frames * u64::from(RECORDS_A_FRAME.get())),
        handed: Count::new(tally.records),
        dropped: Count::new(dropped),
        drains: tally.drains,
        buffer: Some(buffer),
    };
    let line = records_lost("frame", &measured);
    assert!(
        line.kept,
        "drops on a full buffer, each counted, keep the verdict: {}",
        line.measured
    );
    assert!(
        line.measured.contains("dropped on full buffers"),
        "the line says why records were dropped: {}",
        line.measured
    );
}

/// A drop that a full buffer does not explain, or a record neither handed on nor counted, misses.
#[test]
fn a_drop_on_a_buffer_not_full_or_a_record_not_counted_misses() {
    let settings = settings();
    let buffer = fill(&settings, RECORDS_A_FRAME, frame).unwrap().unwrap();
    let counted = Spans {
        latency: LATENCY,
        made: Count::new(1_100),
        handed: Count::new(1_000),
        dropped: Count::new(100),
        drains: Drains {
            drains: 3,
            away_max: Nanos::new(1_000_000),
            full: Some(Full {
                dropped: Count::new(100),
                held_min: buffer.full_min,
            }),
        },
        buffer: Some(buffer),
    };
    assert!(records_lost("frame", &counted).kept, "a full buffer explains the drops");

    let not_full = Spans {
        drains: Drains {
            full: counted.drains.full.map(|full| Full {
                held_min: Count::new(buffer.full_min.get() / 2),
                ..full
            }),
            ..counted.drains
        },
        ..counted
    };
    let line = records_lost("frame", &not_full);
    assert!(!line.kept, "a half-full buffer drops nothing: {}", line.measured);

    let not_counted = Spans {
        handed: Count::new(999),
        ..counted
    };
    assert!(!records_lost("frame", &not_counted).kept, "a record went missing");

    let no_fill = Spans {
        buffer: None,
        ..counted
    };
    assert!(!records_lost("frame", &no_fill).kept, "no full buffer to compare with");
}

/// A frame makes 11 records: the measurement counts records made, not calls, and each is handed on or dropped.
#[test]
fn a_measured_frame_counts_each_of_its_records() {
    let settings = settings();
    let measured = on(&settings, NonZeroU32::MIN, RECORDS_A_FRAME, frame).unwrap().unwrap();
    assert_eq!(
        measured.made.get(),
        21 * 100 * 11,
        "21 batches of 100 frames of 11 records, the untimed one included"
    );
    assert_eq!(
        measured.handed.get() + measured.dropped.get(),
        measured.made.get(),
        "each record is handed on or counted as dropped"
    );
    let line = records_lost("frame", &measured);
    assert!(line.kept, "{}", line.measured);
}
