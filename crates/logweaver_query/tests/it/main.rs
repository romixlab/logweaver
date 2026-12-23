//! Integration tests of `logweaver_query`: runs written by child processes, read together.
//!
//! The modules are `cfg(test)`, so their helpers may unwrap as the tests do.

#[cfg(test)]
mod chrome;
#[cfg(test)]
mod ends;
#[cfg(test)]
mod faults;
#[cfg(test)]
mod find;
#[cfg(test)]
mod history;
#[cfg(test)]
mod join;
#[cfg(test)]
mod journal;
#[cfg(test)]
mod lanes;
#[cfg(test)]
mod lines;
#[cfg(test)]
mod merge;
#[cfg(test)]
mod overview;
mod rounds;
#[cfg(test)]
mod run_lanes;
#[cfg(test)]
mod slow;
#[cfg(test)]
mod trace;
#[cfg(test)]
mod why;

#[cfg(test)]
use std::path::Path;

#[cfg(test)]
use eventfull_store::{ChainReader, ProjectFile, ProjectPieces, ReadMode, RunReader};

/// Runs the ignored test `test` of this binary with `env`, without the build's environment; its stdout.
#[cfg(test)]
fn child(test: &str, env: &[(&str, String)]) -> String {
    use std::process::{Command, Stdio};

    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([test, "--exact", "--ignored", "--nocapture", "--test-threads=1"]);
    for (k, _) in std::env::vars_os() {
        if k.to_str().is_some_and(|k| {
            k.starts_with("CARGO")
                || k.starts_with("NEXTEST")
                || k.starts_with("LOGWEAVER")
                || k == logweaver_marks::trace::TRACEPARENT_ENV
        }) {
            cmd.env_remove(k);
        }
    }
    cmd.envs(env.iter().map(|(k, v)| (k, v)))
        .env(logweaver_marks::FILTER_ENV, "info")
        .stderr(Stdio::null());
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", out.status);
    String::from_utf8(out.stdout).unwrap()
}

/// `path` as text, for a child's environment.
#[cfg(test)]
fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

/// The first run of the project file at `path`.
#[cfg(test)]
fn chain(path: &Path) -> ChainReader<ProjectPieces> {
    let project = ProjectFile::read_state(path).unwrap();
    let id = *project.runs.keys().next().unwrap();
    RunReader::open(path, id, ReadMode::Prefix).unwrap().events
}
