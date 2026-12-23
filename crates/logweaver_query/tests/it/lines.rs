//! Lines of runs in time order over programs: filters, folding, hidden values, limits.

use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use exact_units::{Count, units};
use logweaver::places::Env;
use logweaver_answer::{About, FieldIs, Gap, Line, Order, Shown, Sight, Utc, Window};
use logweaver_core::Level;
use logweaver_marks::{ArgKind, Callsite, Field, Privacy, instant, span};
use logweaver_query::fold::fold;
use logweaver_query::runs::RunSource;
use logweaver_query::source::{Scan, Source};

use crate::{child, text};

/// The state folder the children log under.
const STATE: &str = "LOGWEAVER_TEST_LINES_STATE";
/// The unit a child is.
const UNIT: &str = "LOGWEAVER_TEST_LINES_UNIT";

/// The private values of the mailer's line: one marked, one unmarked.
const PRIVATE: [&str; 2] = ["north-outbox", "quarterly-invoice"];
/// Its secret.
const SECRET: &str = "k3y-9f27";

/// All of time that a log can hold.
const ALL: Window = Window {
    from: Utc(0),
    to: Utc(i64::MAX),
};

static JOB: Callsite = Callsite::span("backup.run").at("backup", file!(), line!());
static COPIED: Callsite = Callsite::instant("backup.copied")
    .with_fields(&[Field::new("file", ArgKind::U64)])
    .at("backup::copy", file!(), line!())
    .with_message("copied file {file}");
static VERIFY: Callsite = Callsite::span("backup.verify").at("backup", file!(), line!());
static CHECKED: Callsite = Callsite::instant("backup.checked").at("backup", file!(), line!());
static DONE: Callsite = Callsite::instant("backup.done").at("backup", file!(), line!());

static SENT: Callsite = Callsite::instant("mail.sent")
    .with_fields(&[
        Field::new("to", ArgKind::Str).with_privacy(Privacy::Private),
        Field::new("subject", ArgKind::Str),
        Field::new("key", ArgKind::Str).with_privacy(Privacy::Secret),
        Field::new("bytes", ArgKind::U64),
        Field::new("queue", ArgKind::Str).with_privacy(Privacy::Plain),
    ])
    .with_level(Level::Warn)
    .at("mail::send", file!(), line!())
    .with_message("sent {bytes} to {to} about {subject} with {key}");
static FULL: Callsite = Callsite::instant("mailer.full")
    .with_level(Level::Error)
    .at("mailer", file!(), line!())
    .with_message("queue full");

/// The child: `backupd`, which runs a job and starts the mailer in the middle of it; or `mailer`.
#[test]
#[ignore = "the child of the line tests; does nothing when run alone"]
fn lines_child() {
    let Some(state) = std::env::var_os(STATE) else {
        return;
    };
    let unit = std::env::var(UNIT).unwrap();
    let env = Env {
        state_home: Some(state.clone()),
        ..Env::default()
    };
    let setup = logweaver::Setup::unit(&unit, logweaver::producer!(), &env).unwrap();
    let logging = setup.start().unwrap();
    if unit == "mailer" {
        let mut sent = instant(&SENT);
        sent.str(0, PRIVATE[0]).str(1, PRIVATE[1]).str(2, SECRET);
        sent.u64(3, 12).str(4, "outbound");
        drop(sent);
        drop(instant(&FULL));
    } else {
        back_up(Path::new(&state));
    }
    logging.finish().unwrap();
}

fn back_up(state: &Path) {
    {
        let mut job = span(&JOB);
        job.new_trace();
        for file in 0..3 {
            instant(&COPIED).u64(0, file);
        }
        run("mailer", state);
        {
            let _verify = span(&VERIFY);
            drop(instant(&CHECKED));
        }
        let worker = std::thread::Builder::new().name("worker".to_owned());
        let worker = worker.spawn(|| {
            instant(&COPIED).u64(0, 3);
        });
        worker.unwrap().join().unwrap();
    }
    drop(instant(&DONE));
}

/// Runs the child as `unit`, which logs under `state`.
fn run(unit: &str, state: &Path) {
    child("lines::lines_child", &[(STATE, text(state)), (UNIT, unit.to_owned())]);
}

/// The logs of both programs in a folder of their own.
struct Logs {
    state: tempfile::TempDir,
    source: RunSource,
}

impl Logs {
    fn written() -> Self {
        let state = tempfile::tempdir().unwrap();
        run("backupd", state.path());
        let source = RunSource::new("north", vec![state.path().join("logweaver")]);
        Self { state, source }
    }

    /// The lines and gaps of `scan`, but for where the logs begin: a window from the start of time begins before them.
    fn scan(&self, scan: Scan<'_>) -> (Vec<Line>, Vec<Gap>) {
        let (lines, gaps) = self.answer(scan);
        (lines, but_begins(gaps))
    }

    /// The lines and every gap of `scan`.
    fn answer(&self, scan: Scan<'_>) -> (Vec<Line>, Vec<Gap>) {
        let mut lines = Vec::new();
        let gaps = self.source.scan(scan, &mut |line| {
            lines.push(line);
            ControlFlow::Continue(())
        });
        (lines, gaps)
    }

    /// Every line, the oldest first, for an asker who may see nothing private.
    fn all(&self) -> Vec<Line> {
        let (lines, gaps) = self.scan(every(&About::default()));
        assert_eq!(gaps, [], "the runs read whole");
        lines
    }

    /// The messages of the lines `about` passes.
    fn about(&self, about: &About) -> Vec<String> {
        messages(&self.scan(every(about)).0)
    }
}

/// `gaps` without those that say where a log begins.
fn but_begins(mut gaps: Vec<Gap>) -> Vec<Gap> {
    gaps.retain(|gap| !matches!(gap, Gap::BeginsLater { .. }));
    gaps
}

/// A scan of all of time for what `about` names, without a limit it meets.
fn every(about: &About) -> Scan<'_> {
    Scan {
        window: ALL,
        about,
        sight: Sight::Plain,
        order: Order::Oldest,
        read_max: Count::new(1_000),
    }
}

fn messages(lines: &[Line]) -> Vec<String> {
    lines.iter().map(|line| line.message.clone()).collect()
}

/// The one line whose message starts with `start`.
fn one<'a>(lines: &'a [Line], start: &str) -> &'a Line {
    let mut found = lines.iter().filter(|line| line.message.starts_with(start));
    let line = found.next().unwrap();
    assert_eq!(found.next(), None, "one line starts with {start}");
    line
}

/// The mailer's line for an asker who may see nothing private.
const SENT_PLAIN: &str = "sent 12 to <text, 12 bytes> about <text, 17 bytes> with <secret>";

#[test]
fn the_lines_of_two_programs_merge_by_time_in_both_orders() {
    let logs = Logs::written();
    let oldest = logs.all();
    let expected = [
        "backup.run",
        "copied file 0",
        "copied file 1",
        "copied file 2",
        SENT_PLAIN,
        "queue full",
        "backup.verify",
        "backup.checked",
        "copied file 3",
        "backup.done",
    ];
    assert_eq!(messages(&oldest), expected);
    assert!(oldest.is_sorted_by_key(|line| line.at), "by time");

    let (mut newest, gaps) = logs.scan(Scan {
        order: Order::Newest,
        ..every(&About::default())
    });
    assert_eq!(gaps, []);
    newest.reverse();
    assert_eq!(newest, oldest, "the newest first is the exact reverse");
}

#[test]
fn a_line_names_its_place_thread_trace_and_span() {
    let logs = Logs::written();
    let lines = logs.all();
    let (job, verify) = (one(&lines, "backup.run"), one(&lines, "backup.verify"));
    let (checked, copied) = (one(&lines, "backup.checked"), one(&lines, "copied file 0"));
    assert!(job.trace.is_some(), "the job starts a trace");
    assert_eq!((verify.trace, verify.parent), (job.trace, job.span), "a span in it");
    assert_eq!(
        (checked.trace, checked.parent),
        (job.trace, verify.span),
        "the nearest span has no trace of its own, so the one around it gives it"
    );
    assert_eq!((copied.trace, copied.parent), (job.trace, job.span));
    assert_eq!(copied.kind, "copied file {file}", "one kind for every file");

    let worker = one(&lines, "copied file 3");
    assert_eq!(
        (worker.thread.as_str(), worker.trace, worker.parent),
        ("worker", None, None)
    );
    let done = one(&lines, "backup.done");
    assert_eq!((done.trace, done.parent), (None, None), "logged after the job");

    for line in &lines {
        assert!(line.span.is_some(), "{} has an id", line.message);
        let is_span = ["backup.run", "backup.verify"].contains(&line.kind.as_str());
        assert_eq!(line.elapsed.is_some(), is_span, "{}", line.message);
        let unit = if line.target.starts_with("mail") {
            "mailer"
        } else {
            "backupd"
        };
        assert_eq!((line.place.host.as_str(), line.place.unit.as_str()), ("north", unit));
    }
    assert_ne!(job.place.run, one(&lines, "sent").place.run, "each program has its run");
}

#[test]
fn each_part_of_a_filter_alone_picks_its_lines() {
    let logs = Logs::written();
    let mailer = [SENT_PLAIN, "queue full"];
    let copied = ["copied file 0", "copied file 1", "copied file 2", "copied file 3"];
    let none = About::default;

    let units = vec!["mailer".to_owned()];
    assert_eq!(logs.about(&About { units, ..none() }), mailer);
    let level = Some(Level::Warn);
    assert_eq!(logs.about(&About { level, ..none() }), mailer);
    let targets = vec!["mail".to_owned()];
    assert_eq!(logs.about(&About { targets, ..none() }), [SENT_PLAIN], "not `mailer`");
    let targets = vec!["backup::copy".to_owned()];
    assert_eq!(logs.about(&About { targets, ..none() }), copied);
    let fields = vec![is("file", "2")];
    assert_eq!(logs.about(&About { fields, ..none() }), ["copied file 2"]);
    let text = Some("COPIED".to_owned());
    assert_eq!(logs.about(&About { text, ..none() }), copied);

    let trace = one(&logs.all(), "backup.run").trace;
    let of_job = [
        "backup.run",
        "copied file 0",
        "copied file 1",
        "copied file 2",
        "backup.verify",
        "backup.checked",
    ];
    assert_eq!(logs.about(&About { trace, ..none() }), of_job);
}

fn is(name: &str, value: &str) -> FieldIs {
    FieldIs {
        name: name.to_owned(),
        value: value.to_owned(),
    }
}

#[test]
fn a_window_holds_its_first_moment_and_not_its_last() {
    let logs = Logs::written();
    let all = logs.all();
    let (first, last) = (one(&all, "sent"), one(&all, "backup.checked"));
    let window = Window {
        from: first.at,
        to: last.at,
    };
    let held: Vec<Line> = all.iter().filter(|line| window.holds(line.at)).cloned().collect();
    assert_eq!(held.first(), Some(first), "the line at its start is in it");
    assert!(!held.contains(last), "the line at its end is not");
    for order in [Order::Oldest, Order::Newest] {
        let (mut lines, gaps) = logs.scan(Scan {
            window,
            order,
            ..every(&About::default())
        });
        if order == Order::Newest {
            lines.reverse();
        }
        assert_eq!((lines, gaps), (held.clone(), vec![]), "{order:?}");
    }
}

#[test]
fn a_window_from_before_the_logs_says_where_they_begin() {
    let logs = Logs::written();
    let begins_later = |window| {
        let anything = About::default();
        let scan = Scan {
            window,
            ..every(&anything)
        };
        let gaps = logs.answer(scan).1;
        assert_eq!(but_begins(gaps.clone()), [], "no other gap");
        let begin = |gap| match gap {
            Gap::BeginsLater { place, at } => Some((place.unit, at)),
            _ => None,
        };
        gaps.into_iter().filter_map(begin).collect::<Vec<_>>()
    };
    let mut begins: Vec<(String, Utc)> = logs.source.begins().into_iter().map(|b| (b.place.unit, b.at)).collect();
    begins.sort();
    assert_eq!(begins_later(ALL), begins, "each log once");

    let last = begins.iter().map(|(_, at)| *at).max().unwrap();
    let after = Window { from: last, to: ALL.to };
    assert_eq!(begins_later(after), [], "a window from the last beginning on");
}

#[test]
fn an_empty_window_and_a_folder_without_logs_give_nothing() {
    let logs = Logs::written();
    let window = Window {
        from: Utc(5),
        to: Utc(5),
    };
    let (lines, _) = logs.scan(Scan {
        window,
        ..every(&About::default())
    });
    assert_eq!(lines, []);

    let empty = Logs {
        source: RunSource::new("north", vec![logs.state.path().join("absent")]),
        state: logs.state,
    };
    assert_eq!(empty.scan(every(&About::default())), (vec![], vec![]));
}

#[test]
fn a_span_open_across_the_windows_start_still_gives_its_trace() {
    let logs = Logs::written();
    let all = logs.all();
    let (job, checked) = (one(&all, "backup.run"), one(&all, "backup.checked"));
    let window = Window {
        from: checked.at,
        to: ALL.to,
    };
    let about = About {
        trace: job.trace,
        ..About::default()
    };
    let (lines, _) = logs.scan(Scan {
        window,
        ..every(&about)
    });
    assert_eq!(lines, std::slice::from_ref(checked), "the job began before the window");
}

#[test]
fn a_value_the_asker_may_not_see_is_nowhere_in_the_answer() {
    let logs = Logs::written();
    for (sight, private_shown) in [(Sight::Plain, false), (Sight::Private, true)] {
        let answer = logs.answer(Scan {
            sight,
            ..every(&About::default())
        });
        let whole = format!("{answer:?}");
        for value in PRIVATE {
            assert_eq!(whole.contains(value), private_shown, "{value} for {sight:?}");
        }
        assert!(!whole.contains(SECRET), "a secret for {sight:?}");
        let sent = one(&answer.0, "sent");
        assert_eq!(sent.field("queue"), Some("outbound"), "a text marked plain");
        assert_eq!(sent.field("bytes"), Some("12"), "a number");
        let key = sent.fields.iter().find(|field| field.name == "key").unwrap();
        assert_eq!(key.value, Shown::Hidden("<secret>".to_owned()));
    }
}

#[test]
fn a_filter_on_a_hidden_value_does_not_tell_that_it_is_there() {
    let logs = Logs::written();
    let fields = |name, value| About {
        fields: vec![is(name, value)],
        ..About::default()
    };
    let text = |text: &str| About {
        text: Some(text.to_owned()),
        ..About::default()
    };
    let asked = |about: &About, sight| logs.scan(Scan { sight, ..every(about) });
    let nothing = asked(&fields("to", "nobody"), Sight::Plain);
    assert_eq!(nothing, (vec![], vec![]));

    for about in [fields("to", PRIVATE[0]), text(PRIVATE[1])] {
        assert_eq!(asked(&about, Sight::Plain), nothing, "as for a value that is not there");
        assert_eq!(asked(&about, Sight::Private).0.len(), 1, "to who may see it");
    }
    for about in [fields("key", SECRET), text(SECRET)] {
        assert_eq!(asked(&about, Sight::Private), nothing, "a secret matches for nobody");
    }
}

#[test]
fn a_scan_ends_after_the_records_it_may_read() {
    let logs = Logs::written();
    let all = logs.all();
    let cut = |read_max| {
        logs.scan(Scan {
            read_max: Count::new(read_max),
            ..every(&About::default())
        })
    };
    let told = |given| Gap::Cut {
        what: "records of the runs read".to_owned(),
        given: Count::<units::Item, u64>::new(given),
        of: None,
    };
    let (lines, gaps) = cut(5);
    assert_eq!(lines.len(), 5, "counted over both programs");
    assert!(all.starts_with(&lines), "the oldest");
    assert_eq!(gaps, [told(5)]);
    assert_eq!(cut(0), (vec![], vec![told(0)]));
    let whole = u64::try_from(all.len()).unwrap();
    assert_eq!(cut(whole), (all, vec![]), "a limit that is just met cuts nothing");
}

#[test]
fn records_the_filter_refuses_count_against_the_limit() {
    let logs = Logs::written();
    let about = About {
        targets: vec!["backup::copy".to_owned()],
        ..About::default()
    };
    // The mailer's run holds no callsite of the target, so none of its records is looked at
    let of_backupd = logs.all().iter().filter(|line| line.place.unit == "backupd").count();
    let whole = u64::try_from(of_backupd).unwrap();
    let cut = |read_max| {
        logs.scan(Scan {
            read_max: Count::new(read_max),
            ..every(&about)
        })
    };
    let (lines, gaps) = cut(whole);
    assert_eq!(
        (lines.len(), gaps),
        (4, vec![]),
        "a limit that is just met cuts nothing"
    );
    let told = Gap::Cut {
        what: "records of the runs read".to_owned(),
        given: Count::new(whole - 1),
        of: None,
    };
    assert_eq!(cut(whole - 1).1, [told]);
}

#[test]
fn a_scan_stops_when_the_asker_has_enough() {
    let logs = Logs::written();
    let mut lines = Vec::new();
    let gaps = logs.source.scan(every(&About::default()), &mut |line| {
        lines.push(line);
        if lines.len() == 2 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    assert_eq!(lines.len(), 2);
    assert!(logs.all().starts_with(&lines), "the oldest");
    assert_eq!(but_begins(gaps), [], "nothing was cut that was asked for");
}

#[test]
fn the_repeats_of_a_callsite_fold_into_its_first_line() {
    let logs = Logs::written();
    let folded = fold(logs.all());
    let copied = one(&folded, "copied");
    let repeats = copied.repeats.unwrap();
    assert_eq!((copied.message.as_str(), repeats.count.get()), ("copied file 0", 4));
    assert_eq!(repeats.last, one(&logs.all(), "copied file 3").at);
}

#[test]
fn runs_and_begins_name_each_program() {
    let logs = Logs::written();
    let (runs, gaps) = logs.source.runs(ALL, &About::default(), Sight::Plain);
    let units: Vec<&str> = runs.iter().map(|run| run.place.unit.as_str()).collect();
    assert_eq!(units, ["backupd", "mailer"], "by start");
    assert_eq!(but_begins(gaps), []);
    let all = logs.all();
    let first = runs.first().unwrap();
    assert_eq!(first.place, one(&all, "backup.done").place, "a line names its run");

    let mut begins = logs.source.begins();
    begins.sort_by(|a, b| a.place.unit.cmp(&b.place.unit));
    let begins: Vec<(&str, &str)> = begins
        .iter()
        .map(|begin| (begin.place.unit.as_str(), begin.place.run.as_str()))
        .collect();
    assert_eq!(begins, [("backupd", ""), ("mailer", "")], "a log is no single run");
}

/// The files under `folder`.
fn files(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[test]
fn damage_in_one_program_is_a_gap_and_leaves_the_other_whole() {
    let logs = Logs::written();
    let (damaged, whole): (Vec<Line>, Vec<Line>) = logs.all().into_iter().partition(|l| l.place.unit == "mailer");
    for file in files(&logs.state.path().join("logweaver").join("mailer")) {
        let mut bytes = std::fs::read(&file).unwrap();
        let from = bytes.len() / 4;
        bytes.iter_mut().skip(from).for_each(|byte| *byte = 0xa5);
        std::fs::write(&file, bytes).unwrap();
    }
    let (lines, gaps) = logs.scan(every(&About::default()));
    let (left, other): (Vec<Line>, Vec<Line>) = lines.into_iter().partition(|l| l.place.unit == "mailer");
    assert_eq!(other, whole, "the other program's lines are all there");
    assert!(left.len() < damaged.len(), "the damage hit the lines");
    assert_ne!(gaps, [], "and the answer says so");
    let told = format!("{left:?}{gaps:?}");
    for value in PRIVATE.iter().chain([&SECRET]) {
        assert!(!told.contains(value), "without {value}");
    }
}
