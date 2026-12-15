//! Host-independent records for metadata discovery and live inspection.

use serde::Serialize;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    Vst3,
    AudioUnit,
}

/// A path found without loading code. It need not contain a usable effect.
#[derive(Debug, Serialize)]
pub struct Candidate {
    pub bundle: PathBuf,
    pub format: Format,
    pub status: &'static str,
    pub name: Option<String>,
    pub vendor: Option<String>,
    pub version: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Inspection {
    pub bundle: PathBuf,
    pub format: Format,
    pub effects: Vec<Effect>,
}

/// Layouts describe the current main buses, not every negotiable configuration.
#[derive(Debug, Serialize)]
pub struct Effect {
    pub class_id: String,
    pub name: String,
    pub vendor: Option<String>,
    pub plugin_version: Option<String>,
    pub main_input_layout: Option<&'static str>,
    pub main_output_layout: Option<&'static str>,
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

/// Evidence from the current value, not a guarantee about arbitrary input text.
#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Support {
    Supported,
    Unsupported,
    Unknown,
}
