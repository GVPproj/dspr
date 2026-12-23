use super::Delay;
use crate::artifacts::{Artifacts, Resolved};
use crate::controls::Overrides;
use crate::host::Diagnostic;
use crate::probe::{self, Settings};
use serde::Serialize;
use std::path::Path;

#[derive(Serialize)]
pub struct Report {
    captures: Vec<Observation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Diagnostic>,
}

#[derive(Serialize)]
struct Observation {
    version: u8,
    #[serde(flatten)]
    data: probe::Report,
}

impl Delay {
    pub fn run(
        self,
        path: &Path,
        class_id: Option<&str>,
        settings: Settings,
        controls: Overrides,
        artifacts: &mut Artifacts,
    ) -> Result<Report, Diagnostic> {
        super::Request {
            pulse: self,
            options: Default::default(),
        }
        .run(path, class_id, settings, controls, artifacts)
    }
}

impl super::Request {
    pub fn run(
        self,
        path: &Path,
        class_id: Option<&str>,
        settings: Settings,
        controls: Overrides,
        artifacts: &mut Artifacts,
    ) -> Result<Report, Diagnostic> {
        let requests = controls.requests()?;
        let mut report = Report {
            captures: Vec::new(),
            error: None,
        };
        for (index, plan) in self.plans(settings)?.into_iter().enumerate() {
            let (mut data, audio) = match probe::render(path, class_id, plan, &requests) {
                Ok(render) => render,
                Err(error) if index == 0 => return Err(error),
                Err(error) => {
                    report.error = Some(error);
                    break;
                }
            };
            data.verify_point(report.captures.first().map(|c| &c.data));
            artifacts.invalid_audio(index + 1, &data, audio.as_ref());
            if let Some(audio) = &audio {
                artifacts.single_plot(1, &data, audio);
            }
            report.error = data.rejection.as_ref().map(|e| Diagnostic {
                kind: e.kind,
                message: format!("{} input: {}", settings.layout.channels()[index], e.message),
                exit: e.exit,
            });
            report.captures.push(Observation { version: 1, data });
            if report.error.is_some() {
                break;
            }
        }
        // A missing reading is not a render rejection: keep the other
        // excitation and any independent feedback fit. Invalid audio exits 1.
        if report.error.is_none() {
            let missing = report
                .captures()
                .filter_map(|c| c.analysis.as_ref()?.delay.as_ref())
                .find_map(super::Capture::gate_error);
            report.error = missing;
        }
        Ok(report)
    }
}

impl Report {
    pub fn captures(&self) -> impl Iterator<Item = &probe::Report> {
        self.captures.iter().map(|c| &c.data)
    }

    pub fn resolved(&self) -> Vec<Resolved<'_>> {
        self.captures()
            .enumerate()
            .map(|(i, r)| Resolved::new(1, i + 1, r))
            .collect()
    }

    pub fn exit_code(&self) -> u8 {
        if let Some(error) = &self.error {
            return error.exit;
        }
        u8::from(self.captures().any(|r| {
            r.analysis
                .as_ref()
                .is_some_and(|a| a.first_non_finite.is_some())
        }))
    }
}
