//! Who may see each field's values: the marks of the callsites with the application's rules by field name, and the
//! arguments a record is written with.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use logweaver_core::{FIELDS_MAX, Privacy, SECRET_SHOWN, Shape, Value, ValueKind};
use logweaver_marks::{Args, Callsite, CallsiteId, Field};
use shrink_wrap::prelude::*;

use crate::WriteError;

/// Rules that mark fields by their name, for callsites that cannot carry a mark.
///
/// A callsite of `tracing` or `log` has no place for a mark, so its fields are unmarked. A rule holds for each
/// unmarked field of exactly its name, in every callsite of the process. A mark at a callsite wins over a rule, except
/// that a rule [`Privacy::Secret`] always wins. The definitions in the run carry the outcome, and the echo follows it.
///
/// [`Self::field_in`] makes a rule for the callsites of one target alone. It wins over the rule of the name for all: a
/// program shows its own messages, say, and hides those of its dependencies.
///
/// Names match exactly: a rule on `password` does not find `Password` or `user.password`. A rule that finds no field
/// hides nothing: [`Logging::unmatched_rules`](crate::Logging::unmatched_rules) names those.
///
/// A rule finds fields, not text: a secret formatted into a message is part of the message. `tracing` and `log` name
/// that field `message`.
///
/// ```
/// use logweaver::PrivacyRules;
/// use logweaver_marks::Privacy;
///
/// let rules = PrivacyRules::new()
///     .field("password", Privacy::Secret)
///     .field("state", Privacy::Plain);
/// # let _ = rules;
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrivacyRules {
    by_name: BTreeMap<String, Privacy>,
    /// By the field's name, then the target.
    within: BTreeMap<String, BTreeMap<String, Privacy>>,
    texts: Option<TextRule>,
}

/// Rewrites a text: `None` leaves it as it is.
type Rewrite = dyn Fn(&str) -> Option<String> + Send + Sync;

/// The application's rule for the texts of records ([`PrivacyRules::texts`]).
#[derive(Clone)]
pub(crate) struct TextRule(Arc<Rewrite>);

impl TextRule {
    /// What the rule makes of `value`; `None` when it stays as it is, as every value but a text does.
    pub(crate) fn rewritten(&self, value: Value<'_>) -> Option<String> {
        match value {
            Value::Str(text) => (self.0)(text),
            _ => None,
        }
    }
}

impl std::fmt::Debug for TextRule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TextRule")
    }
}

/// The same rule, not one that does the same.
impl PartialEq for TextRule {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for TextRule {}

impl PrivacyRules {
    /// No rule.
    pub const fn new() -> Self {
        Self {
            by_name: BTreeMap::new(),
            within: BTreeMap::new(),
            texts: None,
        }
    }

    /// Marks the fields named `name` as `privacy`; it replaces an earlier rule of that name, but a rule
    /// [`Privacy::Secret`] stays.
    pub fn field(mut self, name: impl Into<String>, privacy: Privacy) -> Self {
        put(&mut self.by_name, name.into(), privacy);
        self
    }

    /// Marks the fields named `name` as `privacy` in the callsites of `target` and of the modules below it.
    ///
    /// `app` holds for `app` and `app::store`, not for `apple`. Of two targets that both hold, the longer one's rule
    /// counts. It replaces an earlier rule of that target and name, but a rule [`Privacy::Secret`] stays, and one that
    /// holds for a callsite wins over any other.
    ///
    /// ```
    /// use logweaver::PrivacyRules;
    /// use logweaver_marks::Privacy;
    ///
    /// // the app's messages are fixed texts; a dependency's may quote anything
    /// let rules = PrivacyRules::new().field_in("app", "message", Privacy::Plain);
    /// # let _ = rules;
    /// ```
    pub fn field_in(mut self, target: impl Into<String>, name: impl Into<String>, privacy: Privacy) -> Self {
        put(self.within.entry(name.into()).or_default(), target.into(), privacy);
        self
    }

    /// Gives every text of a record to `rewrite` before it is written or echoed: `Some` replaces it, `None` keeps it.
    ///
    /// Libraries format what they hold into their messages: an error of an HTTP client quotes the address with its key.
    /// No rule by name finds that. This one is the net below the marks and rules, not their replacement. It sees the
    /// texts of every field that is not secret, those marked [`Privacy::Plain`] too, on the thread that writes; so it is
    /// quick and logs nothing. It does not see bytes, field names or a message without arguments, which is source text.
    ///
    /// A text it makes longer than 65 535 bytes is left out, and the record says that it lost an argument. A second
    /// rule replaces the first.
    ///
    /// ```
    /// use logweaver::PrivacyRules;
    ///
    /// let rules = PrivacyRules::new().texts(|text| {
    ///     let (before, _) = text.split_once("token=")?;
    ///     Some(format!("{before}token=..."))
    /// });
    /// # let _ = rules;
    /// ```
    #[must_use]
    pub fn texts(mut self, rewrite: impl Fn(&str) -> Option<String> + Send + Sync + 'static) -> Self {
        self.texts = Some(TextRule(Arc::new(rewrite)));
        self
    }

    /// What holds for `field` of a callsite of `target`: its mark and the rules that find it together.
    fn resolve(&self, target: &str, field: &Field) -> Privacy {
        let mut rule = self.by_name.get(field.name).copied();
        if let Some(targets) = self.within.get(field.name) {
            // Two targets that both hold are one the start of the other, so the longer one comes later
            for (_, &within) in targets.iter().filter(|(rule_of, _)| covers(rule_of, target)) {
                if !rule.is_some_and(is_secret) {
                    rule = Some(within);
                }
            }
        }
        match (rule, field.privacy) {
            (Some(rule), _) if rule.is_secret() => Privacy::Secret,
            (Some(rule), Privacy::Unmarked) => rule,
            (_, marked) => marked,
        }
    }

    /// The rules by the names [`Unmatched`] gives.
    fn names(&self) -> impl Iterator<Item = String> {
        let within = self.within.iter();
        let within = within.flat_map(|(name, targets)| targets.keys().map(move |target| name_in(target, name)));
        self.by_name.keys().cloned().chain(within)
    }
}

/// Puts `privacy` at `key`, unless a rule [`Privacy::Secret`] is there.
fn put(rules: &mut BTreeMap<String, Privacy>, key: String, privacy: Privacy) {
    let rule = rules.entry(key).or_insert(privacy);
    if !rule.is_secret() {
        *rule = privacy;
    }
}

/// Whether a rule of target `rule` holds for `target`: the same one, or a module below it.
fn covers(rule: &str, target: &str) -> bool {
    target
        .strip_prefix(rule)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
}

/// How a rule of one target is named among those that matched nothing.
fn name_in(target: &str, name: &str) -> String {
    format!("{name} in {target}")
}

/// The names of the rules that matched no field yet: the writer takes them off, the guard of its logging reads them.
#[derive(Clone, Debug, Default)]
pub(crate) struct Unmatched(Arc<Mutex<BTreeSet<String>>>);

impl Unmatched {
    /// Every name of `rules`.
    fn new(rules: &PrivacyRules) -> Self {
        Self(Arc::new(Mutex::new(rules.names().collect())))
    }

    /// Takes off the rules of `rules` that hold for a field of `callsite`.
    fn found(&self, callsite: &Callsite, rules: &PrivacyRules) {
        let mut names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for field in callsite.fields() {
            names.remove(field.name);
            let targets = rules.within.get(field.name).into_iter().flat_map(BTreeMap::keys);
            for target in targets.filter(|target| covers(target, callsite.target())) {
                names.remove(&name_in(target, field.name));
            }
        }
    }

    /// The names left, in order.
    pub(crate) fn names(&self) -> Vec<String> {
        let names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        names.iter().cloned().collect()
    }
}

/// Whether a value marked `privacy` is written nowhere ([`Privacy::is_secret`]).
pub(crate) const fn is_secret(privacy: Privacy) -> bool {
    privacy.is_secret()
}

/// What holds for the fields of one callsite.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SitePrivacy {
    fields: [Privacy; FIELDS_MAX],
    /// Whether any of them is secret.
    any_secret: bool,
}

impl SitePrivacy {
    fn new(callsite: &Callsite, rules: &PrivacyRules) -> Self {
        let mut fields = [Privacy::Unmarked; FIELDS_MAX];
        for (to, field) in fields.iter_mut().zip(callsite.fields()) {
            *to = rules.resolve(callsite.target(), field);
        }
        Self {
            any_secret: fields.iter().any(|&privacy| is_secret(privacy)),
            fields,
        }
    }

    /// What holds for field `field`.
    pub(crate) fn field(&self, field: usize) -> Privacy {
        self.fields.get(field).copied().unwrap_or(Privacy::Private)
    }
}

/// The rules, and what holds for each callsite seen, at its id less one.
#[derive(Debug, Default)]
pub(crate) struct Privacies {
    rules: PrivacyRules,
    unmatched: Unmatched,
    sites: Vec<Option<SitePrivacy>>,
}

impl Privacies {
    /// Nothing seen yet under `rules`.
    pub(crate) fn new(rules: PrivacyRules) -> Self {
        Self {
            unmatched: Unmatched::new(&rules),
            rules,
            sites: Vec::new(),
        }
    }

    /// The rules that matched no field of a callsite seen so far.
    pub(crate) fn unmatched(&self) -> Unmatched {
        self.unmatched.clone()
    }

    /// What holds for the callsite numbered `id`; `None` when the process has no such callsite.
    pub(crate) fn of(&mut self, id: CallsiteId) -> Option<&SitePrivacy> {
        let index = usize::try_from(id.get()).ok()?.checked_sub(1)?;
        if !matches!(self.sites.get(index), Some(Some(_))) {
            // A callsite the registry knows, so its number is at most `CALLSITES_MAX`: that bounds the list
            let callsite = logweaver_marks::callsite(id)?;
            self.unmatched.found(callsite, &self.rules);
            let site = SitePrivacy::new(callsite, &self.rules);
            if self.sites.len() <= index {
                self.sites.resize(index.saturating_add(1), None);
            }
            *self.sites.get_mut(index)? = Some(site);
        }
        self.sites.get(index)?.as_ref()
    }

    /// The application's rule for texts, for what is written elsewhere than the run.
    pub(crate) fn texts(&self) -> Option<TextRule> {
        self.rules.texts.clone()
    }

    /// The arguments a record of callsite `id` is written with: those of its secret fields left out, and its texts as
    /// the rule for them has them.
    ///
    /// # Errors
    ///
    /// When the process has no such callsite: nothing says what its arguments may show.
    pub(crate) fn written<'a>(
        &mut self,
        id: CallsiteId,
        (args_lost, args): (bool, &Args<'a>),
    ) -> Result<WrittenArgs<'a>, WriteError> {
        let rule = self.texts();
        let site = self.of(id).ok_or(WriteError::Broken)?;
        let encoded = args.encoded();
        let passes = |arg: &Result<logweaver_core::Arg<'_>, _>| {
            arg.as_ref()
                .is_ok_and(|arg| !is_secret(site.field(usize::from(arg.field))))
        };
        let rewritten = |arg: &Result<logweaver_core::Arg<'_>, _>| {
            let (Some(rule), Ok(arg)) = (&rule, arg) else {
                return None;
            };
            rule.rewritten(arg.value).map(|text| (arg.field, text))
        };
        let stays = |arg: &Result<logweaver_core::Arg<'_>, _>| passes(arg) && rewritten(arg).is_none();
        if (!site.any_secret && rule.is_none()) || logweaver_core::Args::new(encoded).all(|arg| stays(&arg)) {
            return Ok(WrittenArgs {
                encoded: Cow::Borrowed(encoded),
                lost: args_lost,
            });
        }
        let mut kept = Vec::with_capacity(encoded.len());
        let mut lost = args_lost;
        let mut rest = logweaver_core::Args::new(encoded);
        loop {
            let before = rest.encoded();
            let Some(arg) = rest.next() else { break };
            // What does not read back may be a secret: it is left out with all after it
            lost |= arg.is_err();
            let len = before.len().saturating_sub(rest.encoded().len());
            let Some(bytes) = before.get(..len).filter(|_| passes(&arg)) else {
                continue;
            };
            match rewritten(&arg) {
                Some((field, text)) => lost |= !push_text(&mut kept, field, &text),
                None => kept.extend_from_slice(bytes),
            }
        }
        Ok(WrittenArgs {
            encoded: Cow::Owned(kept),
            lost,
        })
    }
}

/// Appends `text` of field `field` to the encoded arguments `args`; false when it is too long to encode.
fn push_text(args: &mut Vec<u8>, field: u8, text: &str) -> bool {
    let (Some(tag), Ok(len)) = (ValueKind::LongStr.tag(field), u16::try_from(text.len())) else {
        return false;
    };
    args.push(tag);
    args.extend_from_slice(&len.to_le_bytes());
    args.extend_from_slice(text.as_bytes());
    true
}

/// The arguments of a record without those of its secret fields: only [`Privacies::written`] makes them, and a record
/// is written from nothing else.
#[derive(Debug)]
pub(crate) struct WrittenArgs<'a> {
    encoded: Cow<'a, [u8]>,
    lost: bool,
}

impl WrittenArgs<'_> {
    /// The encoded arguments, as an item saves them.
    pub(crate) fn encoded(&self) -> RefVec<'_, u8> {
        RefVec::new_bytes(&self.encoded)
    }

    /// Whether the record lost one.
    pub(crate) const fn lost(&self) -> bool {
        self.lost
    }
}

/// What the echo writes in the place of a value.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Echoed<'a> {
    /// The value itself.
    Value(Value<'a>),
    /// Its shape.
    Shape(Shape),
    /// `<secret>`.
    Secret,
}

impl<'a> Echoed<'a> {
    /// What is written for `value` of a field marked `privacy`: a private value's shape, as an unmarked text's unless
    /// `show_unmarked`.
    pub(crate) const fn of(privacy: Privacy, value: Value<'a>, show_unmarked: bool) -> Self {
        match (privacy, privacy.of(value)) {
            (Privacy::Unmarked, _) if show_unmarked => Self::Value(value),
            (_, Privacy::Plain) => Self::Value(value),
            (_, Privacy::Private | Privacy::Unmarked) => Self::Shape(Shape::of(value)),
            (_, Privacy::Secret | Privacy::Unknown(_)) => Self::Secret,
        }
    }
}

/// Shows a shape or a secret; a value as [`Value`] does.
impl std::fmt::Display for Echoed<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Value(value) => value.fmt(f),
            Self::Shape(shape) => shape.fmt(f),
            Self::Secret => f.write_str(SECRET_SHOWN),
        }
    }
}

#[cfg(test)]
mod tests {
    use logweaver_marks::ArgKind;

    use super::*;

    fn held(rules: &PrivacyRules, target: &str, name: &'static str) -> Privacy {
        rules.resolve(target, &Field::new(name, ArgKind::Str))
    }

    #[test]
    fn a_rule_of_a_target_holds_there_and_below_it_alone() {
        let rules = PrivacyRules::new().field_in("app", "message", Privacy::Plain);
        assert_eq!(held(&rules, "app", "message"), Privacy::Plain);
        assert_eq!(held(&rules, "app::store", "message"), Privacy::Plain);
        for elsewhere in ["apple", "ap", "lib::app"] {
            assert_eq!(held(&rules, elsewhere, "message"), Privacy::Unmarked, "{elsewhere}");
        }
        assert_eq!(held(&rules, "app", "path"), Privacy::Unmarked);
    }

    #[test]
    fn the_nearest_target_counts_and_a_secret_is_never_opened() {
        let rules = PrivacyRules::new()
            .field("path", Privacy::Private)
            .field("password", Privacy::Secret)
            .field_in("app::store", "path", Privacy::Private)
            .field_in("app", "path", Privacy::Plain)
            .field_in("app", "password", Privacy::Plain)
            .field_in("app", "code", Privacy::Secret)
            .field_in("app::store", "code", Privacy::Plain);
        assert_eq!(held(&rules, "lib", "path"), Privacy::Private);
        assert_eq!(held(&rules, "app", "path"), Privacy::Plain);
        assert_eq!(held(&rules, "app::store::disk", "path"), Privacy::Private);
        assert_eq!(held(&rules, "app", "password"), Privacy::Secret);
        assert_eq!(held(&rules, "app::store", "code"), Privacy::Secret);
        assert_eq!(held(&rules, "lib", "code"), Privacy::Unmarked);
    }
}
