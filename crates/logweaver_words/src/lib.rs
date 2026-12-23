//! Questions about logs read from command arguments, and their answers put into words.
//!
//! The `logweaver` command asks this PC's logs with it. A tool that relays questions to other PCs reads the same
//! arguments and writes the same answers.

use std::fmt;

use exact_units::Count;
use jiff::ZonedDateTime;
use logweaver_answer::{Limits, Question, Wanted};
use logweaver_cli_args::{AboutArgs, GiveArgs, WhenArgs};

mod about;
pub mod json;
pub mod text;
mod when;

pub use about::AboutError;
/// The time crate of [`question`] and [`text::Style`]: a caller with another version of it takes this one here.
pub use jiff;
pub use when::WhenError;

/// The arguments a question is read from.
#[derive(Clone, Copy, Debug)]
pub struct Asked<'a> {
    /// Programs by unit name; none asks about all.
    pub units: &'a [String],
    /// The window.
    pub when: &'a WhenArgs,
    /// The filter.
    pub about: &'a AboutArgs,
    /// How much is given.
    pub give: &'a GiveArgs,
    /// The trace it is about: 32 hex digits.
    pub trace: Option<&'a str>,
}

/// Why arguments make no question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoQuestion {
    /// The times do not parse, or give no window.
    When(WhenError),
    /// The filter does not parse.
    About(AboutError),
}

impl fmt::Display for NoQuestion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::When(_) => "the times give no window",
            Self::About(_) => "the filter was not understood",
        })
    }
}

impl std::error::Error for NoQuestion {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::When(e) => Some(e),
            Self::About(e) => Some(e),
        }
    }
}

/// The question that `asked` puts at `now`, its times read in the zone of `now`.
pub fn question(asked: &Asked<'_>, wanted: Wanted, now: &ZonedDateTime) -> Result<Question, NoQuestion> {
    let when = when::window(asked.when, now).map_err(NoQuestion::When)?;
    Ok(Question {
        window: when.window,
        at: when.at,
        about: about::about(asked.units, asked.about, asked.trace).map_err(NoQuestion::About)?,
        wanted,
        limits: limits(asked.give),
    })
}

fn limits(give: &GiveArgs) -> Limits {
    let default = Limits::default();
    let given_max = if give.all {
        Count::new(u32::MAX)
    } else {
        give.max.map_or(default.given_max, Count::new)
    };
    Limits { given_max, ..default }
}
