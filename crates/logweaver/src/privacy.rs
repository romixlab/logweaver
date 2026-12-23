//! Who may see each field's values: the marks of the callsites with the application's rules by field name, and the
//! arguments a record is written with.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use logweaver_core::{FIELDS_MAX, Privacy, SECRET_SHOWN, Shape, Value};
use logweaver_marks::{Args, Callsite, CallsiteId, Field};
use shrink_wrap::prelude::*;

use crate::WriteError;

/// Rules that mark fields by their name, for callsites that cannot carry a mark.
///
/// A callsite of `tracing` or `log` has no place for a mark, so its fields are unmarked. A rule holds for each
/// unmarked field of exactly its name, in every callsite of the process. A mark at a callsite wins over a rule, except
/// that a rule [`Privacy::Secret`] always wins. The definitions in the run carry the outcome, and the echo follows it.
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
}

impl PrivacyRules {
    /// No rule.
    pub const fn new() -> Self {
        Self {
            by_name: BTreeMap::new(),
        }
    }

    /// Marks the fields named `name` as `privacy`; it replaces an earlier rule of that name, but a rule
    /// [`Privacy::Secret`] stays.
    pub fn field(mut self, name: impl Into<String>, privacy: Privacy) -> Self {
        let rule = self.by_name.entry(name.into()).or_insert(privacy);
        if !rule.is_secret() {
            *rule = privacy;
        }
        self
    }

    /// What holds for `field`: its mark and the rule of its name together.
    fn resolve(&self, field: &Field) -> Privacy {
        match (self.by_name.get(field.name), field.privacy) {
            (Some(rule), _) if rule.is_secret() => Privacy::Secret,
            (Some(&rule), Privacy::Unmarked) => rule,
            (_, marked) => marked,
        }
    }
}

/// The names of the rules that matched no field yet: the writer takes them off, the guard of its logging reads them.
#[derive(Clone, Debug, Default)]
pub(crate) struct Unmatched(Arc<Mutex<BTreeSet<String>>>);

impl Unmatched {
    /// Every name of `rules`.
    fn new(rules: &PrivacyRules) -> Self {
        Self(Arc::new(Mutex::new(rules.by_name.keys().cloned().collect())))
    }

    /// Takes off the names of `fields`.
    fn found(&self, fields: &[Field]) {
        let mut names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for field in fields {
            names.remove(field.name);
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
            *to = rules.resolve(field);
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
            self.unmatched.found(callsite.fields());
            let site = SitePrivacy::new(callsite, &self.rules);
            if self.sites.len() <= index {
                self.sites.resize(index.saturating_add(1), None);
            }
            *self.sites.get_mut(index)? = Some(site);
        }
        self.sites.get(index)?.as_ref()
    }

    /// The arguments a record of callsite `id` is written with: those of its secret fields left out.
    ///
    /// # Errors
    ///
    /// When the process has no such callsite: nothing says what its arguments may show.
    pub(crate) fn written<'a>(
        &mut self,
        id: CallsiteId,
        (args_lost, args): (bool, &Args<'a>),
    ) -> Result<WrittenArgs<'a>, WriteError> {
        let site = self.of(id).ok_or(WriteError::Broken)?;
        let encoded = args.encoded();
        let passes = |arg: &Result<logweaver_core::Arg<'_>, _>| {
            arg.as_ref()
                .is_ok_and(|arg| !is_secret(site.field(usize::from(arg.field))))
        };
        if !site.any_secret || logweaver_core::Args::new(encoded).all(|arg| passes(&arg)) {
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
            if let Some(bytes) = before.get(..len).filter(|_| passes(&arg)) {
                kept.extend_from_slice(bytes);
            }
        }
        Ok(WrittenArgs {
            encoded: Cow::Owned(kept),
            lost,
        })
    }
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
