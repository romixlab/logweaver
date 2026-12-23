//! Private values under each policy: kept, dropped, hashed or shown as a shape; a secret under none.

use logweaver_core::{Args, ArgsError, Privacy, Value, ValueKind};
use logweaver_redact::{ExportKey, Policy, Redacted, ValueHash};

/// Every kind of value.
const VALUES: [Value<'static>; 6] = [
    Value::U64(7),
    Value::I64(7),
    Value::F64(7.0),
    Value::Bool(true),
    Value::Str("a name"),
    Value::Bytes(b"a name"),
];

fn key(byte: u8) -> ExportKey {
    ExportKey::new([byte; logweaver_redact::EXPORT_KEY_LEN])
}

/// Each policy.
fn policies() -> [Policy; 4] {
    [Policy::Keep, Policy::Shape, Policy::Hash(key(1)), Policy::Drop]
}

/// Each value of [`VALUES`] in a field marked `privacy`, as `policy` shows it.
fn shown(policy: &Policy, privacy: Privacy) -> [String; 6] {
    VALUES.map(|value| policy.redact(privacy, value).to_string())
}

#[test]
fn each_policy_replaces_a_private_value() {
    let shapes = [
        "<number>",
        "<number>",
        "<number>",
        "<bool>",
        "<text, 6 bytes>",
        "<binary, 6 bytes>",
    ];
    assert_eq!(shown(&Policy::Shape, Privacy::Private), shapes, "kind and length alone");
    assert_eq!(shown(&Policy::Drop, Privacy::Private), [""; 6], "nothing");
    let kept = ["7", "7", "7", "true", "a name", "0x61206e616d65"];
    assert_eq!(
        shown(&Policy::Keep, Privacy::Private),
        kept,
        "for a reader who may see them"
    );
    for hash in shown(&Policy::Hash(key(1)), Privacy::Private) {
        assert!(hash.starts_with("<hash ") && hash.len() == 23, "16 hex digits: {hash}");
    }
}

#[test]
fn a_plain_value_is_kept_and_a_secret_hidden_under_every_policy() {
    for policy in policies() {
        for value in VALUES {
            assert_eq!(
                policy.redact(Privacy::Plain, value),
                Redacted::Kept(value),
                "{policy:?}"
            );
            for hidden in [Privacy::Secret, unknown()] {
                assert_eq!(policy.redact(hidden, value), Redacted::Secret, "{policy:?}");
            }
        }
    }
}

/// A mark this version does not know, as a later one may save it.
#[cfg(test)]
fn unknown() -> Privacy {
    use shrink_wrap::prelude::*;
    let later = Privacy::from_ww_bytes(&[0xf0]).unwrap();
    assert!(matches!(later, Privacy::Unknown(_)), "{later:?}");
    later
}

#[test]
fn an_unmarked_field_hides_its_text_and_bytes() {
    let want = ["7", "7", "7", "true", "<text, 6 bytes>", "<binary, 6 bytes>"];
    assert_eq!(shown(&Policy::Shape, Privacy::Unmarked), want);
}

#[test]
fn equal_values_link_inside_an_export_and_never_across() {
    let name = Value::Str("a name");
    let here = ValueHash::of(name, &key(1));
    assert_eq!(here, ValueHash::of(name, &key(1)), "one key, one hash");
    assert_ne!(here, ValueHash::of(Value::Str("a namf"), &key(1)), "another value");
    assert_ne!(here, ValueHash::of(name, &key(2)), "another export");
    let mut hashes = VALUES.map(|value| ValueHash::of(value, &key(1)));
    hashes.sort_unstable();
    assert!(
        hashes.windows(2).all(|pair| pair.first() != pair.last()),
        "a value of another kind is another value: {hashes:?}"
    );
}

#[test]
fn a_key_does_not_show_itself() {
    assert_eq!(format!("{:?}", Policy::Hash(key(0xab))), "Hash(ExportKey(..))");
}

/// The privacy of three fields: unmarked, secret and private.
fn privacy(field: u8) -> Option<Privacy> {
    [Privacy::Unmarked, Privacy::Secret, Privacy::Private]
        .get(usize::from(field))
        .copied()
}

#[cfg(test)]
fn text(field: u8, text: &str) -> Vec<u8> {
    let mut encoded = vec![ValueKind::Str.tag(field).unwrap(), u8::try_from(text.len()).unwrap()];
    encoded.extend_from_slice(text.as_bytes());
    encoded
}

#[test]
fn a_records_arguments_go_through_the_policy() {
    // A writer drops the secret one; a record that holds it all the same shows nothing of it
    let encoded = [text(0, "abc"), text(1, "hunter2"), text(2, "de"), text(7, "f")].concat();
    let shape = Policy::Shape;
    let got: Vec<(u8, String)> = shape
        .args(Args::new(&encoded), privacy)
        .map(|arg| arg.unwrap())
        .map(|(field, value)| (field, value.to_string()))
        .collect();
    let want = [
        (0, "<text, 3 bytes>"),
        (2, "<text, 2 bytes>"),
        (7, "<text, 1 bytes>"),
        (1, "<secret>"),
    ]
    .map(|(field, shown)| (field, shown.to_owned()));
    assert_eq!(got, want, "an undeclared field is private; the secret is named once");
}

#[test]
fn a_field_of_an_unknown_mark_is_named_once_with_and_without_an_argument() {
    let later = unknown();
    let privacy = |field: u8| [Privacy::Plain, later].get(usize::from(field)).copied();
    let without = text(0, "abc");
    let with = [text(0, "abc"), text(1, "hunter2")].concat();
    for encoded in [without, with] {
        for policy in policies() {
            let got: Vec<_> = policy.args(Args::new(&encoded), privacy).collect();
            let want = [Ok((0, Redacted::Kept(Value::Str("abc")))), Ok((1, Redacted::Secret))];
            assert_eq!(got, want, "{policy:?}");
        }
    }
}

#[test]
fn broken_arguments_give_their_error() {
    let mut encoded = text(0, "abc");
    encoded.truncate(3);
    let shape = Policy::Shape;
    let got: Vec<_> = shape.args(Args::new(&encoded), privacy).collect();
    assert_eq!(got, [Err(ArgsError::Truncated), Ok((1, Redacted::Secret))]);
}
