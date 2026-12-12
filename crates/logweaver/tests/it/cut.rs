//! The writer's cuts of its project into pieces by an injected clock, and its trims of the oldest (CAP-22).

use std::num::NonZeroU32;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use eventfull_core::{Actor, ActorId};
use eventfull_store::{PieceListed, ProjectLayout, ProjectOptions, RunFile, WallClock};
use exact_units::Secs;
use logweaver::files::{Cut, Keep};
use logweaver::{Cutting, Settings, TrimError, Writer};
use logweaver_marks::{Drain, Filter, Level, info, set_filter};

use crate::common::{TestNow, options};

/// A writer into a new project of piece files at `path`, its entries dated by `clock`, its first piece named `label`,
/// cut and trimmed by `cutting`, as `Setup::start` makes it.
fn writer(path: &Path, clock: &TestNow, label: &str, cutting: Cutting) -> Writer {
    let mut project = ProjectOptions::new(
        Actor {
            id: ActorId(0),
            session: 0,
        },
        "test",
    );
    project.layout = ProjectLayout::Pieces;
    project.label = Some(label.to_owned());
    project.wall = WallClock::Source(Arc::new(clock.clone()));
    let mut options = options();
    options.cut = ww_tape::CutPolicy::default();
    let run = RunFile::create(path, project, &logweaver_testkit::run::record(), options).unwrap();
    Writer::new(run, Settings::default()).unwrap().cutting(cutting).unwrap()
}

fn labels(pieces: &[PieceListed]) -> Vec<Option<&str>> {
    pieces.iter().map(|p| p.label.as_deref()).collect()
}

/// A day's noon in the year the tests write in: past the real time a project's first piece is dated by.
fn noon(day: u32) -> String {
    format!("2030-03-{day:02}T12:00:00Z")
}

/// CAP-22: ten days written at one mark a day keep the newest seven, one piece per day named by its day.
#[test]
fn a_simulated_week_and_a_half_keeps_seven_day_pieces() {
    set_filter(Filter::up_to(Level::Info));
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app");
    let clock = TestNow::at(&noon(1));
    let keep = Keep {
        pieces_max: NonZeroU32::new(7),
        ..Keep::default()
    };
    let mut writer = writer(
        &path,
        &clock,
        "2030-03-01",
        Cutting::new(Cut::default(), keep).now(clock.clone()),
    );
    let mut drain = Drain::new();
    for day in 1..=10 {
        clock.set(&noon(day), i64::from(day) * 86_400);
        info!("day {day}", day: u64 = u64::from(day));
        drain.drain(&mut writer);
    }
    assert!(writer.failure().is_none(), "{:?}", writer.failure());
    let pieces = writer.run().project().pieces().unwrap();
    assert_eq!(
        labels(&pieces),
        (4..=10)
            .map(|day| Some(format!("2030-03-{day:02}")))
            .collect::<Vec<_>>()
            .iter()
            .map(Option::as_deref)
            .collect::<Vec<_>>(),
        "the newest seven days, each its own piece"
    );
    let run = writer.finish().unwrap();
    run.close(eventfull_store::CloseAs::Closed).unwrap();
}

/// CAP-22: ten days kept for seven: a piece goes once its last record, the next piece's cut, is older than the keep
/// time on the wall clock and on the host clock both. The cuts are dated by the injected clock, not the system's.
#[test]
fn a_keep_time_of_seven_days_trims_the_pieces_older() {
    set_filter(Filter::up_to(Level::Info));
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app");
    let clock = TestNow::at(&noon(1));
    let keep = Keep {
        age_max: Some(Secs::new(7 * 86_400)),
        ..Keep::default()
    };
    let mut writer = writer(
        &path,
        &clock,
        "2030-03-01",
        Cutting::new(Cut::default(), keep).now(clock.clone()),
    );
    let mut drain = Drain::new();
    for day in 1..=10 {
        clock.set(&noon(day), i64::from(day) * 86_400);
        info!("day {day}", day: u64 = u64::from(day));
        drain.drain(&mut writer);
    }
    assert!(writer.failure().is_none(), "{:?}", writer.failure());
    let pieces = writer.run().project().pieces().unwrap();
    // day 1's piece ended at day 2's noon, 8 days ago; day 2's ended 7 days ago, not older than the keep time
    let want: Vec<String> = (2..=10).map(|day| format!("2030-03-{day:02}")).collect();
    assert_eq!(
        labels(&pieces),
        want.iter().map(|l| Some(l.as_str())).collect::<Vec<_>>()
    );
    let firsts: Vec<_> = pieces.iter().map(|p| p.first_wall).collect();
    assert_eq!(
        firsts.first().copied().flatten(),
        Some(now_ns(&noon(2))),
        "dated by the injected clock: {firsts:?}"
    );
    let run = writer.finish().unwrap();
    run.close(eventfull_store::CloseAs::Closed).unwrap();
}

/// `wall` in nanoseconds since the Unix epoch, as the store dates its entries.
fn now_ns(wall: &str) -> eventfull_time::Tick {
    let ns = wall.parse::<jiff::Timestamp>().unwrap().as_nanosecond();
    eventfull_time::Tick(i64::try_from(ns).unwrap())
}

/// CAP-22: drains within one day cut nothing; the first drain of the next day cuts once.
#[test]
fn drains_within_a_day_cut_nothing_and_the_next_day_cuts_once() {
    let root = tempfile::tempdir().unwrap();
    let clock = TestNow::at("2030-03-01T00:00:01Z");
    let mut writer = writer(
        &root.path().join("app"),
        &clock,
        "2030-03-01",
        Cutting::default().now(clock.clone()),
    );
    let mut drain = Drain::new();
    let count = |w: &Writer| w.run().project().pieces().unwrap().len();
    drain.drain(&mut writer);
    let first = count(&writer);
    for hour in [1, 12, 23] {
        clock.set(&format!("2030-03-01T{hour:02}:59:59Z"), hour * 3600);
        drain.drain(&mut writer);
    }
    assert_eq!(count(&writer), first, "one day, one piece");
    clock.set("2030-03-02T00:00:00Z", 86_400);
    drain.drain(&mut writer);
    drain.drain(&mut writer);
    let pieces = writer.run().project().pieces().unwrap();
    assert_eq!(pieces.len(), first + 1, "one cut at midnight");
    assert_eq!(pieces.last().unwrap().label.as_deref(), Some("2030-03-02"));
}

/// CAP-22: a trim that cannot delete a piece fails no logging: it is counted and its error returned, and the next
/// trim deletes the piece.
#[test]
fn a_failed_trim_is_counted_and_the_next_trim_deletes_the_piece() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app");
    let keep = Keep {
        pieces_max: NonZeroU32::new(1),
        ..Keep::default()
    };
    let clock = TestNow::at(&noon(1));
    let mut writer = writer(
        &path,
        &clock,
        "2030-03-01",
        Cutting::new(Cut::NEVER, keep).now(clock.clone()),
    );
    writer.run().project().cut().unwrap();
    let trimmer = writer.trimmer().unwrap();
    let mut drain = Drain::new();
    let trim = |writer: &mut Writer, drain: &mut Drain| {
        let asked = std::thread::spawn({
            let trimmer = trimmer.clone();
            move || trimmer.trim()
        });
        while !asked.is_finished() {
            drain.drain(writer);
        }
        asked.join().unwrap()
    };

    let set_mode = |mode: u32| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    set_mode(0o555);
    if std::fs::write(path.join("probe"), b"").is_ok() {
        // root writes into a read-only folder: there is no failure to see
        return;
    }
    let failed = trim(&mut writer, &mut drain);
    set_mode(0o755);
    assert!(
        matches!(failed, Err(TrimError::Left { removed: 1, .. })),
        "the piece goes off the project, its file stays: {failed:?}"
    );
    assert_eq!(trimmer.failures().get(), 1);
    assert!(writer.failure().is_none(), "the writer goes on: {:?}", writer.failure());
    info!("after the failed trim");
    drain.drain(&mut writer);
    writer.seal().unwrap();

    assert_eq!(
        writer.run().project().pieces().unwrap().len(),
        2,
        "the file left is listed until it is deleted"
    );
    let trimmed = trim(&mut writer, &mut drain);
    assert_eq!(
        trimmed.unwrap(),
        0,
        "no piece goes off the project now; the file left is deleted"
    );
    assert_eq!(writer.run().project().pieces().unwrap().len(), 1);
    assert_eq!(trimmer.failures().get(), 1);
}
