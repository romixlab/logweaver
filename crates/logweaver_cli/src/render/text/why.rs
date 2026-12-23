//! Failures as text: each with its cause, the lines around it, and since when it occurs.

use std::io;

use exact_units::{Count, units};
use logweaver_answer::{Answer, Beside, Burst, Cause, Change, Failure, History, Line, Link, Linked, Pace, Since};

use super::lists;
use super::page::{Look, Page, Row, counted, errors, length};

/// How many bursts of a history are shown, the newest, unless `--all` asks for every one.
const BURSTS_SHOWN_MAX: usize = 5;

/// Why something failed: the failures, what changed, what else failed, since when.
pub(super) fn why(page: &mut Page<'_>, answer: &Answer) -> io::Result<()> {
    failures(page, &answer.failures)?;
    changed(page, &answer.changes)?;
    if answer.failures.is_empty() {
        return Ok(());
    }
    failed_beside(page, &answer.beside)?;
    since(page, &answer.history)
}

/// Each failure with its cause and the lines around it.
fn failures(page: &mut Page<'_>, failures: &[Failure]) -> io::Result<()> {
    if failures.is_empty() {
        return page.none("failure");
    }
    for (at, failure) in failures.iter().enumerate() {
        if at > 0 {
            page.blank()?;
        }
        conclusion(page, 0, failure)?;
        cause(page, 2, &failure.cause)?;
        around(page, failure)?;
    }
    Ok(())
}

fn changed(page: &mut Page<'_>, changes: &[Change]) -> io::Result<()> {
    if changes.is_empty() {
        return page.heading("Nothing is logged that changed before.");
    }
    page.heading("What changed, the newest first:")?;
    lists::change_rows(page, changes)
}

fn failed_beside(page: &mut Page<'_>, others: &[Beside]) -> io::Result<()> {
    if others.is_empty() {
        return page.heading("Nothing else failed then.");
    }
    page.heading("What else failed then:")?;
    for beside in others {
        beside_row(page, beside)?;
    }
    Ok(())
}

fn since(page: &mut Page<'_>, history: &[History]) -> io::Result<()> {
    if history.is_empty() {
        return page.heading("Since when it occurs is not known.");
    }
    page.heading("Since when:")?;
    history_rows(page, history)
}

/// The failures by kind, each with its cause.
pub(super) fn errors_by_kind(page: &mut Page<'_>, answer: &Answer) -> io::Result<()> {
    if answer.failures.is_empty() {
        return page.none("error");
    }
    page.head(&answer.failures, "kind of error", "kinds of error")?;
    for failure in &answer.failures {
        conclusion(page, 2, failure)?;
        cause(page, 4, &failure.cause)?;
    }
    Ok(())
}

/// Since when and how often each kind of failure occurs.
pub(super) fn history(page: &mut Page<'_>, answer: &Answer) -> io::Result<()> {
    if answer.history.is_empty() {
        return page.none("failure");
    }
    page.head(&answer.history, "kind of failure", "kinds of failure")?;
    history_rows(page, &answer.history)
}

/// What failed, when, and how often.
fn conclusion(page: &mut Page<'_>, indent: usize, failure: &Failure) -> io::Result<()> {
    let line = &failure.line;
    let row = page
        .row(indent)
        .whole(Look::Name, &page.name(&line.place))
        .text(Look::Bad, "failed at")
        .whole(Look::Heading, &page.full(line.at))
        .glue(":")
        .text(Look::Heading, &line.message);
    let row = if failure.count.get() > 1 {
        row.text(Look::Plain, &format!("({} of this kind)", errors(failure.count)))
    } else {
        row
    };
    page.put(&row)
}

fn cause(page: &mut Page<'_>, indent: usize, cause: &Cause) -> io::Result<()> {
    let row = page.row(indent);
    let unsaid = "The logs do not say why.";
    let row = match cause {
        Cause::Named(text) => row.text(Look::Heading, "Cause:").cause(text),
        // Time alone is no cause, whoever answered
        Cause::Earlier(Linked { by: Link::Time, .. }) | Cause::NotLogged => row.text(Look::Heading, unsaid),
        Cause::Earlier(linked) => {
            let row = row.text(Look::Heading, "Cause: an earlier line,");
            page.line(link(row, &linked.by).glue(":"), &linked.line)
        }
        Cause::Unknown(_) => row.text(Look::Heading, "The cause is of a sort this version does not know."),
    };
    page.put(&row)
}

/// What links a line to the failure, in words.
fn link(row: Row, by: &Link) -> Row {
    match by {
        Link::Trace => row.text(Look::Plain, "same trace"),
        Link::Field(name) => row.text(Look::Plain, "same").whole(Look::Plain, name),
        Link::Time => row.text(Look::Plain, "at the same time"),
        Link::Unknown(_) => row.text(Look::Plain, "linked in a way this version does not know"),
    }
}

/// The failure among the lines that belong to it, by time.
fn around(page: &mut Page<'_>, failure: &Failure) -> io::Result<()> {
    let related = failure.related.iter().filter(|linked| linked.line != failure.line);
    let mut lines: Vec<(&Line, Option<&Link>)> = related.map(|linked| (&linked.line, Some(&linked.by))).collect();
    lines.push((&failure.line, None));
    lines.sort_by_key(|(line, _)| line.at);
    for (line, by) in lines {
        let row = page.line(page.row(4), line).glue(" ·");
        let row = match by {
            Some(by) => link(row, by),
            None => row.text(Look::Bad, "this failure"),
        };
        page.put(&row)?;
    }
    Ok(())
}

fn beside_row(page: &mut Page<'_>, beside: &Beside) -> io::Result<()> {
    let row = page
        .row(2)
        .whole(Look::Dim, &page.when(beside.first))
        .whole(Look::Name, &page.name(&beside.place))
        .glue(":")
        .text(Look::Plain, &beside.kind.text)
        .glue(",")
        .whole(Look::Plain, &errors(beside.count));
    page.put(&row)
}

fn history_rows(page: &mut Page<'_>, history: &[History]) -> io::Result<()> {
    for history in history {
        let row = page
            .row(2)
            .whole(Look::Name, &page.name(&history.place))
            .glue(":")
            .text(Look::Plain, &history.kind.text);
        page.put(&row)?;
        let row = page.row(4).whole(Look::Plain, &errors(history.count));
        let row = match history.since {
            Since::Exactly(at) => row.text(Look::Plain, "since").whole(Look::Heading, &page.when(at)),
            Since::AtLeast(at) => row
                .text(Look::Plain, "since")
                .whole(Look::Heading, &page.when(at))
                .text(Look::Plain, "or earlier, the logs kept begin there"),
            Since::Unknown(_) => row.text(Look::Plain, "since a time this version cannot read"),
        };
        let row = row
            .glue(",")
            .text(Look::Plain, "the last at")
            .whole(Look::Plain, &page.when(history.last));
        match &history.pace {
            Pace::Few | Pace::Unknown(_) => page.put(&row)?,
            Pace::Steady(every) => {
                let every = format!("one every {}", length(*every));
                page.put(&row.glue(",").text(Look::Plain, "about").whole(Look::Plain, &every))?;
            }
            Pace::Bursts(bursts) => {
                page.put(&row.glue(",").text(Look::Plain, "in bursts:"))?;
                burst_rows(page, bursts)?;
            }
        }
    }
    Ok(())
}

fn burst_rows(page: &mut Page<'_>, bursts: &[Burst]) -> io::Result<()> {
    let left_out = if page.all {
        0
    } else {
        bursts.len().saturating_sub(BURSTS_SHOWN_MAX)
    };
    if left_out > 0 {
        let earlier = counted(
            Count::<units::Item, u64>::new(u64::try_from(left_out).unwrap_or(u64::MAX)),
            "earlier burst",
            "earlier bursts",
        );
        let row = page
            .row(6)
            .text(Look::Dim, &format!("{earlier}; --all shows every one"));
        page.put(&row)?;
    }
    for burst in bursts.iter().skip(left_out) {
        let row = page
            .row(6)
            .whole(Look::Plain, &page.when(burst.first))
            .text(Look::Plain, "to")
            .whole(Look::Plain, &page.when(burst.last))
            .glue(",")
            .whole(Look::Plain, &errors(burst.count));
        page.put(&row)?;
    }
    Ok(())
}
