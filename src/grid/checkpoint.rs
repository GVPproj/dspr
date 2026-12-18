//! One locked experiment, one atomic publication per finished point. A killed
//! writer can leave a staging file, never a partially published success. Hash
//! exact bytes, not re-encoded floats. This detects damage, not forgery: only
//! resume checkpoints from a trusted directory.

use super::{Diagnostic, Experiment, Outcome, Plan, Row, Spec, Spectrum};
use serde::{Deserialize, Serialize};
use serde_json::value::{RawValue, to_raw_value};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const MAX_POINT_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Serialize)]
struct Manifest<'a> {
    version: u8,
    experiment: &'a Experiment,
    points: &'a [Spec],
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope<'a> {
    sha256: String,
    #[serde(borrow)]
    data: &'a RawValue,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record<'a, O, S> {
    id: &'a str,
    outcome: O,
    spectrum: Option<S>,
}

// Verify the checksum over the entire capture but decode only the responses.
#[derive(Deserialize)]
struct Responses {
    outputs: Vec<Output>,
}

#[derive(Deserialize)]
struct Output {
    channel: String,
    response: Option<Vec<crate::spectrum::ResponseBin>>,
}

pub(super) struct Store {
    dir: PathBuf,
    _lock: File,
    resume: bool,
}

fn invalid(path: &Path, reason: impl std::fmt::Display) -> Diagnostic {
    Diagnostic::invalid(
        "invalid_checkpoint",
        format!("{}: {reason}", path.display()),
    )
}

fn failure(path: &Path, error: impl std::fmt::Display) -> Diagnostic {
    Diagnostic {
        kind: "checkpoint_io",
        message: format!("{}: {error}", path.display()),
        exit: 3,
    }
}

impl Store {
    pub(super) fn open(
        dir: PathBuf,
        resume: bool,
        experiment: &Experiment,
        points: &[Spec],
    ) -> Result<Self, Diagnostic> {
        let path = dir.join("manifest.json");
        let error = |e| failure(&path, e);
        let expected = serde_json::to_vec(&Manifest {
            version: 1,
            experiment,
            points,
        })
        .unwrap();
        let mut file = if resume {
            if !path.is_file() || path.is_symlink() {
                return Err(invalid(&path, "expected an existing manifest"));
            }
            File::open(&path).map_err(error)?
        } else {
            fs::create_dir_all(&dir).map_err(error)?;
            if fs::read_dir(&dir).map_err(error)?.next().is_some() {
                return Err(invalid(
                    &dir,
                    "use a new or empty directory, or explicitly --resume",
                ));
            }
            File::create_new(&path).map_err(error)?
        };
        file.try_lock().map_err(|e| failure(&path, e))?;
        if resume {
            let mut actual = Vec::new();
            (&file)
                .take(expected.len() as u64 + 1)
                .read_to_end(&mut actual)
                .map_err(error)?;
            if actual != expected {
                return Err(invalid(
                    &path,
                    "checkpoint version, build, defaults, plan or controls differ",
                ));
            }
        } else {
            file.write_all(&expected)
                .and_then(|()| file.sync_all())
                .map_err(error)?;
        }
        Ok(Self {
            dir,
            _lock: file,
            resume,
        })
    }

    pub(super) fn load(
        &self,
        spec: &Spec,
        plan: &Plan,
    ) -> Result<Option<(Outcome, Vec<Row>)>, Diagnostic> {
        if !self.resume {
            return Ok(None);
        }
        let path = self.dir.join(format!("point-{}.json", spec.index));
        let error = |e| failure(&path, e);
        match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(error(e)),
            Ok(meta) if !meta.is_file() || meta.len() > MAX_POINT_BYTES => {
                return Err(invalid(
                    &path,
                    "expected a regular point file of at most 64 MiB",
                ));
            }
            Ok(_) => {}
        }
        let bytes = fs::read(&path).map_err(error)?;
        let parse = |e: serde_json::Error| invalid(&path, e);
        let envelope: Envelope = serde_json::from_slice(&bytes).map_err(parse)?;
        let data = envelope.data.get();
        if format!("{:x}", Sha256::digest(data)) != envelope.sha256 {
            return Err(invalid(&path, "checksum mismatch"));
        }
        let Record {
            id,
            outcome,
            spectrum,
        }: Record<Outcome, Responses> = serde_json::from_str(data).map_err(parse)?;
        if id != spec.id {
            return Err(invalid(&path, "point identity mismatch"));
        }
        if outcome.exit_code != 0 {
            eprintln!(
                "grid {}: --resume retrying previous exit {}",
                spec.index, outcome.exit_code
            );
            return Ok(None);
        }
        let fft = plan.fft.as_ref().unwrap();
        let channels = plan.settings.layout.channels();
        let incomplete = || invalid(&path, "incomplete or incompatible point");
        let observation = outcome.observation.as_ref().ok_or_else(incomplete)?;
        let parameters = observation["parameters"]
            .as_array()
            .ok_or_else(incomplete)?;
        let readings = observation["channels"].as_array().ok_or_else(incomplete)?;
        let outputs = spectrum.ok_or_else(incomplete)?.outputs;
        if outcome.error.is_some()
            || outputs.len() != channels.len()
            || readings.len() != channels.len()
            || !observation["estimator"].is_object()
            || observation
                .get("first_non_finite")
                .is_none_or(|fault| !fault.is_null())
            || spec.requests.iter().any(|request| {
                !parameters.iter().any(|p| {
                    p["setting"]["request"] == request.request
                        && p["setting"]["mode"] == serde_json::json!(request.mode)
                        && p["effective_normalized"].is_number()
                        && p.get("first_mismatch").is_none()
                })
            })
        {
            return Err(incomplete());
        }
        let mut rows = Vec::with_capacity(channels.len() * fft.bins.len());
        for ((&channel, reading), output) in channels.iter().zip(readings).zip(outputs) {
            let bins = output.response.ok_or_else(incomplete)?;
            if output.channel != channel
                || reading["channel"] != channel
                || reading["non_finite_count"] != 0
                || bins.len() != fft.bins.len()
                || bins
                    .iter()
                    .zip(fft.bins.clone())
                    .any(|(b, k)| b.bin != k || b.frequency_hz != fft.frequency_hz(k))
            {
                return Err(incomplete());
            }
            rows.extend(super::rows(spec.index, channel, &bins));
        }
        Ok(Some((outcome, rows)))
    }

    pub(super) fn save(
        &self,
        spec: &Spec,
        outcome: &Outcome,
        spectrum: Option<&Spectrum>,
    ) -> Result<(), Diagnostic> {
        let path = self.dir.join(format!("point-{}.json", spec.index));
        let temp = self
            .dir
            .join(format!(".point-{}-{}.tmp", spec.index, std::process::id()));
        let data = to_raw_value(&Record {
            id: &spec.id,
            outcome,
            spectrum,
        })
        .map_err(|e| failure(&path, e))?;
        let envelope = Envelope {
            sha256: format!("{:x}", Sha256::digest(data.get())),
            data: &data,
        };
        let mut file = File::create_new(&temp).map_err(|e| failure(&temp, e))?;
        let publish = || -> io::Result<()> {
            serde_json::to_writer(&mut file, &envelope)?;
            if file.metadata()?.len() > MAX_POINT_BYTES {
                return Err(io::Error::other("checkpoint point exceeds 64 MiB"));
            }
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, &path)
        };
        publish().map_err(|e| {
            let _ = fs::remove_file(temp);
            failure(&path, e)
        })
    }
}
