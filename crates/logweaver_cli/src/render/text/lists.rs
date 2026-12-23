//! Lists of an answer as text: lines, runs, changes, what fell silent, slow requests.

use std::io;

use exact_units::{Nanos, Percent};
use logweaver_answer::{Answer, Change, Quiet, RunEnd, RunInfo, Share, Slow};

use super::page::{Look, Page, counted, length};

pub(super) fn lines(page: &mut Page<'_>, answer: &Answer) -> io::Result<()> {
    if answer.lines.is_empty() {
        return page.none("line");
    }
    page.head(&answer.lines, "line", "lines")?;
    for line in &answer.lines {
        page.put(&page.line(page.row(2), line))?;
    }
    Ok(())
}

pub(super) fn runs(page: &mut Page<'_>, answer: &Answer) -> io::Result<()> {
    if answer.runs.is_empty() {
        return page.none("run");
    }
    page.head(&answer.runs, "run", "runs")?;
    for run in &answer.runs {
        run_rows(page, run)?;
    }
    Ok(())
}

fn run_rows(page: &mut Page<'_>, run: &RunInfo) -> io::Result<()> {
    let (look, end) = match run.end {
        RunEnd::Finished => (Look::Plain, "finished"),
        RunEnd::Killed => (
            Look::Bad,
            "stopped without an end (killed, crashed, or the PC went down)",
        ),
        RunEnd::Running => (Look::Plain, "still running"),
        RunEnd::Unknown(_) => (Look::Warning, "ended in a way this version does not know"),
    };
    let row = page.row(2).whole(Look::Name, &page.name(&run.place));
    let row = if run.version.is_empty() {
        row
    } else {
        row.whole(Look::Plain, &run.version)
    };
    let row = row
        .text(Look::Plain, "started")
        .whole(Look::Heading, &page.when(run.started))
        .glue(",")
        .text(look, end)
        .glue(",");
    let row = match run.last {
        Some(last) => row
            .text(Look::Plain, "last record at")
            .whole(Look::Plain, &page.when(last)),
        None => row.text(Look::Plain, "no record"),
    };
    page.put(&row.glue(",").whole(Look::Dim, &format!("run {}", run.place.run)))?;
    for line in &run.last_lines {
        page.put(&page.line(page.row(4), line))?;
    }
    if !run.threads.is_empty() {
        let mut row = page.row(4).text(Look::Dim, "Records by thread");
        for thread in &run.threads {
            let records = format!("{} {}", thread.thread, thread.records.get());
            row = row.glue(",").whole(Look::Dim, &records);
        }
        page.put(&row)?;
    }
    Ok(())
}

pub(super) fn changes(page: &mut Page<'_>, answer: &Answer) -> io::Result<()> {
    if answer.changes.is_empty() {
        return page.none("change");
    }
    page.head(&answer.changes, "change", "changes")?;
    change_rows(page, &answer.changes)
}

/// A row for each of `changes`.
pub(super) fn change_rows(page: &mut Page<'_>, changes: &[Change]) -> io::Result<()> {
    for change in changes {
        let mut row = page
            .row(2)
            .whole(Look::Dim, &page.when(change.line.at))
            .whole(Look::Name, &page.name(&change.line.place))
            .glue(":")
            .whole(Look::Plain, &change.what)
            .text(Look::Heading, &change.subject);
        row = match (change.from.is_empty(), change.to.is_empty()) {
            (true, true) => row,
            (true, false) => row.text(Look::Plain, "to").text(Look::Plain, &change.to),
            (false, true) => row.text(Look::Plain, "from").text(Look::Plain, &change.from),
            (false, false) => row
                .text(Look::Plain, "from")
                .text(Look::Plain, &change.from)
                .text(Look::Plain, "to")
                .text(Look::Plain, &change.to),
        };
        if !change.by.is_empty() {
            row = row.glue(",").text(Look::Plain, "by").text(Look::Plain, &change.by);
        }
        page.put(&row)?;
    }
    Ok(())
}

pub(super) fn quiet(page: &mut Page<'_>, answer: &Answer) -> io::Result<()> {
    if answer.quiet.is_empty() {
        return page.none("line that stopped coming");
    }
    page.head(&answer.quiet, "line stopped coming", "lines stopped coming")?;
    for quiet in &answer.quiet {
        quiet_row(page, quiet)?;
    }
    Ok(())
}

fn quiet_row(page: &mut Page<'_>, quiet: &Quiet) -> io::Result<()> {
    let before = counted(quiet.count, "line", "lines");
    let row = page
        .row(2)
        .whole(Look::Name, &page.name(&quiet.place))
        .glue(":")
        .text(Look::Plain, &quiet.kind.text)
        .glue(",")
        .text(Look::Plain, "silent since")
        .whole(Look::Heading, &page.when(quiet.last))
        .glue(",")
        .text(Look::Plain, "before that one every")
        .whole(Look::Plain, &length(quiet.every))
        .whole(Look::Dim, &format!("({before})"));
    page.put(&row)
}

pub(super) fn slow(page: &mut Page<'_>, answer: &Answer) -> io::Result<()> {
    if answer.slow.is_empty() {
        return page.none("request with a length");
    }
    page.head(&answer.slow, "slow request", "slow requests")?;
    for slow in &answer.slow {
        slow_rows(page, slow)?;
    }
    Ok(())
}

fn slow_rows(page: &mut Page<'_>, slow: &Slow) -> io::Result<()> {
    page.put(&page.line(page.row(2), &slow.line))?;
    let whole = slow.line.elapsed.unwrap_or(Nanos::new(0));
    for share in &slow.shares {
        share_row(page, share, whole)?;
    }
    Ok(())
}

/// How much of `whole` `time` takes, rounded down; nothing of a `whole` without a length.
fn part(time: Nanos<u64>, whole: Nanos<u64>) -> Percent<u64> {
    let hundredfold = u128::from(time.get()).saturating_mul(100);
    let part = hundredfold.checked_div(u128::from(whole.get())).unwrap_or_default();
    Percent::new(u64::try_from(part).unwrap_or(u64::MAX))
}

fn share_row(page: &mut Page<'_>, share: &Share, whole: Nanos<u64>) -> io::Result<()> {
    let row = page
        .row(4)
        .whole(Look::Dim, &format!("{:>3} %", part(share.elapsed, whole).get()))
        .whole(Look::Plain, &format!("{:>9}", length(share.elapsed)));
    let row = match &share.kind {
        Some(kind) => row
            .whole(Look::Name, &page.name(&share.place))
            .glue(":")
            .text(Look::Plain, &kind.text),
        None => row
            .text(Look::Plain, "on the way to")
            .whole(Look::Name, &page.name(&share.place)),
    };
    page.put(&row)
}
