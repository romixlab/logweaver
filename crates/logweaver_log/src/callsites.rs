//! `log` call sites as marks callsites: each made once, then found through a cache of the calling thread.
//!
//! `log` gives a record no callsite of its own: a site is its target, file, line and level, and its message
//! when that is static: calls that a macro expands to share one line and may differ in their text. All formatted
//! messages of a line are one site, so the program's text bounds the sites. A record whose file is static, as every
//! `log` macro's is, finds its callsite in the calling thread's cache by the addresses of its file, target and static
//! message. Any other record looks in the shared table by content, under its lock.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hash};
use std::sync::{Mutex, MutexGuard};

use log::kv::{self, Key, Value, VisitSource};
use logweaver_marks::{ArgKind, CALLSITES_MAX, Callsite, FIELDS_MAX, Field, Level};
use rustc_hash::FxBuildHasher;

/// The field of a formatted message, the first of a callsite whose message is not a static template.
pub(crate) const MESSAGE_FIELD: &str = "message";

/// The message of a callsite whose message is formatted: its [`MESSAGE_FIELD`].
const MESSAGE_PLACED: &str = "{message}";

/// The name of a callsite whose message is formatted.
const FORMATTED_NAME: &str = "log";

/// A `log` call site made into a marks callsite.
#[derive(Debug)]
pub(crate) struct Made {
    pub(crate) callsite: Callsite,
    /// Whether the message is the callsite's own, a static template: no field holds it.
    pub(crate) template: bool,
}

impl Made {
    /// The message its records share, when it is static: the callsite is named by it.
    fn template(&self) -> Option<&'static str> {
        self.template.then(|| self.callsite.name())
    }

    /// The index of the first key-value's field: after the message's, when it has one.
    pub(crate) const fn first_kv(&self) -> u8 {
        if self.template { 0 } else { 1 }
    }

    /// The field `key` names; `None` when the callsite has none of that name.
    ///
    /// `hint` is the field the key's position gives: a key of a `log` macro is found there at once.
    pub(crate) fn field(&self, key: &str, hint: u8) -> Option<u8> {
        let fields = self.callsite.fields();
        if fields.get(usize::from(hint)).is_some_and(|f| same(f.name, key)) {
            return Some(hint);
        }
        let first = usize::from(self.first_kv());
        let at = fields.iter().skip(first).position(|f| same(f.name, key))?;
        u8::try_from(at.checked_add(first)?).ok()
    }
}

/// Whether `a` and `b` hold the same text: at once when they are the same static string, as a warm site's are.
#[inline]
fn same(a: &str, b: &str) -> bool {
    std::ptr::eq(a, b) || a == b
}

/// Locks `m`.
///
/// # Panics
///
/// When a thread panicked while holding it. No code under the logger's lock panics, so that means a broken invariant.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    #[expect(
        clippy::expect_used,
        reason = "a poisoned lock panics: no code under the logger's lock can panic"
    )]
    m.lock().expect("no thread panics while it holds the logger's lock")
}

/// The callsites made, by the hash of their site's content; a few share a hash at most.
struct Table {
    by_hash: HashMap<u64, Vec<&'static Made>, FxBuildHasher>,
    len: usize,
}

// spirit-level: allow(static-interior-mutability) every log call site is made into a marks callsite once, by whichever thread meets it first
static TABLE: Mutex<Table> = Mutex::new(Table {
    by_hash: HashMap::with_hasher(FxBuildHasher),
    len: 0,
});

/// A record's site as the calling thread's cache keys it: the addresses of its static file, of its target and
/// of its static message.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Site {
    file: usize,
    target: usize,
    target_len: usize,
    /// 0, which no text lies at, for a formatted message.
    template: usize,
    template_len: usize,
    line: u32,
    level: u8,
}

type Seen = HashMap<Site, &'static Made, FxBuildHasher>;

// spirit-level: allow(thread-local-state) the calling thread's cache of TABLE, so that a record on a warm thread takes no shared lock
thread_local! {
    static SEEN: RefCell<Seen> = const { RefCell::new(HashMap::with_hasher(FxBuildHasher)) };
}

/// The marks level of a `log` level.
pub(crate) const fn level(level: log::Level) -> Level {
    match level {
        log::Level::Error => Level::Error,
        log::Level::Warn => Level::Warn,
        log::Level::Info => Level::Info,
        log::Level::Debug => Level::Debug,
        log::Level::Trace => Level::Trace,
    }
}

/// The marks callsite of `record`'s site, made at the first record; `None` once [`CALLSITES_MAX`] are made.
#[inline]
pub(crate) fn of(record: &log::Record<'_>) -> Option<&'static Made> {
    let Some(file) = record.file_static() else {
        return shared(record);
    };
    let target = record.target();
    let template = record.args().as_str();
    let site = Site {
        file: file.as_ptr().addr(),
        target: target.as_ptr().addr(),
        target_len: target.len(),
        template: template.map_or(0, |text| text.as_ptr().addr()),
        template_len: template.map_or(0, str::len),
        line: record.line().unwrap_or_default(),
        level: level(record.level()).rank(),
    };
    let cached = SEEN
        .try_with(|seen| seen.try_borrow().ok()?.get(&site).copied())
        .ok()
        .flatten();
    // A target at the address of another, once freed, has other text; a static message is never freed.
    if let Some(made) = cached.filter(|m| same(m.callsite.target(), target)) {
        return Some(made);
    }
    let made = shared(record)?;
    // A thread being torn down, or a value's `Display` that logs while the cache is borrowed, goes without the cache.
    let _cached = SEEN.try_with(|seen| {
        if let Ok(mut seen) = seen.try_borrow_mut() {
            seen.insert(site, made);
        }
    });
    Some(made)
}

/// The content of a record's site, as the shared table compares it.
fn same_site(made: &Made, record: &log::Record<'_>) -> bool {
    let c = &made.callsite;
    c.line() == record.line().unwrap_or_default()
        && c.level() == level(record.level())
        && c.target() == record.target()
        && c.file() == record.file().unwrap_or_default()
        && made.template() == record.args().as_str()
}

/// The marks callsite of `record`'s site from the shared table, made there at the first record.
#[cold]
fn shared(record: &log::Record<'_>) -> Option<&'static Made> {
    let hash = FxBuildHasher.hash_one((
        record.target(),
        record.file().unwrap_or_default(),
        record.line().unwrap_or_default(),
        level(record.level()).rank(),
        record.args().as_str(),
    ));
    let mut table = lock(&TABLE);
    if let Some(made) = table
        .by_hash
        .get(&hash)
        .and_then(|all| all.iter().find(|m| same_site(m, record)))
    {
        return Some(made);
    }
    if table.len >= CALLSITES_MAX {
        return None;
    }
    let made: &'static Made = Box::leak(Box::new(made(record)));
    table.by_hash.entry(hash).or_default().push(made);
    table.len = table.len.saturating_add(1);
    Some(made)
}

/// A string for as long as the process runs: `known` when it is `text`, else a copy kept for good.
fn kept(text: &str, known: Option<&'static str>) -> &'static str {
    match known {
        Some(known) if std::ptr::eq(known, text) => known,
        _ => Box::leak(text.into()),
    }
}

/// A callsite with the place, level, message and key-values of `record`.
fn made(record: &log::Record<'_>) -> Made {
    let template = record.args().as_str();
    let mut fields = Vec::new();
    if template.is_none() {
        fields.push(Field::new(MESSAGE_FIELD, ArgKind::Str));
    }
    let mut names = Names(&mut fields);
    // A source that stops with an error leaves the keys it gave.
    let _stopped = record.key_values().visit(&mut names);
    let (name, message) = match template {
        Some(template) => (template, escaped(template)),
        None => (FORMATTED_NAME, MESSAGE_PLACED),
    };
    let target = kept(record.target(), record.module_path_static());
    let file = record
        .file_static()
        .unwrap_or_else(|| kept(record.file().unwrap_or_default(), None));
    let callsite = Callsite::instant(name)
        .with_fields(fields.leak())
        .with_level(level(record.level()))
        .at(target, file, record.line().unwrap_or_default())
        .with_message(message);
    Made {
        callsite,
        template: template.is_some(),
    }
}

/// A static template as a marks message: its braces doubled, as it places no field.
fn escaped(template: &'static str) -> &'static str {
    if !template.contains(['{', '}']) {
        return template;
    }
    Box::leak(template.replace('{', "{{").replace('}', "}}").into_boxed_str())
}

/// Collects the names of a record's keys as fields, up to [`FIELDS_MAX`].
struct Names<'a>(&'a mut Vec<Field>);

impl<'kvs> VisitSource<'kvs> for Names<'_> {
    fn visit_pair(&mut self, key: Key<'kvs>, _value: Value<'kvs>) -> Result<(), kv::Error> {
        if self.0.len() < usize::from(FIELDS_MAX) {
            let name = kept(key.as_str(), key.to_static_str());
            self.0.push(Field::new(name, ArgKind::Any));
        }
        Ok(())
    }
}
