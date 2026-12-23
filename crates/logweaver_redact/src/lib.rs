//! Private values replaced for a reader who may not see them, or for an export of a run.
//!
//! [`Policy`] says what a private value becomes: kept, its shape, its hash under the export's key, or dropped. A
//! secret value is hidden by every policy. No I/O, no std.

#![no_std]

use core::fmt;

use logweaver_core::{Arg, Args, ArgsError, FIELDS_MAX, Privacy, SECRET_SHOWN, Shape, Value, ValueKind};

/// Bytes of an [`ExportKey`].
pub const EXPORT_KEY_LEN: usize = 32;

/// Bytes of a [`ValueHash`]: enough that two values of one export do not share a hash by chance.
pub const VALUE_HASH_LEN: usize = 8;

/// The key of one export, which its value hashes are made with.
///
/// Take it from the operating system's random bytes, anew for each export, and drop it with the export done. Never
/// write it beside the hashes: whoever holds it can hash a guessed value and look for it.
#[derive(Clone)]
pub struct ExportKey([u8; EXPORT_KEY_LEN]);

impl ExportKey {
    /// The key of random bytes `bytes`.
    pub const fn new(bytes: [u8; EXPORT_KEY_LEN]) -> Self {
        Self(bytes)
    }
}

/// Hides the key.
impl fmt::Debug for ExportKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ExportKey(..)")
    }
}

/// A value's hash under an [`ExportKey`].
///
/// Equal values of one kind have the same hash within an export, whatever their fields, and unrelated ones across
/// exports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ValueHash([u8; VALUE_HASH_LEN]);

impl ValueHash {
    /// The hash of `value` under `key`: BLAKE3's keyed hash of its kind's code and its bytes, cut to its first bytes.
    pub fn of(value: Value<'_>, key: &ExportKey) -> Self {
        let mut hasher = blake3::Hasher::new_keyed(&key.0);
        let mut put = |kind: ValueKind, bytes: &[u8]| {
            hasher.update(&[kind.code()]).update(bytes);
        };
        match value {
            Value::U64(n) => put(ValueKind::U64, &n.to_le_bytes()),
            Value::I64(n) => put(ValueKind::I64, &n.to_le_bytes()),
            Value::F64(x) => put(ValueKind::F64, &x.to_le_bytes()),
            Value::Bool(b) => put(ValueKind::Bool, &[u8::from(b)]),
            Value::Str(text) => put(ValueKind::Str, text.as_bytes()),
            Value::Bytes(bytes) => put(ValueKind::Bytes, bytes),
        }
        let mut cut = [0; VALUE_HASH_LEN];
        for (to, from) in cut.iter_mut().zip(hasher.finalize().as_bytes()) {
            *to = *from;
        }
        Self(cut)
    }

    /// Its bytes.
    pub const fn bytes(self) -> [u8; VALUE_HASH_LEN] {
        self.0
    }
}

/// Shows the hash as `<hash 9f86d081884c7d65>`.
impl fmt::Display for ValueHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<hash ")?;
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))?;
        f.write_str(">")
    }
}

/// What takes the place of a private value.
///
/// Plain values are kept and secret ones are hidden under every policy.
///
/// ```
/// use logweaver_core::{Privacy, Value};
/// use logweaver_redact::Policy;
///
/// let path = Value::Str("a/b.txt");
/// assert_eq!(Policy::Shape.redact(Privacy::Private, path).to_string(), "<text, 7 bytes>");
/// assert_eq!(Policy::Keep.redact(Privacy::Secret, path).to_string(), "<secret>");
/// ```
#[derive(Clone, Debug)]
pub enum Policy {
    /// The value itself: the reader may see private values.
    Keep,
    /// Its [`Shape`].
    Shape,
    /// Its [`ValueHash`] under the export's key: equal values stay recognizable as equal, inside this export only.
    Hash(ExportKey),
    /// Nothing: the field is left out.
    Drop,
}

impl Policy {
    /// `value` of a field marked `privacy`, as this policy lets it through.
    pub fn redact<'a>(&self, privacy: Privacy, value: Value<'a>) -> Redacted<'a> {
        match (privacy.of(value), self) {
            (Privacy::Plain, _) | (Privacy::Private, Self::Keep) => Redacted::Kept(value),
            (Privacy::Private | Privacy::Unmarked, Self::Hash(key)) => Redacted::Hash(ValueHash::of(value, key)),
            (Privacy::Private | Privacy::Unmarked, Self::Drop) => Redacted::Dropped,
            (Privacy::Private | Privacy::Unmarked, Self::Keep | Self::Shape) => Redacted::Shape(Shape::of(value)),
            // A mark of a later version may hide more than any this one knows
            (Privacy::Secret | Privacy::Unknown(_), _) => Redacted::Secret,
        }
    }

    /// The arguments `args` of a record, as this policy lets them through; `privacy` gives the mark of a field by its
    /// index, `None` past the callsite's last.
    ///
    /// Each secret field follows as [`Redacted::Secret`]: the record holds no argument of it. So does each field with
    /// a mark of a later version. An argument of a field the callsite does not declare is private.
    ///
    /// ```
    /// use logweaver_core::{Args, FieldDef, ArgKind, Privacy};
    /// use logweaver_redact::Policy;
    ///
    /// let fields = [
    ///     FieldDef { name: "bytes", kind: ArgKind::U64, privacy: Privacy::Unmarked },
    ///     FieldDef { name: "token", kind: ArgKind::Str, privacy: Privacy::Secret },
    /// ];
    /// let encoded = [0, 7, 0, 0, 0, 0, 0, 0, 0];
    /// let privacy = |field: u8| fields.get(usize::from(field)).map(|f| f.privacy);
    /// let shown: Vec<String> = Policy::Shape
    ///     .args(Args::new(&encoded), privacy)
    ///     .map(|arg| arg.map(|(field, value)| format!("{field} {value}")))
    ///     .collect::<Result<_, _>>()?;
    /// assert_eq!(shown, ["0 7", "1 <secret>"]);
    /// # Ok::<(), logweaver_core::ArgsError>(())
    /// ```
    pub fn args<'a>(
        &'a self,
        args: Args<'a>,
        privacy: impl Fn(u8) -> Option<Privacy> + Copy + 'a,
    ) -> impl Iterator<Item = Result<(u8, Redacted<'a>), ArgsError>> + 'a {
        let is_secret = move |field: u8| matches!(privacy(field), Some(Privacy::Secret | Privacy::Unknown(_)));
        let set = args.filter(move |arg| !matches!(arg, Ok(Arg { field, .. }) if is_secret(*field)));
        let set = set.map(move |arg| {
            arg.map(|Arg { field, value }| {
                let mark = privacy(field).unwrap_or(Privacy::Private);
                (field, self.redact(mark, value))
            })
        });
        let secrets = (0_u8..).take(FIELDS_MAX).filter(move |&field| is_secret(field));
        set.chain(secrets.map(|field| Ok((field, Redacted::Secret))))
    }
}

/// A value as a [`Policy`] lets it through.
///
/// Shown as text it is the value, its shape, its hash or `<secret>`; one left out shows as nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Redacted<'a> {
    /// The value itself.
    Kept(Value<'a>),
    /// A private value's shape.
    Shape(Shape),
    /// A private value's hash.
    Hash(ValueHash),
    /// A private value left out.
    Dropped,
    /// A secret field: its value was never written.
    Secret,
}

impl fmt::Display for Redacted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Kept(value) => value.fmt(f),
            Self::Shape(shape) => shape.fmt(f),
            Self::Hash(hash) => hash.fmt(f),
            Self::Dropped => Ok(()),
            Self::Secret => f.write_str(SECRET_SHOWN),
        }
    }
}
