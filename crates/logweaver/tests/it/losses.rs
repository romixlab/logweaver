//! What the writer counts as lost, and where a reader finds it.

use exact_units::{Bytes, Count};
use logweaver::{Settings, WriteError};
use logweaver_core::{CallsiteDefOwned, LossOwned};
use logweaver_marks::{Callsite, Drain, Filter, Level, event, set_filter, set_target_budget, span};

use crate::common::{finish, memory_writer};

#[test]
fn a_record_past_the_depth_max_is_counted_lost() {
    set_filter(Filter::up_to(Level::Trace));
    {
        let _outer = span!("outer");
        event!("too.deep");
    }
    let mut writer = memory_writer(Settings {
        depth_max: 1,
        ..Settings::default()
    });
    Drain::new().drain(&mut writer);
    assert_eq!(writer.lost().get(), 1, "the record at depth 1");
    assert!(
        matches!(writer.failure(), Some(WriteError::TooDeep { depth: 1 })),
        "{:?}",
        writer.failure()
    );
    let read = finish(writer);
    let writer_losses: Vec<LossOwned> = read
        .losses()
        .into_iter()
        .filter(|l| matches!(l, LossOwned::Writer { .. }))
        .collect();
    assert_eq!(
        writer_losses,
        [LossOwned::Writer { records: Count::new(1) }],
        "written once, at the drain that lost it"
    );
    assert_eq!(read.lanes().len(), 1, "only the outer span's lane");
}

#[test]
fn a_record_past_the_lanes_max_is_counted_lost() {
    set_filter(Filter::up_to(Level::Trace));
    {
        let _outer = span!("outer");
        event!("needs.a.second.lane");
    }
    let mut writer = memory_writer(Settings {
        lanes_max: 1,
        ..Settings::default()
    });
    Drain::new().drain(&mut writer);
    assert_eq!(writer.lost().get(), 1, "the record needing a second lane");
    assert!(
        matches!(writer.failure(), Some(WriteError::TooManyLanes)),
        "{:?}",
        writer.failure()
    );
}

#[test]
fn no_loss_is_written_while_nothing_is_lost() {
    set_filter(Filter::up_to(Level::Trace));
    event!("fine");
    let mut writer = memory_writer(Settings::default());
    Drain::new().drain(&mut writer);
    Drain::new().drain(&mut writer);
    let read = finish(writer);
    assert_eq!(read.losses(), [], "no loss track item");
}

static FLOOD: Callsite = Callsite::span("test.flood").at("app::verbose", file!(), line!());
static QUIET: Callsite = Callsite::span("test.quiet").at("app::quiet", file!(), line!());

#[test]
fn a_flooding_target_is_counted_lost_and_the_others_are_whole() {
    set_filter(Filter::up_to(Level::Trace));
    set_target_budget(Some(Bytes::new(8 << 10)));
    let (flood, quiet) = (10_000_usize, 100_usize);
    for i in 0..flood {
        drop(logweaver_marks::span(&FLOOD));
        if i % (flood / quiet) == 0 {
            drop(logweaver_marks::span(&QUIET));
        }
    }
    let mut writer = memory_writer(Settings::default());
    Drain::new().drain(&mut writer);
    let read = finish(writer);

    let defs = read.callsites();
    let of_target = |target: &str| {
        let ids: Vec<_> = defs
            .iter()
            .filter(|d: &&CallsiteDefOwned| d.target == target)
            .map(|d| d.id)
            .collect();
        let lanes = read.lanes();
        let items = lanes.iter().flat_map(|l| &l.items);
        items.filter(|(_, _, item)| ids.contains(&item.callsite)).count()
    };
    assert_eq!(of_target("app::quiet"), quiet, "the quiet target is whole");
    let kept = of_target("app::verbose");
    let over: Vec<_> = read
        .losses()
        .into_iter()
        .filter(|l| matches!(l, LossOwned::Target { .. }))
        .collect();
    let lost = u64::try_from(flood - kept).unwrap();
    assert_eq!(
        over,
        [LossOwned::Target {
            target: "app::verbose".to_owned(),
            dropped: Count::new(lost),
            bytes: Bytes::new(lost * 32),
        }],
        "the flood's drops past its budget, by target, beside the {kept} kept"
    );
}
