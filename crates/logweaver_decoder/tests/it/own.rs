//! The run this process writes, named from its live callsites.

use eventfull_view::decode::Decoders;
use shrink_wrap::prelude::*;

use crate::runs::{self, labels, lane, open};

fn first() {
    logweaver_marks::info!("own run started");
}

fn later(step: u64) {
    logweaver_marks::info!(name: "own.step", "step {step} done");
}

/// CAP-13: a decoder made for the own run before a callsite's first mark names it; one made from the run's callsite
/// track does not, as the track had not got it when the decoder was made.
#[test]
fn the_own_run_names_a_callsite_registered_after_its_decoder() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("own.efp");
    let mut writer = runs::writer(&path, 3);
    let id = writer.run().id();
    first();
    runs::seal(&mut writer);

    let mut own = Decoders::default();
    logweaver_decoder::register_with_own_run(&mut own, id);
    let mut from_track = Decoders::default();
    logweaver_decoder::register(&mut from_track);
    let made_early = open(&path, id);
    let (live, _) = lane(&made_early, id, &own);
    let (saved, _) = lane(&made_early, id, &from_track);

    later(4);
    runs::seal(&mut writer);
    let now = open(&path, id);
    let (_, payloads) = lane(&now, id, &from_track);
    let step = payloads.last().unwrap();
    let step_id = logweaver_core::MarkItemOwned::from_ww_bytes_owned(step)
        .unwrap()
        .callsite
        .get();

    assert_eq!(labels(&live, step), ["step 4 done", "own.step"]);
    assert_eq!(labels(&saved, step), [format!("callsite {step_id}")]);
    assert_eq!(labels(&live, payloads.first().unwrap()), ["own run started"]);
}
