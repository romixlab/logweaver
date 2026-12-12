//! The filter: which callsites are on, by target and level, as directives in `RUST_LOG`'s form.

use std::collections::VecDeque;
use std::fmt;
use std::str::FromStr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use exact_units::{Bytes, Nanos, Seq, units};
use logweaver_core::Level;

use crate::CALLSITES_MAX;
use crate::boost::Boosts;
use crate::callsite::{Callsite, Interest};
use crate::clock::now;
use crate::thread::lock;

/// The environment variable [`Filter::from_env`] reads: directives such as `info,ww_tape::read=trace`.
pub const FILTER_ENV: &str = "LOGWEAVER_LOG";

/// Bytes of a filter's text at most.
pub const FILTER_TEXT_MAX: Bytes<u16> = Bytes::new(4096);

/// Directives of one filter at most, beside its default level.
pub const DIRECTIVES_MAX: usize = 64;

/// Hooks [`on_replace`] keeps at most.
pub const HOOKS_MAX: usize = 8;

/// Changes of the filter kept for drains that have not handed them on yet; an older one is lost to such a drain.
pub const FILTER_CHANGES_MAX: usize = 64;

/// One target's level: `None` turns the target off.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Directive {
    target: Box<str>,
    level: Option<Level>,
}

impl Directive {
    /// Whether it covers `target`: the same path, or a module inside it (`ww_tape` covers `ww_tape::read`, not
    /// `ww_tape_cli`).
    fn covers(&self, target: &str) -> bool {
        target
            .strip_prefix(&*self.target)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
    }
}

/// Which marks are recorded: a default level and a level per target, as `RUST_LOG` writes them.
///
/// The text is directives separated by commas:
///
/// | Directive | Selects |
/// |---|---|
/// | `debug` | every target up to [`Level::Debug`] unless a target says otherwise |
/// | `ww_tape::read=trace` | target `ww_tape::read` and the modules inside it, up to [`Level::Trace`] |
/// | `eventfull_store` | that target at every level |
/// | `ww_tape=off`, `off` | nothing of that target, nothing by default |
///
/// The directive of the longest target that covers a callsite's target decides; a target covers itself and the
/// modules inside it. A callsite no target covers takes the default level, off unless one is given. A later
/// directive of the same target replaces an earlier one. Levels are written in any case. `RUST_LOG`'s span and
/// regular-expression filters (`[span]`, `/regex`) are refused.
///
/// ```
/// use logweaver_marks::{Filter, Level};
///
/// let filter: Filter = "info,ww_tape::read=trace,ww_tape=warn".parse()?;
/// assert!(filter.selects("ww_tape::read::piece", Level::Trace));
/// assert!(!filter.selects("ww_tape::write", Level::Info));
/// assert!(filter.selects("app", Level::Info));
/// # Ok::<(), logweaver_marks::FilterError>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Filter {
    default: Option<Level>,
    /// Longest target first, so that the first that covers a target is the one that decides.
    directives: Vec<Directive>,
}

impl Filter {
    /// Nothing selected: what is in force until [`set_filter`] is first called.
    pub const OFF: Self = Self {
        default: None,
        directives: Vec::new(),
    };

    /// Every target up to `level`.
    pub const fn up_to(level: Level) -> Self {
        Self {
            default: Some(level),
            directives: Vec::new(),
        }
    }

    /// The filter of directives `text`.
    ///
    /// # Errors
    ///
    /// When `text` is longer than [`FILTER_TEXT_MAX`], holds more than [`DIRECTIVES_MAX`] directives, or a directive
    /// is not a level, a target or `target=level`.
    pub fn parse(text: &str) -> Result<Self, FilterError> {
        if text.len() > usize::from(FILTER_TEXT_MAX.get()) {
            return Err(FilterError::TooLong);
        }
        let mut filter = Self::OFF;
        for directive in text.split(',').map(str::trim).filter(|d| !d.is_empty()) {
            let (target, level) = match directive.split_once('=') {
                Some((target, level)) => (Some(target.trim()), parse_level(level.trim(), directive)?),
                None => match parse_level(directive, directive) {
                    Ok(level) => (None, level),
                    Err(_) => (Some(directive), Some(Level::Trace)),
                },
            };
            match target {
                None => filter.default = level,
                Some(target) => filter.set(check_target(target, directive)?, level)?,
            }
        }
        Ok(filter)
    }

    /// The filter of the directives in [`FILTER_ENV`]; [`Filter::OFF`] when it is not set.
    ///
    /// # Errors
    ///
    /// When the variable is not Unicode, or [`Filter::parse`] refuses its text.
    pub fn from_env() -> Result<Self, FilterError> {
        Self::from_env_or(Self::OFF)
    }

    /// The filter of the directives in [`FILTER_ENV`]; `default` when it is not set.
    ///
    /// # Errors
    ///
    /// When the variable is not Unicode, or [`Filter::parse`] refuses its text.
    pub fn from_env_or(default: Self) -> Result<Self, FilterError> {
        Self::from_var(std::env::var(FILTER_ENV), default)
    }

    /// The filter of a variable's value as read; `default` when it is not set.
    fn from_var(var: Result<String, std::env::VarError>, default: Self) -> Result<Self, FilterError> {
        match var {
            Ok(text) => Self::parse(&text),
            Err(std::env::VarError::NotPresent) => Ok(default),
            Err(error) => Err(FilterError::Env(error)),
        }
    }

    /// Sets `target`'s level, replacing a directive of the same target.
    fn set(&mut self, target: &str, level: Option<Level>) -> Result<(), FilterError> {
        if let Some(same) = self.directives.iter_mut().find(|d| &*d.target == target) {
            same.level = level;
            return Ok(());
        }
        if self.directives.len() >= DIRECTIVES_MAX {
            return Err(FilterError::TooMany);
        }
        let at = self
            .directives
            .iter()
            .position(|d| (d.target.len(), &*d.target) < (target.len(), target))
            .unwrap_or(self.directives.len());
        self.directives.insert(
            at,
            Directive {
                target: target.into(),
                level,
            },
        );
        Ok(())
    }

    /// The finest level selected for `target`; `None` when it is off.
    pub fn level_of(&self, target: &str) -> Option<Level> {
        match self.directives.iter().find(|d| d.covers(target)) {
            Some(directive) => directive.level,
            None => self.default,
        }
    }

    /// Whether marks of `target` at `level` are selected.
    pub fn selects(&self, target: &str, level: Level) -> bool {
        self.level_of(target).is_some_and(|max| level <= max)
    }

    /// The finest level selected for any target; `None` when nothing is.
    pub fn max_level(&self) -> Option<Level> {
        self.directives.iter().map(|d| d.level).fold(self.default, Option::max)
    }

    /// This filter raised by `by`: each target's level is the finer of the two filters' levels for it.
    ///
    /// It may hold more than [`DIRECTIVES_MAX`] directives, and its text more than [`FILTER_TEXT_MAX`] bytes.
    pub(crate) fn raised(&self, by: &Self) -> Self {
        let mut targets: Vec<&str> = self
            .directives
            .iter()
            .chain(&by.directives)
            .map(|d| &*d.target)
            .collect();
        targets.sort_unstable_by(|a, b| (b.len(), *b).cmp(&(a.len(), *a)));
        targets.dedup();
        // The longest target of either filter that covers a callsite's target covers no other target of either:
        // each filter's level for the callsite is its level for that target.
        let directives = targets
            .into_iter()
            .map(|target| Directive {
                target: target.into(),
                level: self.level_of(target).max(by.level_of(target)),
            })
            .collect();
        Self {
            default: self.default.max(by.default),
            directives,
        }
    }
}

impl FromStr for Filter {
    type Err = FilterError;

    fn from_str(text: &str) -> Result<Self, FilterError> {
        Self::parse(text)
    }
}

/// The directives, the default level first, then the longest target first: text that parses back to the same filter.
impl fmt::Display for Filter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        if self.default.is_some() || self.directives.is_empty() {
            f.write_str(level_name(self.default))?;
            first = false;
        }
        for directive in &self.directives {
            if !first {
                f.write_str(",")?;
            }
            first = false;
            write!(f, "{}={}", directive.target, level_name(directive.level))?;
        }
        Ok(())
    }
}

/// The level named `text`, `Some(None)` for `off`; `directive` names the directive it came from in the error.
fn parse_level(text: &str, directive: &str) -> Result<Option<Level>, FilterError> {
    if text.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    Level::ALL
        .into_iter()
        .find(|level| text.eq_ignore_ascii_case(level.as_str()))
        .map(Some)
        .ok_or_else(|| FilterError::Level(directive.into()))
}

/// `target` if it is a target, which `RUST_LOG`'s span and regular-expression filters are not.
fn check_target<'a>(target: &'a str, directive: &str) -> Result<&'a str, FilterError> {
    if target.is_empty() {
        return Err(FilterError::Target(directive.into()));
    }
    if target.contains(['[', ']', '{', '}', '/', '=']) || target.contains(char::is_whitespace) {
        return Err(FilterError::Unsupported(directive.into()));
    }
    Ok(target)
}

/// A level's name as a directive writes it.
const fn level_name(level: Option<Level>) -> &'static str {
    match level {
        None => "off",
        Some(Level::Error) => "error",
        Some(Level::Warn) => "warn",
        Some(Level::Info) => "info",
        Some(Level::Debug) => "debug",
        Some(Level::Trace) => "trace",
    }
}

/// Why a filter's text was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilterError {
    /// The text is longer than [`FILTER_TEXT_MAX`].
    TooLong,
    /// The text holds more than [`DIRECTIVES_MAX`] directives.
    TooMany,
    /// The directive's level is not `off`, `error`, `warn`, `info`, `debug` or `trace`.
    Level(Box<str>),
    /// The directive's target is empty.
    Target(Box<str>),
    /// The directive is a span or regular-expression filter of `RUST_LOG`, which a filter does not hold.
    Unsupported(Box<str>),
    /// [`FILTER_ENV`] is set but not Unicode.
    Env(std::env::VarError),
}

impl fmt::Display for FilterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong => write!(f, "a filter is at most {} bytes", FILTER_TEXT_MAX.get()),
            Self::TooMany => write!(f, "a filter holds at most {DIRECTIVES_MAX} directives"),
            Self::Level(d) => write!(f, "`{d}`: not a level (off, error, warn, info, debug, trace)"),
            Self::Target(d) => write!(f, "`{d}`: no target before the `=`"),
            Self::Unsupported(d) => write!(f, "`{d}`: span and regular-expression filters are not supported"),
            Self::Env(_) => write!(f, "{FILTER_ENV} is not Unicode"),
        }
    }
}

impl std::error::Error for FilterError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Env(error) => Some(error),
            _ => None,
        }
    }
}

/// Who replaced the filter.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterOrigin {
    /// A call of [`set_filter`] in the process: its start, or the application's own settings.
    Call,
    /// A tool or an agent from outside the process, through a resource such as `logweaver_remote`'s.
    Remote,
}

/// One replace of the filter, as a drain hands it to its sink ([`crate::Sink::filter`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterChange {
    /// Its number in the process, from 1: a gap between two changes a sink is handed means changes it lost, more
    /// than [`FILTER_CHANGES_MAX`] between two drains.
    pub seq: Seq<units::Event, u64>,
    /// When it was put in force, on the marks' clock.
    pub at: Nanos<u64>,
    /// The filter put in force.
    pub filter: Filter,
    /// Who put it in force.
    pub origin: FilterOrigin,
}

/// The filter set, the boosts on it, every callsite whose interest they decided, and the latest changes.
struct Selection {
    /// The filter [`set_filter`] put in force.
    filter: Filter,
    /// `filter` raised by every boost in force everywhere: what decides a callsite outside boosted spans.
    in_force: Filter,
    boosts: Boosts,
    seen: Vec<&'static Callsite>,
    /// The latest changes, oldest first, at most [`FILTER_CHANGES_MAX`].
    changes: VecDeque<FilterChange>,
}

impl Selection {
    /// Raises the filter by the boosts again and decides every callsite seen so far again.
    fn reselect(&mut self) {
        self.in_force = self.boosts.raise(&self.filter);
        for callsite in &self.seen {
            decide(&self.in_force, &self.boosts, callsite);
        }
        let max = self.in_force.max_level();
        MAX_RANK.store(max.map_or(0, Level::rank), Ordering::Relaxed);
        let boosted = max.max(self.boosts.max_level_in_spans());
        MAX_RANK_BOOSTED.store(boosted.map_or(0, Level::rank), Ordering::Relaxed);
    }
}

// spirit-level: allow(static-interior-mutability) the one filter of the process: replaced by set_filter, raised by boosts, read by a callsite's first mark
static SELECTION: Mutex<Selection> = Mutex::new(Selection {
    filter: Filter::OFF,
    in_force: Filter::OFF,
    boosts: Boosts::new(),
    seen: Vec::new(),
    changes: VecDeque::new(),
});

/// The rank of the finest level the filter selects anywhere; 0 for none.
static MAX_RANK: AtomicU8 = AtomicU8::new(0);

/// The rank of the finest level the filter or a boost inside spans selects anywhere; 0 for none.
static MAX_RANK_BOOSTED: AtomicU8 = AtomicU8::new(0);

/// The number of the latest change; 0 before the first.
static CHANGE_SEQ: AtomicU64 = AtomicU64::new(0);

// spirit-level: allow(static-interior-mutability) the hooks bridges add once, called after each replace
static HOOKS: Mutex<Vec<fn()>> = Mutex::new(Vec::new());

/// Puts `filter` in force: every callsite seen so far turns on or off at once, then the [`on_replace`] hooks run.
///
/// Boosts in force ([`crate::boost`]) stay in force over it, each until its end.
///
/// The change is kept, with its time on the marks' clock, for the next drain to hand to its sink: a writer records
/// it in the run. Reading that time fixes the marks' [`epoch`](crate::epoch) if no mark or read of the clock fixed
/// it before. A thread that marks while the filter is replaced may record a mark or two by the old filter; a mark
/// that starts after `set_filter` returns, on a thread that has synchronized with the caller, follows the new one.
pub fn set_filter(filter: Filter) {
    set_filter_from(filter, FilterOrigin::Call);
}

/// Puts `filter` in force as [`set_filter`] does, the change recorded as coming from `origin`.
pub fn set_filter_from(filter: Filter, origin: FilterOrigin) {
    {
        let mut selection = lock(&SELECTION);
        let seq = Seq::new(CHANGE_SEQ.load(Ordering::Relaxed)).next();
        if selection.changes.len() >= FILTER_CHANGES_MAX {
            selection.changes.pop_front();
        }
        selection.changes.push_back(FilterChange {
            seq,
            at: now(),
            filter: filter.clone(),
            origin,
        });
        selection.filter = filter;
        selection.reselect();
        CHANGE_SEQ.store(seq.get(), Ordering::Release);
    }
    run_hooks();
}

/// Runs `change` on the boosts; when it returns `Ok`, decides every callsite seen so far again and runs the
/// [`on_replace`] hooks.
pub(crate) fn reselect<R, E>(change: impl FnOnce(&mut Boosts) -> Result<R, E>) -> Result<R, E> {
    let changed = {
        let mut selection = lock(&SELECTION);
        let changed = change(&mut selection.boosts);
        if changed.is_ok() {
            selection.reselect();
        }
        changed
    };
    if changed.is_ok() {
        run_hooks();
    }
    changed
}

/// What `read` reads of the boosts.
pub(crate) fn with_boosts<R>(read: impl FnOnce(&Boosts) -> R) -> R {
    read(&lock(&SELECTION).boosts)
}

/// Runs the [`on_replace`] hooks, copied out and run without a lock: a hook calls back into the filter, as
/// `tracing`'s cache rebuild does.
fn run_hooks() {
    let hooks = lock(&HOOKS).clone();
    for hook in hooks {
        hook();
    }
}

/// The number of the latest change of the filter; 0 before the first. One relaxed load: a drain's check for news.
pub(crate) fn latest_change() -> u64 {
    CHANGE_SEQ.load(Ordering::Acquire)
}

/// Appends to `into` the changes after number `seen`, oldest first, as far as they are kept; with `seen` `None`, the
/// latest change only: the filter in force when a drain first looks.
pub(crate) fn changes_since(seen: Option<u64>, into: &mut Vec<FilterChange>) {
    let selection = lock(&SELECTION);
    match seen {
        None => into.extend(selection.changes.back().cloned()),
        Some(seen) => into.extend(
            selection
                .changes
                .iter()
                .filter(|change| change.seq.get() > seen)
                .cloned(),
        ),
    }
}

/// The filter in force, as [`set_filter`] put it: without the boosts on it.
pub fn filter() -> Filter {
    lock(&SELECTION).filter.clone()
}

/// The finest level the filter in force, raised by the boosts everywhere, selects for any target; `None` when it
/// selects nothing.
pub fn max_level() -> Option<Level> {
    Level::from_rank(MAX_RANK.load(Ordering::Relaxed))
}

/// The finest level a mark may be recorded at anywhere: [`max_level`], raised also by the boosts inside spans; `None`
/// when nothing is selected.
///
/// A bridge whose API checks one global level before it calls the bridge, as `log` does, sets that level from it, so
/// that a boost inside spans reaches the calls made within those spans.
pub fn max_level_boosted() -> Option<Level> {
    Level::from_rank(MAX_RANK_BOOSTED.load(Ordering::Relaxed))
}

/// Whether the filter in force, raised by the boosts everywhere, selects marks of `target` at `level`.
///
/// It takes the filter's lock: for a cache's first look at a callsite, as `tracing`'s `register_callsite`, never
/// for each mark.
pub fn selects(target: &str, level: Level) -> bool {
    lock(&SELECTION).in_force.selects(target, level)
}

/// Adds `hook`, called after each [`set_filter`] and each start and end of a boost: for a bridge that keeps a cache of its own, as `tracing` does.
///
/// # Panics
///
/// When [`HOOKS_MAX`] hooks are added already.
pub fn on_replace(hook: fn()) {
    let mut hooks = lock(&HOOKS);
    assert!(hooks.len() < HOOKS_MAX, "at most HOOKS_MAX hooks are added");
    hooks.push(hook);
}

/// Decides and keeps the interest of `callsite` under the filter `in_force` and the boosts inside spans.
fn decide(in_force: &Filter, boosts: &Boosts, callsite: &Callsite) -> Interest {
    let on = in_force.selects(callsite.target(), callsite.level());
    let (inside, opens) = boosts.masks(callsite, on);
    callsite.set_boosts(inside, opens);
    let interest = if on {
        Interest::On
    } else if inside != 0 || opens != 0 {
        Interest::Boosted
    } else {
        Interest::Off
    };
    callsite.set_interest(interest);
    interest
}

/// Decides the interest of a callsite not seen before, and keeps it so that [`set_filter`] decides it again;
/// [`Interest::Lost`] once [`CALLSITES_MAX`] are seen.
#[cold]
pub(crate) fn see(callsite: &'static Callsite) -> Interest {
    let mut selection = lock(&SELECTION);
    if let Some(known) = callsite.interest_seen() {
        return known;
    }
    if selection.seen.len() >= CALLSITES_MAX {
        callsite.set_interest(Interest::Lost);
        return Interest::Lost;
    }
    selection.seen.push(callsite);
    decide(&selection.in_force, &selection.boosts, callsite)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Filter {
        Filter::parse(text).unwrap()
    }

    #[test]
    fn a_variable_not_set_gives_the_default_and_a_set_one_its_directives() {
        let default = Filter::up_to(Level::Info);
        let unset = Filter::from_var(Err(std::env::VarError::NotPresent), default.clone());
        assert_eq!(unset, Ok(default.clone()), "not set");
        let set = Filter::from_var(Ok("warn".to_owned()), default.clone());
        assert_eq!(
            set,
            Ok(Filter::up_to(Level::Warn)),
            "its directives win over the default"
        );
        let empty = Filter::from_var(Ok(String::new()), default.clone());
        assert_eq!(empty, Ok(Filter::OFF), "set and empty selects nothing");
        let bad = Filter::from_var(Ok("ww_tape=loud".to_owned()), default);
        assert!(matches!(bad, Err(FilterError::Level(_))), "{bad:?}");
    }

    #[test]
    fn the_longest_covering_target_decides() {
        let filter = parse("info,ww_tape=warn,ww_tape::read=trace");
        assert_eq!(filter.level_of("ww_tape::read"), Some(Level::Trace), "its own target");
        assert_eq!(
            filter.level_of("ww_tape::read::piece"),
            Some(Level::Trace),
            "a module inside"
        );
        assert_eq!(
            filter.level_of("ww_tape::write"),
            Some(Level::Warn),
            "the shorter target"
        );
        assert_eq!(
            filter.level_of("ww_tape"),
            Some(Level::Warn),
            "the shorter target itself"
        );
        assert_eq!(filter.level_of("app"), Some(Level::Info), "the default");
        assert_eq!(filter.level_of(""), Some(Level::Info), "no target takes the default");
    }

    #[test]
    fn a_target_covers_modules_not_names_it_begins() {
        let filter = parse("ww_tape=debug");
        assert_eq!(filter.level_of("ww_tape_cli"), None, "another crate");
        assert_eq!(filter.level_of("ww_tap"), None, "a shorter name");
        assert_eq!(filter.level_of("ww_tape::x"), Some(Level::Debug), "a module");
    }

    #[test]
    fn a_target_alone_is_every_level_and_off_is_none() {
        let filter = parse("eventfull_store, ww_tape = OFF ,Debug");
        assert_eq!(filter.level_of("eventfull_store"), Some(Level::Trace), "a target alone");
        assert_eq!(filter.level_of("ww_tape::read"), None, "off");
        assert_eq!(filter.level_of("x"), Some(Level::Debug), "a level in any case");
        assert!(!filter.selects("ww_tape", Level::Error), "off selects no level");
        assert!(filter.selects("x", Level::Debug), "up to the level");
        assert!(!filter.selects("x", Level::Trace), "not past it");
    }

    #[test]
    fn a_later_directive_replaces_an_earlier() {
        let filter = parse("a=trace,info,a=warn,error");
        assert_eq!(filter.level_of("a"), Some(Level::Warn), "the later target");
        assert_eq!(filter.level_of("b"), Some(Level::Error), "the later default");
    }

    #[test]
    fn empty_text_and_off_select_nothing() {
        for text in ["", " , ", "off"] {
            let filter = parse(text);
            assert_eq!(filter, Filter::OFF, "{text:?}");
            assert_eq!(filter.max_level(), None, "{text:?}");
        }
    }

    #[test]
    fn the_max_level_is_the_finest_of_any_directive() {
        assert_eq!(parse("warn,a=debug,b=off").max_level(), Some(Level::Debug));
        assert_eq!(parse("a=error").max_level(), Some(Level::Error));
        assert_eq!(Filter::up_to(Level::Info).max_level(), Some(Level::Info));
    }

    #[test]
    fn a_raise_takes_the_finer_level_of_each_target() {
        let raised =
            parse("info,ww_tape=warn,ww_tape::read::piece=off").raised(&parse("ww_tape::read=trace,app=error"));
        for (target, level) in [
            ("ww_tape::read::piece", Some(Level::Trace)),
            ("ww_tape::read", Some(Level::Trace)),
            ("ww_tape::write", Some(Level::Warn)),
            ("app", Some(Level::Info)),
            ("other", Some(Level::Info)),
        ] {
            assert_eq!(raised.level_of(target), level, "{target}");
        }
        assert_eq!(parse("warn").raised(&parse("debug")), parse("debug"), "the default too");
        assert_eq!(Filter::OFF.raised(&Filter::OFF), Filter::OFF);
        let shown = raised.to_string();
        assert_eq!(parse(&shown), raised, "{shown:?} parses back");
    }

    #[test]
    fn display_parses_back_to_the_same_filter() {
        for text in ["off", "info", "a=debug", "warn,a::b=trace,a=off,b=error", "x=off"] {
            let filter = parse(text);
            let shown = filter.to_string();
            assert_eq!(parse(&shown), filter, "{text:?} shown as {shown:?}");
        }
        assert_eq!(parse("a=debug, a::b=trace,warn").to_string(), "warn,a::b=trace,a=debug");
        assert_eq!(Filter::OFF.to_string(), "off");
    }

    #[test]
    fn refused_directives_name_themselves() {
        assert_eq!(Filter::parse("a=loud"), Err(FilterError::Level("a=loud".into())));
        assert_eq!(Filter::parse("=info"), Err(FilterError::Target("=info".into())));
        assert_eq!(
            Filter::parse("a[span]=debug"),
            Err(FilterError::Unsupported("a[span]=debug".into()))
        );
        assert_eq!(Filter::parse("a/foo"), Err(FilterError::Unsupported("a/foo".into())));
        assert_eq!(Filter::parse("a=b=c"), Err(FilterError::Level("a=b=c".into())));
    }

    #[test]
    fn limits_refuse_long_text_and_many_directives() {
        let long = "a".repeat(usize::from(FILTER_TEXT_MAX.get()) + 1);
        assert_eq!(Filter::parse(&long), Err(FilterError::TooLong));
        let at_max: Vec<String> = (0..DIRECTIVES_MAX).map(|i| format!("t{i}=info")).collect();
        assert!(Filter::parse(&at_max.join(",")).is_ok(), "DIRECTIVES_MAX fit");
        let past: Vec<String> = (0..=DIRECTIVES_MAX).map(|i| format!("t{i}=info")).collect();
        assert_eq!(Filter::parse(&past.join(",")), Err(FilterError::TooMany));
        let same: Vec<&str> = (0..=DIRECTIVES_MAX).map(|_| "t=info").collect();
        assert!(Filter::parse(&same.join(",")).is_ok(), "a repeated target counts once");
    }
}
