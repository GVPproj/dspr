//! Optional run evidence. Paths in the manifest are relative to the requested
//! directory. Only one-based ordinals, never plugin or suite text, form names.

mod delay;
mod distortion;
mod envelope;
mod impulse;
mod lines;
mod modulation;
mod motion;
pub(crate) mod plot;
mod spectrum;
mod step;
mod steps;
mod sweep;
mod trajectory;

use crate::curve::Curve;
use crate::host::Diagnostic;
use crate::probe::{Audio, EffectiveParameter, Plan, Plugin, Report};
use serde::Serialize;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

const REPORT: &str = "report.json";
const SETTINGS: &str = "settings.json";

#[derive(Serialize)]
struct Plot {
    case_index: usize,
    svg: String,
}

#[derive(Serialize)]
struct Recording {
    case_index: usize,
    point_index: usize,
    channels: &'static [&'static str],
    input: String,
    output: String,
}

/// Settings actually returned by the host. A rejected edit may have a plan
/// and parameter readback even when processing never started.
#[derive(Serialize)]
pub struct Resolved<'a> {
    case_index: usize,
    point_index: usize,
    plugin: &'a Plugin,
    parameters: &'a [EffectiveParameter],
    sample_format: &'static str,
    #[serde(flatten)]
    plan: &'a Plan,
    latency_frames: u32,
    rendered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    stimulus: Option<&'a crate::noise::Stimulus>,
}

impl<'a> Resolved<'a> {
    pub fn new(case_index: usize, point_index: usize, report: &'a Report) -> Self {
        Self {
            case_index,
            point_index,
            plugin: &report.plugin,
            parameters: &report.parameters,
            sample_format: report.sample_format,
            plan: &report.plan,
            latency_frames: report.latency_frames,
            rendered: report.analysis.is_some(),
            stimulus: report.analysis.as_ref().and_then(|a| a.stimulus.as_ref()),
        }
    }
}

/// Disabled by default. Capture a write failure separately from the experiment:
/// even an unusable destination must not suppress the plugin diagnostics.
#[derive(Default, Serialize)]
pub struct Artifacts {
    #[serde(skip)]
    dir: PathBuf,
    #[serde(skip)]
    reserved: Option<File>,
    #[serde(skip_serializing_if = "Option::is_none")]
    report: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    settings: Option<&'static str>,
    audio: Vec<Recording>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    plots: Vec<Plot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Diagnostic>,
}

impl Artifacts {
    pub fn new(dir: PathBuf) -> Self {
        let mut artifacts = Self {
            dir,
            ..Self::default()
        };
        match artifacts.reserve() {
            Ok(file) => {
                artifacts.reserved = Some(file);
                artifacts.report = Some(REPORT);
            }
            Err(e) => artifacts.record_error(e),
        }
        artifacts
    }

    // Claim the directory before recording any audio. create_new also refuses
    // pre-existing symlinks and competing writers that passed the empty check.
    fn reserve(&self) -> io::Result<File> {
        fs::create_dir_all(&self.dir)?;
        if fs::read_dir(&self.dir)?.next().transpose()?.is_some() {
            return Err(io::Error::other("expected a new or empty directory"));
        }
        File::create_new(self.dir.join(REPORT))
    }

    fn record_error(&mut self, error: io::Error) {
        self.error = Some(Diagnostic {
            kind: "artifact_io",
            message: format!("{}: {error}", self.dir.display()),
            exit: 3,
        });
    }

    pub(crate) fn invalid_audio(
        &mut self,
        point_index: usize,
        report: &Report,
        audio: Option<&Audio>,
    ) {
        if let Some(audio) = audio
            && report
                .analysis
                .as_ref()
                .is_some_and(|a| a.first_non_finite.is_some())
        {
            self.failure(1, point_index, report, audio);
        }
    }

    /// Save one pair per failed point, with all channels in layout order.
    /// `probe::render` has already validated the raw lengths and channel count.
    pub(crate) fn failure(
        &mut self,
        case_index: usize,
        point_index: usize,
        report: &Report,
        audio: &Audio,
    ) {
        if self.reserved.is_none() || self.error.is_some() {
            return;
        }
        let settings = report.plan.settings;
        let channels = settings.layout.channels();
        let prefix = format!("case-{case_index}-point-{point_index}");
        let input = format!("{prefix}-input.wav");
        let output = format!("{prefix}-output.wav");
        let input_path = self.dir.join(&input);
        let inputs: Vec<_> = audio.input.iter().map(Vec::as_slice).collect();
        let outputs: Vec<_> = audio.output.iter().map(Vec::as_slice).collect();
        if let Err(e) = wav(&input_path, settings.sample_rate_hz, &inputs) {
            self.record_error(e);
        } else if let Err(e) = wav(&self.dir.join(&output), settings.sample_rate_hz, &outputs) {
            let _ = fs::remove_file(input_path);
            self.record_error(e);
        } else {
            self.audio.push(Recording {
                case_index,
                point_index,
                channels,
                input,
                output,
            });
        }
    }

    pub(crate) fn plot<'a>(
        &mut self,
        case_index: usize,
        curve: Curve,
        points: impl Iterator<Item = plot::Point<'a>>,
    ) {
        if self.reserved.is_none() || self.error.is_some() {
            return;
        }
        let points: Vec<_> = points.collect();
        let Some(plot::Point::Measured { tone, .. }) = points.first() else {
            // A host error on the first attempt leaves no observations to plot.
            return;
        };
        self.save_plot(case_index, curve, |writer| {
            plot::write(writer, case_index, curve, tone, &points)
        });
    }

    /// Draw from the same validated raw buffers as the detector, before they are dropped.
    pub(crate) fn single_plot(&mut self, case_index: usize, report: &Report, audio: &Audio) {
        if self.reserved.is_none() || self.error.is_some() || report.rejection.is_some() {
            return;
        }
        let Some(analysis) = &report.analysis else {
            return;
        };
        if let (Some(grid), Some(spectrum)) = (&report.plan.fft, &analysis.spectrum) {
            self.save_plot(case_index, "spectrum", |writer| {
                if analysis.imd.is_some() || analysis.foldback.is_some() {
                    lines::write(
                        writer,
                        case_index,
                        &report.plugin.name,
                        grid,
                        spectrum,
                        analysis,
                    )
                } else {
                    spectrum::write(writer, case_index, &report.plugin.name, grid, spectrum)
                }
            });
            // Mono noise can supply both a response spectrum and a trajectory.
            if self.error.is_some() || analysis.trajectory.is_none() {
                return;
            }
        }
        if let Some(capture) = &analysis.trajectory {
            self.save_plot(case_index, "trajectory", |writer| {
                trajectory::write(writer, case_index, report, capture)
            });
            return;
        }
        use crate::probe::Probe;
        let name = &report.plugin.name;
        let samples = || {
            let window = report.plan.output_window(report.latency_frames as usize);
            audio
                .output
                .iter()
                .map(|s| &s[window.clone()])
                .collect::<Vec<_>>()
        };
        match report.plan.probe {
            Probe::Sweep(probe) => {
                if let Some(capture) = &analysis.sweep {
                    self.save_plot(case_index, "sweep", |writer| {
                        sweep::write(writer, case_index, name, probe, capture)
                    });
                }
            }
            Probe::Delay { input, .. } => {
                if let Some(capture) = &analysis.delay {
                    self.save_plot(case_index, format!("delay-{input}"), |writer| {
                        delay::write(writer, case_index, report, capture)
                    });
                }
            }
            Probe::Impulse(probe) => {
                if let Some(capture) = &analysis.impulse {
                    self.save_plot(case_index, "impulse", |writer| {
                        impulse::write(writer, case_index, name, probe, capture, &samples())
                    });
                }
            }
            Probe::Steps => {
                if let Some(capture) = &analysis.steps {
                    self.save_plot(case_index, "steps", |writer| {
                        steps::write(writer, case_index, report, capture)
                    });
                }
            }
            Probe::Step(probe) => {
                if let Some(capture) = &analysis.step {
                    self.save_plot(case_index, "step", |writer| {
                        step::write(writer, case_index, name, probe, capture, &samples())
                    });
                }
            }
            Probe::Envelope(probe) => {
                if let Some(capture) = &analysis.envelope {
                    self.save_plot(case_index, "envelope", |writer| {
                        envelope::write(writer, case_index, name, probe, capture)
                    });
                }
            }
            Probe::Motion(probe) => {
                if let Some(capture) = &analysis.motion {
                    self.save_plot(case_index, "motion", |writer| {
                        motion::write(
                            writer,
                            case_index,
                            name,
                            probe,
                            capture,
                            &report.plan,
                            &samples(),
                        )
                    });
                }
            }
            Probe::Modulation(probe) => {
                if let Some(capture) = &analysis.modulation {
                    self.save_plot(case_index, "modulation", |writer| {
                        modulation::write(
                            writer,
                            case_index,
                            name,
                            probe,
                            capture,
                            report.plan.measurement.clone(),
                            report.plan.settings.sample_rate_hz,
                        )
                    });
                }
            }
            _ => {}
        }
    }

    pub(crate) fn delay_comparison_plot(&mut self, role: &str, report: &Report) {
        if let Some(capture) = report.analysis.as_ref().and_then(|a| a.delay.as_ref()) {
            self.comparison_plot(&format!("{role}-delay-{}", capture.input), |writer| {
                delay::write(writer, 1, report, capture)
            });
        }
    }

    pub(crate) fn comparison_plot(
        &mut self,
        kind: &str,
        write: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
    ) {
        if self.reserved.is_some() && self.error.is_none() {
            self.save_plot(1, kind, write);
        }
    }

    fn save_plot(
        &mut self,
        case_index: usize,
        kind: impl std::fmt::Display,
        write: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
    ) {
        let svg = format!("case-{case_index}-{kind}.svg");
        match write_new(&self.dir.join(&svg), write) {
            Ok(()) => self.plots.push(Plot { case_index, svg }),
            Err(e) => self.record_error(e),
        }
    }

    pub fn save_settings(&mut self, points: Vec<Resolved<'_>>) {
        if self.reserved.is_none() {
            return;
        }
        #[derive(Serialize)]
        struct Settings<'a> {
            version: u8,
            points: Vec<Resolved<'a>>,
        }
        let result = write_new(&self.dir.join(SETTINGS), |writer| {
            serde_json::to_writer_pretty(writer, &Settings { version: 1, points })?;
            Ok(())
        });
        match result {
            Ok(()) => self.settings = Some(SETTINGS),
            Err(e) => self.record_error(e),
        }
    }

    /// Returns false if stdout must be regenerated without the report link.
    pub fn save_report(&mut self, json: &str) -> bool {
        if let Some(mut file) = self.reserved.take()
            && let Err(e) = writeln!(file, "{json}")
        {
            drop(file);
            let _ = fs::remove_file(self.dir.join(REPORT));
            self.report = None;
            self.record_error(e);
            return false;
        }
        true
    }

    pub fn print(&self) {
        for path in self
            .report
            .into_iter()
            .chain(self.settings)
            .chain(self.plots.iter().map(|p| p.svg.as_str()))
            .chain(
                self.audio
                    .iter()
                    .flat_map(|a| [a.input.as_str(), a.output.as_str()]),
            )
        {
            println!("  {}", self.dir.join(path).display());
        }
        if let Some(error) = &self.error {
            eprintln!("{}: {}", error.kind, error.message);
        }
    }
}

fn write_new(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>,
) -> io::Result<()> {
    let mut writer = BufWriter::new(File::create_new(path)?);
    if let Err(error) = write(&mut writer).and_then(|_| writer.flush()) {
        drop(writer);
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

fn wav(path: &Path, sample_rate: u32, channels: &[&[f32]]) -> io::Result<()> {
    let spec = hound::WavSpec {
        channels: channels.len() as u16,
        sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    write_new(path, |writer| {
        let mut wav = hound::WavWriter::new(writer, spec).map_err(io::Error::other)?;
        for frame in 0..channels[0].len() {
            for channel in channels {
                wav.write_sample(channel[frame]).map_err(io::Error::other)?;
            }
        }
        wav.finalize().map_err(io::Error::other)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_noise_saves_spectrum_and_trajectory_from_one_render() {
        use crate::probe::{self, Analyzer, Layout, Settings};

        let settings = Settings {
            layout: Layout::Mono,
            settle_ms: 50.,
            measure_ms: 50.,
            ..probe::DEFAULT_SETTINGS
        };
        let mut plan = crate::trajectory::Request::default()
            .plan(settings.into())
            .unwrap()
            .with_fft(crate::spectrum::Options {
                fft_length: 480,
                window: crate::spectrum::Window::Hann,
                overlap_frames: 240,
                band_from_hz: 0.,
                band_to_hz: None,
            })
            .unwrap();
        plan.analyze.push(Analyzer::Response);
        let input = plan.prepare_shared().unwrap().to_vec();
        let mut output = input.clone();
        output[0].rotate_right(37);
        let render = probe::Rendered {
            schedule: vec![],
            audio: Some(Audio { input, output }),
            rejection: None,
            plugin: Plugin {
                bundle: "delay.vst3".into(),
                format: crate::host::Format::Vst3,
                class_id: "01".repeat(16),
                name: "Delay".into(),
                plugin_version: None,
                binary_sha256: "a".repeat(64),
            },
            host_version: "synthetic",
            latency_frames: 0,
            parameters: vec![],
            diagnostics: vec![],
        };
        let (report, audio) = probe::observe(plan, render).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut artifacts = Artifacts::new(dir.path().into());
        artifacts.single_plot(1, &report, &audio.unwrap());

        let manifest = serde_json::to_value(&artifacts).unwrap();
        assert_eq!(
            manifest["plots"],
            serde_json::json!([
                {"case_index":1, "svg":"case-1-spectrum.svg"},
                {"case_index":1, "svg":"case-1-trajectory.svg"}
            ])
        );
        for (kind, evidence) in [("spectrum", "H1"), ("trajectory", "<circle")] {
            let svg = fs::read_to_string(dir.path().join(format!("case-1-{kind}.svg"))).unwrap();
            roxmltree::Document::parse(&svg).unwrap();
            assert!(svg.contains(evidence));
        }
    }

    #[test]
    fn wav_keeps_float_bits_and_channel_order() {
        let dir = tempfile::tempdir().unwrap();
        let left = [-1.5_f32, f32::from_bits(0x7fc01234), -0.0];
        let right = [1.25_f32, f32::INFINITY, 0.25];
        let channels = [left.as_slice(), right.as_slice()];
        for count in [1, 2] {
            let file = dir.path().join(format!("{count}.wav"));
            wav(&file, 44100, &channels[..count]).unwrap();
            let reader = hound::WavReader::open(file).unwrap();
            assert_eq!(reader.spec().channels as usize, count);
            assert_eq!(reader.spec().sample_rate, 44100);
            let mut samples = reader.into_samples::<f32>();
            for i in 0..left.len() {
                for channel in &channels[..count] {
                    let sample = samples.next().unwrap().unwrap();
                    assert_eq!(sample.to_bits(), channel[i].to_bits());
                }
            }
            assert!(samples.next().is_none());
        }
    }
}
