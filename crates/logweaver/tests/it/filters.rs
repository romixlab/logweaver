//! What a reader sees of the filter: each replace, its directives and who made it, at the time it was put in force.

use logweaver::Settings;
use logweaver_core::{FilterChangeOwned, FilterOrigin};
use logweaver_marks::{Drain, Filter, FilterOrigin as MarksOrigin, Level, set_filter, set_filter_from};
use shrink_wrap::prelude::*;

use crate::common::{finish, memory_writer};

#[test]
fn the_filter_in_force_and_each_replace_are_items_of_the_run() {
    set_filter(Filter::up_to(Level::Info));
    set_filter_from(Filter::parse("warn,store=trace").unwrap(), MarksOrigin::Remote);
    let mut writer = memory_writer(Settings::default());
    let mut drain = Drain::new();
    drain.drain(&mut writer);
    set_filter(Filter::up_to(Level::Debug));
    drain.drain(&mut writer);
    assert!(writer.failure().is_none(), "{:?}", writer.failure());
    let read = finish(writer);
    let items = read.labelled(logweaver::tracks::FILTERS);
    let changes: Vec<(u64, String, FilterOrigin)> = items
        .iter()
        .map(|i| {
            let c = FilterChangeOwned::from_ww_bytes_owned(&i.payload).unwrap();
            (c.seq.get(), c.filter, c.origin)
        })
        .collect();
    let want = [
        (2, "warn,store=trace".to_owned(), FilterOrigin::Remote),
        (3, "debug".to_owned(), FilterOrigin::Call),
    ];
    assert_eq!(
        changes, want,
        "the filter in force at the first drain, then each replace, with its origin"
    );
    let starts: Vec<i64> = items.iter().map(|i| i.start).collect();
    assert!(starts.is_sorted(), "at the times they were put in force: {starts:?}");
}
