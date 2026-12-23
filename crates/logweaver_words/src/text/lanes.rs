//! The lanes of runs as text: how many each uses of those it may, and what each holds.

use std::io;

use logweaver_answer::{Answer, LaneUse, LanesUse};

use super::page::{Look, Page, Row, counted};

/// Writes the runs, each with its lanes.
pub(super) fn lanes(page: &mut Page<'_>, answer: &Answer) -> io::Result<()> {
    if answer.runs.is_empty() {
        return page.none("run");
    }
    page.head(&answer.runs, "run", "runs")?;
    for run in &answer.runs {
        let row = page.row(2).whole(Look::Name, &page.name(&run.place));
        let row = row
            .text(Look::Plain, "started")
            .whole(Look::Heading, &page.when(run.started))
            .glue(",");
        // A gap says why, unless its files were removed since they were listed
        let row = match &run.lanes {
            Some(lanes) => lanes_used(row, lanes),
            None => row.text(Look::Warning, "its lanes could not be read"),
        };
        page.put(&row.glue(",").whole(Look::Dim, &format!("run {}", run.place.run)))?;
        for lane in run.lanes.iter().flat_map(|lanes| &lanes.lanes) {
            page.put(&lane_row(page, lane))?;
        }
    }
    Ok(())
}

/// `row` with how many lanes a run uses of those it may.
fn lanes_used(row: Row, lanes: &LanesUse) -> Row {
    let used = lanes.used.get();
    match lanes.max.map(|max| u64::from(max.get())) {
        Some(max) if used >= max => row
            .text(Look::Bad, &format!("all {max} lanes used"))
            .glue(",")
            .text(Look::Plain, "a record that needs one more is lost"),
        Some(max) => row.text(Look::Plain, &format!("{used} of {max} lanes used")),
        None => row
            .text(Look::Plain, &format!("{} used", counted(lanes.used, "lane", "lanes")))
            .glue(",")
            .text(Look::Plain, "the run does not say how many it may have"),
    }
}

/// A lane: its thread and depth, its first and last mark and how many it holds.
fn lane_row(page: &Page<'_>, lane: &LaneUse) -> Row {
    let row = page
        .row(4)
        .whole(Look::Name, &lane.thread)
        .whole(Look::Plain, &format!("depth {}", lane.depth))
        .glue(":");
    match (lane.first, lane.last) {
        (Some(first), Some(last)) => row
            .text(Look::Plain, "first mark at")
            .whole(Look::Plain, &page.when(first))
            .glue(",")
            .text(Look::Plain, "last at")
            .whole(Look::Plain, &page.when(last))
            .glue(",")
            .whole(Look::Dim, &counted(lane.records, "mark", "marks")),
        _ => row.text(Look::Plain, "no mark"),
    }
}
