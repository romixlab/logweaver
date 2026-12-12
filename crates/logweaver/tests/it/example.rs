//! The example `logs_per_day`, run on its injected clock (CAP-22).

use logweaver::files::Keep;
use logweaver_marks::set_filter;

#[path = "../../examples/logs_per_day.rs"]
#[expect(dead_code, reason = "the example's main reads a command line and is not run here")]
mod logs_per_day;

use exact_units::Secs;

/// A week on the example's clock leaves the pieces of the days inside the keep time, each named by its day.
#[test]
fn a_keep_time_of_three_days_leaves_the_pieces_of_the_last_days() {
    set_filter(logweaver_marks::Filter::up_to(logweaver_marks::Level::Info));
    let root = tempfile::tempdir().unwrap();
    let keep = Keep {
        age_max: Some(Secs::new(3 * 86_400)),
        ..Keep::default()
    };
    let outcome = logs_per_day::simulate(root.path(), keep).unwrap();
    let names = outcome.left;
    assert!(
        names.iter().all(|n| n.contains(".wwt")) && names.last().is_some_and(|n| n.contains("2030-03-07")),
        "{names:?}"
    );
    // a piece ends at the next day's noon: the pieces of days 1 and 2 ended more than three days before day 7's noon
    let days: Vec<_> = names
        .iter()
        .map(|n| n.trim_end_matches(".wwt").rsplit('-').next().unwrap().to_owned())
        .collect();
    assert_eq!(days, ["03", "04", "05", "06", "07"], "{names:?}");
}

/// A rule of the application's own keeps the newest pieces by count.
#[test]
fn an_own_keep_rule_keeps_the_newest_two_pieces() {
    set_filter(logweaver_marks::Filter::up_to(logweaver_marks::Level::Info));
    let root = tempfile::tempdir().unwrap();
    let names = logs_per_day::simulate(root.path(), logs_per_day::NewestPieces(2))
        .unwrap()
        .left;
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(names.last().is_some_and(|n| n.contains("2030-03-07")), "{names:?}");
}
