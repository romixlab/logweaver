//! The journal as a source, over saved exports: entries made up for these tests in the form `journalctl` writes them.

use std::cell::{Cell, RefCell};
use std::ops::ControlFlow;

use exact_units::Count;
use logweaver_answer::{About, Gap, Line, Order, Sight, SourceKind, Utc, Window};
use logweaver_core::Level;
use logweaver_query::journal::{Export, ExportError, JournalSource, Pick, SYSTEMD_TARGET};
use logweaver_query::runs::RunSource;
use logweaver_query::source::{Scan, Source};

use crate::find::Writing;

const UNITS: &str = include_str!("../data/journal/units.jsonl");
const VALUES: &str = include_str!("../data/journal/values.jsonl");
const FORGED: &str = include_str!("../data/journal/forged.jsonl");
const DESCRIBED: &str = include_str!("../data/journal/described.jsonl");
const ECHOES: &str = include_str!("../data/journal/echoes.jsonl");
const DAMAGED: &str = include_str!("../data/journal/damaged.jsonl");

/// The variable that names the project a child of the find tests writes.
const PROJECT: &str = "FIND_TEST_PROJECT";

const SECOND: i64 = 1_000_000_000;

/// What a source asked of its export: the units, the targets, the level and the order.
type Asked = (Vec<String>, Vec<String>, Option<Level>, Order);

/// A saved export. Like `journalctl` it gives the entries in the order asked for; it gives those of every unit and
/// level.
#[derive(Default)]
struct Saved {
    entries: String,
    begins: Option<Utc>,
    /// How both calls fail, after the entries.
    fails: Option<fn() -> ExportError>,
    asked: RefCell<Vec<Asked>>,
    /// How often it was asked where it begins.
    asked_begins: Cell<u32>,
}

impl Saved {
    fn new(entries: &str) -> Self {
        Self {
            entries: entries.to_owned(),
            ..Self::default()
        }
    }
}

impl Export for &Saved {
    fn entries(&self, pick: Pick<'_>, each: &mut dyn FnMut(&str) -> ControlFlow<()>) -> Result<(), ExportError> {
        let asked = (pick.units.to_vec(), pick.targets.to_vec(), pick.level, pick.order);
        self.asked.borrow_mut().push(asked);
        let mut entries: Vec<&str> = self.entries.lines().collect();
        if pick.order == Order::Newest {
            entries.reverse();
        }
        for entry in entries {
            if each(entry).is_break() {
                break;
            }
        }
        self.fails.map_or(Ok(()), |fails| Err(fails()))
    }

    fn begins(&self) -> Result<Option<Utc>, ExportError> {
        self.asked_begins.set(self.asked_begins.get().saturating_add(1));
        self.fails.map_or(Ok(self.begins), |fails| Err(fails()))
    }
}

fn whole() -> Window {
    Window {
        from: Utc(0),
        to: Utc(i64::MAX),
    }
}

fn scan(about: &About, sight: Sight) -> Scan<'_> {
    Scan {
        window: whole(),
        about,
        sight,
        order: Order::Oldest,
        read_max: Count::new(1000),
    }
}

fn scanned(saved: &Saved, scan: Scan<'_>) -> (Vec<Line>, Vec<Gap>) {
    let mut lines = Vec::new();
    let gaps = JournalSource::new("north", saved).scan(scan, &mut |line| {
        lines.push(line);
        ControlFlow::Continue(())
    });
    (lines, gaps)
}

/// The lines of all `entries`, as an asker with `sight` sees them.
fn seen(entries: &str, sight: Sight) -> Vec<Line> {
    scanned(&Saved::new(entries), scan(&About::default(), sight)).0
}

/// The line of the entry in `entries` taken at `second`.
fn at(entries: &str, second: i64, sight: Sight) -> Line {
    let mut lines = seen(entries, sight).into_iter();
    lines
        .find(|line| line.at.0.checked_div(SECOND) == Some(second))
        .unwrap()
}

#[test]
fn what_systemd_says_about_a_unit_is_plain_and_names_that_unit() {
    let started = at(UNITS, 100, Sight::Plain);
    assert_eq!(started.place.host, "north");
    assert_eq!(started.place.unit, "backupd");
    assert_eq!(started.place.source, SourceKind::Journal);
    assert_eq!(started.target, SYSTEMD_TARGET);
    assert_eq!(started.message, "start of backupd: done");
    assert_eq!(started.field("job_type"), Some("start"));
    assert_eq!(started.field("job_result"), Some("done"));
    let exited = at(UNITS, 103, Sight::Plain);
    assert_eq!(exited.field("exit_code"), Some("exited"));
    assert_eq!(exited.field("exit_status"), Some("78"));
    assert_eq!(exited.message, "<text, 67 bytes>", "no field tells it");
    let failed = at(UNITS, 104, Sight::Plain);
    assert_eq!(failed.level, Level::Warn);
    assert_eq!(failed.message, "backupd failed: exit-code");
    assert_eq!(failed.field("unit_result"), Some("exit-code"));
}

#[test]
fn a_units_description_is_told_to_who_may_see_it() {
    let messages = |sight| -> Vec<String> { seen(DESCRIBED, sight).into_iter().map(|line| line.message).collect() };
    assert_eq!(
        messages(Sight::Plain),
        [
            "start of session-4.scope: done",
            "start of run-7 begins",
            "start of run-8: done",
            "run-7 ended: success",
            "<text, 26 bytes>",
            "run-7 failed: exit-code",
        ]
    );
    let plain = format!("{:?}", seen(DESCRIBED, Sight::Plain));
    assert!(!plain.contains("secret"), "{plain}");
    let private = messages(Sight::Private);
    assert_eq!(private.first().unwrap(), "Started Session 4 of User secret-reader.");
    let ended = at(DESCRIBED, 403, Sight::Plain);
    assert_eq!(ended.field("unit_result"), Some("success"));
}

#[test]
fn a_timer_keeps_its_ending_and_a_users_unit_counts_as_one() {
    assert_eq!(at(UNITS, 105, Sight::Plain).place.unit, "prune.timer");
    let stopped = at(UNITS, 106, Sight::Plain);
    assert_eq!(
        (stopped.place.unit.as_str(), stopped.target.as_str()),
        ("mailer", "systemd")
    );
    assert_eq!(stopped.message, "stop of mailer: done");
    assert_eq!(at(UNITS, 107, Sight::Plain).place.unit, "mailer");
}

#[test]
fn a_programs_message_is_its_shape_to_a_plain_asker() {
    let plain = at(UNITS, 102, Sight::Plain);
    assert_eq!(plain.message, "<text, 25 bytes>");
    assert_eq!(plain.kind, "<text, 25 bytes>");
    assert_eq!(
        (plain.level, plain.target.as_str(), plain.field("priority")),
        (Level::Error, "backupd", Some("3"))
    );
    assert_eq!(at(UNITS, 102, Sight::Private).message, "cannot reach secret-shelf");
}

#[test]
fn repeats_are_of_one_kind_at_every_sight() {
    let entry = |n: &str| {
        format!("{{\"__REALTIME_TIMESTAMP\":\"1\",\"_COMM\":\"mailer\",\"MESSAGE\":\"letter {n} took {n}.5 ms\"}}")
    };
    for sight in [Sight::Plain, Sight::Private] {
        let lines = seen(&format!("{}\n{}", entry("7"), entry("1234")), sight);
        let [few, many] = lines.as_slice() else {
            assert_eq!(lines.len(), 2);
            return;
        };
        assert_eq!(few.kind(), many.kind());
        assert_ne!(few.message, many.message);
    }
    let shown = seen(&entry("7"), Sight::Private);
    assert_eq!(shown.first().unwrap().kind, "letter # took # ms");
}

#[test]
fn the_kernel_is_a_unit_and_a_process_outside_any_has_its_programs_name() {
    let kernel = at(UNITS, 108, Sight::Plain);
    assert_eq!(
        (kernel.place.unit.as_str(), kernel.target.as_str()),
        ("kernel", "kernel")
    );
    assert_eq!(at(VALUES, 206, Sight::Plain).place.unit, "script");
}

#[test]
fn every_form_of_a_message_is_read() {
    let message = |second| at(VALUES, second, Sight::Private).message;
    assert_eq!(message(200), "n\u{fffd}", "bytes that are no text");
    assert_eq!(message(201), "one\ntwo", "several values");
    assert_eq!(message(202), "<text, too large>");
    assert_eq!(message(203), "", "none");
    assert_eq!(at(VALUES, 204, Sight::Plain).level, Level::Info, "without a priority");
    assert_eq!(at(VALUES, 205, Sight::Plain).field("priority"), None, "9 is none");
}

#[test]
fn no_program_passes_for_systemd() {
    let lines = seen(FORGED, Sight::Plain);
    assert_eq!(lines.len(), FORGED.lines().count());
    for line in lines {
        assert!(!format!("{line:?}").contains("secret"), "{line:?}");
        assert_ne!(line.target, SYSTEMD_TARGET);
        assert_eq!(line.field("unit_result"), None);
        assert_eq!(line.field("signal"), None);
    }
    assert_eq!(
        at(FORGED, 300, Sight::Plain).place.unit,
        "backupd",
        "its own unit, not the one it names"
    );
    assert_eq!(at(FORGED, 302, Sight::Private).place.unit, "mailer");
}

#[test]
fn a_name_a_program_gives_its_command_is_private() {
    let names = |second, sight| {
        let line = at(FORGED, second, sight);
        (line.place.unit, line.target)
    };
    let pair = |unit: &str, target: &str| (unit.to_owned(), target.to_owned());
    assert_eq!(names(306, Sight::Plain), pair("backupd", "backupd"));
    assert_eq!(names(306, Sight::Private), pair("backupd", "secret-comm"));
    assert_eq!(names(307, Sight::Plain), pair("script", "script"));
    assert_eq!(names(308, Sight::Plain), pair("", ""));
    assert_eq!(names(308, Sight::Private), pair("", "secret-comm"));
}

#[test]
fn a_damaged_entry_is_none() {
    let read = seen(DAMAGED, Sight::Private);
    assert_eq!(read.len(), 1);
    assert_eq!(read.first().unwrap().message, "whole");
}

#[test]
fn damaged_entries_are_counted_and_never_quoted() {
    let (lines, gaps) = scanned(&Saved::new(DAMAGED), scan(&About::default(), Sight::Plain));
    assert_eq!(lines.len(), 1);
    assert_eq!(
        gaps,
        [Gap::Unreadable {
            what: "the system journal".to_owned(),
            why: "6 of its entries are damaged".to_owned(),
        }]
    );
}

#[test]
fn a_scan_gives_the_unit_asked_for_in_the_order_asked_for() {
    let about = About {
        units: vec!["backupd.service".to_owned()],
        ..About::default()
    };
    let saved = Saved::new(UNITS);
    let newest = Scan {
        order: Order::Newest,
        ..scan(&about, Sight::Plain)
    };
    let (lines, gaps) = scanned(&saved, newest);
    let seconds: Vec<i64> = lines.iter().map(|line| line.at.0 / SECOND).collect();
    assert_eq!(seconds, [104, 103, 102, 101, 100]);
    assert_eq!(gaps, []);
    assert_eq!(
        *saved.asked.borrow(),
        [(vec!["backupd".to_owned()], vec![], None, Order::Newest)]
    );
}

#[test]
fn a_scan_keeps_to_its_window_and_level() {
    let about = About {
        level: Some(Level::Warn),
        ..About::default()
    };
    let part = Scan {
        window: Window {
            from: Utc(102 * SECOND),
            to: Utc(107 * SECOND),
        },
        ..scan(&about, Sight::Plain)
    };
    let saved = Saved::new(UNITS);
    let (lines, _) = scanned(&saved, part);
    let seconds: Vec<i64> = lines.iter().map(|line| line.at.0 / SECOND).collect();
    assert_eq!(seconds, [102, 104]);
    assert_eq!(
        *saved.asked.borrow(),
        [(vec![], vec![], Some(Level::Warn), Order::Oldest)]
    );
}

#[test]
fn a_text_asked_for_finds_no_hidden_message() {
    let asks = |text: &str, sight| {
        let about = About {
            text: Some(text.to_owned()),
            ..About::default()
        };
        scanned(&Saved::new(UNITS), scan(&about, sight)).0.len()
    };
    assert_eq!(asks("secret-shelf", Sight::Private), 1);
    assert_eq!(asks("secret-shelf", Sight::Plain), 0, "a match would tell what it says");
    assert_eq!(asks("<text", Sight::Plain), 0, "a shape is no text");
    assert_eq!(asks("Nightly", Sight::Private), 1);
    assert_eq!(asks("Nightly", Sight::Plain), 0, "a unit's description is hidden too");
    assert_eq!(asks("start of backupd", Sight::Plain), 1);
}

#[test]
fn a_scan_ends_at_its_limit_and_says_so() {
    let about = About::default();
    let few = |max| Scan {
        read_max: Count::new(max),
        ..scan(&about, Sight::Plain)
    };
    let entries = u64::try_from(UNITS.lines().count()).unwrap();
    let (lines, gaps) = scanned(&Saved::new(UNITS), few(2));
    assert_eq!(lines.len(), 2);
    assert_eq!(
        gaps,
        [Gap::Cut {
            what: "records of the journal read".to_owned(),
            given: Count::new(2),
            of: None,
        }]
    );
    let (_, gaps) = scanned(&Saved::new(UNITS), few(entries));
    assert_eq!(gaps, [], "nothing was left");
}

#[test]
fn a_missing_right_is_named_beside_what_was_read() {
    let saved = Saved {
        fails: Some(|| ExportError::NoRight),
        ..Saved::new(UNITS)
    };
    let (lines, gaps) = scanned(&saved, scan(&About::default(), Sight::Plain));
    assert_eq!(lines.len(), UNITS.lines().count());
    assert_eq!(
        gaps,
        [Gap::NoRight {
            what: "the system journal".to_owned(),
            right: "the group systemd-journal".to_owned(),
        }]
    );
    assert_eq!(JournalSource::new("north", &saved).begins(), []);
}

#[test]
fn what_journalctl_said_is_shown_to_who_may_see_it() {
    let saved = Saved {
        fails: Some(|| ExportError::Failed("a secret path".to_owned())),
        ..Saved::default()
    };
    let (_, gaps) = scanned(&saved, scan(&About::default(), Sight::Plain));
    assert!(!format!("{gaps:?}").contains("secret"), "{gaps:?}");
    assert!(matches!(gaps.as_slice(), [Gap::Unreadable { .. }]));
    let (_, gaps) = scanned(&saved, scan(&About::default(), Sight::Private));
    assert!(format!("{gaps:?}").contains("a secret path"));
}

#[test]
fn a_journal_that_begins_within_the_window_is_a_gap() {
    let saved = Saved {
        begins: Some(Utc(100 * SECOND)),
        ..Saved::new(UNITS)
    };
    let about = About::default();
    let (_, gaps) = scanned(&saved, scan(&about, Sight::Plain));
    assert!(
        matches!(gaps.as_slice(), [Gap::BeginsLater { place, at: Utc(at) }] if *at == 100 * SECOND
            && place.unit.is_empty() && place.source == SourceKind::Journal),
        "{gaps:?}"
    );
    let from_there = Scan {
        window: Window {
            from: Utc(100 * SECOND),
            to: Utc(i64::MAX),
        },
        ..scan(&about, Sight::Plain)
    };
    assert_eq!(scanned(&saved, from_there).1, []);
}

#[test]
fn a_source_asks_once_where_the_journal_begins() {
    let saved = Saved {
        begins: Some(Utc(100 * SECOND)),
        ..Saved::new(UNITS)
    };
    let source = JournalSource::new("north", &saved);
    let about = About::default();
    for _ in 0..2 {
        let gaps = source.scan(scan(&about, Sight::Plain), &mut |_| ControlFlow::Continue(()));
        assert_eq!(gaps.len(), 1, "{gaps:?}");
    }
    assert_eq!(source.begins().first().unwrap().at, Utc(100 * SECOND));
    assert_eq!(saved.asked_begins.get(), 1);
}

#[test]
fn the_targets_asked_for_reach_the_export() {
    let about = About {
        targets: vec![SYSTEMD_TARGET.to_owned()],
        ..About::default()
    };
    let saved = Saved::new(UNITS);
    let (lines, _) = scanned(&saved, scan(&about, Sight::Plain));
    assert!(lines.iter().all(|line| line.target == SYSTEMD_TARGET));
    assert_eq!(lines.len(), 5);
    assert_eq!(
        *saved.asked.borrow(),
        [(vec![], vec![SYSTEMD_TARGET.to_owned()], None, Order::Oldest)]
    );
}

#[test]
fn an_echo_of_a_run_is_left_out_and_nothing_else() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("backupd");
    std::fs::create_dir_all(&folder).unwrap();
    // A run that goes on holds every record since it started
    let writing = Writing::start("find::find_child", PROJECT, &folder.join("log"));
    writing.wait_written(1);
    let about = About::default();
    let saved = Saved::new(ECHOES);
    let mut messages = Vec::new();
    JournalSource::new("north", &saved)
        .with_runs(&RunSource::new("north", vec![root.path().to_owned()]))
        .scan(scan(&about, Sight::Private), &mut |line| {
            messages.push(line.message);
            ControlFlow::Continue(())
        });
    writing.finish();
    assert_eq!(
        messages,
        [
            "INFO backupd::copy: at another priority",
            "copied without a level",
            "INFO backupd::copy: not from its stdout",
            "INFO mailer::send: sent 3 letters",
        ]
    );
}

#[test]
fn an_echo_without_its_run_stays() {
    let root = tempfile::tempdir().unwrap();
    let about = About::default();
    let saved = Saved::new(UNITS);
    let mut echoes = 0;
    JournalSource::new("north", &saved)
        .with_runs(&RunSource::new("north", vec![root.path().to_owned()]))
        .scan(scan(&about, Sight::Private), &mut |line| {
            echoes += usize::from(line.message == "INFO backupd::copy: copied 12 files");
            ControlFlow::Continue(())
        });
    assert_eq!(echoes, 1, "no run holds its record");
}

#[test]
fn an_entry_belongs_to_no_trace() {
    let about = About {
        trace: Some(logweaver_core::TraceId([3; 16])),
        ..About::default()
    };
    let saved = Saved::new(UNITS);
    assert_eq!(scanned(&saved, scan(&about, Sight::Private)).0, []);
    assert_eq!(*saved.asked.borrow(), [], "the journal is not even read");
}

#[test]
fn a_journal_has_no_runs() {
    let saved = Saved::new(UNITS);
    let (runs, gaps) = JournalSource::new("north", &saved).runs(whole(), &About::default(), Sight::Plain);
    assert_eq!(runs, []);
    assert_eq!(gaps, []);
}
