//! The command starts, and says what it can do.

use std::process::Command;

fn logweaver(args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_logweaver"))
        .args(args)
        .output()
        .unwrap();
    (out.status.success(), String::from_utf8(out.stdout).unwrap())
}

#[test]
fn every_command_has_help_with_examples() {
    let (ok, help) = logweaver(&["--help"]);
    assert!(ok, "--help failed");
    assert!(help.contains("Examples:"), "{help}");
    for command in [
        "why", "lines", "errors", "trace", "runs", "changes", "history", "quiet", "slow",
    ] {
        let (ok, help) = logweaver(&[command, "--help"]);
        assert!(ok, "{command} --help failed");
        assert!(help.contains("Examples:\n  logweaver "), "{help}");
    }
}

#[test]
fn the_version_names_the_commit() {
    let (ok, version) = logweaver(&["--version"]);
    assert!(ok, "--version failed");
    assert!(version.starts_with("logweaver ") && version.contains('('), "{version}");
}
