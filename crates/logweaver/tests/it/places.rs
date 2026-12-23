//! The standard places of logs, and a run started in one.

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use exact_units::{Bytes, Secs};
use logweaver::places::{Env, FOLDER, PROJECT, PlaceError};
use logweaver::{Producer, Setup, StartError, UNIT_KEEP};
use logweaver_marks::{Filter, Level, info};

use crate::common::{TestNow, read_file};

/// An environment whose user's state folder is `state`.
fn user(state: &Path) -> Env {
    Env {
        state_home: Some(state.into()),
        ..Env::default()
    }
}

/// A setup of the program `backupd` in its standard place under `env`.
fn backupd(env: &Env) -> Setup {
    let producer = Producer::new("backupd", "backupd", "1.0.0");
    Setup::unit("backupd", producer, env)
        .unwrap()
        .filter(Filter::up_to(Level::Info))
}

/// The labels of the piece files in the project folder at `path`, in their order.
fn labels(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| Path::new(name).extension().is_some_and(|kind| kind == "wwt"))
        .collect();
    names.sort();
    names
        .iter()
        .map(|name| name.trim_end_matches(".wwt").split_once('-').unwrap().1.to_owned())
        .collect()
}

#[test]
fn a_programs_first_start_makes_its_folder_for_its_user_alone() {
    let root = tempfile::tempdir().unwrap();
    let env = user(&root.path().join("state"));
    let logging = backupd(&env).start().unwrap();
    let folder = root.path().join("state").join(FOLDER).join("backupd");
    let path = folder.join(PROJECT);
    assert_eq!(logging.path(), Some(path.as_path()));
    info!("places.first");
    logging.finish().unwrap();

    assert_eq!(read_file(&path).1, ["places.first"]);
    let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700, "no other user reads it");
}

#[test]
fn a_system_unit_logs_into_the_folder_given_and_leaves_its_mode() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join(FOLDER).join("backupd");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o750)).unwrap();
    let mut logs = OsString::from(root.path().join("other"));
    logs.push(":");
    logs.push(&folder);
    let env = Env {
        logs_directory: Some(logs),
        ..user(&root.path().join("state"))
    };
    let logging = backupd(&env).start().unwrap();
    assert_eq!(logging.path(), Some(folder.join(PROJECT).as_path()));
    logging.finish().unwrap();

    let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o750, "as it was given");
    assert!(!root.path().join("state").exists(), "nothing in the user's place");
}

#[test]
fn a_unit_keeps_thirty_days() {
    let root = tempfile::tempdir().unwrap();
    let env = user(root.path());
    let path = env.project("backupd").unwrap();
    let start_on = |day: &str| {
        let clock = TestNow::at(&format!("{day}T12:00:00Z"));
        backupd(&env).now(clock).start().unwrap().finish().unwrap();
        labels(&path)
    };
    start_on("2030-03-01");
    start_on("2030-03-02");
    assert_eq!(
        start_on("2030-03-20"),
        ["2030-03-01", "2030-03-02", "2030-03-20"],
        "none is 30 days old"
    );
    assert_eq!(
        start_on("2030-04-10"),
        ["2030-03-02", "2030-03-20", "2030-04-10"],
        "the first piece ended on 2 March, 39 days before; the second on 20 March, 21 days before"
    );
}

#[test]
fn a_unit_keeps_512_mib_at_most() {
    assert_eq!(UNIT_KEEP.age_max, Some(Secs::new(2_592_000)));
    assert_eq!(UNIT_KEEP.bytes_max, Some(Bytes::new(536_870_912)));
    assert_eq!(UNIT_KEEP.pieces_max, None);
}

#[test]
fn a_unit_without_a_place_or_a_name_has_no_setup() {
    let producer = || Producer::new("backupd", "backupd", "1.0.0");
    let nowhere = Setup::unit("backupd", producer(), &Env::default());
    assert!(matches!(nowhere, Err(PlaceError::NoPlace)), "{nowhere:?}");
    let root = tempfile::tempdir().unwrap();
    let outside = Setup::unit("../backupd", producer(), &user(root.path()));
    assert!(
        matches!(&outside, Err(PlaceError::Unit(unit)) if unit == "../backupd"),
        "{outside:?}"
    );
}

#[test]
fn a_folder_that_cannot_be_made_refuses_the_start_and_names_it() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("state");
    std::fs::write(&file, b"").unwrap();
    let refused = backupd(&user(&file)).start();
    let folder = file.join(FOLDER).join("backupd");
    assert!(
        matches!(&refused, Err(StartError::Store(cause)) if cause.to_string().contains(folder.to_str().unwrap())),
        "a file stands where the folder goes: {refused:?}"
    );
}
