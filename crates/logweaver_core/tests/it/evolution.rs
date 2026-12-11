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
