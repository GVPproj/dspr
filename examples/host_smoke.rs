//! Check the local fixtures built by `scripts/build-fixtures.sh`, not arbitrary gain plugins.
//! `cargo run --features hosting --example host_smoke -- target/fixtures/plughost-test-delay.vst3`
//! See `docs/site/src/content/docs/guides/native-fixtures.md` for the checks and exit codes.

use dspr::host::{self, BLOCK_FRAMES, Diagnostic, GAIN_TOLERANCE_DB, Render, SAMPLE_RATE_HZ};
use dspr::measurement::{Levels, measure};
use dspr::signal::reference_tone;
use serde::Serialize;
use serde_json::json;
use std::ops::Range;
use std::path::Path;
use std::process::ExitCode;

const HELP: &str = "Usage: host_smoke [--json] [--transition] <fixture.vst3|fixture.component>
Check stereo unity and -6 dB (Apple Silicon macOS 15+, --features hosting).
  --transition  Step at frame 511 instead of the reference sine; check latency and settled gain
  --json        Write one versioned document to stdout";
const ONSET: usize = 511;

#[derive(Serialize)]
struct Point {
    requested_db: f64,
    readback_db: f64,
    gain_db: [f64; 2],
    latency_frames: u32,
    removed_frames: u32,
    tail_frames: usize,
    compensation: &'static str,
    window: Range<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transition_frames: Option<[usize; 2]>,
}

impl Point {
    fn measure(
        render: &Render,
        input: &Levels,
        window: Range<usize>,
        transition: bool,
    ) -> Result<Self, Diagnostic> {
        let mut gain_db = [0.0; 2];
        for (gain, channel) in gain_db.iter_mut().zip(render.window(window.clone())?) {
            *gain = measure(channel)
                .and_then(|output| output.rms_gain_db_from(input))
                .filter(|g| g.is_finite())
                .ok_or_else(|| {
                    Diagnostic::invalid("unavailable_gain", "expected finite, non-silent audio")
                })?;
        }
        // Observe the edge in the original host buffer, never shift to make it match.
        let transition_frames = if transition {
            let channels = render.window(0..window.end)?;
            let [left, right] = channels.map(|ch| {
                ch.iter()
                    .position(|&x| x != 0.0)
                    .ok_or_else(|| Diagnostic::invalid("unavailable_transition", "missing step"))
            });
            Some([left?, right?])
        } else {
            None
        };
        Ok(Self {
            requested_db: render.requested_db,
            readback_db: render.readback_db,
            gain_db,
            latency_frames: render.latency_frames,
            removed_frames: render.removed_frames,
            tail_frames: render.tail_frames,
            compensation: "host",
            window,
            transition_frames,
        })
    }

    fn passed(&self) -> bool {
        self.gain_db
            .iter()
            .all(|gain| (gain - self.requested_db).abs() <= GAIN_TOLERANCE_DB)
            && self
                .transition_frames
                .is_none_or(|edges| edges == [ONSET; 2])
    }
}

#[derive(Serialize)]
struct Report {
    version: u8,
    bundle: String,
    class_id: String,
    sample_rate_hz: u32,
    block_frames: usize,
    stimulus: &'static str,
    renders: Vec<Point>,
    passed: bool,
}

fn check(path: &Path, transition: bool) -> Result<Report, Diagnostic> {
    let (samples, start, stimulus) = if transition {
        let mut step = vec![0.25; SAMPLE_RATE_HZ as usize];
        step[..ONSET].fill(0.0);
        (step, 1024, "step")
    } else {
        (reference_tone(), 0, "reference_tone")
    };
    let window = start..samples.len();
    let input = measure(&samples[window.clone()]).expect("valid reference input");
    let experiment = host::render_fixture(path, &samples)?;
    let mut renders = Vec::new();
    for render in experiment.renders {
        renders.push(Point::measure(&render, &input, window.clone(), transition)?);
    }
    Ok(Report {
        version: 1,
        bundle: experiment.bundle.display().to_string(),
        class_id: experiment.class_id,
        sample_rate_hz: SAMPLE_RATE_HZ,
        block_frames: BLOCK_FRAMES,
        stimulus,
        passed: renders.iter().all(Point::passed),
        renders,
    })
}

fn print_report(report: &Report) {
    println!(
        "{} ({})\n{}: {SAMPLE_RATE_HZ} Hz stereo, {BLOCK_FRAMES}-frame blocks",
        report.bundle, report.class_id, report.stimulus
    );
    for point in &report.renders {
        println!(
            "{:.2} dB requested, {:.2} dB read back; RMS gain L {:.2}, R {:.2} dB",
            point.requested_db, point.readback_db, point.gain_db[0], point.gain_db[1]
        );
        println!(
            "  latency {} frames, host removed {}; window [{}, {})",
            point.latency_frames, point.removed_frames, point.window.start, point.window.end
        );
        if let Some([left, right]) = point.transition_frames {
            println!("  transition L {left}, R {right}; expected frame {ONSET}");
        }
    }
}

fn main() -> ExitCode {
    if let Some(exit) = host::run_as_helper() {
        return exit;
    }
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    let json = args.iter().any(|arg| arg == "--json");
    args.retain(|arg| arg != "--json");
    let result = match args.as_slice() {
        [arg] if arg == "--help" || arg == "-h" => {
            if json {
                println!("{}", json!({"version": 1, "help": HELP}));
            } else {
                println!("{HELP}");
            }
            return ExitCode::SUCCESS;
        }
        [flag, path] if flag == "--transition" => check(Path::new(path), true),
        [path] if !path.as_encoded_bytes().starts_with(b"-") => check(Path::new(path), false),
        _ => Err(Diagnostic::invalid("usage", HELP)),
    };
    match result {
        Ok(report) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string(&report).expect("finite measurements")
                );
            } else {
                print_report(&report);
            }
            if report.passed {
                ExitCode::SUCCESS
            } else {
                eprintln!(
                    "fixture mismatch: expected gain within {GAIN_TOLERANCE_DB} dB and any step at frame {ONSET}"
                );
                ExitCode::FAILURE
            }
        }
        Err(error) => {
            if json {
                println!(
                    "{}",
                    json!({"version": 1, "error": {"kind": error.kind, "message": error.message}})
                );
            } else {
                eprintln!("{}: {}", error.kind, error.message);
            }
            ExitCode::from(error.exit)
        }
    }
}
