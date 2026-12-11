//! What the writer counts as lost, and where a reader finds it.

use exact_units::Count;
use logweaver::{Settings, WriteError};
use logweaver_core::Loss;
use logweaver_marks::{Drain, Filter, Level, event, set_filter, span};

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
    let writer_losses: Vec<Loss> = read
        .losses()
        .into_iter()
        .filter(|l| matches!(l, Loss::Writer { .. }))
        .collect();
    assert_eq!(
        writer_losses,
        [Loss::Writer { records: Count::new(1) }],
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
