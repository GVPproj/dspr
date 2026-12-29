//! Metadata discovery, direct-path inspection and fixture rendering.

mod catalog;
pub use catalog::*;

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

pub const SAMPLE_RATE_HZ: u32 = 48_000;
pub const BLOCK_FRAMES: usize = 512;
pub const GAIN_TOLERANCE_DB: f64 = 0.01;

#[derive(Debug)]
pub struct Render {
    pub requested_db: f64,
    pub readback_db: f64,
    pub channels: [Vec<f32>; 2],
    pub latency_frames: u32,
    pub removed_frames: u32,
    pub tail_frames: usize,
}

impl Render {
    /// Half-open input-time frames. The host already removed latency; tail samples
    /// must not make a truncated measurement look complete.
    pub fn window(&self, frames: Range<usize>) -> Result<[&[f32]; 2], Diagnostic> {
        if self.latency_frames != self.removed_frames {
            return Err(Diagnostic::invalid(
                "unavailable_window",
                "host compensation differs from declared latency",
            ));
        }
        let [left, right] = self.channels.each_ref().map(|channel| {
            let end = channel.len().checked_sub(self.tail_frames)?;
            channel[..end].get(frames.clone())
        });
        match (left, right) {
            (Some(left), Some(right)) if !frames.is_empty() => Ok([left, right]),
            _ => Err(Diagnostic::invalid(
                "unavailable_window",
                format!("incomplete stereo window {frames:?}"),
            )),
        }
    }
}

#[derive(Debug)]
pub struct Experiment {
    pub bundle: PathBuf,
    pub class_id: String,
    pub renders: [Render; 2],
}

#[derive(Debug, serde::Serialize)]
pub struct Diagnostic {
    pub kind: &'static str,
    pub message: String,
    #[serde(skip)]
    pub exit: u8,
}

impl Diagnostic {
    pub fn invalid(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            exit: 2,
        }
    }
}

#[cfg(all(feature = "hosting", target_os = "macos", target_arch = "aarch64"))]
#[path = "host/macos.rs"]
mod native;

#[cfg(not(all(feature = "hosting", target_os = "macos", target_arch = "aarch64")))]
mod native {
    use super::{Candidate, Diagnostic, Experiment, Inspection, Path};
    use std::process::ExitCode;

    pub fn run_as_helper() -> Option<ExitCode> {
        None
    }

    fn unavailable() -> Diagnostic {
        Diagnostic::invalid(
            "no_host",
            "requires --features hosting on Apple Silicon macOS 15+",
        )
    }

    pub(super) fn scan(_: Option<&Path>) -> Result<Vec<Candidate>, Diagnostic> {
        Err(unavailable())
    }

    pub(super) fn inspect(_: &Path, _: Option<&str>) -> Result<Inspection, Diagnostic> {
        Err(unavailable())
    }

    pub(super) fn render(
        _: &Path,
        _: Option<&str>,
        _: &crate::probe::Plan,
        _: &[crate::controls::Request],
        _: Option<&crate::grid::Identity>,
        _: Option<super::Preflight<'_>>,
    ) -> Result<crate::probe::Rendered, Diagnostic> {
        Err(unavailable())
    }

    pub(super) fn grid_identity(
        _: &Path,
        _: Option<&str>,
        _: &crate::probe::Plan,
    ) -> Result<crate::grid::Identity, Diagnostic> {
        Err(unavailable())
    }

    pub(super) fn probe_control(
        _: &Path,
        _: Option<&str>,
        _: &crate::probe::Plan,
        _: &crate::controls::Request,
    ) -> Result<crate::control_probe::Sample, Diagnostic> {
        Err(unavailable())
    }

    pub(super) fn render_fixture(
        _: &Path,
        _: Option<&str>,
        _: &[f32],
    ) -> Result<Experiment, Diagnostic> {
        Err(unavailable())
    }
}

pub(crate) const STARTUP_TIMEOUT_MS: std::ops::RangeInclusive<i64> = 1..=300_000;
static STARTUP_TIMEOUT: OnceLock<Duration> = OnceLock::new();

/// Set once at CLI startup, before any grid workers or helpers are launched.
/// Each inspection and fresh instance gets its own stall limit.
pub fn set_startup_timeout_ms(ms: u32) -> Result<(), Diagnostic> {
    if !STARTUP_TIMEOUT_MS.contains(&i64::from(ms)) {
        return Err(Diagnostic::invalid(
            "usage",
            "--startup-timeout-ms must be in 1..=300000",
        ));
    }
    STARTUP_TIMEOUT
        .set(Duration::from_millis(u64::from(ms)))
        .map_err(|_| Diagnostic::invalid("usage", "startup timeout already set"))
}

/// Call at program startup. The same executable serves as its isolated plugin helper.
pub use native::run_as_helper;

/// Discover candidates without executing them. A directory replaces all default roots.
pub fn scan(directory: Option<&Path>) -> Result<Vec<Candidate>, Diagnostic> {
    native::scan(directory)
}

/// Inspect one exact build in the helper. Without a class ID, report unsupported siblings separately.
pub fn inspect(path: &Path, class_id: Option<&str>) -> Result<Inspection, Diagnostic> {
    with_bundle(path, || native::inspect(path, class_id))
}

pub(crate) fn grid_identity(
    path: &Path,
    class_id: Option<&str>,
    plan: &crate::probe::Plan,
) -> Result<crate::grid::Identity, Diagnostic> {
    with_bundle(path, || native::grid_identity(path, class_id, plan))
}

pub(crate) fn probe_control(
    path: &Path,
    class_id: Option<&str>,
    plan: &crate::probe::Plan,
    request: &crate::controls::Request,
) -> Result<crate::control_probe::Sample, Diagnostic> {
    with_bundle(path, || {
        native::probe_control(path, class_id, plan, request)
    })
}

/// Called on prepared controls before either side of a scheduled comparison
/// processes audio. Dropping the callback aborts the other side's preflight.
pub(crate) type Startup = Box<dyn FnOnce() -> Result<(), Diagnostic>>;
pub(crate) type Preflight<'a> = (
    Startup,
    Box<
        dyn FnOnce(
                &[crate::probe::EffectiveParameter],
                &[crate::schedule::Event],
            ) -> Result<(), Diagnostic>
            + 'a,
    >,
);

pub(crate) fn render(
    path: &Path,
    class_id: Option<&str>,
    plan: &crate::probe::Plan,
    controls: &[crate::controls::Request],
    expected: Option<&crate::grid::Identity>,
    preflight: Option<Preflight<'_>>,
) -> Result<crate::probe::Rendered, Diagnostic> {
    with_bundle(path, || {
        native::render(path, class_id, plan, controls, expected, preflight)
    })
}

/// Render the sole effect at unity and −6 dB in fresh instances.
pub fn render_fixture(path: &Path, input: &[f32]) -> Result<Experiment, Diagnostic> {
    render_fixture_class(path, None, input)
}

/// Multi-effect fixtures require an explicit class ID, even after inspection.
pub fn render_fixture_class(
    path: &Path,
    class_id: Option<&str>,
    input: &[f32],
) -> Result<Experiment, Diagnostic> {
    with_bundle(path, || native::render_fixture(path, class_id, input))
}

fn with_bundle<T>(
    path: &Path,
    run: impl FnOnce() -> Result<T, Diagnostic>,
) -> Result<T, Diagnostic> {
    if Format::from_path(path).is_none() {
        return Err(Diagnostic::invalid(
            "unsupported_format",
            "expected a .vst3 or .component bundle",
        ));
    }
    run().map_err(|mut error| {
        error.message = format!("{}: {}", path.display(), error.message);
        error
    })
}
