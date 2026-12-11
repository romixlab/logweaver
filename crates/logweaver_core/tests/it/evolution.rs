//! The saved types against their snapshot in `api_snapshots/`: fails when the snapshot of the current version is
//! missing or differs from the source. On the design line `w0`, differences from an earlier version are information.
//! `WW_API_SAVE=1 cargo nextest run -p logweaver_core evolution` saves the current version's snapshot.

#[test]
fn api_evolution() {
    wire_weaver_evolution::Check::new(env!("CARGO_MANIFEST_DIR"))
        .require_current(true)
        .strict(true)
        .assert();
}
