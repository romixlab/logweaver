//! From a command's arguments to its answer on stdout.

use std::fmt;
use std::io::{IsTerminal, Write};

use jiff::ZonedDateTime;
use logweaver::places::Env;
use logweaver_answer::{Limits, Question, Sight, Utc};
use logweaver_cli_args::GiveArgs;
use logweaver_query::ask::{Desk, ask};
use logweaver_query::journal::{JournalSource, Journalctl};
use logweaver_query::runs::RunSource;
use logweaver_query::source::Source;
use vc_ui::{Exit, Paint};

use crate::about::{self, AboutError};
use crate::commands::Asks;
use crate::render::{json, text};
use crate::waiting;
use crate::when::{self, WhenError};

/// Why a command gave no answer.
#[derive(Debug)]
pub(crate) enum Failed {
    /// No command was named, or an unknown one.
    NoCommand,
    /// The arguments do not parse.
    Args(clap::Error),
    /// The times do not parse, or give no window.
    When(WhenError),
    /// The filter does not parse.
    About(AboutError),
    /// The answer could not be written.
    Out(std::io::Error),
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoCommand => f.write_str("no such command; `logweaver --help` lists them"),
            Self::Args(e) => e.fmt(f),
            Self::When(_) => f.write_str("the times give no window"),
            Self::About(_) => f.write_str("the filter was not understood"),
            Self::Out(_) => f.write_str("the answer could not be written"),
        }
    }
}

impl std::error::Error for Failed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoCommand | Self::Args(_) => None,
            Self::When(e) => Some(e),
            Self::About(e) => Some(e),
            Self::Out(e) => Some(e),
        }
    }
}

/// Answers `command` from this PC's logs and writes the answer to stdout.
pub(crate) fn run_asked<C: Asks>(command: &C) -> Result<Exit, Failed> {
    let args = command.ask();
    let now = ZonedDateTime::now();
    let when = when::window(&args.when, &now).map_err(Failed::When)?;
    let question = Question {
        window: when.window,
        at: when.at,
        about: about::about(&args.units, &args.about, command.trace()).map_err(Failed::About)?,
        wanted: command.wanted(),
        limits: limits(&args.give),
    };
    let host = host();
    let roots = if args.from.root.is_empty() {
        Env::from_process().roots()
    } else {
        args.from.root.clone()
    };
    let runs = RunSource::new(&host, roots);
    let journal = JournalSource::new(&host, Journalctl).with_runs(&runs);
    let mut sources: Vec<&dyn Source> = vec![&runs];
    if !args.from.no_journal {
        sources.push(&journal);
    }
    let desk = Desk {
        host: &host,
        sources: &sources,
        sight: if args.give.private {
            Sight::Private
        } else {
            Sight::Plain
        },
        now: Utc(i64::try_from(now.timestamp().as_nanosecond()).unwrap_or(i64::MAX)),
    };
    let told = !args.give.json && std::io::stderr().is_terminal();
    let answer = waiting::during(told, || ask(desk, &question));
    let mut out = std::io::stdout().lock();
    let written = if args.give.json {
        json::write(&mut out, &answer)
    } else {
        let style = text::Style {
            paint: Paint::stdout(),
            zone: now.time_zone().clone(),
            width: rustix::termios::tcgetwinsize(std::io::stdout())
                .ok()
                .map(|size| usize::from(size.ws_col))
                .filter(|columns| *columns > 0),
        };
        text::write(&mut out, &question, &answer, &style)
    };
    written.and_then(|()| out.flush()).map_err(Failed::Out)?;
    Ok(Exit::SUCCESS)
}

fn limits(give: &GiveArgs) -> Limits {
    let default = Limits::default();
    let given_max = if give.all {
        exact_units::Count::new(u32::MAX)
    } else {
        give.max.map_or(default.given_max, exact_units::Count::new)
    };
    Limits { given_max, ..default }
}

/// This PC's name.
fn host() -> String {
    rustix::system::uname().nodename().to_string_lossy().into_owned()
}
