//! Contributor tools, separate from the shipped CLI and its dependency tree.

mod docs;
mod lint;
mod notices;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod package;
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
mod package {
    pub fn build(_: Option<std::path::PathBuf>) -> super::Result<()> {
        Err("packaging requires Apple Silicon macOS".into())
    }

    pub fn verify(_: Option<std::path::PathBuf>) -> super::Result<()> {
        Err("release verification requires Apple Silicon macOS".into())
    }
}

use clap::Parser;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Parser)]
#[command(bin_name = "cargo xtask", about = "Check and package dspr locally")]
enum Task {
    /// Build the HTML and Markdown handbooks.
    Docs {
        #[command(subcommand)]
        action: Option<docs::Action>,
    },
    /// Reject Python files, shebangs and Python-based automation.
    Lint,
    /// Print third-party notices for the locked Apple Silicon hosting build.
    Notices,
    /// Build an Apple Silicon snapshot, run all release checks and keep the archive locally.
    Package {
        /// New output directory (default: target/dist-<version>).
        destination: Option<PathBuf>,
    },
    /// Run the same checks without keeping a new archive (Apple Silicon macOS).
    VerifyRelease {
        /// Verify this trusted local package directory instead of building a fresh archive.
        #[arg(long)]
        dist: Option<PathBuf>,
    },
}

fn output(command: &mut Command) -> Result<String> {
    let result = command.output().map_err(|e| format!("{command:?}: {e}"))?;
    if !result.status.success() {
        eprint!("{}", String::from_utf8_lossy(&result.stdout));
        eprint!("{}", String::from_utf8_lossy(&result.stderr));
        return Err(format!("{command:?} failed: {}", result.status).into());
    }
    Ok(String::from_utf8(result.stdout)?)
}

fn run() -> Result<()> {
    let task = Task::parse();
    let cwd = std::env::current_dir()?;
    std::env::set_current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/.."))?;
    match task {
        Task::Docs { action } => docs::run(action),
        Task::Lint => lint::check(),
        Task::Notices => {
            print!("{}", notices::generate()?);
            Ok(())
        }
        Task::Package { destination } => package::build(destination.map(|path| cwd.join(path))),
        Task::VerifyRelease { dist } => package::verify(dist.map(|path| cwd.join(path))),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
