//! An answer as text.

use std::io::{self, Write};

use jiff::tz::TimeZone;
use logweaver_answer::{Answer, Question, Wanted};
pub use vc_ui::Paint;

use page::Page;

mod gaps;
mod lanes;
mod lists;
mod page;
#[cfg(test)]
mod tests;
mod why;

/// How the text looks.
#[derive(Clone, Debug)]
pub struct Style {
    /// Colour, or none.
    pub paint: Paint,
    /// The zone times are shown in.
    pub zone: TimeZone,
    /// The columns of the terminal; `None` when it writes to none, so no line is broken.
    pub width: Option<usize>,
}

/// Writes `answer` to `question` as text, the conclusion first.
///
/// For [`logweaver_answer::Wanted::Why`]: the failure, its cause, the lines linked to it by time, what changed before,
/// what else failed, since when; then every gap. A list that was wanted and is empty says so in a line. A list that a
/// limit cut names `--all`. A link by time alone reads "at the same time", never as a cause. Text from the logs is
/// escaped before it reaches a terminal ([`vc_ui::escape`]). When a hidden value is among it, the last line names
/// `--private`.
pub fn write(out: &mut dyn Write, question: &Question, answer: &Answer, style: &Style) -> io::Result<()> {
    let mut page = Page::new(out, question, answer, style);
    match question.wanted {
        Wanted::Why => why::why(&mut page, answer),
        Wanted::Lines { .. } => lists::lines(&mut page, answer),
        Wanted::Errors => why::errors_by_kind(&mut page, answer),
        Wanted::Runs => lists::runs(&mut page, answer),
        Wanted::Changes => lists::changes(&mut page, answer),
        Wanted::History => why::history(&mut page, answer),
        Wanted::Quiet => lists::quiet(&mut page, answer),
        Wanted::Slow => lists::slow(&mut page, answer),
        Wanted::Lanes => lanes::lanes(&mut page, answer),
        // Its gap says so
        Wanted::Unknown(_) => Ok(()),
    }?;
    gaps::gaps(&mut page, &answer.gaps)?;
    page.hint()
}
