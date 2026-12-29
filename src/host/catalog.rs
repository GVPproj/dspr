//! Host-independent records for metadata discovery and live inspection.

use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    Vst3,
    AudioUnit,
}

impl Format {
    pub(crate) fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?;
        if ext.eq_ignore_ascii_case("vst3") {
            Some(Self::Vst3)
        } else if ext.eq_ignore_ascii_case("component") {
            Some(Self::AudioUnit)
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateStatus {
    Discovered,
    MissingMetadata,
}

/// A path found without loading code. It need not contain a usable effect.
#[derive(Debug, Serialize)]
pub struct Candidate {
    pub bundle: PathBuf,
    pub format: Format,
    pub status: CandidateStatus,
    pub name: Option<String>,
    pub vendor: Option<String>,
    pub version: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Inspection {
    pub bundle: PathBuf,
    pub format: Format,
    pub effects: Vec<Effect>,
    pub unsupported_classes: Vec<UnsupportedClass>,
}

#[derive(Debug, Serialize)]
pub struct UnsupportedClass {
    pub class_id: String,
    pub reason: String,
}

/// Offline preparation of matching input/output layouts in separate instances.
#[derive(Debug, Serialize)]
pub struct LayoutProbes {
    pub sample_rate_hz: u32,
    pub block_frames: usize,
    pub mono: Support,
    pub stereo: Support,
}

/// Current main buses are captured before any layout probes.
#[derive(Debug, Serialize)]
pub struct Effect {
    pub class_id: String,
    pub name: String,
    pub vendor: Option<String>,
    pub plugin_version: Option<String>,
    pub main_input_layout: Option<&'static str>,
    pub main_output_layout: Option<&'static str>,
    pub layout_probes: LayoutProbes,
    /// VST3 controls before preparation; AU controls after successful stereo
    /// preparation, or mono if stereo is unsupported. No edits or rendering.
    pub parameters: Vec<Parameter>,
}

/// IDs are scoped to this format and class. `intervals` alone does not imply discreteness.
#[derive(Debug, Serialize)]
pub struct Parameter {
    pub id: u64,
    pub title: String,
    pub units: Option<String>,
    pub normalized: Option<f64>,
    pub display: Option<String>,
    pub default_normalized: Option<f64>,
    pub discrete: bool,
    pub intervals: u32,
    pub editable: bool,
    pub automatable: bool,
    pub bypass: bool,
    pub hidden: bool,
    pub list: bool,
    pub program_change: bool,
    pub format_value: Support,
    pub parse_display: Support,
    pub choices: Vec<Choice>,
    pub choices_complete: bool,
}

#[derive(Debug, Serialize)]
pub struct Choice {
    pub normalized: f64,
    pub label: Option<String>,
}

/// Evidence for the particular configuration or value probed.
#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Support {
    Supported,
    Unsupported,
    Unknown,
}
