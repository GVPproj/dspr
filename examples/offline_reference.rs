//! Package man pages and shell completions without running dspr.

mod commands;
mod offline;

use clap::Parser;
use std::io;
use std::path::PathBuf;

/// Generate dspr man pages and Bash and Zsh completions.
#[derive(Parser)]
struct Args {
    /// Install under this directory's share/ tree.
    #[arg(long)]
    prefix: PathBuf,

    /// Fail on missing, changed or obsolete files without writing anything.
    #[arg(long)]
    check: bool,
}

fn main() -> io::Result<()> {
    let args = Args::parse();
    offline::generate(&args.prefix, args.check)
}
