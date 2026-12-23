//! The saved types against the newest snapshot in `api_snapshots/`, by the rules of wire line `w1`: a change needs the
//! wire bump they ask. The crate version is the release's, which `just release-files` checks when it saves the snapshot
//! (`logweaver_testkit::evolution`).

use std::path::Path;

#[test]
fn api_evolution() {
    logweaver_testkit::evolution::check(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
}

/// The bundle a run carries: made from this source on wire line w1, every saved type in it, nothing of the machine.
#[test]
fn source_bundle_describes_the_saved_types() {
    let wire = logweaver_core::SOURCE_WIRE.unwrap();
    assert_eq!(
        (wire.line.0, wire.revision.0),
        (1, 7),
        "wire line w1.7, as Cargo.toml declares"
    );
    let text = String::from_utf8_lossy(logweaver_core::SOURCE_BUNDLE);
    for name in [
        "CallsiteDef",
        "MarkItem",
        "AsyncMarkItem",
        "AsyncEnd",
        "OpenSpanItem",
        "Loss",
        "FilterChange",
        "FilterOrigin",
        "BoostChange",
        "BoostEnd",
        "Instance",
        "Record",
        "Level",
        "Privacy",
        "SpanTrace",
        "SpanIds",
        "WriterLimits",
    ] {
        assert!(text.contains(name), "{name} is in the bundle");
    }
    for leak in [env!("CARGO_MANIFEST_DIR"), "/home/", "/tmp/", ".cargo"] {
        assert!(!text.contains(leak), "the bundle names {leak}");
    }
    assert_eq!(
        logweaver_core::CRATE.crate_id,
        "logweaver_core",
        "the crate the type references name"
    );
}
