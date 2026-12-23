//! The commands: what each wants of its question. Each registers itself ([`crate::registry`]).

use clap::Parser;
use logweaver_answer::{Order, Wanted};
use logweaver_cli_args::{AskArgs, Changes, Errors, History, Lanes, Lines, Quiet, Runs, Slow, Trace, Why};

use crate::registry::Registered;

/// A command: a question with its arguments.
pub(crate) trait Asks: Parser {
    /// What it wants.
    fn wanted(&self) -> Wanted;
    /// The arguments every command has.
    fn ask(&self) -> &AskArgs;
    /// The trace it is about, as given.
    fn trace(&self) -> Option<&str> {
        None
    }
}

inventory::submit! { Registered::of::<Why>() }

impl Asks for Why {
    fn wanted(&self) -> Wanted {
        Wanted::Why
    }

    fn ask(&self) -> &AskArgs {
        &self.ask
    }
}

inventory::submit! { Registered::of::<Lines>() }

impl Asks for Lines {
    fn wanted(&self) -> Wanted {
        Wanted::Lines {
            order: if self.newest { Order::Newest } else { Order::Oldest },
            fold: !self.unfolded,
        }
    }

    fn ask(&self) -> &AskArgs {
        &self.ask
    }
}

inventory::submit! { Registered::of::<Errors>() }

impl Asks for Errors {
    fn wanted(&self) -> Wanted {
        Wanted::Errors
    }

    fn ask(&self) -> &AskArgs {
        &self.ask
    }
}

inventory::submit! { Registered::of::<Trace>() }

impl Asks for Trace {
    fn wanted(&self) -> Wanted {
        Wanted::Lines {
            order: Order::Oldest,
            fold: false,
        }
    }

    fn ask(&self) -> &AskArgs {
        &self.ask
    }

    fn trace(&self) -> Option<&str> {
        Some(&self.id)
    }
}

inventory::submit! { Registered::of::<Runs>() }

impl Asks for Runs {
    fn wanted(&self) -> Wanted {
        Wanted::Runs
    }

    fn ask(&self) -> &AskArgs {
        &self.ask
    }
}

inventory::submit! { Registered::of::<Lanes>() }

impl Asks for Lanes {
    fn wanted(&self) -> Wanted {
        Wanted::Lanes
    }

    fn ask(&self) -> &AskArgs {
        &self.ask
    }
}

inventory::submit! { Registered::of::<Changes>() }

impl Asks for Changes {
    fn wanted(&self) -> Wanted {
        Wanted::Changes
    }

    fn ask(&self) -> &AskArgs {
        &self.ask
    }
}

inventory::submit! { Registered::of::<History>() }

impl Asks for History {
    fn wanted(&self) -> Wanted {
        Wanted::History
    }

    fn ask(&self) -> &AskArgs {
        &self.ask
    }
}

inventory::submit! { Registered::of::<Quiet>() }

impl Asks for Quiet {
    fn wanted(&self) -> Wanted {
        Wanted::Quiet
    }

    fn ask(&self) -> &AskArgs {
        &self.ask
    }
}

inventory::submit! { Registered::of::<Slow>() }

impl Asks for Slow {
    fn wanted(&self) -> Wanted {
        Wanted::Slow
    }

    fn ask(&self) -> &AskArgs {
        &self.ask
    }
}
