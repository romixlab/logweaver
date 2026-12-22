//! Arguments split by their tags, without the callsite's definition.

use logweaver_core::{Arg, Args, ArgsError, FIELDS_MAX, Value, ValueKind};

#[expect(clippy::unwrap_used, reason = "a test fixture: a field past the tag fails the test")]
fn tag(field: u8, kind: ValueKind) -> u8 {
    kind.tag(field).unwrap()
}

#[test]
fn every_kind_reads_back() {
    let mut encoded = vec![tag(0, ValueKind::U64)];
    encoded.extend_from_slice(&u64::MAX.to_le_bytes());
    encoded.push(tag(1, ValueKind::I64));
    encoded.extend_from_slice(&(-5_i64).to_le_bytes());
    encoded.push(tag(2, ValueKind::F64));
    encoded.extend_from_slice(&0.25_f64.to_le_bytes());
    encoded.extend_from_slice(&[tag(3, ValueKind::Bool), 1]);
    encoded.extend_from_slice(&[tag(4, ValueKind::Str), 6]);
    encoded.extend_from_slice(b"lane 3");
    encoded.extend_from_slice(&[tag(31, ValueKind::Bytes), 3, 1, 2, 3]);

    let got: Vec<Arg<'_>> = Args::new(&encoded).map(|a| a.unwrap()).collect();
    let want = [
        (0, Value::U64(u64::MAX)),
        (1, Value::I64(-5)),
        (2, Value::F64(0.25)),
        (3, Value::Bool(true)),
        (4, Value::Str("lane 3")),
        (31, Value::Bytes(&[1, 2, 3])),
    ]
    .map(|(field, value)| Arg { field, value });
    assert_eq!(got, want, "the arguments as written");
}

#[test]
fn long_text_reads_back_as_text() {
    let long = "a".repeat(300);
    let mut encoded = vec![tag(2, ValueKind::LongStr)];
    encoded.extend_from_slice(&300_u16.to_le_bytes());
    encoded.extend_from_slice(long.as_bytes());
    encoded.extend_from_slice(&[tag(3, ValueKind::Bool), 1]);
    let got: Vec<Arg<'_>> = Args::new(&encoded).map(|a| a.unwrap()).collect();
    let want = [(2, Value::Str(long.as_str())), (3, Value::Bool(true))].map(|(field, value)| Arg { field, value });
    assert_eq!(got, want, "the text whole, and the argument after it");

    let (cut, _) = encoded.split_at(100);
    assert!(
        matches!(Args::new(cut).next(), Some(Err(_))),
        "a text cut short is an error"
    );
}

#[test]
fn kinds_round_trip_their_codes() {
    let kinds = [
        ValueKind::U64,
        ValueKind::I64,
        ValueKind::F64,
        ValueKind::Bool,
        ValueKind::Str,
        ValueKind::Bytes,
        ValueKind::LongStr,
    ];
    for kind in kinds {
        assert_eq!(ValueKind::from_code(kind.code()), Some(kind), "{kind:?}");
    }
    assert_eq!(ValueKind::from_code(7), None, "7 is no kind");
    let last = u8::try_from(FIELDS_MAX - 1).unwrap();
    assert_eq!(ValueKind::Bytes.tag(last), Some(0b1111_1101), "the last field");
    assert_eq!(ValueKind::U64.tag(last + 1), None, "past FIELDS_MAX");
}

#[test]
fn broken_arguments_end_with_an_error() {
    let encoded = [tag(0, ValueKind::Bool), 0, 0b0000_0111];
    let mut args = Args::new(&encoded);
    assert_eq!(
        args.next(),
        Some(Ok(Arg {
            field: 0,
            value: Value::Bool(false)
        })),
        "the argument before"
    );
    assert_eq!(
        args.next(),
        Some(Err(ArgsError::UnknownKind { tag: 7 })),
        "an unknown kind"
    );
    assert_eq!(args.next(), None, "and nothing after it");

    let cut = [tag(0, ValueKind::U64), 1, 2];
    assert_eq!(
        Args::new(&cut).next(),
        Some(Err(ArgsError::Truncated)),
        "a number cut short"
    );
    let cut = [tag(0, ValueKind::Str), 4, b'a'];
    assert_eq!(
        Args::new(&cut).next(),
        Some(Err(ArgsError::Truncated)),
        "text cut short"
    );

    let bad = [tag(0, ValueKind::Str), 1, 0xff];
    assert!(
        matches!(Args::new(&bad).next(), Some(Err(ArgsError::NotUtf8(_)))),
        "text that is not UTF-8"
    );
}

#[test]
fn encoded_gives_what_is_not_read_yet() {
    let second = [tag(1, ValueKind::Str), 2, b'o', b'k'];
    let mut encoded = vec![tag(0, ValueKind::Bool), 1];
    encoded.extend_from_slice(&second);
    let mut args = Args::new(&encoded);
    assert_eq!(args.encoded(), encoded.as_slice(), "all of them before the first read");
    args.next();
    assert_eq!(args.encoded(), second, "the rest after one");
}
