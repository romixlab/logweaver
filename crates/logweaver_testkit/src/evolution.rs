//! The check of a crate's saved types against its API snapshots, which the evolution test of each crate with saved
//! types runs.

use std::fmt;
use std::path::Path;

use wire_weaver_evolution::{Check, Outcome, SAVE_ENV, unreasoned_message};

/// Why a check failed: the report, printed as it is by `Debug` too, so that an `unwrap` shows it readably.
pub struct Failed(pub String);

impl fmt::Debug for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\n{}", self.0)
    }
}

/// Checks the crate at `dir` against the newest snapshot in its `api_snapshots/`: what it found, or why it fails.
///
/// It fails on a change its wire version is not bumped for, on a stored setting's rule broken, and on a bare
/// `#[no_unit_hint]`. Once a release saved a snapshot, a crate without one to compare with fails too.
///
/// The crate version is not checked: it is the release's, and sessions never move it. The release's
/// `just release-files` sets [`SAVE_ENV`], and then the snapshot of the current version is saved first; the save refuses
/// a version not bumped enough since the previous snapshot.
pub fn check(dir: &Path) -> Result<String, Failed> {
    check_text(dir).map_err(Failed)
}

fn check_text(dir: &Path) -> Result<String, String> {
    let report = if std::env::var_os(SAVE_ENV).is_some_and(|v| !v.is_empty() && v != "0") {
        let saved = Check::new(dir).save(false)?;
        saved.iter().map(|s| s.to_string() + "\n").collect()
    } else {
        String::new()
    };
    let released = std::fs::read_dir(dir.join("api_snapshots"))
        .map_err(|e| format!("reading {}: {e}", dir.display()))?
        .filter_map(Result::ok)
        .any(|e| e.path().extension().is_some_and(|x| x == "ron"));
    let outcome = Check::new(dir).strict(released).run()?;
    if let Some(message) = unreasoned_message(outcome.unreasoned()) {
        return Err(format!("{outcome}\n{message}"));
    }
    let Outcome::Compared(compared) = &outcome else {
        // nothing to compare with, which strict refuses, or several API roots, which these crates do not have
        return outcome.verdict().map(|ok| format!("{report}{outcome}\n{ok}"));
    };
    let wire = &compared.report;
    wire.check_wire()
        .and_then(|()| wire.check_settings())
        .map_err(|e| format!("{outcome}\n{e}\nBump the wire version and mark what is new with `#[since]`."))?;
    Ok(format!(
        "{report}{outcome}\nwire version bumped enough; the crate version is the release's"
    ))
}
