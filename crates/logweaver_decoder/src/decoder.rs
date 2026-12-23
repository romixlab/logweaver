//! The decoder of a run's marks: each named from a table of its run's callsites, its message put together with its
//! arguments.

use std::fmt::{self, Write as _};

use eventfull_view::Texts;
use eventfull_view::decode::{Decoder, Tooltip, float};
use logweaver_core::{
    Arg, Args, AsyncEnd, AsyncMarkItem, FieldDefOwned, Level, MarkItem, MarkKind, Piece, Privacy, SECRET_SHOWN, Value,
    pieces,
};
use shrink_wrap::prelude::*;

/// A callsite as a decoder reads it: from a run's definition, or from a live callsite of this process.
#[derive(Clone, Copy)]
pub(crate) struct Site<'a> {
    pub(crate) name: &'a str,
    pub(crate) kind: MarkKind,
    pub(crate) level: Level,
    pub(crate) target: &'a str,
    pub(crate) file: &'a str,
    pub(crate) line: u32,
    pub(crate) message: &'a str,
    pub(crate) fields: Fields<'a>,
}

/// A callsite's fields, by the index an argument's tag holds.
#[derive(Clone, Copy)]
pub(crate) enum Fields<'a> {
    /// As a run's definition holds them.
    Saved(&'a [FieldDefOwned]),
    /// As a live callsite of this process declares them.
    Live(&'static [logweaver_marks::Field]),
}

impl<'a> Fields<'a> {
    /// The name of the field an argument's tag numbers `field`; None past the last.
    fn name(self, field: u8) -> Option<&'a str> {
        let at = usize::from(field);
        match self {
            Self::Saved(f) => f.get(at).map(|f| f.name.as_str()),
            Self::Live(f) => f.get(at).map(|f| f.name),
        }
    }

    /// Whether the field an argument's tag numbers `field` is secret, or has a mark this version does not know.
    fn is_secret(self, field: u8) -> bool {
        let at = usize::from(field);
        let privacy = match self {
            Self::Saved(f) => f.get(at).map(|f| f.privacy),
            Self::Live(f) => f.get(at).map(|f| f.privacy),
        };
        privacy.is_some_and(Privacy::is_secret)
    }

    /// The names of the secret fields, in order: a mark holds no argument of them.
    fn secrets(self) -> impl Iterator<Item = &'a str> {
        let fields = (0_u8..).map_while(move |field| Some((field, self.name(field)?)));
        fields.filter_map(move |(field, name)| self.is_secret(field).then_some(name))
    }
}

/// The callsites a decoder names marks from, by the number a mark's item holds.
pub(crate) trait Table: Send + Sync {
    /// The callsite numbered `id`; None for a number the table does not hold.
    fn site(&self, id: u32) -> Option<Site<'_>>;
}

/// A run's marks, each named from its callsite in `table`: the items of its threads' lanes.
///
/// Its labels, longest first: the message put together with the arguments and the fields it does not place
/// (`read 7 bytes lane=3`), the message alone, and the callsite's name where the message is not the name. A mark
/// without a message is its name and its fields. A secret field, whose value no run holds, reads `<secret>`. Its colour category is its level. Nothing it writes allocates once
/// the buffers given have grown.
pub(crate) struct Marks<T> {
    pub(crate) table: T,
}

/// A run's async spans, named and coloured as [`Marks`] are: the items of its async lanes.
///
/// The tooltip adds the thread that opened the span and how it came to its end.
pub(crate) struct AsyncMarks<T> {
    pub(crate) marks: Marks<T>,
}

impl<T: Table> Marks<T> {
    fn item_labels(&self, item: &MarkItem<'_>, digits: u8, out: &mut Texts) {
        let id = item.callsite.get();
        let Some(site) = self.table.site(id) else {
            out.list_fmt(format_args!("callsite {id}"));
            return;
        };
        let args = item.args.as_slice();
        if unplaced(site, args).next().is_some() || unplaced_secrets(site).next().is_some() {
            out.list_fmt(format_args!("{}", full(site, args, digits)));
        }
        out.list_fmt(format_args!("{}", said(site, args, digits)));
        if !site.message.is_empty() && site.message != site.name {
            out.list_str(site.name);
        }
    }

    fn item_category(&self, item: &MarkItem<'_>) -> Option<u8> {
        let site = self.table.site(item.callsite.get())?;
        Some(site.level.rank().saturating_sub(1))
    }

    fn item_tooltip(&self, item: &MarkItem<'_>, digits: u8, out: &mut Tooltip) {
        let id = item.callsite.get();
        let args = item.args.as_slice();
        let site = self.table.site(id);
        match site {
            Some(site) => site_lines(site, args, digits, out),
            None => out.line("callsite", format_args!("{id}, not defined in its run")),
        }
        for arg in Args::new(args) {
            match arg {
                Ok(arg) if site.is_some_and(|s| s.fields.is_secret(arg.field)) => {}
                Ok(arg) => match site.and_then(|s| s.fields.name(arg.field)) {
                    Some(name) => out.line(name, format_args!("{}", shown(arg.value, digits))),
                    None => out.line_fmt(
                        format_args!("field {}", arg.field),
                        format_args!("{}", shown(arg.value, digits)),
                    ),
                },
                Err(e) => {
                    out.line("arguments", format_args!("{e}"));
                    break;
                }
            }
        }
        for name in site.into_iter().flat_map(|s| s.fields.secrets()) {
            out.line(name, format_args!("{SECRET_SHOWN}"));
        }
        out.line("seq", format_args!("{}", item.seq.get()));
        if let Some(cause) = item.cause {
            out.line(
                "cause",
                format_args!("thread {} seq {}", cause.thread.get(), cause.seq.get()),
            );
        }
        if item.args_lost {
            out.line("arguments lost", format_args!("one did not fit the capture's buffer"));
        }
    }
}

impl<T: Table> Decoder for Marks<T> {
    fn labels(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Texts) {
        match MarkItem::from_ww_bytes(payload) {
            Ok(item) => self.item_labels(&item, digits, out),
            Err(_not_a_mark) => out.list_str(NOT_A_MARK),
        }
    }

    fn category(&self, payload: &[u8], _flags: u32) -> Option<u8> {
        self.item_category(&MarkItem::from_ww_bytes(payload).ok()?)
    }

    fn tooltip(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Tooltip) {
        match MarkItem::from_ww_bytes(payload) {
            Ok(item) => self.item_tooltip(&item, digits, out),
            Err(_not_a_mark) => not_a_mark(payload, out),
        }
    }
}

impl<T: Table> Decoder for AsyncMarks<T> {
    fn labels(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Texts) {
        match AsyncMarkItem::from_ww_bytes(payload) {
            Ok(item) => self.marks.item_labels(&item.mark, digits, out),
            Err(_not_a_mark) => out.list_str(NOT_A_MARK),
        }
    }

    fn category(&self, payload: &[u8], _flags: u32) -> Option<u8> {
        self.marks
            .item_category(&AsyncMarkItem::from_ww_bytes(payload).ok()?.mark)
    }

    fn tooltip(&self, payload: &[u8], _flags: u32, digits: u8, out: &mut Tooltip) {
        let Ok(item) = AsyncMarkItem::from_ww_bytes(payload) else {
            not_a_mark(payload, out);
            return;
        };
        self.marks.item_tooltip(&item.mark, digits, out);
        out.line("opened by", format_args!("thread {}", item.thread.get()));
        let end = match item.end {
            AsyncEnd::Ended => "ended",
            AsyncEnd::Dropped => "dropped before its end",
            AsyncEnd::Open => "still open when the run finished",
            AsyncEnd::Unknown(_) => "unknown to this version",
        };
        out.line("end", format_args!("{end}"));
    }
}

/// The label of an item that is no mark.
const NOT_A_MARK: &str = "not a mark";

fn not_a_mark(payload: &[u8], out: &mut Tooltip) {
    out.line("payload", format_args!("{NOT_A_MARK}, {} bytes", payload.len()));
}

/// The lines of a mark's callsite: its name, message, level and place.
fn site_lines(site: Site<'_>, args: &[u8], digits: u8, out: &mut Tooltip) {
    let kind = match site.kind {
        MarkKind::Span => "span",
        MarkKind::Instant => "instant",
        MarkKind::Unknown(_) => "mark",
    };
    out.line(kind, format_args!("{}", site.name));
    if !site.message.is_empty() {
        out.line("message", format_args!("{}", said(site, args, digits)));
    }
    out.line("level", format_args!("{}", site.level));
    if !site.target.is_empty() {
        out.line("target", format_args!("{}", site.target));
    }
    if !site.file.is_empty() {
        out.line("at", format_args!("{}:{}", site.file, site.line));
    }
}

/// The value of the argument of field `name` in `args`; None when the mark has none.
fn value_of<'a>(site: Site<'_>, args: &'a [u8], name: &str) -> Option<Value<'a>> {
    Args::new(args)
        .map_while(Result::ok)
        .find(|a| site.fields.name(a.field) == Some(name))
        .map(|a| a.value)
}

/// Whether the message of `site` places field `name`.
fn places(site: Site<'_>, name: &str) -> bool {
    pieces(site.message).any(|p| p == Piece::Field(name))
}

/// The arguments of `args` whose field the message does not place, in order; none of a secret field.
fn unplaced<'a>(site: Site<'a>, args: &'a [u8]) -> impl Iterator<Item = Arg<'a>> + 'a {
    Args::new(args)
        .map_while(Result::ok)
        .filter(move |a| !site.fields.is_secret(a.field))
        .filter(move |a| site.fields.name(a.field).is_none_or(|name| !places(site, name)))
}

/// The names of the secret fields of `site` its message does not place, in order.
fn unplaced_secrets(site: Site<'_>) -> impl Iterator<Item = &str> {
    site.fields.secrets().filter(move |name| !places(site, name))
}

/// The mark's message put together with its arguments; its callsite's name when it has none. A placeholder whose
/// field the mark has no argument for stays as written; a secret field's reads `<secret>`.
fn said<'a>(site: Site<'a>, args: &'a [u8], digits: u8) -> impl fmt::Display + 'a {
    fmt::from_fn(move |f| {
        if site.message.is_empty() {
            return f.write_str(site.name);
        }
        for piece in pieces(site.message) {
            match piece {
                Piece::Text(text) => f.write_str(text)?,
                Piece::Field(name) if site.fields.secrets().any(|secret| secret == name) => {
                    f.write_str(SECRET_SHOWN)?;
                }
                Piece::Field(name) => match value_of(site, args, name) {
                    Some(value) => write!(f, "{}", shown(value, digits))?,
                    None => write!(f, "{{{name}}}")?,
                },
            }
        }
        Ok(())
    })
}

/// [said] and each argument it does not place, as `name=value`; then the secret fields.
fn full<'a>(site: Site<'a>, args: &'a [u8], digits: u8) -> impl fmt::Display + 'a {
    fmt::from_fn(move |f| {
        write!(f, "{}", said(site, args, digits))?;
        for arg in unplaced(site, args) {
            match site.fields.name(arg.field) {
                Some(name) => write!(f, " {name}={}", shown(arg.value, digits))?,
                None => write!(f, " #{}={}", arg.field, shown(arg.value, digits))?,
            }
        }
        for name in unplaced_secrets(site) {
            write!(f, " {name}={SECRET_SHOWN}")?;
        }
        Ok(())
    })
}

/// An argument's value as text: a float to `digits` significant digits, bytes in hex.
fn shown(value: Value<'_>, digits: u8) -> impl fmt::Display + '_ {
    fmt::from_fn(move |f| match value {
        Value::U64(v) => write!(f, "{v}"),
        Value::I64(v) => write!(f, "{v}"),
        Value::F64(v) => write!(f, "{}", float(v, digits)),
        Value::Bool(v) => write!(f, "{v}"),
        Value::Str(v) => f.write_str(v),
        Value::Bytes(v) => {
            for (i, b) in v.iter().enumerate() {
                if i > 0 {
                    f.write_char(' ')?;
                }
                write!(f, "{b:02X}")?;
            }
            Ok(())
        }
    })
}

#[cfg(test)]
mod tests {
    use eventfull_view::Texts;
    use eventfull_view::decode::{Decoder, Tooltip};
    use logweaver_core::{ArgKind, CallsiteId, FieldDefOwned, Level, MarkItemOwned, MarkKind, Privacy, ValueKind};
    use shrink_wrap::prelude::*;

    use super::{Fields, Marks, Site, Table};

    struct One(Vec<FieldDefOwned>);

    impl Table for One {
        fn site(&self, id: u32) -> Option<Site<'_>> {
            (id == 1).then(|| Site {
                name: "store.write",
                kind: MarkKind::Instant,
                level: Level::Error,
                target: "",
                file: "",
                line: 0,
                message: "wrote {piece} to {lane}",
                fields: Fields::Saved(&self.0),
            })
        }
    }

    fn marks() -> Marks<One> {
        let field = |name: &str| FieldDefOwned {
            name: name.to_owned(),
            kind: ArgKind::Any,
            privacy: Privacy::Unmarked,
        };
        Marks {
            table: One(vec![field("piece"), field("key"), field("ratio")]),
        }
    }

    /// A mark of callsite `id` with `args`, each a field index, a kind and its value's bytes.
    fn mark(id: u32, args: &[(u8, ValueKind, &[u8])]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (field, kind, value) in args {
            bytes.push(kind.tag(*field).unwrap());
            bytes.extend_from_slice(value);
        }
        MarkItemOwned {
            callsite: CallsiteId::new(id).unwrap(),
            seq: exact_units::Seq::new(0),
            cause: None,
            args_lost: true,
            args: bytes,
            trace: None,
        }
        .to_ww_bytes_owned()
        .unwrap()
    }

    fn labels(payload: &[u8]) -> Vec<String> {
        let mut texts = Texts::default();
        marks().labels(payload, 0, 3, &mut texts);
        texts.list(texts.list_since(0)).map(str::to_owned).collect()
    }

    /// A placeholder without an argument stays as written; fields the message does not place follow it, bytes in
    /// hex, floats to the digits asked for, a field the callsite does not declare by its index.
    #[test]
    fn a_mark_reads_its_message_and_the_fields_it_does_not_place() {
        let payload = mark(
            1,
            &[
                (0, ValueKind::U64, &7_u64.to_le_bytes()),
                (1, ValueKind::Bytes, &[2, 0xAB, 0x01]),
                (2, ValueKind::F64, &(2.0_f64 / 3.0).to_le_bytes()),
                (5, ValueKind::Bool, &[1]),
            ],
        );
        assert_eq!(
            labels(&payload),
            [
                "wrote 7 to {lane} key=AB 01 ratio=0.667 #5=true",
                "wrote 7 to {lane}",
                "store.write"
            ]
        );
        assert_eq!(marks().category(&payload, 0), Some(0), "an error");
        let mut tip = Tooltip::default();
        marks().tooltip(&payload, 0, 3, &mut tip);
        let lines: Vec<String> = tip
            .items()
            .flat_map(|i| i.lines().map(|(n, v)| format!("{n}: {v}")).collect::<Vec<_>>())
            .collect();
        for line in [
            "instant: store.write",
            "field 5: true",
            "arguments lost: one did not fit the capture's buffer",
        ] {
            assert!(lines.iter().any(|l| l == line), "{line} in {lines:?}");
        }
    }

    /// A callsite the run does not define shows its number; a payload that is no mark says so.
    #[test]
    fn an_unknown_callsite_or_payload_is_named_as_such() {
        assert_eq!(labels(&mark(9, &[])), ["callsite 9"]);
        assert_eq!(labels(&[0xFF; 3]), ["not a mark"]);
        assert_eq!(marks().category(&mark(9, &[]), 0), None);
    }

    /// No run holds a secret field's value: its place in the message and its name read `<secret>`, even were a mark
    /// to hold one.
    #[test]
    fn a_secret_field_reads_as_one() {
        let field = |name: &str, privacy| FieldDefOwned {
            name: name.to_owned(),
            kind: ArgKind::Any,
            privacy,
        };
        let marks = Marks {
            table: One(vec![
                field("piece", Privacy::Secret),
                field("lane", Privacy::Private),
                field("token", Privacy::Secret),
            ]),
        };
        let lane = (1, ValueKind::U64, &3_u64.to_le_bytes()[..]);
        let held = (2, ValueKind::U64, &4417_u64.to_le_bytes()[..]);
        for payload in [mark(1, &[lane]), mark(1, &[lane, held])] {
            let mut texts = Texts::default();
            marks.labels(&payload, 0, 3, &mut texts);
            let labels: Vec<&str> = texts.list(texts.list_since(0)).collect();
            assert_eq!(
                labels,
                [
                    "wrote <secret> to 3 token=<secret>",
                    "wrote <secret> to 3",
                    "store.write"
                ]
            );
            let mut tip = Tooltip::default();
            marks.tooltip(&payload, 0, 3, &mut tip);
            let lines: Vec<String> = tip
                .items()
                .flat_map(|i| i.lines().map(|(n, v)| format!("{n}: {v}")).collect::<Vec<_>>())
                .collect();
            for line in ["piece: <secret>", "lane: 3", "token: <secret>"] {
                assert!(lines.iter().any(|l| l == line), "{line} in {lines:?}");
            }
            assert!(!lines.iter().any(|l| l.contains("4417")), "{lines:?}");
        }
    }
}
