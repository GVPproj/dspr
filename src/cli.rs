//! The same clap definitions are available with and without native hosting.

use crate::host::Diagnostic;
use clap::{Parser, Subcommand};
use serde_json::json;
use std::path::PathBuf;
use std::process::ExitCode;

/// Discover and inspect audio effects without a DAW.
#[derive(Parser)]
#[command(name = "dspr", version)]
pub struct Cli {
    /// Write one versioned JSON document to stdout.
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Find VST3 and Audio Unit candidates without loading plugins.
    ///
    /// Searches the system and user VST3 and Components directories on macOS.
    /// A candidate may have no metadata and is not guaranteed to load.
    #[command(after_help = "Examples:\n  dspr scan\n  dspr scan ./build --json")]
    Scan {
        /// Search only this directory and its subdirectories instead.
        dir: Option<PathBuf>,
    },
    /// List effects, main bus layouts and host parameters for one bundle.
    ///
    /// Loads plugin code in a helper, not a sandbox. Only inspect trusted builds.
    /// Reports current buses and tests mono and stereo preparation separately.
    /// Unsupported classes are listed alongside usable effects. No prior scan is required.
    Inspect {
        /// Path to a .vst3 or .component bundle.
        plugin: PathBuf,
        /// Inspect only this effect class (default: all effects in the bundle).
        #[arg(long)]
        class_id: Option<String>,
    },
}

/// Handle help and usage failures consistently, including when parsing fails
/// before clap can return the value of the JSON flag.
pub fn parse<T: Parser>() -> Result<T, ExitCode> {
    T::try_parse().map_err(|error| {
        let json = std::env::args_os()
            .take_while(|arg| arg != "--")
            .any(|arg| arg == "--json");
        if !json {
            let _ = error.print();
        } else if error.use_stderr() {
            return report_error(Diagnostic::invalid("usage", error.to_string()), true);
        } else {
            println!("{}", json!({"version": 1, "help": error.to_string()}));
        }
        ExitCode::from(error.exit_code() as u8)
    })
}

pub fn report_error(error: Diagnostic, json: bool) -> ExitCode {
    if json {
        println!("{}", json!({"version": 1, "error": error}));
    } else {
        eprintln!("{}: {}", error.kind, error.message);
    }
    ExitCode::from(error.exit)
}
