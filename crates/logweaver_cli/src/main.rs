//! `logweaver`: questions about the logs of this PC. See the README for the commands.

use std::process::ExitCode;

use clap::{CommandFactory, FromArgMatches, Parser};
use clap_complete::engine::ArgValueCandidates;
use vc_ui::Exit;

mod about;
mod commands;
mod complete;
mod registry;
mod render;
mod run;
mod waiting;
mod when;

use run::Failed;

/// The tool's name, in front of its error lines.
const TOOL: &str = "logweaver";

/// Why something failed, and the lines, errors, runs and changes around it, from this PC's logs
#[derive(Parser)]
#[command(
    name = "logweaver",
    version = vc_build::version!(),
    after_help = "Examples:\n  logweaver why backupd --at 19:33\n  logweaver errors --since today\n  logweaver lines backupd --since 1h --level warn\n  logweaver runs --since 1d --json"
)]
struct Cli {
    #[command(flatten)]
    color: vc_ui::ColorFlag,
}

/// The root command with every registered command under it, its units completed live.
fn cli() -> clap::Command {
    let mut root = registry::root(Cli::command());
    for command in root.get_subcommands_mut() {
        *command = command
            .clone()
            .mut_arg("units", |arg| arg.add(ArgValueCandidates::new(complete::units)));
    }
    root
}

fn main() -> ExitCode {
    vc_ui::restore_sigpipe();
    vc_complete::complete(cli);
    let matches = vc_ui::matches(cli);
    let parsed = match Cli::from_arg_matches(&matches) {
        Ok(parsed) => parsed,
        Err(e) => e.exit(),
    };
    parsed.color.apply();
    vc_ui::finish(TOOL, registry::run(&matches), exit_of).into()
}

/// The exit code of an error: the arguments are at fault, unless the answer could not be written.
fn exit_of(error: &(dyn std::error::Error + 'static)) -> Option<Exit> {
    match error.downcast_ref::<Failed>() {
        Some(Failed::Out(_)) | None => None,
        Some(_) => Some(Exit::BAD_ARGS),
    }
}
