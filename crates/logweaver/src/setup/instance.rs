//! Which project of the application a start takes: the first that no other process holds.

use std::error::Error;
use std::ffi::OsString;
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};

use eventfull_store::StoreError;
use ww_tape_fs::FsError;

use super::StartError;

/// The projects a start tries at most unless [`Setup::instances_max`](crate::Setup::instances_max) says otherwise:
/// the first and 15 numbered ones.
pub const INSTANCES_MAX_DEFAULT: NonZeroU16 = NonZeroU16::MIN.saturating_add(15);

/// Bytes an instance id ([`Setup::instance`](crate::Setup::instance)) holds at most.
pub const INSTANCE_ID_BYTES_MAX: usize = 64;

/// The projects a start tries, in order, with the count of those before each: `base`, or `base-id` for instance
/// `id`, then the same with `_1`, `_2` and on, `max` in all.
pub(crate) fn candidates<'a>(
    base: &'a Path,
    id: Option<&'a str>,
    max: NonZeroU16,
) -> impl Iterator<Item = (u16, PathBuf)> + 'a {
    (0..max.get()).map(move |n| {
        let mut name = base.file_name().map(OsString::from).unwrap_or_default();
        if let Some(id) = id {
            name.push("-");
            name.push(id);
        }
        if n > 0 {
            name.push(format!("_{n}"));
        }
        (n, base.with_file_name(name))
    })
}

/// `id` as an instance id: refused when empty, longer than [`INSTANCE_ID_BYTES_MAX`] or holding other than ASCII
/// letters, digits, `.`, `_` and `-`, so it names a file on every system.
pub(crate) fn check_id(id: &str) -> Result<(), StartError> {
    let fits = !id.is_empty() && id.len() <= INSTANCE_ID_BYTES_MAX && id != "." && id != "..";
    let named = id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if fits && named {
        Ok(())
    } else {
        Err(StartError::Instance(id.to_owned()))
    }
}

/// Whether `error` says another writer holds the project: its file's lock is taken.
pub(crate) fn held(error: &StoreError) -> bool {
    let mut cause: Option<&(dyn Error + 'static)> = Some(error);
    while let Some(e) = cause {
        if matches!(e.downcast_ref::<FsError>(), Some(FsError::Locked(_))) {
            return true;
        }
        cause = e.source();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(base: &str, id: Option<&str>, max: u16) -> Vec<(u16, PathBuf)> {
        let max = NonZeroU16::new(max).unwrap_or(NonZeroU16::MIN);
        candidates(Path::new(base), id, max).collect()
    }

    #[test]
    fn a_start_without_an_id_tries_the_app_then_numbered_projects() {
        assert_eq!(
            names("logs/app", None, 3),
            [
                (0, PathBuf::from("logs/app")),
                (1, PathBuf::from("logs/app_1")),
                (2, PathBuf::from("logs/app_2"))
            ]
        );
    }

    #[test]
    fn an_instance_tries_its_own_project_then_numbered_ones() {
        assert_eq!(
            names("logs/app", Some("east"), 2),
            [
                (0, PathBuf::from("logs/app-east")),
                (1, PathBuf::from("logs/app-east_1"))
            ]
        );
    }

    #[test]
    fn an_id_that_names_no_file_alone_is_refused() {
        assert!(check_id("worker-2.b_c").is_ok());
        let long = "a".repeat(INSTANCE_ID_BYTES_MAX + 1);
        for bad in ["", ".", "..", "a/b", "a\\b", "a b", "ä", long.as_str()] {
            assert!(matches!(check_id(bad), Err(StartError::Instance(_))), "{bad:?}");
        }
    }
}
