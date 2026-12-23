//! What an answer lacks, as text.

use std::io;

use exact_units::{Count, units};
use logweaver_answer::{Gap, LostBy};

use super::page::{Look, Page, Row, counted, length};

/// Every gap in a row of its own, under a heading; nothing when there is none.
pub(super) fn gaps(page: &mut Page<'_>, gaps: &[Gap]) -> io::Result<()> {
    if gaps.is_empty() {
        return Ok(());
    }
    page.heading("What this answer lacks:")?;
    for gap in gaps {
        let row = gap_row(page, page.row(2), gap);
        page.put(&row)?;
    }
    Ok(())
}

fn gap_row(page: &Page<'_>, row: Row, gap: &Gap) -> Row {
    let plain = Look::Plain;
    match gap {
        Gap::Lost { place, by, count } => {
            let row = row
                .whole(Look::Name, &page.name(place))
                .text(plain, "lost")
                .whole(Look::Warning, &counted(*count, "record", "records"))
                .glue(":");
            lost(row, by)
        }
        Gap::Unreadable { what, why } => row
            .text(Look::Name, what)
            .text(plain, "could not be read:")
            .text(plain, why),
        Gap::NoRight { what, right } => row
            .text(Look::Name, what)
            .text(plain, "was not read, this right is missing:")
            .text(Look::Heading, right),
        Gap::HostSilent { host, why } => row
            .whole(Look::Name, host)
            .text(plain, "did not answer:")
            .text(plain, why),
        Gap::BeginsLater { place, at } => row
            .text(plain, "The log of")
            .whole(Look::Name, &page.name(place))
            .text(plain, "begins at")
            .whole(plain, &page.full(*at))
            .glue(";")
            .text(plain, "what came before is not known."),
        Gap::Clock { host, error } => {
            let row = row.text(plain, "The times of").whole(Look::Name, host);
            match error {
                Some(error) => row.text(plain, "may be off by").whole(plain, &length(*error)).glue("."),
                None => row.text(plain, "may be off, by how much is not known."),
            }
        }
        Gap::Cut { what, given, of } => cut(page, row, what, *given, *of),
        Gap::Unknown(_) => row.text(plain, "Something this version of logweaver does not know."),
    }
}

fn lost(row: Row, by: &LostBy) -> Row {
    let plain = Look::Plain;
    match by {
        LostBy::Buffer => row.text(plain, "a thread's buffer was full."),
        LostBy::Writer => row.text(plain, "the writer had no room, or the disk refused."),
        LostBy::Budget(target) => row
            .text(plain, "the byte budget was used up of")
            .whole(plain, target)
            .glue("."),
        LostBy::Echo => row.text(plain, "in the journal only, whose queue was full; the run holds them."),
        LostBy::Other(name) => row.text(plain, name).glue("."),
        LostBy::Unknown(_) => row.text(plain, "in a way this version does not know."),
    }
}

/// A list or the reading that a limit cut. `--all` is named only where it helps: for a list that the question's own
/// limit cut.
fn cut(
    page: &Page<'_>,
    row: Row,
    what: &str,
    given: Count<units::Item, u64>,
    of: Option<Count<units::Item, u64>>,
) -> Row {
    let shown = given.get();
    if let Some(read) = what.strip_suffix(" read") {
        return row.text(
            Look::Warning,
            &format!("Reading stopped after {shown} {read}; ask about a shorter window or one program."),
        );
    }
    let row = match of {
        Some(of) => row.text(
            Look::Warning,
            &format!("Only {shown} of {} {what} are shown;", of.get()),
        ),
        None => row.text(
            Look::Warning,
            &format!("Only {shown} {what} are shown, there are more;"),
        ),
    };
    if !logweaver_query::merge::LISTS.contains(&what) {
        row.text(Look::Plain, "this limit is fixed.")
    } else if page.is_raised_by_all(given) {
        row.text(Look::Heading, "--all shows more.")
    } else {
        row.text(Look::Plain, "ask about a shorter window or one program.")
    }
}
