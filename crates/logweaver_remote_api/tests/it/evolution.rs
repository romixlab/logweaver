//! The API against the newest snapshot in `api_snapshots/`. On the design line `w0`, differences from it are
//! information. The crate version is the release's, which `just release-files` checks when it saves the snapshot
//! (`logweaver_testkit::evolution`).

use std::path::Path;

#[test]
fn api_evolution() {
    logweaver_testkit::evolution::check(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
}
