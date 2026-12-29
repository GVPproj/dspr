//! The same clap definitions are available with and without native hosting.

use crate::controls::{Mode, Overrides};
use crate::host::Diagnostic;
use clap::{Arg, ArgAction, ArgMatches, Args, FromArgMatches, Parser, Subcommand};
use serde_json::json;
use std::path::PathBuf;
use std::process::ExitCode;

/// Discover, inspect, measure and test audio effects without a DAW.
#[derive(Parser)]
#[command(name = "dspr", version)]
pub struct Cli {
    /// Write one versioned JSON document to stdout.
    #[arg(long, global = true)]
    pub json: bool,
    /// Limit trusted plugin inspection and load stalls (1–300000 ms; default 2000).
    ///
    /// Includes bus, parameter and layout probes in inspect. Answer prompts yourself.
    /// With this option the five-second render deadline starts after loading.
    /// During a render, control and audio calls still time out after two seconds.
    #[arg(long, global = true, value_name = "MS", value_parser = clap::value_parser!(u32).range(crate::host::STARTUP_TIMEOUT_MS))]
    pub startup_timeout_ms: Option<u32>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Measure a trusted effect in a fresh helper instance per point.
    ///
    /// Use a matching mono or stereo layout, offline float32. Settling, measurement
    /// and latency flush together must fit in 2,880,000 frames per point.
    // Register local options at both levels: clap replaces a global argument's
    // earlier occurrences when the same flag follows a subcommand.
    #[command(
        mut_subcommands = Overrides::augment_args,
        after_help = "Example: dspr measure ./Filter.vst3 tone --frequency-hz 1000 --level-dbfs-peak -18 --json"
    )]
    Measure {
        /// Path to a .vst3 or .component bundle.
        plugin: PathBuf,
        /// Effect to load (required for multiple effects; see dspr inspect).
        #[arg(long, global = true)]
        class_id: Option<String>,
        /// Save the report, settings, SVG plots and any non-finite audio WAVs in a new or empty directory.
        #[arg(long, global = true, value_name = "DIR")]
        artifacts: Option<PathBuf>,
        #[command(flatten)]
        settings: crate::probe::Options,
        /// With --json omit raw modulation, motion or trajectory rows after plotting.
        /// Signed trajectories retain the first and last supported readings.
        #[arg(long, global = true)]
        compact: bool,
        /// Include the per-channel signed pitch summary alongside raw modulation points in JSON.
        #[arg(long, global = true)]
        pitch: bool,
        // Read both sets of matches before clap extracts the probe subcommand.
        #[command(flatten)]
        controls: Overrides,
        #[command(subcommand)]
        probe: crate::curve::Measurement,
    },
    /// Measure seeded-noise response or scalar pitch and gain across fixed controls.
    ///
    /// Run one fresh instance per combination, last axis varying fastest.
    /// Up to 256 points, 28,800,000 input frames and 1,000,000 channel-bins.
    /// Progress goes to stderr. Use --json for compact rows and point evidence.
    #[command(
        after_help = "Example: dspr grid ./EQ.vst3 --axis normalized:Gain=1,0.5 --axis 'Frequency=1000 Hz,5000 Hz' --seed 42 --json"
    )]
    Grid(crate::grid::Options),
    /// Save a trusted effect's output on a supplied WAV to a new float32 WAV.
    ///
    /// Keep the input rate, mono or stereo layout and exact frame count. Remove
    /// declared latency once, with no settling trim, extra tail, normalization
    /// or clipping. Input plus latency must fit in 2,880,000 frames.
    /// Use --at for discrete control steps on one continuous instance.
    #[command(after_help = "Example: dspr render ./Filter.vst3 input.wav --output wet.wav --json")]
    Render(crate::render::Render),
    /// Compare two trusted builds on the same input, candidate minus reference.
    ///
    /// Render each point once per build in fresh helpers. By default both sides must
    /// match editable IDs, titles, positions and displays, including shared
    /// edits. Alternatively, use --map for every editable control. Check
    /// readbacks at block boundaries. Remove only declared latency; do not align,
    /// normalize or set a pass threshold. A completed comparison exits 0
    /// even for a nonzero residual. The wav probe accepts --at or --map-at steps.
    #[command(
        mut_subcommands = Overrides::augment_args,
        after_help = "Examples:\n  dspr compare ./old/Filter.vst3 ./new/Filter.vst3 tone --json\n  dspr compare A.vst3 B.vst3 tone --map 'Gain=25 units' 'Level=25 units' --map - 'normalized:Output Trim=1'"
    )]
    Compare(crate::compare::Comparison),
    /// Compare local spectra from two full measure motion JSON reports offline.
    ///
    /// No plugins are loaded. Verify the stimulus, plan and control readbacks,
    /// then score candidate minus reference. Below 95% matched cells on any
    /// selected output, keep the evidence and exit 2. Not a waveform null.
    #[command(
        mut_arg("output", |a| a.help("Output to score (default: all). Check both full captures even when selecting one output.")),
        mut_arg("entries", |a| a.help("Pair recorded CONTROL=TEXT edits in capture order (repeatable). Required for different effects.")
            .long_help("Repeat the exact saved edits in order, prefixing --set-normalized edits with normalized:. Pair equivalent readbacks or use - opposite a side-only pin. Cover every editable control. Required for different effects; never changes settings.")),
        after_help = "Example: dspr diff reference.json candidate.json --output left --band-from-hz 100 --band-to-hz 16000 --json"
    )]
    Diff(crate::compare::Diff),
    /// Run a v1 YAML suite against a trusted effect, in a fresh instance per point.
    ///
    /// Check distortion at exact drives and harmonic orders, use another
    /// named probe (including delay for stereo routing and band loss), or
    /// analyze one signal for levels, impulse timing, echo spacing and gain,
    /// step response, gain transitions or noise response.
    /// Check readings with absolute tolerances or inclusive bounds.
    /// A quiet hold between echoes cannot establish a tail upper bound.
    /// Exit 0: pass, 1: assertion or invalid audio, 2: invalid or unavailable,
    /// 3: execution error. The highest code wins.
    #[command(
        after_help = "Example: dspr test examples/gain.yaml --plugin ./build/Gain.vst3 --json"
    )]
    Test {
        /// Suite path. Relative plugin paths in YAML start at the suite directory.
        suite: PathBuf,
        /// Replace the suite's plugin path (relative to the working directory).
        #[arg(long)]
        plugin: Option<PathBuf>,
        /// Save the JSON report, resolved settings, SVG plots and failure WAVs in a new or empty directory.
        #[arg(long, value_name = "DIR")]
        artifacts: Option<PathBuf>,
    },
    /// Find VST3 and Audio Unit candidates without loading plugins.
    ///
    /// Searches the system and user VST3 and Components directories on macOS.
    /// A candidate may have no metadata and is not guaranteed to load.
    #[command(after_help = "Examples:\n  dspr scan\n  dspr scan ./build --json")]
    Scan {
        /// Search only this directory and its subdirectories instead.
        dir: Option<PathBuf>,
    },
    /// Probe 1–32 independent control requests on a trusted effect.
    ///
    /// Unlike inspect, this edits one control per fresh instance. Repeat --set
    /// or --set-normalized to sample positions. Check before processing and
    /// after each 512-frame block of 100 ms silence at 48 kHz plus latency.
    /// Stable rounding may suggest a normalized retry; verify it independently.
    /// Mismatches are observations, not verified settings. Samples cannot
    /// establish the full range or resolution.
    #[command(
        mut_arg("set", |a| a.help("Probe display text by exact title or host ID, even if formatting rounds it (repeatable).")),
        after_help = "Example: dspr probe ./Filter.vst3 --set-normalized Gain=0.5 --set 'Gain=3.75 dB' --json"
    )]
    Probe(crate::control_probe::Options),
    /// List effects, main bus layouts and host parameters for one bundle.
    ///
    /// Loads plugin code in a helper, not a sandbox. Only inspect trusted builds.
    /// Reports current buses and tests mono and stereo preparation separately.
    /// Reads Audio Unit controls after stereo preparation (mono if stereo is
    /// unsupported), without rendering audio or editing controls.
    /// Unsupported classes are listed alongside usable effects. No prior scan is required.
    Inspect {
        /// Path to a .vst3 or .component bundle.
        plugin: PathBuf,
        /// Inspect only this effect class (default: all effects in the bundle).
        #[arg(long)]
        class_id: Option<String>,
    },
}

impl Args for Overrides {
    fn augment_args(cmd: clap::Command) -> clap::Command {
        cmd.arg(
            Arg::new("set")
                .long("set")
                .action(ArgAction::Append)
                .value_name("CONTROL=TEXT")
                .help("Set verified display text by exact title or host ID (repeatable). Use title:NAME or id:ID to disambiguate."),
        )
        .arg(
            Arg::new("set-normalized")
                .long("set-normalized")
                .action(ArgAction::Append)
                .value_name("CONTROL=VALUE")
                .help("Set a normalized position in [0,1], rounded to declared steps (repeatable)."),
        )
    }

    fn augment_args_for_update(cmd: clap::Command) -> clap::Command {
        Self::augment_args(cmd)
    }
}

impl FromArgMatches for Overrides {
    fn from_arg_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        let mut controls = Self::default();
        controls.update_from_arg_matches(matches)?;
        Ok(controls)
    }

    fn update_from_arg_matches(&mut self, matches: &ArgMatches) -> Result<(), clap::Error> {
        // Indices restart at the probe. Merge the two flags within each level,
        // then append the probe's occurrences after the parent's.
        let probe = matches.subcommand().map(|(_, args)| args);
        for args in std::iter::once(matches).chain(probe) {
            let mut ordered = Vec::new();
            for (flag, mode) in [("set", Mode::Display), ("set-normalized", Mode::Normalized)] {
                if let (Some(indices), Some(values)) =
                    (args.indices_of(flag), args.get_many::<String>(flag))
                {
                    ordered.extend(
                        indices
                            .zip(values)
                            .map(|(index, value)| (index, mode, value)),
                    );
                }
            }
            ordered.sort_unstable_by_key(|&(index, _, _)| index);
            self.0.extend(
                ordered
                    .into_iter()
                    .map(|(_, mode, value)| (mode, value.clone())),
            );
        }
        Ok(())
    }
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
