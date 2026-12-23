//! From a command's arguments to its answer on stdout.

use std::fmt;
use std::io::{IsTerminal, Write};

use jiff::ZonedDateTime;
use logweaver::places::Env;
use logweaver_answer::{Sight, Utc};
use logweaver_query::ask::{Desk, ask};
use logweaver_query::journal::{JournalSource, Journalctl};
use logweaver_query::runs::RunSource;
use logweaver_query::source::Source;
use logweaver_words::{Asked, NoQuestion, json, question, text};
use vc_ui::{Exit, Paint};

use crate::commands::Asks;
use crate::waiting;

/// Why a command gave no answer.
#[derive(Debug)]
pub(crate) enum Failed {
    /// No command was named, or an unknown one.
    NoCommand,
    /// The arguments do not parse.
    Args(clap::Error),
    /// The arguments make no question.
    Question(NoQuestion),
    /// The answer could not be written.
    Out(std::io::Error),
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoCommand => f.write_str("no such command; `logweaver --help` lists them"),
            Self::Args(e) => e.fmt(f),
            Self::Question(e) => e.fmt(f),
            Self::Out(_) => f.write_str("the answer could not be written"),
        }
    }
}

impl std::error::Error for Failed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoCommand | Self::Args(_) => None,
            Self::Question(e) => e.source(),
            Self::Out(e) => Some(e),
        }
    }
}

/// Answers `command` from this PC's logs and writes the answer to stdout.
pub(crate) fn run_asked<C: Asks>(command: &C) -> Result<Exit, Failed> {
    let args = command.ask();
    let now = ZonedDateTime::now();
    let asked = Asked {
        units: &args.units,
        when: &args.when,
        about: &args.about,
        give: &args.give,
        trace: command.trace(),
    };
    let question = question(&asked, command.wanted(), &now).map_err(Failed::Question)?;
    let host = host();
    let roots = if args.from.root.is_empty() {
        Env::from_process().roots()
    } else {
        args.from.root.clone()
    };
    let runs = RunSource::new(&host, roots);
    let journal = JournalSource::new(&host, Journalctl::All).with_runs(&runs);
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

/// This PC's name.
fn host() -> String {
    rustix::system::uname().nodename().to_string_lossy().into_owned()
}
