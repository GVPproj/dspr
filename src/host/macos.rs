#[path = "macos/discovery.rs"]
mod discovery;
#[path = "macos/inspection.rs"]
mod inspection;

use super::{
    BLOCK_FRAMES, Candidate, Diagnostic, Experiment, Format, GAIN_TOLERANCE_DB, Inspection, Render,
    SAMPLE_RATE_HZ,
};
use plughost::{
    Chain, ChainCanceller, Events, FailureKind, HostIdentity, Layout, ParameterInfo, PluginFormat,
    PluginKind, PluginRef, RenderError, RenderOptions, ScanOutcome, Scanner, SpawnOptions,
    TailPolicy, Timeouts,
};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

// A wall-clock stall budget, independent of the number of audio frames. plughost
// terminates the helper on timeout; it discards plugin stdout and inherits stderr.
const STALL: Duration = Duration::from_secs(2);
const RENDER_BUDGET: Duration = Duration::from_secs(5);

pub fn run_as_helper() -> Option<ExitCode> {
    plughost_helper::started_as_helper().then(plughost_helper::run)
}

fn failure(kind: FailureKind, message: String) -> Diagnostic {
    let (kind, exit) = match kind {
        FailureKind::InvalidInput
        | FailureKind::Unsupported
        | FailureKind::Configuration
        | FailureKind::NotFound => ("unsupported_request", 2),
        FailureKind::Crashed => ("helper_crashed", 3),
        FailureKind::TimedOut => ("helper_timeout", 3),
        _ => ("host_failure", 3),
    };
    Diagnostic {
        kind,
        message,
        exit,
    }
}

impl From<plughost::Error> for Diagnostic {
    fn from(error: plughost::Error) -> Self {
        let mut message = error.to_string();
        let mut cause = error.source();
        while let Some(source) = cause {
            message.push_str(&format!(": {source}"));
            cause = source.source();
        }
        if matches!(
            error,
            plughost::Error::Render(RenderError::NonFiniteOutput { .. })
        ) {
            return Diagnostic {
                kind: "non_finite_output",
                message,
                exit: 1,
            };
        }
        failure(error.kind(), message)
    }
}

fn require_host() -> Result<(), Diagnostic> {
    if !objc2::available!(macos = 15.0) {
        return Err(Diagnostic::invalid("no_host", "requires macOS 15+"));
    }
    Ok(())
}

pub(super) fn scan(directory: Option<&Path>) -> Result<Vec<Candidate>, Diagnostic> {
    require_host()?;
    discovery::scan(directory)
}

fn identity() -> HostIdentity {
    HostIdentity::new("dspr", "dspr", env!("CARGO_PKG_VERSION"))
}

fn options() -> SpawnOptions {
    let mut timeouts = Timeouts::default();
    timeouts.load = STALL;
    timeouts.control = STALL;
    timeouts.process = STALL;
    SpawnOptions::new(identity(), timeouts)
}

pub(super) fn inspect(path: &Path, class_id: Option<&str>) -> Result<Inspection, Diagnostic> {
    let bundle = resolve(path, class_id)?;
    let options = options();
    let mut effects = Vec::new();
    for plugin in &bundle.effects {
        effects.push(with_instance(
            &bundle.helper,
            &options,
            plugin,
            inspection::effect,
        )?);
    }
    Ok(Inspection {
        bundle: bundle.path,
        format: bundle.format,
        effects,
    })
}

pub(super) fn render_fixture(
    path: &Path,
    class_id: Option<&str>,
    input: &[f32],
) -> Result<Experiment, Diagnostic> {
    let bundle = resolve(path, class_id)?;
    let [plugin] = bundle.effects.as_slice() else {
        return Err(Diagnostic::invalid(
            "ambiguous_class",
            "multiple effects; use dspr inspect and pass --class-id",
        ));
    };
    let mut options = options();
    let canceller = ChainCanceller::new();
    options.canceller = Some(canceller.clone());

    // A responsive plugin can require millions of blocks to flush its declared
    // latency. Bound both instances together, including startup and teardown.
    let mut timed_out = false;
    let result = std::thread::scope(|scope| {
        let (finished, wait) = mpsc::channel::<()>();
        let expired = &mut timed_out;
        scope.spawn(move || {
            if wait.recv_timeout(RENDER_BUDGET) == Err(RecvTimeoutError::Timeout) {
                *expired = true;
                canceller.cancel();
            }
        });
        // Dropping the sender also wakes the watchdog on early return.
        let render = |db| {
            with_instance(&bundle.helper, &options, plugin, |chain| {
                process(chain, plugin.id().format(), input, db)
            })
        };
        let renders = [render(0.0)?, render(-6.0)?];
        drop(finished);
        Ok(Experiment {
            bundle: bundle.path,
            class_id: plugin.id().class_id().as_str().to_owned(),
            renders,
        })
    });
    if timed_out {
        return Err(failure(
            FailureKind::TimedOut,
            "render deadline exceeded".into(),
        ));
    }
    result
}

struct Bundle {
    helper: PathBuf,
    path: PathBuf,
    format: Format,
    effects: Vec<PluginRef>,
}

// One explicit path only: never enumerate plugin directories or consult a cache.
fn resolve(path: &Path, class_id: Option<&str>) -> Result<Bundle, Diagnostic> {
    require_host()?;
    let helper = std::env::current_exe().map_err(|e| failure(FailureKind::Host, e.to_string()))?;
    let bundle = path
        .canonicalize()
        .map_err(|e| Diagnostic::invalid("invalid_bundle", e.to_string()))?;
    if !path
        .extension()
        .zip(bundle.extension())
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    {
        return Err(Diagnostic::invalid(
            "invalid_bundle",
            "symlink changes the requested format",
        ));
    }
    let inspected = Scanner::without_cache(&helper)
        .host(identity())
        .stall_timeout(STALL)
        .inspect(&bundle)?;
    match &inspected.outcome {
        ScanOutcome::Found(_) => (),
        ScanOutcome::UnsupportedArchitecture => {
            return Err(Diagnostic::invalid(
                "unsupported_architecture",
                "bundle has no native arm64 binary",
            ));
        }
        ScanOutcome::Crashed(reason) => return Err(failure(FailureKind::Crashed, reason.clone())),
        ScanOutcome::TimedOut => {
            return Err(failure(
                FailureKind::TimedOut,
                "inspection timed out".into(),
            ));
        }
        ScanOutcome::Failed(error) => return Err(failure(error.kind, error.message.clone())),
        other => {
            return Err(Diagnostic::invalid(
                "invalid_bundle",
                format!("inspection: {other:?}"),
            ));
        }
    }
    let (format, expected) = if bundle
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("component"))
    {
        (Format::AudioUnit, PluginFormat::AudioUnit)
    } else {
        (Format::Vst3, PluginFormat::Vst3)
    };
    let mut effects = Vec::new();
    for (plugin, class) in inspected.plugins() {
        if class.id.format() != expected || plugin.bundle() != Some(&bundle) {
            return Err(Diagnostic::invalid(
                "invalid_bundle",
                "class does not match the requested bundle",
            ));
        }
        if class_id.is_some_and(|id| !class.id.class_id().as_str().eq_ignore_ascii_case(id)) {
            continue;
        }
        if class.kind == PluginKind::Effect {
            effects.push(plugin);
        } else if class_id.is_some() {
            return Err(Diagnostic::invalid(
                "unsupported_effect",
                "not an audio effect",
            ));
        }
    }
    if effects.is_empty() {
        return Err(match class_id {
            Some(id) => {
                Diagnostic::invalid("unknown_class", format!("no class {id} in this bundle"))
            }
            None => Diagnostic::invalid("unsupported_effect", "no supported audio effect"),
        });
    }
    Ok(Bundle {
        helper,
        path: bundle,
        format,
        effects,
    })
}

fn with_instance<T>(
    helper: &Path,
    options: &SpawnOptions,
    plugin: &PluginRef,
    run: impl FnOnce(&mut Chain) -> Result<T, Diagnostic>,
) -> Result<T, Diagnostic> {
    let mut chain = Chain::spawn(helper, &[plugin.clone().into()], options)?;
    let monitor = chain.helper_monitor();
    let result = run(&mut chain);
    // A rejected call can leave diagnostics in a live helper. Drain them before
    // shutdown without replacing the original failure if the helper already died.
    let diagnostics = chain.take_diagnostics().map(|batch| {
        for record in batch.records {
            // Optional conversion probes already report refusals as capabilities.
            // Keep plugin-authored messages (no failure_kind) and actual failures.
            if result.is_ok()
                && matches!(
                    record.failure_kind,
                    Some(FailureKind::Unsupported | FailureKind::InvalidInput)
                )
            {
                continue;
            }
            eprintln!("plugin {:?}: {}", record.severity, record.message);
        }
        if batch.dropped > 0 {
            eprintln!("{} plugin diagnostics dropped", batch.dropped);
        }
    });
    drop(chain);
    let value = result?;
    diagnostics?;
    // Plugin termination runs during drop, after the last successful IPC call.
    match monitor.exit_status() {
        Some(status) if status.success() => Ok(value),
        Some(status) => Err(failure(
            FailureKind::Crashed,
            format!("helper failed during shutdown: {status}"),
        )),
        None => Err(failure(FailureKind::TimedOut, "helper did not exit".into())),
    }
}

fn process(
    chain: &mut Chain,
    format: PluginFormat,
    input: &[f32],
    requested_db: f64,
) -> Result<Render, Diagnostic> {
    let config = chain.main_bus_config(
        f64::from(SAMPLE_RATE_HZ),
        BLOCK_FRAMES,
        Layout::Stereo,
        &[Layout::Stereo],
    )?;
    chain.prepare_audio(&config)?;
    let readback_db = set_gain(chain, format, requested_db)?;
    let latency_frames = chain.latency();
    let output = plughost::render(
        chain,
        &[input, input],
        input.len(),
        &Events::new(),
        &RenderOptions::new(TailPolicy::Reported, 0.0),
    )?;
    let channels = output
        .channels
        .try_into()
        .map_err(|_| Diagnostic::invalid("invalid_layout", "expected stereo output"))?;
    Ok(Render {
        requested_db,
        readback_db,
        channels,
        latency_frames,
        removed_frames: output.latency,
        tail_frames: output.tail,
    })
}

fn set_gain(chain: &mut Chain, format: PluginFormat, requested_db: f64) -> Result<f64, Diagnostic> {
    let parameters = chain.parameters(0)?;
    let gain = ParameterInfo::find_by_title(parameters.iter().map(|(info, _)| info), "Gain")
        .map_err(|e| Diagnostic::invalid("gain_unavailable", e.to_string()))?;
    // The AU's plain value is linear gain (0..2); the VST3 multiplies by the
    // normalized value directly, not by its nonlinear display value.
    let au = format == PluginFormat::AudioUnit;
    let multiplier = 10.0_f64.powf(requested_db / 20.0);
    let normalized = if au {
        chain.parameter_to_normalized(0, gain.id, multiplier)?
    } else {
        multiplier
    };
    chain.set_parameter(0, gain.id, normalized)?;
    let effective = chain
        .parameter_value(0, gain.id)?
        .filter(|v| v.is_finite() && *v > 0.0)
        .ok_or_else(|| Diagnostic::invalid("gain_unavailable", "no positive gain readback"))?;
    let linear = if au {
        chain.parameter_to_plain(0, gain.id, effective)?
    } else {
        effective
    };
    let readback_db = 20.0 * linear.log10();
    if !readback_db.is_finite() || (readback_db - requested_db).abs() > GAIN_TOLERANCE_DB {
        return Err(Diagnostic::invalid(
            "readback_mismatch",
            format!("requested {requested_db} dB, read {readback_db} dB"),
        ));
    }
    Ok(readback_db)
}
