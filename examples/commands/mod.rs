//! Shared clap input for generators. Use the whole tree for completions or
//! walk the public commands for one file per command (web reference, man pages).

use clap::{Command, CommandFactory};
use dspr::cli::Cli;

pub fn tree() -> Command {
    let mut root = Cli::command();
    // Resolve inherited options and parent positionals in nested usage lines.
    root.build();
    root
}

pub fn children(command: &Command) -> impl Iterator<Item = &Command> {
    // clap synthesizes a `help` subtree that mirrors the real commands.
    command
        .get_subcommands()
        .filter(|child| !child.is_hide_set() && child.get_name() != "help")
}

pub fn walk(command: &Command, visit: &mut impl FnMut(&Command)) {
    visit(command);
    for child in children(command) {
        walk(child, visit);
    }
}
