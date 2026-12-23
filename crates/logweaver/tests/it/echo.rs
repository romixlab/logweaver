//! The echo: records at or above a level as text lines in an output, and the lines a slow output lost, in the run.

use exact_units::{Bytes, Count, Millis};
use logweaver::{Echo, Settings, Setup, Writer};
use logweaver_core::LossOwned;
use logweaver_marks::{Drain, Filter, Level, debug, end_span, error, event, info, set_filter, span, trace, warn};
use logweaver_testkit::out::Out;

use crate::common::{Read, finish, memory_writer};

/// A writer into a run in memory that echoes into `echo`.
fn echoing(echo: Echo) -> Writer {
    memory_writer(Settings::default()).echo(echo).unwrap()
}

/// The echo's losses in the run, in their order.
fn echo_losses(read: &Read) -> Vec<LossOwned> {
    read.losses()
        .into_iter()
        .filter(|loss| matches!(loss, LossOwned::Echo { .. }))
        .collect()
}

#[test]
fn records_at_or_above_the_level_are_lines_of_text() {
    set_filter(Filter::up_to(Level::Trace));
    let (out, gate) = Out::open();
    let mut writer = echoing(Echo::to(Level::Info, out).show_unmarked(true));
    let unit = 7_u64;
    info!("unit {unit} overdue", doing = "pass 2", since_ms: u64 = 1200);
    debug!("below the level");
    warn!("fallback", why = "a=b", raw: bytes = &[1_u8, 0xab][..], ratio = 0.25);
    error!("failed", text = "two\nlines", empty = "", ok = false, delta: i64 = -3);
    event!("cache.hit", key = "lane 3");
    drop(span!("step"));
    Drain::new().drain(&mut writer);
    let read = finish(writer);

    let want = "INFO it::echo: unit 7 overdue doing=\"pass 2\" since_ms=1200\n\
                WARN it::echo: fallback why=\"a=b\" raw=0x01ab ratio=0.25\n\
                ERROR it::echo: failed text=\"two\\nlines\" empty=\"\" ok=false delta=-3\n\
                INFO it::echo: cache.hit key=\"lane 3\"\n";
    assert_eq!(
        gate.text(),
        want,
        "a line each, in their order; no span, nothing below info"
    );
    assert_eq!(echo_losses(&read), [], "nothing lost");
}

#[test]
fn a_long_cause_is_whole_in_the_run_and_the_echo() {
    set_filter(Filter::up_to(Level::Trace));
    let (out, gate) = Out::open();
    let mut writer = echoing(Echo::to(Level::Info, out));
    let cause = "é".repeat(2000);
    let failed = std::io::Error::other(cause.clone());
    error!("no answer", cause: str plain = logweaver_marks::Causes(&failed), turn: u64 = 7);
    Drain::new().drain(&mut writer);
    let read = finish(writer);

    assert_eq!(
        gate.text(),
        format!("ERROR it::echo: no answer cause={cause} turn=7\n"),
        "4000 bytes, and the field after them"
    );
    let whole = read
        .lanes()
        .iter()
        .flat_map(|lane| &lane.items)
        .any(|(_, _, mark)| mark.args.windows(cause.len()).any(|held| held == cause.as_bytes()));
    assert!(whole, "whole in the run");
}

#[test]
fn spans_and_syslog_priorities_are_written_when_asked() {
    set_filter(Filter::up_to(Level::Trace));
    let (out, gate) = Out::open();
    let mut writer = echoing(Echo::to(Level::Debug, out).spans(true).priority(true));
    let decode = span!(Level::Debug, "decode", frames: u64 = _);
    end_span!(decode, frames: u64 = 48);
    info!("started");
    trace!("below the level");
    Drain::new().drain(&mut writer);
    let _read = finish(writer);

    let text = gate.text();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    let decode = lines.first().unwrap();
    assert!(
        decode.starts_with("<7>DEBUG it::echo: decode frames=48 elapsed=") && decode.ends_with("ms"),
        "{decode}"
    );
    assert_eq!(lines.get(1), Some(&"<6>INFO it::echo: started"));
}

#[test]
fn a_slow_output_loses_lines_counted_in_the_run_and_the_drain_goes_on() {
    set_filter(Filter::up_to(Level::Trace));
    let line = "INFO it::echo: line 100\n".len();
    let (out, gate) = Out::held();
    let queue_max = Bytes::new(u32::try_from(line * 3).unwrap());
    let mut writer = echoing(Echo::to(Level::Info, out).queue_max(queue_max));
    for n in 100_u64..120 {
        info!("line {n}");
    }
    Drain::new().drain(&mut writer);
    assert_eq!(writer.echo_lost(), Count::new(17), "three lines fit the queue");

    gate.wait_begun(1);
    for n in 120_u64..140 {
        info!("line {n}");
    }
    Drain::new().drain(&mut writer);
    assert_eq!(
        writer.echo_lost(),
        Count::new(34),
        "the output holds the first three; the drain queued three more and went on"
    );
    gate.open();
    let read = finish(writer);

    let want: String = [100, 101, 102, 120, 121, 122]
        .iter()
        .map(|n| format!("INFO it::echo: line {n}\n"))
        .collect::<Vec<_>>()
        .concat();
    assert_eq!(gate.text(), want, "the lines that fit, in their order");
    assert_eq!(
        echo_losses(&read),
        [
            LossOwned::Echo { lines: Count::new(17) },
            LossOwned::Echo { lines: Count::new(34) }
        ],
        "the count at each drain that lost lines"
    );
}

#[test]
fn lines_still_queued_when_the_end_stops_waiting_are_counted_lost() {
    set_filter(Filter::up_to(Level::Trace));
    let (out, gate) = Out::held();
    let mut writer = echoing(Echo::to(Level::Info, out).end_wait(Millis::new(0)));
    info!("taken by the output");
    Drain::new().drain(&mut writer);
    gate.wait_begun(1);
    info!("queued behind it");
    info!("queued too");
    Drain::new().drain(&mut writer);
    let read = finish(writer);

    assert_eq!(
        echo_losses(&read),
        [LossOwned::Echo { lines: Count::new(2) }],
        "the two lines queued; the one being written is not counted"
    );
    let taken = "INFO it::echo: taken by the output\n";
    gate.open();
    gate.wait_lines(Count::new(1));
    assert_eq!(gate.text(), taken, "the output got only the line it held");
}

#[test]
fn lines_the_output_refuses_are_counted_lost() {
    set_filter(Filter::up_to(Level::Trace));
    let (out, gate) = Out::refusing();
    let mut writer = echoing(Echo::to(Level::Info, out));
    info!("one");
    info!("two");
    info!("three");
    Drain::new().drain(&mut writer);
    let read = finish(writer);

    assert_eq!(gate.text(), "", "nothing written");
    assert_eq!(
        echo_losses(&read).last(),
        Some(&LossOwned::Echo { lines: Count::new(3) }),
        "the three refused, counted by the end"
    );
}

#[test]
fn a_setup_echoes_into_its_output() {
    let root = tempfile::tempdir().unwrap();
    let (out, gate) = Out::open();
    let producer = logweaver::Producer::new("app", "app_package", "1.0.0");
    let logging = Setup::new(root.path().join("app"), producer)
        .filter(Filter::up_to(Level::Debug))
        .echo(Echo::to(Level::Warn, out))
        .start()
        .unwrap();
    info!("not echoed");
    warn!("disk {free_pct} full", free_pct: u64 = 97);
    logging.finish().unwrap();

    assert_eq!(gate.text(), "WARN it::echo: disk 97 full\n");
}
