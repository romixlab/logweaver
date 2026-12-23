//! Overviews of runs written by child processes: where the time went, the long spans, the errors and warnings, and
//! what changed between a run before and a run after.

use std::path::{Path, PathBuf};

use eventfull_store::ProjectPieces;
use exact_units::Nanos;
use logweaver::UTC_CLOCK;
use logweaver_core::Level;
use logweaver_marks::{error, info, span, warn};
use logweaver_query::join::Runs;
use logweaver_query::overview::{Over, Problem, Profile, SiteChange};
use logweaver_redact::Policy;

use crate::{chain, child, text};

/// The run file a child writes into.
const RUN: &str = "LOGWEAVER_TEST_OVERVIEW_RUN";
/// Set in the child of the run after: one step more, an instant renamed.
const AFTER: &str = "LOGWEAVER_TEST_OVERVIEW_AFTER";
/// The private value of a failed disk.
const LABEL: &str = "north-archive";
/// The secret value of a failed disk.
const TOKEN: &str = "k3y-9f27";

/// The child: a job of steps with a worker thread, two failed disks and a slow warning.
#[test]
#[ignore = "the child of the overview tests; does nothing when run alone"]
fn overview_child() {
    let Some(path) = std::env::var_os(RUN) else {
        return;
    };
    let after = std::env::var_os(AFTER).is_some();
    let logging = logweaver::setup!(&path).start().unwrap();
    {
        let _job = span!("job");
        let steps = if after { 3_u64 } else { 2 };
        for step in 0..steps {
            drop(span!("job.step", step));
        }
        std::thread::Builder::new()
            .name("worker".to_owned())
            .spawn(|| drop(span!("job.worker")))
            .unwrap()
            .join()
            .unwrap();
    }
    if after {
        info!("new");
    } else {
        info!("gone");
    }
    for disk in ["sda", "sdb"] {
        error!(
            name: "disk.failed",
            "disk {disk} of {label} failed with {token}",
            disk,
            label: str private = LABEL,
            token: str secret = TOKEN
        );
    }
    warn!("slow");
    logging.finish().unwrap();
}

/// The project file of a child's run, the run after when `after`.
fn run_of(root: &Path, after: bool) -> PathBuf {
    let path = root.join(if after { "after.wwt" } else { "before.wwt" });
    let mut env = vec![(RUN, text(&path))];
    env.extend(after.then(|| (AFTER, "1".to_owned())));
    child("overview::overview_child", &env);
    path
}

fn read(paths: &[&Path]) -> Runs<ProjectPieces> {
    Runs::new(paths.iter().map(|p| chain(p))).unwrap()
}

fn before(root: &Path) -> Runs<ProjectPieces> {
    read(&[&run_of(root, false)])
}

#[test]
fn a_profile_sums_the_time_per_callsite_and_per_thread() {
    let root = tempfile::tempdir().unwrap();
    let profile = Profile::read(&before(root.path())).unwrap();
    let job = profile.site("job").unwrap();
    let steps = profile.site("job.step").unwrap();
    let worker = profile.site("job.worker").unwrap();
    assert_eq!([job.count.get(), steps.count.get(), worker.count.get()], [1, 2, 1]);
    assert_eq!(job.max, job.total, "one job");
    assert!(
        steps.max <= steps.total && steps.total <= job.total,
        "{steps:?} {job:?}"
    );
    assert_eq!(profile.site("gone").unwrap().total.get(), 0, "an instant takes no time");
    assert!(profile.sites.is_sorted_by(|a, b| a.total >= b.total));

    let thread = |name: &str| profile.threads.iter().find(|t| t.thread == name).unwrap();
    let on_worker = thread("worker");
    assert_eq!((on_worker.count.get(), on_worker.busy), (1, worker.total));
    let main = profile.threads.iter().find(|t| t.busy == job.total).unwrap();
    assert_eq!(main.count.get(), 1 + 2 + 1 + 2 + 1, "the job, its steps, the instants");
    assert_eq!(profile.threads.len(), 2);
}

#[test]
fn spans_over_a_length_come_longest_first_without_instants() {
    let root = tempfile::tempdir().unwrap();
    let runs = before(root.path());
    let all = Over::read(&runs, Nanos::new(0)).unwrap();
    assert_eq!(all.matched.get(), 4, "the job, two steps, the worker");
    assert_eq!(all.spans.len(), 4);
    assert!(all.spans.is_sorted_by(|a, b| a.length >= b.length));
    let first = all.spans.first().unwrap();
    assert_eq!(
        (first.name.as_deref(), first.length.get()),
        (Some("job"), first.mark.end.0.abs_diff(first.mark.start.0))
    );
    let worker = all
        .spans
        .iter()
        .find(|s| s.name.as_deref() == Some("job.worker"))
        .unwrap();
    assert_eq!(worker.thread, "worker");

    let long = Over::read(&runs, first.length).unwrap();
    let names: Vec<Option<&str>> = long.spans.iter().map(|s| s.name.as_deref()).collect();
    assert_eq!((names, long.matched.get()), (vec![Some("job")], 1));
}

#[test]
fn errors_and_warnings_group_by_callsite_with_counts_and_times() {
    let root = tempfile::tempdir().unwrap();
    let problems = Problem::read(&before(root.path()), UTC_CLOCK, &Policy::Keep).unwrap();
    let found: Vec<(Level, &str, u64, &str)> = problems
        .iter()
        .map(|p| (p.level, p.name.as_str(), p.count.get(), p.message.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            (
                Level::Error,
                "disk.failed",
                2,
                "disk sda of north-archive failed with <secret>"
            ),
            (Level::Warn, "slow", 1, "slow"),
        ],
        "errors first, info left out, the first's message"
    );
    let [failed, slow]: &[Problem; 2] = problems.as_slice().try_into().unwrap();
    assert_eq!((failed.first.at.clock, failed.last.at.clock), (UTC_CLOCK, UTC_CLOCK));
    assert!(failed.first.at.tick <= failed.last.at.tick);
    assert!(failed.last.at.tick <= slow.first.at.tick, "the warning is logged last");
    assert_eq!(slow.first, slow.last);
    // 2020-01-01 in nanoseconds since the Unix epoch: the times are dates
    assert!(failed.first.at.tick.0 > 1_577_836_800_000_000_000);
}

#[test]
fn a_problems_message_hides_private_values_unless_they_are_kept() {
    let root = tempfile::tempdir().unwrap();
    let runs = before(root.path());
    let message = |policy| {
        let problems = Problem::read(&runs, UTC_CLOCK, &policy).unwrap();
        assert!(!format!("{problems:?}").contains(TOKEN), "a secret under {policy:?}");
        problems.first().unwrap().message.clone()
    };
    assert_eq!(
        message(Policy::Shape),
        "disk <text, 3 bytes> of <text, 13 bytes> failed with <secret>"
    );
    assert_eq!(
        message(Policy::Drop),
        "disk {disk} of {label} failed with <secret>",
        "a value left out"
    );
}

#[test]
fn a_diff_names_callsites_in_one_run_only_then_the_changed() {
    let root = tempfile::tempdir().unwrap();
    let (before, after) = (run_of(root.path(), false), run_of(root.path(), true));
    let profiles = [&before, &after].map(|p| Profile::read(&read(&[p])).unwrap());
    let [old, new] = &profiles;
    let changes = old.diff(new);
    let seen = |c: &SiteChange| (c.name.clone().unwrap(), c.before.is_some(), c.after.is_some());
    let mut first = changes.iter();
    let (gone, added) = (first.next().unwrap(), first.next().unwrap());
    assert_eq!(
        [seen(gone), seen(added)],
        [("gone".to_owned(), true, false), ("new".to_owned(), false, true)]
    );
    let steps = changes.iter().find(|c| c.name.as_deref() == Some("job.step")).unwrap();
    let counts = [&steps.before, &steps.after].map(|s| s.as_ref().unwrap().count.get());
    assert_eq!(counts, [2, 3]);
    assert!(changes.iter().skip(2).all(|c| c.before.is_some() && c.after.is_some()));

    let both = Profile::read(&read(&[&before, &after])).unwrap();
    assert_eq!(
        both.site("job.step").unwrap().count.get(),
        5,
        "runs read together add up"
    );
}
