//! The callsite definitions of a run: what names its marks and their fields.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_store::describe::track_def_id;
use eventfull_store::{ChainReader, PieceSources, StoreError};
use eventfull_time::Tick;
use exact_units::{Count, units};
use logweaver::tracks;
use logweaver_answer::{Field, Gap, Shown, Sight};
use logweaver_core::{Args, CallsiteDefOwned, CallsiteId, Piece, Value, pieces};
use logweaver_redact::{Policy, Redacted};
use shrink_wrap::prelude::*;

/// Callsite definitions read from one run at most: a run past it names its other marks by number only.
pub(crate) const CALLSITES_MAX: usize = 1 << 16;

/// The callsite definitions of one run, by number.
#[derive(Clone, Debug, Default)]
pub(crate) struct Sites {
    by_id: BTreeMap<u32, Arc<CallsiteDefOwned>>,
    /// The track held no definition that is left out.
    whole: bool,
    /// How many definitions were read and how many there are, when [`CALLSITES_MAX`] left some out.
    cut: Option<[Count<units::Item, u64>; 2]>,
}

impl Sites {
    /// The definitions in force at the end of `chain`'s callsite track, up to [`CALLSITES_MAX`]; none when it has no
    /// such track.
    ///
    /// Each piece of a run carries every definition put before it, so pieces whose earlier pieces are gone still
    /// name their marks. A definition that does not decode is left out: its marks have no definition.
    pub(crate) fn read<P: PieceSources>(chain: &ChainReader<P>) -> Result<Self, StoreError> {
        let described = chain.described();
        let def = described.tracks.values().find(|d| d.label == tracks::CALLSITES);
        let Some(track) = def.map(track_def_id) else {
            return Ok(Self::default());
        };
        let Some(keys) = chain.keys_at(track, Tick(i64::MAX), b"")? else {
            return Ok(Self::default());
        };
        Ok(Self::of(
            keys.keys.values().map(|put| put.value.as_slice()),
            CALLSITES_MAX,
        ))
    }

    /// The definitions `saved` holds, `max` of them at most.
    fn of<'a>(saved: impl ExactSizeIterator<Item = &'a [u8]>, max: usize) -> Self {
        let count = |n: usize| Count::new(u64::try_from(n).unwrap_or(u64::MAX));
        let held = saved.len();
        let by_id: BTreeMap<_, _> = saved
            .take(max)
            .filter_map(|def| CallsiteDefOwned::from_ww_bytes_owned(def).ok())
            .map(|def| (def.id.get(), Arc::new(def)))
            .collect();
        Self {
            whole: by_id.len() == held,
            cut: (held > max).then(|| [count(max), count(held)]),
            by_id,
        }
    }

    /// The gap of the definitions of `run` that [`CALLSITES_MAX`] left out; `None` when it left out none.
    pub(crate) fn cut(&self, run: &str) -> Option<Gap> {
        self.cut.map(|[read, held]| Gap::Cut {
            what: format!("callsite definitions of {run} read"),
            given: read,
            of: Some(held),
        })
    }

    /// Whether every definition of the track is there.
    pub(crate) const fn whole(&self) -> bool {
        self.whole
    }

    /// The definitions, by number.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Arc<CallsiteDefOwned>> {
        self.by_id.values()
    }

    /// The definition of callsite `id`.
    pub(crate) fn get(&self, id: CallsiteId) -> Option<&Arc<CallsiteDefOwned>> {
        self.by_id.get(&id.get())
    }
}

/// The raw value of field `name` among `args`, the arguments of a mark of callsite `def`, a private one too; `None`
/// when the callsite has no such field or the mark no such argument.
pub(crate) fn field<'a>(def: &CallsiteDefOwned, args: &'a [u8], name: &str) -> Option<Value<'a>> {
    let index = def.fields.iter().position(|f| f.name == name)?;
    let index = u8::try_from(index).ok()?;
    Args::new(args)
        .map_while(Result::ok)
        .find(|a| a.field == index)
        .map(|a| a.value)
}

/// The value of field `name` among `args`, the arguments of a mark of callsite `def`, as `policy` lets it through;
/// `None` when the callsite has no such field or the mark no such argument.
///
/// A secret field is [`Redacted::Secret`] in every mark: none holds an argument of it.
pub(crate) fn redacted<'a>(
    def: &CallsiteDefOwned,
    args: &'a [u8],
    name: &str,
    policy: &Policy,
) -> Option<Redacted<'a>> {
    let privacy = def.fields.iter().find(|f| f.name == name)?.privacy;
    if privacy.is_secret() {
        return Some(Redacted::Secret);
    }
    field(def, args, name).map(|value| policy.redact(privacy, value))
}

/// `message` with each field in braces replaced by its text, which `text` gives; one it has no text for stays.
fn compose(message: &str, text: impl Fn(&str) -> Option<String>) -> String {
    let mut whole = String::new();
    for piece in pieces(message) {
        match piece {
            Piece::Text(t) => whole.push_str(t),
            Piece::Field(name) => {
                if let Some(value) = text(name) {
                    whole.push_str(&value);
                } else {
                    whole.push('{');
                    whole.push_str(name);
                    whole.push('}');
                }
            }
        }
    }
    whole
}

/// A mark's message and fields as a policy lets them through.
pub(crate) struct Redaction<'a> {
    /// The message, empty when the callsite has none. A field without a value stays in braces.
    pub(crate) message: String,
    /// The fields the mark has an argument for and its secret ones, in the callsite's order, those the policy drops
    /// left out.
    pub(crate) fields: Vec<(&'a str, Redacted<'a>)>,
    /// Every argument decoded and has a declared field.
    pub(crate) whole: bool,
}

/// What `policy` lets through of a mark of callsite `def` with arguments `args`: the privacy of each field decides,
/// and the message is put together from the values let through.
pub(crate) fn redact<'a>(def: &'a CallsiteDefOwned, args: &'a [u8], policy: &'a Policy) -> Redaction<'a> {
    let privacy = move |field: u8| def.fields.get(usize::from(field)).map(|declared| declared.privacy);
    let mut whole = true;
    let mut values = Vec::new();
    for arg in policy.args(Args::new(args), privacy) {
        match arg {
            // The definition has no name for it
            Ok((field, _)) if usize::from(field) >= def.fields.len() => whole = false,
            Ok((_, Redacted::Dropped)) => {}
            Ok(arg) => values.push(arg),
            Err(_) => whole = false,
        }
    }
    let fields: Vec<(&str, Redacted<'_>)> = (0_u8..=u8::MAX)
        .zip(def.fields.iter())
        .filter_map(|(index, declared)| {
            let (_, value) = values.iter().find(|(field, _)| *field == index)?;
            Some((declared.name.as_str(), *value))
        })
        .collect();
    let message = compose(&def.message, |name| {
        let (_, value) = fields.iter().find(|(field, _)| *field == name)?;
        Some(value.to_string())
    });
    Redaction { message, fields, whole }
}

/// A mark's message and fields as an asker may see them.
pub(crate) struct Told {
    /// The message, or the callsite's name when it has none.
    pub(crate) message: String,
    /// The fields the mark has an argument for and its secret ones, in the callsite's order.
    pub(crate) fields: Vec<Field>,
    /// Every argument decoded and has a declared field.
    pub(crate) whole: bool,
}

/// What an asker of `sight` sees of a mark of callsite `def` with arguments `args`, see [`redact`].
pub(crate) fn told(def: &CallsiteDefOwned, args: &[u8], sight: Sight) -> Told {
    let policy = policy(sight);
    let Redaction { message, fields, whole } = redact(def, args, &policy);
    let field = |(name, value): &(&str, Redacted<'_>)| Field {
        name: (*name).to_owned(),
        value: shown(value),
    };
    Told {
        message: if def.message.is_empty() {
            def.name.clone()
        } else {
            message
        },
        fields: fields.iter().map(field).collect(),
        whole,
    }
}

/// What an asker of `sight` is let see. What is not known to be allowed is hidden.
fn policy(sight: Sight) -> Policy {
    match sight {
        Sight::Private => Policy::Keep,
        _ => Policy::Shape,
    }
}

fn shown(value: &Redacted<'_>) -> Shown {
    match value {
        Redacted::Kept(value) => Shown::Value(value.to_string()),
        hidden => Shown::Hidden(hidden.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use exact_units::Count;
    use logweaver_answer::{Gap, Shown, Sight};
    use logweaver_core::{
        ArgKind, CallsiteDefOwned, CallsiteId, FieldDefOwned, Level, MarkKind, Privacy, Value, ValueKind,
    };
    use shrink_wrap::prelude::*;

    use super::{Sites, compose, policy, shown, told};

    /// The definition of callsite `id`, whose one field is a plain text named `file`.
    fn copied(id: u32) -> CallsiteDefOwned {
        let file = FieldDefOwned {
            name: "file".to_owned(),
            kind: ArgKind::Str,
            privacy: Privacy::Plain,
        };
        CallsiteDefOwned {
            id: CallsiteId::new(id).unwrap(),
            name: "backup.copied".to_owned(),
            kind: MarkKind::Instant,
            level: Level::Info,
            target: "backup".to_owned(),
            file: "src/copy.rs".to_owned(),
            line: 7,
            message: "copied {file}".to_owned(),
            fields: MaxLen::new(vec![file]).unwrap(),
        }
    }

    /// The text `text` as an argument for field `field`.
    fn arg(field: u8, text: &str) -> Vec<u8> {
        let mut encoded = vec![ValueKind::Str.tag(field).unwrap(), u8::try_from(text.len()).unwrap()];
        encoded.extend_from_slice(text.as_bytes());
        encoded
    }

    #[test]
    fn an_argument_without_a_declared_field_is_told_and_not_shown() {
        let def = copied(1);
        let declared = told(&def, &arg(0, "a.txt"), Sight::Plain);
        assert_eq!((declared.message.as_str(), declared.whole), ("copied a.txt", true));

        let more = told(&def, &[arg(0, "a.txt"), arg(1, "b.txt")].concat(), Sight::Plain);
        assert_eq!((more.message.as_str(), more.whole), ("copied a.txt", false));
        assert_eq!(more.fields, declared.fields, "the declared field alone");
    }

    #[test]
    fn definitions_a_limit_leaves_out_are_a_gap() {
        let saved = [1, 2].map(|id| copied(id).to_ww_bytes_owned().unwrap());
        let of = |max| Sites::of(saved.iter().map(Vec::as_slice), max);
        let whole = of(2);
        assert_eq!((whole.whole(), whole.iter().count()), (true, 2), "a limit just met");
        assert_eq!(whole.cut("run 1 of backupd"), None);

        let cut = of(1);
        assert_eq!((cut.whole(), cut.iter().count()), (false, 1));
        let gap = Gap::Cut {
            what: "callsite definitions of run 1 of backupd read".to_owned(),
            given: Count::new(1),
            of: Some(Count::new(2)),
        };
        assert_eq!(cut.cut("run 1 of backupd"), Some(gap));
    }

    #[test]
    fn a_definition_that_does_not_decode_is_left_out_without_a_cut() {
        let sites = Sites::of([[].as_slice()].into_iter(), 1);
        assert_eq!((sites.whole(), sites.iter().count()), (false, 0));
        assert_eq!(sites.cut("run 1 of backupd"), None);
    }

    #[test]
    fn a_field_without_a_text_stays_in_braces() {
        let text = |name: &str| (name == "a").then(|| "1".to_owned());
        assert_eq!(compose("{a} of {b} {{c}}", text), "1 of {b} {c}");
    }

    #[test]
    fn privacy_and_sight_decide_what_is_shown() {
        let shown = |privacy, value, sight| shown(&policy(sight).redact(privacy, value));
        let is_shown = |privacy, value, sight| matches!(shown(privacy, value, sight), Shown::Value(_));
        let text = Value::Str("a name");
        assert!(is_shown(Privacy::Unmarked, Value::U64(7), Sight::Plain), "a number");
        assert!(!is_shown(Privacy::Unmarked, text, Sight::Plain), "an unmarked text");
        assert!(
            !is_shown(Privacy::Unmarked, Value::Bytes(b"ab"), Sight::Plain),
            "unmarked bytes"
        );
        assert!(
            is_shown(Privacy::Unmarked, text, Sight::Private),
            "a text to who may see it"
        );
        assert!(is_shown(Privacy::Plain, text, Sight::Plain), "a text marked plain");
        assert!(
            !is_shown(Privacy::Private, Value::U64(7), Sight::Plain),
            "a private number"
        );
        assert!(!is_shown(Privacy::Secret, Value::U64(7), Sight::Private), "a secret");
        assert_eq!(
            shown(Privacy::Secret, text, Sight::Private),
            Shown::Hidden("<secret>".to_owned())
        );
    }
}
