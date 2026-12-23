//! Rows of text that break between words, never inside a time or a name.

use std::io::{self, Write};

use exact_units::{Count, Nanos, units};
use jiff::civil::Date;
use jiff::{Timestamp, ZonedDateTime};
use logweaver_answer::{Answer, Gap, Line, Place, Question, Shown, Sight, Utc, Window};
use logweaver_core::{Level, Piece, SECRET_SHOWN, pieces};
use vc_ui::{Paint, escape, visible_width};

use super::Style;

/// Columns by which the rest of a broken row stands further in.
const HANG: usize = 4;

/// How a word looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Look {
    Plain,
    Heading,
    Bad,
    Warning,
    Dim,
    Name,
}

impl Look {
    fn paint(self, paint: Paint, text: &str) -> String {
        match self {
            Self::Plain => text.to_owned(),
            Self::Heading => paint.paint(vc_ui::HEADING, text),
            Self::Bad => paint.err(text),
            Self::Warning => paint.warn(text),
            Self::Dim => paint.dim(text),
            Self::Name => paint.id(text),
        }
    }
}

/// What of a text's private values was shown as shapes, the least first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Hidden {
    Nothing,
    Values,
    /// Values, the cause of a failure among them.
    Cause,
}

/// A row in the making: words a line may break between.
#[derive(Clone, Debug)]
pub(super) struct Row {
    paint: Paint,
    indent: usize,
    words: Vec<(String, usize)>,
    hidden: Hidden,
}

impl Row {
    fn push(&mut self, look: Look, word: &str) {
        self.words.push((look.paint(self.paint, word), visible_width(word)));
    }

    fn hide(&mut self, what: Hidden) {
        self.hidden = self.hidden.max(what);
    }

    /// Text that may break at its spaces. Whatever a terminal would act on in it is escaped.
    pub(super) fn text(mut self, look: Look, text: &str) -> Self {
        if holds_shape(text) {
            self.hide(Hidden::Values);
        }
        for word in escape(text).split(' ') {
            self.push(look, word);
        }
        self
    }

    /// The cause of a failure, as [`Self::text`] writes it. A hidden one is named in the page's last line.
    pub(super) fn cause(mut self, text: &str) -> Self {
        if holds_shape(text) {
            self.hide(Hidden::Cause);
        }
        self.text(Look::Plain, text)
    }

    /// Text that never breaks: a time, a name. Whatever a terminal would act on in it is escaped.
    pub(super) fn whole(mut self, look: Look, text: &str) -> Self {
        if holds_shape(text) {
            self.hide(Hidden::Values);
        }
        self.push(look, &escape(text));
        self
    }

    /// A mark right behind the last word.
    pub(super) fn glue(mut self, mark: &str) -> Self {
        if let Some((shown, width)) = self.words.last_mut() {
            shown.push_str(mark);
            *width = width.saturating_add(visible_width(mark));
        }
        self
    }
}

/// Whether `text` holds the shape of a value in its place ([`logweaver_core::Shape`]).
fn holds_shape(text: &str) -> bool {
    ["<text, ", "<binary, ", "<number>", "<bool>"]
        .iter()
        .any(|shape| text.contains(shape))
}

/// Where an answer is written, and what its rows share.
pub(super) struct Page<'a> {
    out: &'a mut dyn Write,
    style: &'a Style,
    window: Window,
    units: &'a [String],
    sight: Sight,
    many_hosts: bool,
    unread: bool,
    /// Whether lists are given whole, as `--all` asks.
    pub(super) all: bool,
    given_max: Count<units::Item, u32>,
    hidden: Hidden,
}

impl<'a> Page<'a> {
    pub(super) fn new(out: &'a mut dyn Write, question: &'a Question, answer: &Answer, style: &'a Style) -> Self {
        Self {
            out,
            style,
            window: answer.window,
            units: &question.about.units,
            sight: answer.sight,
            many_hosts: answer.hosts.len() > 1,
            unread: answer.gaps.iter().any(|gap| !matches!(gap, Gap::Clock { .. })),
            all: question.limits.given_max.get() == u32::MAX,
            given_max: question.limits.given_max,
            hidden: Hidden::Nothing,
        }
    }

    /// Whether `--all` gives more of a list that holds `given` items: the question's own limit cut it, no smaller one.
    pub(super) fn is_raised_by_all(&self, given: Count<units::Item, u64>) -> bool {
        !self.all && given.get() >= u64::from(self.given_max.get())
    }

    /// An empty row, `indent` columns in.
    pub(super) fn row(&self, indent: usize) -> Row {
        Row {
            paint: self.style.paint,
            indent,
            words: Vec::new(),
            hidden: Hidden::Nothing,
        }
    }

    /// Writes `row`, broken between words where the terminal ends.
    pub(super) fn put(&mut self, row: &Row) -> io::Result<()> {
        self.hidden = self.hidden.max(row.hidden);
        let hang = row.indent.saturating_add(HANG);
        let mut column = row.indent;
        write!(self.out, "{:1$}", "", row.indent)?;
        for (at, (word, width)) in row.words.iter().enumerate() {
            let end = column.saturating_add(1).saturating_add(*width);
            if at == 0 {
                column = column.saturating_add(*width);
            } else if self.style.width.is_some_and(|max| end > max) {
                write!(self.out, "\n{:hang$}", "")?;
                column = hang.saturating_add(*width);
            } else {
                self.out.write_all(b" ")?;
                column = end;
            }
            self.out.write_all(word.as_bytes())?;
        }
        self.out.write_all(b"\n")
    }

    /// Writes an empty line.
    pub(super) fn blank(&mut self) -> io::Result<()> {
        self.out.write_all(b"\n")
    }

    /// Writes an empty line and a heading.
    pub(super) fn heading(&mut self, text: &str) -> io::Result<()> {
        self.blank()?;
        self.put(&self.row(0).text(Look::Heading, text))
    }

    /// Writes what heads the list of `items`: how many, of which programs, in which window.
    pub(super) fn head<T>(&mut self, items: &[T], one: &str, many: &str) -> io::Result<()> {
        let count = Count::<units::Item, u64>::new(u64::try_from(items.len()).unwrap_or(u64::MAX));
        let row = self.row(0).text(Look::Heading, &counted(count, one, many));
        self.put(&self.over(row).glue(":"))
    }

    /// Writes that the window holds no `what`, and that a gap may be why.
    pub(super) fn none(&mut self, what: &str) -> io::Result<()> {
        let row = self.row(0).text(Look::Heading, &format!("No {what}"));
        let row = self.over(row).glue(".");
        let row = if self.unread {
            row.text(Look::Plain, "The logs could not be read in full, see below.")
        } else {
            row
        };
        self.put(&row)
    }

    /// `row` with the programs asked about and the window.
    fn over(&self, row: Row) -> Row {
        let row = if self.units.is_empty() {
            row
        } else {
            row.text(Look::Plain, "of").text(Look::Name, &self.units.join(", "))
        };
        row.text(Look::Plain, "from")
            .whole(Look::Plain, &self.full(self.window.from))
            .text(Look::Plain, "to")
            .whole(Look::Plain, &self.full(self.window.to))
    }

    /// Writes the last line when values were hidden: what shows them.
    pub(super) fn hint(&mut self) -> io::Result<()> {
        if self.sight == Sight::Private {
            return Ok(());
        }
        let hint = match self.hidden {
            Hidden::Nothing => return Ok(()),
            Hidden::Values => "Private values are shown as their shape; --private shows them.",
            Hidden::Cause => "Private values, a cause among them, are shown as their shape; --private shows them.",
        };
        self.blank()?;
        self.put(&self.row(0).text(Look::Dim, hint))
    }

    fn zoned(&self, at: Utc) -> Option<ZonedDateTime> {
        let at = Timestamp::from_nanosecond(i128::from(at.0)).ok()?;
        Some(at.to_zoned_datetime(self.style.zone.clone()))
    }

    fn date(&self, at: Utc) -> Option<Date> {
        self.zoned(at).map(|at| at.date())
    }

    fn formatted(&self, at: Utc, format: &str) -> String {
        match self.zoned(at) {
            Some(zoned) => zoned.strftime(format).to_string(),
            None => format!("{} after 1970", Nanos::<i64>::new(at.0)),
        }
    }

    /// `at` with its date and year, to the second.
    pub(super) fn full(&self, at: Utc) -> String {
        self.formatted(at, "%-d %b %Y %H:%M:%S")
    }

    /// `at` to the millisecond, with the date where the window does not already say it.
    pub(super) fn when(&self, at: Utc) -> String {
        let last = self.date(Utc(self.window.to.0.saturating_sub(1)));
        let day = self.date(at);
        let format = if day == last && self.date(self.window.from) == last {
            "%H:%M:%S%.3f"
        } else if day.map(Date::year) == last.map(Date::year) {
            "%-d %b %H:%M:%S%.3f"
        } else {
            "%-d %b %Y %H:%M:%S%.3f"
        };
        self.formatted(at, format)
    }

    /// The program of `place`, with its PC when the answer has several.
    pub(super) fn name(&self, place: &Place) -> String {
        if self.many_hosts {
            format!("{}/{}", place.host, place.unit)
        } else {
            place.unit.clone()
        }
    }

    /// `row` with `line`: its time, level, program, message, the fields its message lacks, its length and repeats.
    pub(super) fn line(&self, row: Row, line: &Line) -> Row {
        let look = match line.level {
            Level::Error => Look::Bad,
            Level::Warn => Look::Warning,
            Level::Info => Look::Plain,
            Level::Debug | Level::Trace => Look::Dim,
        };
        let mut row = row
            .whole(Look::Dim, &self.when(line.at))
            .whole(look, &format!("{:<5}", line.level.as_str()))
            .whole(Look::Name, &self.name(&line.place))
            .glue(":")
            .text(Look::Plain, &line.message);
        for field in &line.fields {
            // A secret is shown to nobody
            if matches!(&field.value, Shown::Hidden(shape) if shape != SECRET_SHOWN) {
                row.hide(Hidden::Values);
            }
            if !in_message(&line.kind, &field.name) && !is_message(&field.value, &line.message) {
                row = row.text(Look::Dim, &format!("{}={}", field.name, value(&field.value)));
            }
        }
        if let Some(elapsed) = line.elapsed {
            row = row.whole(Look::Plain, &format!("took {}", length(elapsed)));
        }
        if let Some(repeats) = line.repeats {
            let times = counted(repeats.count, "time", "times");
            row = row
                .whole(Look::Heading, &times)
                .text(Look::Plain, "up to")
                .whole(Look::Dim, &self.when(repeats.last));
        }
        row
    }
}

/// Whether the message of `kind` holds the value of field `name`.
fn in_message(kind: &str, name: &str) -> bool {
    pieces(kind).any(|piece| match piece {
        // `{all:?}` is field `all` with a format
        Piece::Field(field) => field.split(':').next() == Some(name),
        Piece::Text(_) => false,
    })
}

/// Whether `value` is the whole of `message`, as the text of a bridge's line is.
fn is_message(value: &Shown, message: &str) -> bool {
    match value {
        Shown::Value(text) | Shown::Hidden(text) => text == message,
        Shown::Unknown(_) => false,
    }
}

/// A field's value, in quotes where it would run into the text around it.
fn value(shown: &Shown) -> String {
    match shown {
        Shown::Value(value) if value.is_empty() || value.contains(char::is_whitespace) => format!("\"{value}\""),
        Shown::Value(value) => value.clone(),
        Shown::Hidden(shape) => shape.clone(),
        Shown::Unknown(_) => "?".to_owned(),
    }
}

/// `count` with its noun: `1 line`, `2 lines`.
pub(super) fn counted<Of>(count: Count<Of, u64>, one: &str, many: &str) -> String {
    let count = count.get();
    format!("{count} {}", if count == 1 { one } else { many })
}

/// `count` lines of failure in words.
pub(super) fn errors(count: Count<units::Line, u64>) -> String {
    counted(count, "error", "errors")
}

const MICRO: Nanos<u64> = Nanos::new(1_000);
const MILLI: Nanos<u64> = Nanos::new(1_000_000);
const SECOND: Nanos<u64> = Nanos::new(1_000_000_000);
const MINUTE: Nanos<u64> = Nanos::new(60_000_000_000);
const HOUR: Nanos<u64> = Nanos::new(3_600_000_000_000);
const DAY: Nanos<u64> = Nanos::new(86_400_000_000_000);

/// A length of time as a person reads it: `310 ms`, `4.2 s`, `2 h 5 min`.
pub(super) fn length(time: Nanos<u64>) -> String {
    if time < MICRO {
        time.to_string()
    } else if time < MILLI {
        tenths(time, MICRO, "µs")
    } else if time < SECOND {
        tenths(time, MILLI, "ms")
    } else if time < MINUTE {
        tenths(time, SECOND, "s")
    } else if time < HOUR {
        pair(time, (MINUTE, "min"), (SECOND, "s"))
    } else if time < DAY {
        pair(time, (HOUR, "h"), (MINUTE, "min"))
    } else {
        pair(time, (DAY, "d"), (HOUR, "h"))
    }
}

/// How often `unit` fits into `time`, and what is left.
fn split(time: Nanos<u64>, unit: Nanos<u64>) -> (u64, Nanos<u64>) {
    let whole = time.get().checked_div(unit.get()).unwrap_or_default();
    (whole, time.saturating_sub(unit.saturating_mul(whole)))
}

fn tenths(time: Nanos<u64>, unit: Nanos<u64>, name: &str) -> String {
    let (whole, rest) = split(time, unit);
    match split(rest.saturating_mul(10), unit).0 {
        0 => format!("{whole} {name}"),
        tenth => format!("{whole}.{tenth} {name}"),
    }
}

fn pair(time: Nanos<u64>, big: (Nanos<u64>, &str), small: (Nanos<u64>, &str)) -> String {
    let (whole, rest) = split(time, big.0);
    match split(rest, small.0).0 {
        0 => format!("{whole} {}", big.1),
        part => format!("{whole} {} {part} {}", big.1, small.1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_reads_in_the_unit_that_fits() {
        let cases = [
            (0, "0 ns"),
            (999, "999 ns"),
            (1_000, "1 µs"),
            (310_000_000, "310 ms"),
            (4_250_000_000, "4.2 s"),
            (60_000_000_000, "1 min"),
            (65_000_000_000, "1 min 5 s"),
            (7_500_000_000_000, "2 h 5 min"),
            (604_800_000_000_000, "7 d"),
            (u64::MAX, "213503 d 23 h"),
        ];
        for (time, expected) in cases {
            assert_eq!(length(Nanos::new(time)), expected);
        }
    }

    #[test]
    fn a_field_is_found_in_its_message() {
        assert!(in_message("read {piece} of {all:?}", "piece"), "plain");
        assert!(in_message("read {piece} of {all:?}", "all"), "with a format");
        assert!(!in_message("read {pieces}", "piece"), "another name");
        assert!(!in_message("write {{piece}} to name it", "piece"), "braces as text");
    }
}
