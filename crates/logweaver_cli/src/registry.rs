//! The commands of `logweaver`: each registers itself with `inventory::submit!`. The root command, the run of a command
//! and completion are built from the registrations.

use clap::{ArgMatches, Command};
use vc_ui::Exit;

use crate::commands::Asks;
use crate::run::{Failed, run_asked};

/// A command, as its module registers it.
pub(crate) struct Registered {
    command: fn() -> Command,
    run: fn(&ArgMatches) -> Result<Exit, Failed>,
}

inventory::collect!(Registered);

impl Registered {
    /// The registration of command `C`.
    pub(crate) const fn of<C: Asks>() -> Self {
        Self {
            command: C::command,
            run: parse_and_run::<C>,
        }
    }
}

fn parse_and_run<C: Asks>(matches: &ArgMatches) -> Result<Exit, Failed> {
    run_asked(&C::from_arg_matches(matches).map_err(Failed::Args)?)
}

/// Every command, in help order.
pub(crate) fn commands() -> Vec<(Command, &'static Registered)> {
    let mut all: Vec<(Command, &Registered)> = inventory::iter::<Registered>
        .into_iter()
        .map(|registered| ((registered.command)(), registered))
        .collect();
    all.sort_by_key(|(command, _)| (command.get_display_order(), command.get_name().to_owned()));
    all
}

/// `root` with every command under it.
pub(crate) fn root(root: Command) -> Command {
    root.subcommand_required(true)
        .arg_required_else_help(true)
        .subcommands(commands().into_iter().map(|(command, _)| command))
}

/// Runs the command `matches` chose.
pub(crate) fn run(matches: &ArgMatches) -> Result<Exit, Failed> {
    let Some((name, sub)) = matches.subcommand() else {
        return Err(Failed::NoCommand);
    };
    let found = commands().into_iter().find(|(command, _)| command.get_name() == name);
    let (_, registered) = found.ok_or(Failed::NoCommand)?;
    (registered.run)(sub)
}

#[cfg(test)]
mod tests {
    #[test]
    fn registered_commands_are_the_expected_ones() {
        let names: Vec<String> = super::commands()
            .iter()
            .map(|(command, _)| command.get_name().to_owned())
            .collect();
        assert_eq!(
            names,
            [
                "why", "lines", "errors", "trace", "runs", "changes", "history", "quiet", "slow", "lanes"
            ]
        );
    }
}
