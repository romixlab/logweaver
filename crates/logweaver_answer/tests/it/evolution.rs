//! The types against the newest snapshot in `api_snapshots/`, by the rules of wire line `w1`
//! (`logweaver_testkit::evolution`).

use std::path::Path;

#[test]
fn api_evolution() {
    logweaver_testkit::evolution::check(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
}
