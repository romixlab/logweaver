//! Repeats of an echoed line, written a few times and then counted.

use exact_units::{Bytes, Count, Secs};
use logweaver::{Echo, Repeats, Settings, Writer};
use logweaver_core::LossOwned;
use logweaver_marks::{Drain, Filter, Level, error, info, set_filter, warn};
use logweaver_testkit::out::Out;

use crate::common::{finish, memory_writer};

/// The first line of a callsite, then a count at the writer's end: a period no test outlasts.
const ONE_THEN_END: Repeats = Repeats {
    first: Count::new(1),
    every: Secs::new(u32::MAX),
};

/// A writer into a run in memory that echoes into `echo`, every level selected.
fn echoing(echo: Echo) -> Writer {
    set_filter(Filter::up_to(Level::Trace));
    memory_writer(Settings::default()).echo(echo).unwrap()
}

#[test]
fn repeats_are_counted_at_the_end_and_the_run_keeps_every_record() {
    let (out, gate) = Out::open();
    let mut writer = echoing(Echo::to(Level::Info, out).repeats(ONE_THEN_END).priority(true));
    let mut drain = Drain::new();
    for free_pct in 1..=3_u64 {
        warn!("disk {free_pct} full", volume = "north");
        drain.drain(&mut writer);
    }
    info!("started");
    drain.drain(&mut writer);
    let read = finish(writer);

    assert_eq!(
        gate.text(),
        "<4>WARN it::repeats: disk 1 full volume=<text, 5 bytes>\n\
         <6>INFO it::repeats: started\n\
         <4>WARN it::repeats: disk {free_pct} full repeated=2\n",
        "the count names no value of the lines it counts, and a line alone has none"
    );
    let kept: usize = read.lanes().iter().map(|lane| lane.items.len()).sum();
    assert_eq!(kept, 4, "every record in the run");
    assert_eq!(read.losses(), [], "a line counted is not lost");
}

#[test]
fn an_error_is_thinned_like_any_other() {
    let (out, gate) = Out::open();
    let mut writer = echoing(Echo::to(Level::Info, out).repeats(ONE_THEN_END));
    for _ in 0..4 {
        error!("no answer");
    }
    Drain::new().drain(&mut writer);
    finish(writer);

    assert_eq!(
        gate.text(),
        "ERROR it::repeats: no answer\nERROR it::repeats: no answer repeated=3\n"
    );
}

#[test]
fn a_count_due_is_written_at_a_drain_before_the_end() {
    let (out, gate) = Out::open();
    let at_once = Repeats {
        first: Count::new(0),
        every: Secs::new(0),
    };
    let mut writer = echoing(Echo::to(Level::Info, out).repeats(at_once));
    for _ in 0..3 {
        info!("polled");
    }
    Drain::new().drain(&mut writer);
    gate.wait_lines(Count::new(1));
    let counted = "INFO it::repeats: polled repeated=3\n";
    assert_eq!(gate.text(), counted, "written by the drain");
    finish(writer);
    assert_eq!(gate.text(), counted, "and not again at the end");
}

#[test]
fn records_the_echo_does_not_select_are_not_counted() {
    let (out, gate) = Out::open();
    let mut writer = echoing(Echo::to(Level::Warn, out).repeats(ONE_THEN_END));
    for _ in 0..3 {
        info!("below the level");
    }
    Drain::new().drain(&mut writer);
    finish(writer);
    assert_eq!(gate.text(), "");
}

#[test]
fn a_count_line_past_the_queue_is_counted_lost() {
    let line = "INFO it::repeats: polled\n";
    let (out, gate) = Out::open();
    let queue_max = Bytes::new(u32::try_from(line.len()).unwrap());
    let mut writer = echoing(Echo::to(Level::Info, out).repeats(ONE_THEN_END).queue_max(queue_max));
    for _ in 0..3 {
        info!("polled");
    }
    Drain::new().drain(&mut writer);
    let read = finish(writer);

    assert_eq!(gate.text(), line, "the count's line is longer than the queue");
    assert_eq!(read.losses(), [LossOwned::Echo { lines: Count::new(1) }]);
}
