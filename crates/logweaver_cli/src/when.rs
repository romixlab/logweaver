//! Times as people write them, read against the time now.

use std::fmt;

use exact_units::prefix::Nano;
use exact_units::{Nanos, Secs};
use jiff::civil::{Date, Time};
use jiff::tz::AmbiguousOffset;
use jiff::{Timestamp, ZonedDateTime};
use logweaver_answer::{Utc, Window};
use logweaver_cli_args::WhenArgs;

/// The window of a question and its moment of interest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct When {
    pub(crate) window: Window,
    pub(crate) at: Option<Utc>,
}

/// A time or a duration that was not understood.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WhenError {
    /// The text is no time; the option it was given to, and the text.
    Time(&'static str, String),
    /// The text is no duration; the option and the text.
    Duration(&'static str, String),
    /// The time lies after now; the option and the text.
    Future(&'static str, String),
    /// The clocks never showed the time: they went forward over it; the option and the text.
    Skipped(&'static str, String),
    /// The window ends before it begins, or where it begins.
    Backwards,
}

impl fmt::Display for WhenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Time(option, text) => write!(
                f,
                "{option} {text}: not a time; write `19:33`, `yesterday 19:33`, `2026-12-12 19:33`, `today` or `2h`"
            ),
            Self::Duration(option, text) => {
                write!(f, "{option} {text}: not a duration; write `90s`, `10m`, `2h` or `7d`")
            }
            Self::Future(option, text) => write!(f, "{option} {text}: this time is yet to come"),
            Self::Skipped(option, text) => write!(
                f,
                "{option} {text}: no such time in this zone, the clocks went forward over it that day"
            ),
            Self::Backwards => f.write_str("--until does not lie after --since, which is 1h ago when not given"),
        }
    }
}

impl std::error::Error for WhenError {}

/// How far back a window without `--since` and `--at` reaches: an hour.
const SINCE_DEFAULT: Nanos<i64> = Nanos::new(3_600_000_000_000);

/// The letters a duration may end in, each with the length it stands for; a day is 24 hours.
const LENGTHS: [(&str, Secs<i64>); 4] = [
    ("s", Secs::new(1)),
    ("m", Secs::new(60)),
    ("h", Secs::new(3_600)),
    ("d", Secs::new(86_400)),
];

/// How many days back a time of day alone is looked for: a day may lack it, when the clocks go forward over it.
const DAYS_BACK_MAX: usize = 3;

/// The points a text names: two when the clocks went back over the time, else twice the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Points {
    first: i64,
    last: i64,
}

impl Points {
    const fn one(at: i64) -> Self {
        Self { first: at, last: at }
    }
}

/// The window `args` describe at `now`, in its zone.
///
/// With `--at` it reaches `--around` to each side; else from `--since`, or an hour ago, to `--until`, or now. A time
/// of day alone is the last one: `19:33` asked at 08:00 is yesterday's. No window reaches past `now`.
///
/// A dated time the clocks showed twice stands for both: the window holds the two, and the later is the moment of
/// interest.
pub(crate) fn window(args: &WhenArgs, now: &ZonedDateTime) -> Result<When, WhenError> {
    let end = utc(now.timestamp()).unwrap_or(i64::MAX);
    if let Some(text) = &args.at {
        let at = past("--at", text, now, end)?;
        let around = duration(&args.around)
            .filter(|around| around.get() > 0)
            .ok_or_else(|| WhenError::Duration("--around", args.around.clone()))?;
        return Ok(When {
            window: Window {
                from: Utc(at.first.saturating_sub(around.get())),
                to: Utc(at.last.saturating_add(around.get()).min(end)),
            },
            at: Some(Utc(at.last)),
        });
    }
    let from = match &args.since {
        Some(text) => past("--since", text, now, end)?.first,
        None => end.saturating_sub(SINCE_DEFAULT.get()),
    };
    let to = match &args.until {
        Some(text) => points("--until", text, now, end)?.last.min(end),
        None => end,
    };
    if to <= from {
        return Err(WhenError::Backwards);
    }
    Ok(When {
        window: Window {
            from: Utc(from),
            to: Utc(to),
        },
        at: None,
    })
}

/// The points `text` names, none of them after `end`, which is now.
fn past(option: &'static str, text: &str, now: &ZonedDateTime, end: i64) -> Result<Points, WhenError> {
    let points = points(option, text, now, end)?;
    if points.first > end {
        return Err(WhenError::Future(option, text.to_owned()));
    }
    Ok(Points {
        first: points.first,
        last: if points.last > end { points.first } else { points.last },
    })
}

/// The points `text`, given to `option`, names at `now`, which is `end` in UTC.
///
/// A date after today's that lies past the last nanosecond a [`Utc`] holds is that last one: it is yet to come too.
fn points(option: &'static str, text: &str, now: &ZonedDateTime, end: i64) -> Result<Points, WhenError> {
    let not_a_time = || WhenError::Time(option, text.to_owned());
    let trimmed = text.trim();
    if let Some(ago) = duration(trimmed) {
        return Ok(Points::one(end.saturating_sub(ago.get())));
    }
    if let Some(time) = time_of_day(trimmed) {
        return last_shown(time, now, end).map(Points::one).ok_or_else(not_a_time);
    }
    let (day, time) = match trimmed.split_once(' ') {
        Some((day, time)) => (day, Some(time_of_day(time.trim_start()).ok_or_else(not_a_time)?)),
        None => (trimmed, None),
    };
    let date = match day {
        "today" => now.date(),
        "yesterday" => now.date().yesterday().map_err(|_beyond_the_calendar| not_a_time())?,
        day => Date::strptime("%Y-%m-%d", day).map_err(|_said_as_a_whole| not_a_time())?,
    };
    let beyond = || {
        if date > now.date() {
            Ok(Points::one(i64::MAX))
        } else {
            Err(not_a_time())
        }
    };
    let Some(time) = time else {
        let start = date.to_zoned_datetime(now.time_zone().clone()).ok();
        let start = start.and_then(|start| utc(start.timestamp()));
        return start.map_or_else(beyond, |start| Ok(Points::one(start)));
    };
    match shown(date, time, now) {
        Shown::Never => Err(WhenError::Skipped(option, text.to_owned())),
        Shown::At(points) => Ok(points),
        Shown::Beyond => beyond(),
    }
}

/// When the clocks of a zone showed a time.
enum Shown {
    /// Then.
    At(Points),
    /// They went forward over it.
    Never,
    /// Outside the times a question can name.
    Beyond,
}

/// When the clocks of `now`'s zone showed `time` on `date`.
fn shown(date: Date, time: Time, now: &ZonedDateTime) -> Shown {
    let ambiguous = now.time_zone().to_ambiguous_zoned_datetime(date.to_datetime(time));
    if matches!(ambiguous.offset(), AmbiguousOffset::Gap { .. }) {
        return Shown::Never;
    }
    let first = ambiguous.clone().earlier().ok().and_then(|at| utc(at.timestamp()));
    let last = ambiguous.later().ok().and_then(|at| utc(at.timestamp()));
    match (first, last) {
        (Some(first), Some(last)) => Shown::At(Points { first, last }),
        _ => Shown::Beyond,
    }
}

/// The last point up to `end` at which the clocks showed `time`.
fn last_shown(time: Time, now: &ZonedDateTime, end: i64) -> Option<i64> {
    let days = std::iter::successors(Some(now.date()), |day| day.yesterday().ok());
    days.take(DAYS_BACK_MAX).find_map(|day| match shown(day, time, now) {
        Shown::At(points) => [points.last, points.first].into_iter().find(|at| *at <= end),
        Shown::Never | Shown::Beyond => None,
    })
}

/// `19:33` or `19:33:05`.
fn time_of_day(text: &str) -> Option<Time> {
    ["%H:%M", "%H:%M:%S"]
        .iter()
        .find_map(|format| Time::strptime(format, text).ok())
}

/// The length `90s`, `10m`, `2h` or `7d` stands for: a whole number and one of [`LENGTHS`].
fn duration(text: &str) -> Option<Nanos<i64>> {
    let (count, one) = LENGTHS
        .iter()
        .find_map(|(letter, one)| Some((text.strip_suffix(letter)?, *one)))?;
    // `parse` alone would take `+5` and `-5`
    if !count.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    one.checked_mul(count.parse().ok()?)?.to::<Nano, i64>()
}

/// `at` as nanoseconds of UTC; `None` when they do not fit.
fn utc(at: Timestamp) -> Option<i64> {
    i64::try_from(at.as_nanosecond()).ok()
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;
    use jiff::tz::TimeZone;

    use super::*;

    /// Central Europe's rule: forward at 02:00 on the last Sunday of March, back at 03:00 on the last of October.
    fn zone() -> TimeZone {
        TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap()
    }

    fn at(day: (i16, i8, i8), hour: i8, minute: i8) -> ZonedDateTime {
        let (year, month, day) = day;
        let civil = date(year, month, day).at(hour, minute, 0, 0);
        zone().to_ambiguous_zoned_datetime(civil).unambiguous().unwrap()
    }

    fn nanos(at: &ZonedDateTime) -> i64 {
        utc(at.timestamp()).unwrap()
    }

    fn at_args(text: &str, around: &str) -> WhenArgs {
        WhenArgs {
            at: Some(text.to_owned()),
            around: around.to_owned(),
            ..WhenArgs::default()
        }
    }

    fn since(since: Option<&str>, until: Option<&str>) -> WhenArgs {
        WhenArgs {
            since: since.map(str::to_owned),
            until: until.map(str::to_owned),
            ..WhenArgs::default()
        }
    }

    const SECOND: i64 = 1_000_000_000;
    const MINUTE: i64 = 60 * SECOND;
    const HOUR: i64 = 60 * MINUTE;
    const DAY: (i16, i8, i8) = (2026, 12, 12);

    /// The point `text` names, as `--at` takes it.
    fn moment(text: &str, now: &ZonedDateTime) -> i64 {
        window(&at_args(text, "10m"), now).unwrap().at.unwrap().0
    }

    #[test]
    fn without_times_the_window_is_the_last_hour() {
        let now = at(DAY, 20, 0);
        let when = window(&since(None, None), &now).unwrap();
        assert_eq!(when.at, None);
        assert_eq!(when.window.to.0, nanos(&now));
        assert_eq!(when.window.from.0, nanos(&now) - HOUR);
    }

    #[test]
    fn each_form_names_its_point() {
        let now = at(DAY, 20, 0);
        let cases = [
            ("19:33", at(DAY, 19, 33)),
            ("today", at(DAY, 0, 0)),
            ("today 08:00", at(DAY, 8, 0)),
            ("yesterday", at((2026, 12, 11), 0, 0)),
            ("yesterday 19:33", at((2026, 12, 11), 19, 33)),
            ("2026-12-01", at((2026, 12, 1), 0, 0)),
            ("2026-12-01 19:33", at((2026, 12, 1), 19, 33)),
            ("90s", at(DAY, 19, 58)),
            ("10m", at(DAY, 19, 50)),
            ("2h", at(DAY, 18, 0)),
            ("7d", at((2026, 12, 5), 20, 0)),
        ];
        for (text, expected) in cases {
            let expected = nanos(&expected) + if text == "90s" { 30 * SECOND } else { 0 };
            assert_eq!(moment(text, &now), expected, "{text}");
            let from = window(&since(Some(text), None), &now).unwrap().window.from.0;
            assert_eq!(from, expected, "--since {text}");
        }
        assert_eq!(moment("19:33:05", &now), nanos(&at(DAY, 19, 33)) + 5 * SECOND);
    }

    #[test]
    fn a_time_of_day_alone_is_the_last_one() {
        assert_eq!(moment("19:33", &at(DAY, 8, 0)), nanos(&at((2026, 12, 11), 19, 33)));
        assert_eq!(moment("19:33", &at(DAY, 19, 33)), nanos(&at(DAY, 19, 33)), "now itself");
    }

    #[test]
    fn at_reaches_around_to_each_side_and_not_past_now() {
        let now = at(DAY, 19, 35);
        let when = window(&at_args("19:33", "10m"), &now).unwrap();
        assert_eq!(when.window.from.0, nanos(&at(DAY, 19, 23)));
        assert_eq!(when.window.to.0, nanos(&now));
        let when = window(&at_args("19:33", "1m"), &now).unwrap();
        assert_eq!(when.window.to.0, nanos(&at(DAY, 19, 34)));
    }

    #[test]
    fn until_past_now_ends_now() {
        let now = at(DAY, 20, 0);
        let when = window(&since(Some("today"), Some("2026-12-13 08:00")), &now).unwrap();
        assert_eq!(when.window.to.0, nanos(&now));
        for far in ["2999-01-01", "2999-01-01 08:00"] {
            assert_eq!(window(&since(Some("today"), Some(far)), &now), Ok(when), "{far}");
        }
    }

    #[test]
    fn a_time_the_clocks_skipped_is_told_and_the_day_before_is_the_last_one() {
        // On 29 March 2026 the clocks went from 02:00 to 03:00
        let now = at((2026, 3, 29), 12, 0);
        let text = "2026-03-29 02:30";
        assert_eq!(
            window(&at_args(text, "10m"), &now),
            Err(WhenError::Skipped("--at", text.to_owned()))
        );
        assert_eq!(moment("02:30", &now), nanos(&at((2026, 3, 28), 2, 30)));
        assert_eq!(
            moment("1d", &now),
            nanos(&at((2026, 3, 28), 11, 0)),
            "a day ago is 24 hours ago"
        );
    }

    #[test]
    fn a_time_the_clocks_showed_twice() {
        // On 25 October 2026 the clocks went from 03:00 to 02:00
        let day = (2026, 10, 25);
        let now = at(day, 12, 0);
        let second = nanos(&at(day, 3, 0)) - 30 * MINUTE;
        assert_eq!(moment("02:30", &now), second, "the last one");
        let when = window(&at_args("2026-10-25 02:30", "10m"), &now).unwrap();
        assert_eq!(when.at, Some(Utc(second)));
        assert_eq!(
            when.window.from.0,
            second - HOUR - 10 * MINUTE,
            "both are in the window"
        );
        assert_eq!(when.window.to.0, second + 10 * MINUTE);
        let both = window(&since(Some("2026-10-25 02:30"), Some("2026-10-25 02:30")), &now).unwrap();
        assert_eq!(both.window.to.0 - both.window.from.0, HOUR);

        let between = Timestamp::from_nanosecond(i128::from(second - 10 * MINUTE)).unwrap();
        let between = between.to_zoned_datetime(zone());
        assert_eq!(moment("02:30", &between), second - HOUR, "the second is yet to come");
        assert_eq!(moment("2026-10-25 02:30", &between), second - HOUR);
    }

    #[test]
    fn what_is_yet_to_come_is_told() {
        let now = at(DAY, 8, 0);
        for text in [
            "today 19:33",
            "2026-12-13",
            "2027-01-01 00:00",
            // Past the last nanosecond an i64 holds, which lies in 2262
            "2999-01-01",
            "2999-01-01 08:00",
            "9999-12-31",
        ] {
            assert_eq!(
                window(&at_args(text, "10m"), &now),
                Err(WhenError::Future("--at", text.to_owned()))
            );
            assert_eq!(
                window(&since(Some(text), None), &now),
                Err(WhenError::Future("--since", text.to_owned()))
            );
        }
    }

    #[test]
    fn a_window_that_holds_nothing_is_told() {
        let now = at(DAY, 20, 0);
        for (from, until) in [
            (Some("1h"), "2h"),
            (Some("19:33"), "19:33"),
            (None, "yesterday"),
            (Some("0s"), "0s"),
        ] {
            assert_eq!(
                window(&since(from, Some(until)), &now),
                Err(WhenError::Backwards),
                "{from:?} {until}"
            );
        }
    }

    #[test]
    fn what_is_no_time_is_told_with_its_option() {
        let now = at(DAY, 20, 0);
        let long = "9".repeat(30) + "d";
        for text in [
            "",
            "soon",
            "25:00",
            "19:33 yesterday",
            "2026-13-01",
            // Before the first nanosecond an i64 holds
            "0001-01-01",
            "0001-01-01 08:00",
            "today soon",
            "-5m",
            "5",
            "5w",
            "é",
            &long,
        ] {
            assert_eq!(
                window(&since(Some(text), None), &now),
                Err(WhenError::Time("--since", text.to_owned()))
            );
            assert_eq!(
                window(&since(None, Some(text)), &now),
                Err(WhenError::Time("--until", text.to_owned()))
            );
        }
        for around in ["", "19:33", "0m", "5"] {
            assert_eq!(
                window(&at_args("19:33", around), &now),
                Err(WhenError::Duration("--around", around.to_owned()))
            );
        }
    }
}
