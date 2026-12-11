//! The saved types against the newest snapshot in `api_snapshots/`, by the rules of wire line `w1`: a change needs the
//! bump they ask. Between two releases the source may gain what the next snapshot saves; `just api-save` saves it
//! with the release.

use std::path::Path;

/// Strict once a release saved a snapshot: then a crate without one to compare with fails instead of passing
/// unchecked. Before the first, nothing is there to compare with.
#[test]
fn api_evolution() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let released = std::fs::read_dir(dir.join("api_snapshots"))
        .unwrap()
        .any(|e| e.unwrap().path().extension().is_some_and(|x| x == "ron"));
    wire_weaver_evolution::Check::new(dir).strict(released).assert();
}

/// The bundle a run carries: made from this source on wire line w1, every saved type in it, nothing of the machine.
#[test]
fn source_bundle_describes_the_saved_types() {
    let wire = logweaver_core::SOURCE_WIRE.unwrap();
    assert_eq!(
        (wire.line.0, wire.revision.0),
        (1, 0),
        "wire line w1.0, as Cargo.toml declares"
    );
    let text = String::from_utf8_lossy(logweaver_core::SOURCE_BUNDLE);
    for name in [
        "CallsiteDef",
        "MarkItem",
        "Loss",
        "FilterChange",
        "FilterOrigin",
        "Record",
        "Level",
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
