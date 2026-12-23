//! The arguments of the `logweaver` command: one struct for each command, and [`AskArgs`], which they share.

use clap::{Args, Parser};

/// What every command asks: when, about what, how much and in which form.
#[derive(Args, Clone, Debug, Default, PartialEq, Eq)]
pub struct AskArgs {
    /// Programs by unit name; none asks about all
    #[arg(value_name = "UNIT")]
    pub units: Vec<String>,
    #[command(flatten)]
    pub when: WhenArgs,
    #[command(flatten)]
    pub about: AboutArgs,
    #[command(flatten)]
    pub from: FromArgs,
    #[command(flatten)]
    pub give: GiveArgs,
}

/// The window, as the user writes it: read against the time now in the local zone.
#[derive(Args, Clone, Debug, Default, PartialEq, Eq)]
#[command(next_help_heading = "When")]
pub struct WhenArgs {
    /// Around this moment: `19:33` (the last one), `yesterday 19:33`, `2026-12-12 19:33`
    #[arg(long, value_name = "TIME", conflicts_with_all = ["since", "until"])]
    pub at: Option<String>,
    /// How far around --at to look, on each side
    #[arg(long, value_name = "DURATION", default_value = "10m", requires = "at")]
    pub around: String,
    /// From this time on: a time as in --at, `today`, or how long ago: `90s`, `2h`, `7d`; without --at, 1h
    #[arg(long, value_name = "TIME")]
    pub since: Option<String>,
    /// Up to this time; now when not given
    #[arg(long, value_name = "TIME")]
    pub until: Option<String>,
}

/// Which lines: those that pass every part given.
#[derive(Args, Clone, Debug, Default, PartialEq, Eq)]
#[command(next_help_heading = "About")]
pub struct AboutArgs {
    /// This level and the more important ones: error, warn, info, debug, trace
    #[arg(long, value_name = "LEVEL")]
    pub level: Option<String>,
    /// Targets that begin with this module path; may repeat
    #[arg(long, value_name = "TARGET")]
    pub target: Vec<String>,
    /// Lines whose field has this value; may repeat
    #[arg(long, value_name = "NAME=VALUE")]
    pub field: Vec<String>,
    /// Lines that hold this text, case ignored
    #[arg(long, value_name = "TEXT")]
    pub text: Option<String>,
}

/// Where the lines come from.
#[derive(Args, Clone, Debug, Default, PartialEq, Eq)]
#[command(next_help_heading = "From")]
pub struct FromArgs {
    /// Read the logs under this folder, or the piece files in it, in place of the standard places; may repeat
    #[arg(long, value_name = "DIR")]
    pub root: Vec<std::path::PathBuf>,
    /// Leave the systemd journal out
    #[arg(long)]
    pub no_journal: bool,
}

/// How much is given, and how.
#[derive(Args, Clone, Debug, Default, PartialEq, Eq)]
#[command(next_help_heading = "Output")]
pub struct GiveArgs {
    /// Give at most this many items of each list
    #[arg(long, value_name = "N", conflicts_with = "all")]
    pub max: Option<u32>,
    /// Give every item
    #[arg(long)]
    pub all: bool,
    /// Show private values too, in place of their shape
    #[arg(long)]
    pub private: bool,
    /// Write JSON lines: one object for each item, its list named in `list`
    #[arg(long)]
    pub json: bool,
}

/// What failed in the window, and why: the cause, its trace in every program, changes before, since when
#[derive(Parser, Clone, Debug, PartialEq, Eq)]
#[command(
    name = "why",
    display_order = 1,
    after_help = "Examples:\n  logweaver why backupd --at 19:33\n  logweaver why --since 1h\n  logweaver why backupd --at 19:33 --json"
)]
pub struct Why {
    #[command(flatten)]
    pub ask: AskArgs,
}

/// The lines of the window, repeats folded into one with a count
#[derive(Parser, Clone, Debug, PartialEq, Eq)]
#[command(
    name = "lines",
    display_order = 2,
    after_help = "Examples:\n  logweaver lines backupd --since 1h\n  logweaver lines --level warn --at '2026-12-12 19:33' --around 2m\n  logweaver lines backupd --field job=42 --newest"
)]
pub struct Lines {
    /// The newest lines first
    #[arg(long)]
    pub newest: bool,
    /// Give every line, repeats too
    #[arg(long)]
    pub unfolded: bool,

    #[command(flatten)]
    pub ask: AskArgs,
}

/// The errors of the window by kind, each with its cause
#[derive(Parser, Clone, Debug, PartialEq, Eq)]
#[command(
    name = "errors",
    display_order = 3,
    after_help = "Examples:\n  logweaver errors --since today\n  logweaver errors backupd --since 7d"
)]
pub struct Errors {
    #[command(flatten)]
    pub ask: AskArgs,
}

/// The lines of one trace, from every program, by time
#[derive(Parser, Clone, Debug, PartialEq, Eq)]
#[command(
    name = "trace",
    display_order = 4,
    after_help = "Examples:\n  logweaver trace --id 4bf92f3577b34da6a3ce929d0e0e4736\n  logweaver trace --id 4bf92f3577b34da6a3ce929d0e0e4736 --since 7d"
)]
pub struct Trace {
    /// The trace id: 32 hex digits
    #[arg(long = "id", value_name = "TRACE", required = true)]
    pub id: String,

    #[command(flatten)]
    pub ask: AskArgs,
}

/// The runs in the window: how each ended, its last lines, what it lost
#[derive(Parser, Clone, Debug, PartialEq, Eq)]
#[command(
    name = "runs",
    display_order = 5,
    after_help = "Examples:\n  logweaver runs backupd --since 1d\n  logweaver runs --at 03:12"
)]
pub struct Runs {
    #[command(flatten)]
    pub ask: AskArgs,
}

/// What changed in the window: installs, settings, units started and stopped
#[derive(Parser, Clone, Debug, PartialEq, Eq)]
#[command(
    name = "changes",
    display_order = 6,
    after_help = "Examples:\n  logweaver changes --since 1d\n  logweaver changes --at 19:33 --around 1h"
)]
pub struct Changes {
    #[command(flatten)]
    pub ask: AskArgs,
}

/// Since when each kind of failure occurs, how often, steadily or in bursts
#[derive(Parser, Clone, Debug, PartialEq, Eq)]
#[command(
    name = "history",
    display_order = 7,
    after_help = "Examples:\n  logweaver history backupd\n  logweaver history --since 1h"
)]
pub struct History {
    #[command(flatten)]
    pub ask: AskArgs,
}

/// What logged regularly and stopped
#[derive(Parser, Clone, Debug, PartialEq, Eq)]
#[command(
    name = "quiet",
    display_order = 8,
    after_help = "Examples:\n  logweaver quiet --since 7d\n  logweaver quiet backupd --since 1d"
)]
pub struct Quiet {
    #[command(flatten)]
    pub ask: AskArgs,
}

/// The slowest requests of the window and where their time went
#[derive(Parser, Clone, Debug, PartialEq, Eq)]
#[command(
    name = "slow",
    display_order = 9,
    after_help = "Examples:\n  logweaver slow --since 1h\n  logweaver slow backupd --since today --max 5"
)]
pub struct Slow {
    #[command(flatten)]
    pub ask: AskArgs,
}

/// The lanes of each run in the window: how many of the most it may have, each with its thread and its first and last mark
#[derive(Parser, Clone, Debug, PartialEq, Eq)]
#[command(
    name = "lanes",
    display_order = 10,
    after_help = "Examples:\n  logweaver lanes backupd --since 1d\n  logweaver lanes --root copied/backupd --since 30d --all"
)]
pub struct Lanes {
    #[command(flatten)]
    pub ask: AskArgs,
}
