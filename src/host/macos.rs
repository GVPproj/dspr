#[path = "macos/discovery.rs"]
mod discovery;
#[path = "macos/inspection.rs"]
mod inspection;
#[path = "macos/measure.rs"]
mod measure;
pub(super) use measure::{grid_identity, probe_control, render};

use super::{
    BLOCK_FRAMES, Candidate, Diagnostic, Experiment, Format, GAIN_TOLERANCE_DB, Inspection, Render,
    SAMPLE_RATE_HZ, STARTUP_TIMEOUT, UnsupportedClass,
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
use std::time::{Duration, Instant};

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

fn startup_timeout() -> Duration {
    STARTUP_TIMEOUT.get().copied().unwrap_or(STALL)
}

// Time the failed helper stage, not earlier instances, analysis or reporting.
fn timed<T>(stage: &str, run: impl FnOnce() -> Result<T, Diagnostic>) -> Result<T, Diagnostic> {
    let start = Instant::now();
    run().map_err(|error| stage_failure(stage, start, error))
}

fn stage_failure(stage: &str, start: Instant, mut error: Diagnostic) -> Diagnostic {
    // Startup refusals can map to exit 2. During a render, leave input
    // rejections and measurement failures unchanged.
    if stage != "render" || error.exit == 3 {
        let reason = if error.kind == "helper_timeout" {
            "timed out"
        } else {
            "failed"
        };
        let ms = start.elapsed().as_millis();
        error.message = format!("{stage} {reason} after {ms} ms: {}", error.message);
    }
    error
}

fn options() -> SpawnOptions {
    let mut timeouts = Timeouts::default();
    timeouts.load = startup_timeout();
    timeouts.control = STALL;
    timeouts.process = STALL;
    SpawnOptions::new(identity(), timeouts)
}

pub(super) fn inspect(path: &Path, class_id: Option<&str>) -> Result<Inspection, Diagnostic> {
    let bundle = resolve(path, class_id)?;
    let mut options = options();
    // Bus, parameter and layout probes use control IPC, not the load call.
    options.timeouts.control = startup_timeout();
    let mut effects = Vec::new();
    let mut unsupported_classes = Vec::new();
    for plugin in &bundle.effects {
        match inspection::effect(&bundle.helper, &options, plugin) {
            Ok(effect) => effects.push(effect),
            Err(error) if error.kind == "unsupported_effect" && bundle.effects.len() > 1 => {
                unsupported_classes.push(UnsupportedClass {
                    class_id: plugin.id().class_id().as_str().to_owned(),
                    reason: error.message,
                });
            }
            Err(error) => return Err(error),
        }
    }
    if effects.is_empty() {
        return Err(Diagnostic::invalid(
            "unsupported_effect",
            "no supported audio effect",
        ));
    }
    Ok(Inspection {
        bundle: bundle.path,
        format: bundle.format,
        effects,
        unsupported_classes,
    })
}

pub(super) fn render_fixture(
    path: &Path,
    class_id: Option<&str>,
    input: &[f32],
) -> Result<Experiment, Diagnostic> {
    let bundle = resolve(path, class_id)?;
    let plugin = bundle.selected()?;
    with_deadline(|options| {
        let render = |db| {
            with_instance(&bundle.helper, options, plugin, "render", |chain| {
                process(chain, plugin.id().format(), input, db)
            })
        };
        let renders = [render(0.0)?, render(-6.0)?];
        Ok(Experiment {
            bundle: bundle.path.clone(),
            class_id: plugin.id().class_id().as_str().to_owned(),
            renders,
        })
    })
}

fn with_render<T>(
    helper: &Path,
    plugin: &PluginRef,
    startup: Option<super::Startup>,
    run: impl FnOnce(&mut Chain) -> Result<T, Diagnostic>,
) -> Result<T, Diagnostic> {
    // Keep the original end-to-end deadline unless the caller explicitly
    // budgets startup. Never give unused startup time to a render.
    if STARTUP_TIMEOUT.get().is_none() {
        if let Some(ready) = startup {
            ready()?;
        }
        return with_deadline(|options| with_instance(helper, options, plugin, "render", run));
    }
    let chain = load(helper, &options(), plugin)?;
    // A peer may still be using its own extended startup allowance.
    // Start both render clocks only once both loads have completed.
    if let Some(ready) = startup {
        ready()?;
    }
    watch_render(chain.canceller(), || run_loaded(chain, "render", run))
}

fn with_deadline<T>(
    run: impl FnOnce(&SpawnOptions) -> Result<T, Diagnostic>,
) -> Result<T, Diagnostic> {
    let mut options = options();
    let canceller = ChainCanceller::new();
    options.canceller = Some(canceller.clone());
    watch_render(canceller, || run(&options))
}

fn watch_render<T>(
    canceller: ChainCanceller,
    run: impl FnOnce() -> Result<T, Diagnostic>,
) -> Result<T, Diagnostic> {
    // Even a responsive plugin can require millions of blocks to flush its latency.
    let start = Instant::now();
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
        let result = run();
        drop(finished);
        result
    });
    if timed_out {
        return Err(failure(
            FailureKind::TimedOut,
            format!(
                "render deadline exceeded after {} ms",
                start.elapsed().as_millis()
            ),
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

impl Bundle {
    fn selected(&self) -> Result<&PluginRef, Diagnostic> {
        match self.effects.as_slice() {
            [plugin] => Ok(plugin),
            _ => Err(Diagnostic::invalid(
                "ambiguous_class",
                "multiple effects; use dspr inspect and specify the effect class ID",
            )),
        }
    }
}

// One explicit path only: never enumerate plugin directories or consult a cache.
fn resolve(path: &Path, class_id: Option<&str>) -> Result<Bundle, Diagnostic> {
    require_host()?;
    let helper = std::env::current_exe().map_err(|e| failure(FailureKind::Host, e.to_string()))?;
    let bundle = path
        .canonicalize()
        .map_err(|e| Diagnostic::invalid("invalid_bundle", e.to_string()))?;
    let format = Format::from_path(&bundle)
        .filter(|format| Some(*format) == Format::from_path(path))
        .ok_or_else(|| {
            Diagnostic::invalid("invalid_bundle", "symlink changes the requested format")
        })?;
    let expected = match format {
        Format::Vst3 => PluginFormat::Vst3,
        Format::AudioUnit => PluginFormat::AudioUnit,
    };
    let inspected = timed("inspection", || {
        let inspected = Scanner::without_cache(&helper)
            .host(identity())
            .stall_timeout(startup_timeout())
            .inspect(&bundle)?;
        match &inspected.outcome {
            ScanOutcome::Found(_) => Ok(inspected),
            ScanOutcome::UnsupportedArchitecture => Err(Diagnostic::invalid(
                "unsupported_architecture",
                "bundle has no native arm64 binary",
            )),
            ScanOutcome::Crashed(reason) => Err(failure(FailureKind::Crashed, reason.clone())),
            ScanOutcome::TimedOut => Err(failure(
                FailureKind::TimedOut,
                "no progress from helper".into(),
            )),
            ScanOutcome::Failed(error) => Err(failure(error.kind, error.message.clone())),
            other => Err(Diagnostic::invalid(
                "invalid_bundle",
                format!("inspection: {other:?}"),
            )),
        }
    })?;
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
    stage: &str,
    run: impl FnOnce(&mut Chain) -> Result<T, Diagnostic>,
) -> Result<T, Diagnostic> {
    run_loaded(load(helper, options, plugin)?, stage, run)
}

fn load(helper: &Path, options: &SpawnOptions, plugin: &PluginRef) -> Result<Chain, Diagnostic> {
    timed("plugin load", || {
        Chain::spawn(helper, &[plugin.clone().into()], options).map_err(|error| {
            // A class advertised as an effect can lack an audio processor.
            let unsupported = error.kind() == FailureKind::Unsupported;
            let mut diagnostic = Diagnostic::from(error);
            if unsupported {
                diagnostic.kind = "unsupported_effect";
            }
            diagnostic
        })
    })
}

fn run_loaded<T>(
    mut chain: Chain,
    stage: &str,
    run: impl FnOnce(&mut Chain) -> Result<T, Diagnostic>,
) -> Result<T, Diagnostic> {
    let monitor = chain.helper_monitor();
    let result = timed(stage, || run(&mut chain));
    // A rejected call can leave diagnostics in a live helper. Drain them before
    // shutdown without replacing the original failure if the helper already died.
    let shutdown = timed("helper shutdown", || {
        let diagnostics = drain_diagnostics(&mut chain, None);
        drop(chain);
        diagnostics?;
        // Plugin termination runs during drop, after the last successful IPC call.
        match monitor.exit_status() {
            Some(status) if status.success() => Ok(()),
            Some(status) => Err(failure(FailureKind::Crashed, status.to_string())),
            None => Err(failure(FailureKind::TimedOut, "helper did not exit".into())),
        }
    });
    if result.as_ref().is_err_and(|error| error.exit == 3) {
        return result;
    }
    shutdown?;
    result
}

// Only an optional probe that just received a refusal can consume that record.
// Plugin-authored messages have no failure kind and are always printed.
fn drain_diagnostics(chain: &mut Chain, refusal: Option<FailureKind>) -> Result<(), Diagnostic> {
    for message in diagnostics(chain, refusal)? {
        eprintln!("{message}");
    }
    Ok(())
}

fn diagnostics(chain: &mut Chain, refusal: Option<FailureKind>) -> Result<Vec<String>, Diagnostic> {
    let mut batch = chain.take_diagnostics()?;
    if let Some(kind) = refusal
        && let Some(index) = batch
            .records
            .iter()
            .rposition(|r| r.failure_kind == Some(kind))
    {
        batch.records.remove(index);
    }
    let mut messages: Vec<_> = batch
        .records
        .into_iter()
        .map(|record| format!("plugin {:?}: {}", record.severity, record.message))
        .collect();
    if batch.dropped > 0 {
        messages.push(format!("{} plugin diagnostics dropped", batch.dropped));
    }
    Ok(messages)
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
