//! Verify saved motion measurements without consulting a host or reopening a
//! plugin. Only the original observations carry the full gain matrices.
use super::mapping::{self, Mapping, Role, Row};
use super::spectrum::{Band, Evidence, Summary, score};
use crate::controls::{Mode, Origin, Request, Setting};
use crate::host::Diagnostic;
use crate::motion::{Coverage, Motion, Options};
use crate::probe::{self, ControlEdit, EffectiveParameter, Plan, Plugin, Probe, Settings};
use clap::Args;
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};

#[derive(Args)]
pub struct Diff {
    /// Full reference JSON from measure motion (not --compact).
    reference: PathBuf,
    /// Full candidate JSON from measure motion (not --compact).
    candidate: PathBuf,
    #[command(flatten)]
    band: Band,
    #[command(flatten)]
    mapping: Mapping,
}

#[derive(Serialize)]
pub struct DiffReport {
    #[serde(flatten)]
    plan: Plan,
    frames: usize,
    sample_sha256: String,
    reference: Source,
    candidate: Source,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    control_map: Vec<Row>,
    motion_spectrum: Summary,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Diagnostic>,
}

#[derive(Serialize)]
struct Source {
    file: PathBuf,
    plugin: Plugin,
    latency_frames: u32,
    editable_ids: Vec<u64>,
    parameters: Vec<EffectiveParameter>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Signal {
    Motion(Motion),
}

// Reject error-only documents before reporting missing measurement fields.
fn reject_error<'de, D: serde::Deserializer<'de>>(d: D) -> Result<(), D::Error> {
    #[derive(Deserialize)]
    struct Failure {
        kind: String,
        message: String,
    }
    let error = Failure::deserialize(d)?;
    Err(serde::de::Error::custom(format!(
        "capture error {}: {}",
        error.kind, error.message
    )))
}

fn finite_audio<'de, D: serde::Deserializer<'de>>(d: D) -> Result<(), D::Error> {
    if Option::<IgnoredAny>::deserialize(d)?.is_some() {
        return Err(serde::de::Error::custom(
            "first_non_finite indicates invalid audio",
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default, deserialize_with = "reject_error", rename = "error")]
    _error: (),
}

#[derive(Deserialize)]
struct Levels {
    peak: f64,
    rms: f64,
    silent: bool,
    dc_offset: f64,
}

#[derive(Deserialize)]
struct Channel {
    channel: String,
    non_finite_count: usize,
    input: Levels,
    output: Option<Levels>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Parameter {
    id: u64,
    title: String,
    #[serde(deserialize_with = "Option::deserialize")]
    effective_normalized: Option<f64>,
    #[serde(deserialize_with = "Option::deserialize")]
    display: Option<String>,
    setting: Option<Edit>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    mode: Mode,
    request: String,
    resolved_normalized: f64,
    quantized: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    #[serde(rename = "tool_version")]
    _tool_version: String,
    #[serde(rename = "host_version")]
    _host_version: String,
    #[serde(rename = "os")]
    _os: String,
    #[serde(rename = "cpu")]
    _cpu: String,
    #[serde(rename = "diagnostics")]
    _diagnostics: Vec<String>,
    plugin: Plugin,
    parameters: Vec<Parameter>,
    editable_ids: Vec<u64>,
    control_edits: Vec<ControlEdit>,
    #[serde(default, deserialize_with = "reject_error", rename = "error")]
    _error: (),
    #[serde(rename = "artifacts")]
    _artifacts: Option<Manifest>,
    #[serde(deserialize_with = "finite_audio", rename = "first_non_finite")]
    _first_non_finite: (),
    channels: Vec<Channel>,
    version: u32,
    sample_format: String,
    sample_sha256: String,
    frames: usize,
    settings: Settings,
    probe: Signal,
    settling: Range<usize>,
    measurement: Range<usize>,
    latency_frames: u32,
    #[serde(default)]
    motion_options: Options,
    motion: Evidence,
}

fn invalid(message: impl Into<String>) -> Diagnostic {
    Diagnostic::invalid("invalid_observation", message)
}

fn check_output(
    output: &super::spectrum::Output<Vec<Option<f64>>>,
    levels: &Levels,
    windows: usize,
    options: Options,
) -> Result<(), Diagnostic> {
    let name = &output.channel;
    let rows = output.full_rows()?;
    if rows.len() != windows {
        return Err(invalid(format!(
            "{name}: expected {windows} motion rows, got {}",
            rows.len()
        )));
    }
    let mut counts = Coverage::default();
    for row in rows {
        if row.signed_return.is_some() != options.signed() {
            return Err(invalid(format!(
                "{name} frame {}: signed_return inconsistent with return_gate",
                row.frame
            )));
        }
        counts.record(row.status, row.signed_return.as_deref());
        // Even a full window of f32::MAX at the minimum excitation is below 1000 dB.
        if row
            .gain_db
            .iter()
            .flatten()
            .any(|v| !(-120.0..=1000.0).contains(v))
        {
            return Err(invalid(format!(
                "{name} frame {}: invalid gain_db",
                row.frame
            )));
        }
    }
    if levels.peak < 0.
        || levels.rms < 0.
        || levels.rms > levels.peak * (1. + 1e-9)
        || levels.dc_offset.abs() > levels.rms * (1. + 1e-9)
        || levels.silent != (levels.peak == 0.)
        || levels.silent != (levels.rms == 0.)
        || (levels.peak <= 1e-9 && counts.ok + counts.overlap > 0)
    {
        return Err(invalid(format!(
            "{name}: output levels inconsistent with motion rows"
        )));
    }
    if output.coverage.is_some() != options.needs_details()
        || output.coverage.as_ref().is_some_and(|c| {
            c.total != windows
                || c.invalid_audio != 0
                || c.ok != counts.ok
                || c.silent != counts.silent
                || c.weak_input != counts.weak_input
                || c.overlap != counts.overlap
                || c.signed_returns != counts.signed_returns
        })
    {
        return Err(invalid(format!(
            "{name}: motion coverage inconsistent with rows or invalid_audio"
        )));
    }

    Ok(())
}

impl Saved {
    fn read(path: &Path) -> Result<(Self, Plan), Diagnostic> {
        const LIMIT: u64 = 64 * 1024 * 1024;
        let io = |error: std::io::Error| invalid(error.to_string());
        let oversized = || invalid("report exceeds 64 MiB; recapture with a shorter --measure-ms");
        let metadata = path.metadata().map_err(io)?;
        if !metadata.is_file() {
            return Err(invalid("expected a regular measure motion JSON file"));
        }
        if metadata.len() > LIMIT {
            return Err(oversized());
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        std::fs::File::open(path)
            .map_err(io)?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(io)?;
        if bytes.len() > LIMIT as usize {
            return Err(oversized());
        }
        let saved: Self = serde_json::from_slice(&bytes).map_err(|e| invalid(e.to_string()))?;
        let plan = saved.plan()?;
        Ok((saved, plan))
    }

    fn plan(&self) -> Result<Plan, Diagnostic> {
        if self.version != 1 || self.sample_format != "float32" {
            return Err(invalid("expected version 1 and sample_format float32"));
        }
        if self.plugin.class_id.trim().is_empty()
            || self.plugin.binary_sha256.len() != 64
            || !self
                .plugin
                .binary_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err(invalid("invalid plugin class_id or binary_sha256"));
        }
        let Signal::Motion(pulse) = self.probe;
        let plan =
            Plan::new(self.settings, Probe::Motion(pulse))?.with_motion(self.motion_options)?;
        if self.motion.return_gate != self.motion_options.return_gate() {
            return Err(invalid("motion.return_gate does not match motion_options"));
        }
        if self.settling != plan.settling
            || self.measurement != plan.measurement
            || self.frames != plan.measurement.end
        {
            return Err(invalid(
                "settling, measurement or frames inconsistent with settings",
            ));
        }
        if self.motion.removed_frames != self.latency_frames as usize {
            return Err(invalid("motion.removed_frames differs from latency_frames"));
        }
        // Regenerate only the bounded input, not a render. Matching two hashes
        // alone would accept a pair of stale or incorrectly labelled captures.
        let input = plan.input(self.latency_frames)?;
        if self.sample_sha256 != probe::sample_sha256(&input) {
            return Err(invalid(
                "sample_sha256 does not match the planned motion stimulus",
            ));
        }
        if self.channels.len() != input.len() {
            return Err(invalid("incomplete channels for layout"));
        }
        for ((channel, samples), &name) in self
            .channels
            .iter()
            .zip(input)
            .zip(self.settings.layout.channels())
        {
            if channel.channel != name || channel.non_finite_count != 0 || channel.output.is_none()
            {
                return Err(invalid(format!(
                    "expected {name} output with non_finite_count 0"
                )));
            }
            let expected = crate::measurement::measure(&samples[plan.measurement.clone()]).unwrap();
            let levels = &channel.input;
            if levels.peak != expected.peak
                || levels.rms != expected.rms
                || levels.silent != expected.silent
                || levels.dc_offset != expected.dc_offset
            {
                return Err(invalid(format!(
                    "{name} input levels inconsistent with sample_sha256"
                )));
            }
        }
        // A saved observation needs an explicit status for every pulse, even
        // on unselected routes. The shared scorer checks row shapes and keys.
        let windows = plan.measurement.len() / pulse.window_frames;
        for output in &self.motion.outputs {
            let name = &output.channel;
            let levels = self
                .channels
                .iter()
                .find(|c| c.channel == *name)
                .and_then(|c| c.output.as_ref())
                .ok_or_else(|| invalid(format!("missing output: {name}")))?;
            check_output(output, levels, windows, self.motion_options)?;
        }
        Ok(plan)
    }

    fn controls(&self, mapped: Option<&[Request]>) -> Result<Vec<EffectiveParameter>, Diagnostic> {
        if mapped.is_some_and(|requests| requests.len() != self.control_edits.len()) {
            return Err(Diagnostic::invalid(
                "invalid_map",
                "--map must match the recorded control_edits in order",
            ));
        }
        let mut ids = BTreeSet::new();
        let mut editable: BTreeSet<_> = self.editable_ids.iter().copied().collect();
        let mut edits: BTreeMap<_, _> = self
            .control_edits
            .iter()
            .enumerate()
            .map(|(i, edit)| (edit.id, (i, edit)))
            .collect();
        if editable.len() != self.editable_ids.len() || edits.len() != self.control_edits.len() {
            return Err(invalid("duplicate ID in editable_ids or control_edits"));
        }
        let mut parameters = Vec::with_capacity(self.parameters.len());
        for p in &self.parameters {
            if !ids.insert(p.id) {
                return Err(invalid(format!("duplicate parameter #{}", p.id)));
            }
            let active = editable.remove(&p.id);
            if p.effective_normalized
                .map_or(active, |v| !(0.0..=1.0).contains(&v))
            {
                return Err(invalid(format!(
                    "#{}: invalid effective_normalized readback",
                    p.id
                )));
            }
            let setting = match (&p.setting, edits.remove(&p.id)) {
                (None, None) => None,
                (Some(saved), Some((index, edit))) if active => {
                    let original = if let Some(requests) = mapped {
                        let request = &requests[index];
                        if request.mode != saved.mode || request.request != saved.request {
                            return Err(Diagnostic::invalid(
                                "invalid_map",
                                format!(
                                    "{}: expected recorded edit #{} {} in capture order",
                                    request.description(),
                                    p.id,
                                    saved.request
                                ),
                            ));
                        }
                        request.clone()
                    } else {
                        Request::parse(saved.mode, saved.request.clone(), Origin::Capture(index))?
                    };
                    let id = original
                        .select(self.parameters.iter().map(|p| (p.id, p.title.as_str())))?;
                    let setting = Setting {
                        original,
                        resolved_normalized: saved.resolved_normalized,
                        quantized: saved.quantized,
                        units: edit.units.clone(),
                        discrete: edit.discrete,
                        intervals: edit.intervals,
                    };
                    if id != p.id
                        || !setting
                            .matches_readback(p.effective_normalized.unwrap(), p.display.as_deref())
                    {
                        return Err(invalid(format!(
                            "#{}: setting does not match saved readback",
                            p.id
                        )));
                    }
                    Some(setting)
                }
                _ => {
                    return Err(invalid(format!(
                        "#{}: setting, editable_ids and control_edits disagree",
                        p.id
                    )));
                }
            };
            parameters.push(EffectiveParameter {
                id: p.id,
                title: p.title.clone(),
                editable: active,
                display: p.display.clone(),
                effective_normalized: p.effective_normalized,
                setting,
                first_mismatch: None,
            });
        }
        if !editable.is_empty() || !edits.is_empty() {
            return Err(invalid(
                "editable_ids or control_edits refer to missing parameters",
            ));
        }
        Ok(parameters)
    }

    fn source(self, file: PathBuf, parameters: Vec<EffectiveParameter>) -> Source {
        Source {
            file,
            plugin: self.plugin,
            latency_frames: self.latency_frames,
            editable_ids: self.editable_ids,
            parameters,
        }
    }

    fn compatible(&self, other: &Self) -> Result<(), Diagnostic> {
        let (a, b) = (self.settings, other.settings);
        let (Signal::Motion(x), Signal::Motion(y)) = (&self.probe, &other.probe);
        for (equal, field) in [
            (a.sample_rate_hz == b.sample_rate_hz, "sample_rate_hz"),
            (a.layout == b.layout, "layout"),
            (a.block_frames == b.block_frames, "block_frames"),
            (a.settle_ms == b.settle_ms, "settle_ms"),
            (a.measure_ms == b.measure_ms, "measure_ms"),
            (x.window_frames == y.window_frames, "window_frames"),
            (x.level_dbfs_peak == y.level_dbfs_peak, "level_dbfs_peak"),
            (
                self.motion_options.input == other.motion_options.input,
                "input",
            ),
            (
                self.motion.return_gate == other.motion.return_gate,
                "return_gate",
            ),
            (self.sample_sha256 == other.sample_sha256, "sample_sha256"),
        ] {
            if !equal {
                return Err(Diagnostic::invalid(
                    "incompatible_observations",
                    format!("different {field}"),
                ));
            }
        }
        Ok(())
    }
}

impl Diff {
    pub fn run(self) -> Result<DiffReport, Diagnostic> {
        let (requests, mut control_map) = self
            .mapping
            .prepare(Mapping::default(), Default::default())?;
        let read = |role: Role, path: &Path| {
            Saved::read(path)
                .and_then(|(saved, plan)| {
                    let mapped =
                        (!control_map.is_empty()).then_some(requests[role as usize].as_slice());
                    let parameters = saved.controls(mapped)?;
                    Ok((saved, plan, parameters))
                })
                .map_err(|mut error| {
                    error.message =
                        format!("{} {}: {}", role.name(), path.display(), error.message);
                    error
                })
        };
        let (reference, plan, a) = read(Role::Reference, &self.reference)?;
        let (candidate, _, b) = read(Role::Candidate, &self.candidate)?;
        reference.compatible(&candidate)?;
        if control_map.is_empty() {
            if reference.plugin.format != candidate.plugin.format
                || reference.plugin.class_id != candidate.plugin.class_id
            {
                return Err(Diagnostic::invalid(
                    "invalid_map",
                    "different plugin format or class_id; provide --map for every editable control",
                ));
            }
            super::run::verify_controls(&a, &b)?;
            // Live strict mode constructs *one* shared list of requests. Two
            // files can use the same text in different modes or edit orders.
            let modes = |saved: &Saved| {
                saved
                    .parameters
                    .iter()
                    .filter_map(|p| Some((p.id, p.setting.as_ref()?.mode)))
                    .collect::<BTreeMap<_, _>>()
            };
            if reference.control_edits != candidate.control_edits
                || modes(&reference) != modes(&candidate)
            {
                return Err(invalid(
                    "different control_edits order, units or request mode",
                ));
            }
        } else {
            mapping::record(&mut control_map, Role::Reference, &a);
            mapping::record(&mut control_map, Role::Candidate, &b);
            mapping::verify(&control_map, &a, &b)?;
        }
        let motion_spectrum = score(&plan, self.band, &reference.motion, &candidate.motion)?;
        Ok(DiffReport {
            plan,
            sample_sha256: reference.sample_sha256.clone(),
            frames: reference.frames,
            reference: reference.source(self.reference, a),
            candidate: candidate.source(self.candidate, b),
            control_map,
            error: motion_spectrum.error(),
            motion_spectrum,
        })
    }
}

impl DiffReport {
    pub fn exit_code(&self) -> u8 {
        self.error.as_ref().map_or(0, |e| e.exit)
    }

    pub fn print(&self) {
        for (name, source) in [
            ("reference", &self.reference),
            ("candidate", &self.candidate),
        ] {
            println!(
                "{name}: {} · {} · binary sha256 {}",
                source.file.display(),
                source.plugin.class_id,
                source.plugin.binary_sha256
            );
        }
        for (index, row) in self.control_map.iter().enumerate() {
            println!("map row {}: {}", index + 1, row.describe());
        }
        self.motion_spectrum.print();
        if let Some(error) = &self.error {
            eprintln!("{}: {}", error.kind, error.message);
        }
    }
}
