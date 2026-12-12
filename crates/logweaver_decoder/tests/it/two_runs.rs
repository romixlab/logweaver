//! Two runs of two processes, whose callsite numbers name other callsites, each named from its own definitions.

use std::io::BufRead;
use std::path::Path;
use std::process::Stdio;

use eventfull_core::RunId;
use eventfull_view::decode::{DecoderKind, Decoders};
use logweaver_testkit::alloc::allocations;
use shrink_wrap::prelude::*;

use crate::runs::{self, labels, lane, open, tooltip};

/// The project file the child writes its run into.
const ROLE: &str = "LOGWEAVER_VIEW_TEST_RUN";
/// `read` or `late`: the callsite the child marks first, which gets number 1 in its process.
const FIRST: &str = "LOGWEAVER_VIEW_TEST_FIRST";

/// A span with a message that places one of its two fields.
fn read(piece: u64) {
    let _read = logweaver_marks::span!(Level::Debug, "view.read", "read {piece}", bytes: u64 = 4096);
}

/// A warning named by its message, which places both its fields.
fn late(lane: u64) {
    logweaver_marks::warn!("lane {lane} late by {late_ms} ms", late_ms: f64 = 1.5);
}

/// The child: writes a run into the project file `ROLE` names, marking `FIRST`'s callsite first, and prints the run's
/// id as `run-id`, the 16 bytes of its record and its nonce.
#[test]
#[ignore = "the child of the two-runs test; does nothing when run alone"]
fn run_child() {
    let (Some(path), Some(first)) = (std::env::var_os(ROLE), std::env::var(FIRST).ok()) else {
        return;
    };
    let nonce = if first == "read" { 1 } else { 2 };
    let mut writer = runs::writer(Path::new(&path), nonce);
    if first == "read" {
        read(7);
        late(3);
    } else {
        late(3);
        read(7);
    }
    read(8);
    runs::seal(&mut writer);
    let id = writer.run().id();
    let record: Vec<String> = id.record.iter().map(u8::to_string).collect();
    println!("run-id {} {}", record.join(" "), id.nonce);
    writer
        .finish()
        .unwrap()
        .close(eventfull_store::CloseAs::Closed)
        .unwrap();
}

/// Runs this binary's `run_child` on `path`, without the build's environment, and reads the id it prints.
fn write_run(path: &Path, first: &str) -> RunId {
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "two_runs::run_child",
        "--exact",
        "--ignored",
        "--nocapture",
        "--test-threads=1",
    ]);
    for (k, _) in std::env::vars_os() {
        if k.to_str()
            .is_some_and(|k| k.starts_with("CARGO") || k.starts_with("NEXTEST"))
        {
            cmd.env_remove(k);
        }
    }
    let out = cmd
        .env(ROLE, path)
        .env(FIRST, first)
        .stderr(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "the child wrote its run");
    // the test harness writes its own text before it on the line
    let line = out
        .stdout
        .lines()
        .map(Result::unwrap)
        .find_map(|l| Some(l.split_once("run-id ")?.1.to_owned()));
    let numbers: Vec<u64> = line.unwrap().split(' ').map(|n| n.parse().unwrap()).collect();
    let (nonce, record) = numbers.split_last().unwrap();
    let record: Vec<u8> = record.iter().map(|b| u8::try_from(*b).unwrap()).collect();
    RunId {
        record: record.try_into().unwrap(),
        nonce: *nonce,
    }
}

/// CAP-13: callsite 1 is `view.read` in one run and the warning in the other; each run's marks are named from its
/// own callsite track, read once, and a warm frame allocates nothing.
#[test]
fn each_run_names_its_marks_from_its_own_callsites() {
    let dir = tempfile::tempdir().unwrap();
    let (path_a, path_b) = (dir.path().join("a.efp"), dir.path().join("b.efp"));
    let (id_a, id_b) = (write_run(&path_a, "read"), write_run(&path_b, "late"));
    assert_ne!(id_a, id_b, "two runs");
    let (run_a, run_b) = (open(&path_a, id_a), open(&path_b, id_b));

    let mut decoders = Decoders::default();
    logweaver_decoder::register(&mut decoders);
    let named = |run, id| -> Vec<Vec<String>> {
        let (decoder, payloads) = lane(run, id, &decoders);
        assert_eq!(decoder.kind(), DecoderKind::Registered);
        payloads.iter().map(|p| labels(&decoder, p)).collect()
    };
    let read_7 = ["read 7 bytes=4096", "read 7", "view.read"].map(String::from).to_vec();
    let read_8 = ["read 8 bytes=4096", "read 8", "view.read"].map(String::from).to_vec();
    let late = vec!["lane 3 late by 1.5 ms".to_owned()];
    assert_eq!(named(&run_a, id_a), [read_7.clone(), late.clone(), read_8.clone()]);
    assert_eq!(named(&run_b, id_b), [late, read_7, read_8]);

    // the same number names other callsites in the two runs
    let first = |run, id| {
        let (_, payloads) = lane(run, id, &decoders);
        let item = logweaver_core::MarkItemOwned::from_ww_bytes_owned(payloads.first().unwrap()).unwrap();
        item.callsite.get()
    };
    assert_eq!(
        first(&run_a, id_a),
        first(&run_b, id_b),
        "both runs' first callsite is number 1"
    );

    let (decoder, payloads) = lane(&run_b, id_b, &decoders);
    let mut each = payloads.iter();
    let (late, read_7) = (each.next().unwrap(), each.next().unwrap());
    let lines = tooltip(&decoder, read_7);
    for line in [
        "span: view.read",
        "message: read 7",
        "piece: 7",
        "bytes: 4096",
        "level: DEBUG",
    ] {
        assert!(lines.iter().any(|l| l == line), "{line} in {lines:?}");
    }
    assert_eq!(decoder.category(late, 0), Some(1), "a warning");

    let mut texts = eventfull_view::Texts::default();
    let mut tip = eventfull_view::decode::Tooltip::default();
    let frame = |texts: &mut eventfull_view::Texts, tip: &mut eventfull_view::decode::Tooltip| {
        texts.clear();
        tip.clear();
        for p in &payloads {
            decoder.labels(p, 0, texts);
            decoder.tooltip(p, 0, tip);
        }
    };
    frame(&mut texts, &mut tip);
    let before = allocations();
    frame(&mut texts, &mut tip);
    assert_eq!(allocations(), before, "a warm frame allocates nothing");
}
