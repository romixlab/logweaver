//! Async spans named in the timeline as the marks of a thread are, with how each came to its end.

use eventfull_view::decode::Decoders;
use logweaver_marks::{async_span, end_span};

use crate::runs::{self, labels, marks_of, open, tooltip};

#[test]
fn an_async_span_reads_as_a_mark_with_its_end() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("async.efp");
    let mut writer = runs::writer(&path, 5);
    let id = writer.run().id();
    let call = async_span!("mcp.call", tool = "deploy", outcome: str = _);
    end_span!(call, outcome = "approved");
    drop(async_span!("mcp.call", tool = "erase", outcome: str = _));
    runs::seal(&mut writer);

    let mut from_track = Decoders::default();
    logweaver_decoder::register(&mut from_track);
    let mut own = Decoders::default();
    logweaver_decoder::register_with_own_run(&mut own, id);
    for decoders in [&from_track, &own] {
        let run = open(&path, id);
        let lanes = marks_of(&run, (id, &logweaver_decoder::async_mark_type()), decoders);
        assert_eq!(lanes.len(), 1, "one after the other, on one lane");
        let (decoder, spans) = lanes.first().unwrap();
        assert_eq!(spans.len(), 2, "two spans: {spans:?}");
        let (ended, dropped) = (spans.first().unwrap(), spans.last().unwrap());
        assert_eq!(
            labels(decoder, ended),
            ["mcp.call tool=deploy outcome=approved", "mcp.call"],
            "the fields of its start and its end"
        );
        let lines = tooltip(decoder, ended);
        for line in ["span: mcp.call", "outcome: approved", "end: ended"] {
            assert!(lines.iter().any(|l| l == line), "{line} in {lines:?}");
        }
        assert!(
            lines.iter().any(|l| l.starts_with("opened by: thread ")),
            "its opener in {lines:?}"
        );
        assert_eq!(
            labels(decoder, dropped),
            ["mcp.call tool=erase", "mcp.call"],
            "no outcome"
        );
        let lines = tooltip(decoder, dropped);
        assert!(
            lines.iter().any(|l| l == "end: dropped before its end"),
            "dropped in {lines:?}"
        );
    }
}
