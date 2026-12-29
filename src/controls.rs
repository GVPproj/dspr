//! Resolve fixed controls on the selected class. A plugin accepting a string
//! isn't evidence that it understood the requested setting.

use crate::host::{Diagnostic, Parameter};
use serde::Serialize;

/// Raw overrides in command-line order, before validation.
#[derive(Debug, Default)]
pub struct Overrides(pub Vec<(Mode, String)>);

#[derive(Debug, Clone, Copy, Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Display,
    Normalized,
}

impl Mode {
    pub(crate) fn inline(edit: &str) -> (Self, &str) {
        match edit.strip_prefix("normalized:") {
            Some(text) => (Self::Normalized, text),
            None => (Self::Display, edit),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    Override,
    Scheduled(usize),
    /// Ordered measure motion edit; verify unit metadata as for a live map.
    Capture(usize),
    Axis,
    /// One-based row of an explicit comparison, including side-only pins.
    MapRow(usize),
}

#[derive(Debug, Clone, Serialize)]
pub struct Request {
    pub mode: Mode,
    pub request: String,
    #[serde(skip)]
    selector: Selector,
    #[serde(skip)]
    pub(crate) origin: Origin,
    #[serde(skip)]
    value: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Selector {
    Id(u64),
    Title(String),
    Numeric { title: String, id: u64 },
}

#[derive(Debug, Clone)]
enum Value {
    Display(DisplayText),
    Normalized(f64),
}

#[derive(Debug, Clone)]
struct DisplayText {
    text: String,
    quantity: Option<(f64, String)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Setting {
    #[serde(flatten)]
    pub original: Request,
    pub resolved_normalized: f64,
    pub quantized: bool,
    /// A bare numeric readback may need the host unit for cross-plugin comparisons.
    #[serde(skip)]
    pub(crate) units: Option<String>,
    /// Host grid used at resolution, saved only for standalone motion captures.
    #[serde(skip)]
    pub(crate) discrete: bool,
    #[serde(skip)]
    pub(crate) intervals: u32,
}

impl Overrides {
    pub fn requests(self) -> Result<Vec<Request>, Diagnostic> {
        self.0
            .into_iter()
            .map(|(mode, request)| Request::parse(mode, request, Origin::Override))
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resolution {
    Verified,
    Probe,
}

fn grid_position(value: f64, discrete: bool, intervals: u32) -> f64 {
    if !discrete {
        value
    } else if intervals == 0 {
        0.0
    } else {
        let n = f64::from(intervals);
        (value * n).round() / n
    }
}

impl Request {
    pub(crate) fn parse(mode: Mode, request: String, origin: Origin) -> Result<Self, Diagnostic> {
        let error =
            |reason: &str| Diagnostic::invalid("invalid_parameter", format!("{request}: {reason}"));
        let (key, text) = request
            .split_once('=')
            .map(|(key, text)| (key.trim(), text.trim()))
            .filter(|(key, text)| !key.is_empty() && !text.is_empty())
            .ok_or_else(|| error("expected CONTROL=VALUE"))?;
        let selector = if let Some(id) = key.strip_prefix("id:") {
            Selector::Id(
                id.trim()
                    .parse()
                    .map_err(|_| error("expected id:ID with a numeric host ID"))?,
            )
        } else if let Some(title) = key.strip_prefix("title:") {
            let title = title.trim();
            if title.is_empty() {
                return Err(error("expected title:NAME with a nonempty title"));
            }
            Selector::Title(title.to_owned())
        } else if let Ok(id) = key.parse() {
            Selector::Numeric {
                title: key.to_owned(),
                id,
            }
        } else {
            Selector::Title(key.to_owned())
        };
        let value = match mode {
            Mode::Display => Value::Display(DisplayText::new(text)),
            Mode::Normalized => Value::Normalized(
                text.parse::<f64>()
                    .ok()
                    .filter(|v| (0.0..=1.0).contains(v))
                    .ok_or_else(|| error("expected a finite normalized value in [0,1]"))?,
            ),
        };
        Ok(Self {
            mode,
            request,
            selector,
            origin,
            value,
        })
    }

    pub(crate) fn same_selector(&self, other: &Self) -> bool {
        self.selector == other.selector
    }

    pub(crate) fn same_value(&self, other: &Self) -> bool {
        match (&self.value, &other.value) {
            (Value::Normalized(a), Value::Normalized(b)) => a == b,
            (Value::Display(a), Value::Display(b)) => a.equivalent(&b.text, None),
            _ => false,
        }
    }

    pub(crate) fn description(&self) -> String {
        match self.origin {
            Origin::Scheduled(frame) => format!("frame {frame} ({})", self.request),
            Origin::MapRow(row) => format!("map row {row} ({})", self.request),
            _ => self.request.clone(),
        }
    }

    fn error(&self, reason: &str) -> Diagnostic {
        Diagnostic::invalid(
            "invalid_parameter",
            format!("{}: {reason}", self.description()),
        )
    }

    pub fn select<'a>(
        &self,
        controls: impl Iterator<Item = (u64, &'a str)>,
    ) -> Result<u64, Diagnostic> {
        let mut matches = controls.filter(|&(id, title)| match &self.selector {
            Selector::Id(n) => id == *n,
            Selector::Title(name) => title == name,
            Selector::Numeric { title: name, id: n } => title == name || id == *n,
        });
        let (id, _) = matches
            .next()
            .ok_or_else(|| self.error("unknown control; check dspr inspect"))?;
        if matches.next().is_some() {
            return Err(self.error("ambiguous control; use id:ID or title:NAME from dspr inspect"));
        }
        Ok(id)
    }

    /// The fallback converts and formats on the same instance without editing it.
    pub fn resolve(
        &self,
        p: &Parameter,
        convert: impl FnOnce(&str) -> Result<(f64, Option<String>), Diagnostic>,
    ) -> Result<Setting, Diagnostic> {
        self.resolve_position(p, convert, Resolution::Verified)
    }

    /// Only a deliberate control probe can audition a finite position whose
    /// formatter disagrees with the request. Verification still records it.
    pub(crate) fn resolve_position(
        &self,
        p: &Parameter,
        convert: impl FnOnce(&str) -> Result<(f64, Option<String>), Diagnostic>,
        policy: Resolution,
    ) -> Result<Setting, Diagnostic> {
        if !p.editable {
            return Err(self.error(&format!("#{} {} is read-only", p.id, p.title)));
        }
        let grid = |value| grid_position(value, p.discrete, p.intervals);
        let (resolved_normalized, quantized) = match &self.value {
            Value::Normalized(value) => {
                let position = grid(*value);
                (position, *value != position)
            }
            Value::Display(request) => {
                let matches = |label: &str| request.equivalent(label, p.units.as_deref());
                let mut choices = p
                    .choices
                    .iter()
                    .filter(|c| c.label.as_deref().is_some_and(matches));
                let choice = choices.next();
                let rejected = |reason: &str| {
                    let prefix = match self.origin {
                        Origin::MapRow(_) | Origin::Scheduled(_) => "normalized:",
                        Origin::Axis => "--axis normalized:",
                        Origin::Override | Origin::Capture(_) => "--set-normalized ",
                    };
                    self.error(&format!(
                        "#{} {}: {reason}; use {prefix}id:{}=VALUE",
                        p.id, p.title, p.id
                    ))
                };
                if choices.next().is_some() {
                    return Err(rejected("ambiguous choice"));
                }
                if let Some(choice) = choice.filter(|_| p.choices_complete) {
                    (choice.normalized, false)
                } else {
                    let (value, label) = convert(&request.text).map_err(|error| {
                        if error.exit == 2 {
                            rejected(&error.message)
                        } else {
                            error
                        }
                    })?;
                    if !(0.0..=1.0).contains(&value)
                        || grid(value) != value
                        || (policy != Resolution::Probe && !label.as_deref().is_some_and(matches))
                    {
                        return Err(rejected(&format!(
                            "cannot verify conversion to {value} ({})",
                            label.as_deref().unwrap_or("unknown")
                        )));
                    }
                    (value, false)
                }
            }
        };
        Ok(Setting {
            original: self.clone(),
            units: p.units.clone(),
            discrete: p.discrete,
            intervals: p.intervals,
            resolved_normalized,
            quantized,
        })
    }
}

impl Setting {
    fn matches(
        &self,
        value: f64,
        display: Option<&str>,
        units: Option<&str>,
        discrete: bool,
        intervals: u32,
    ) -> bool {
        let delta = (value - self.resolved_normalized).abs();
        (0.0..=1.0).contains(&value)
            && delta <= 1e-6
            && (!discrete || delta * f64::from(intervals) < 0.5)
            && match &self.original.value {
                // Normalized requests prescribe no label.
                Value::Normalized(_) => true,
                Value::Display(request) => {
                    display.is_some_and(|label| request.equivalent(label, units))
                }
            }
    }

    /// Replay normalized resolution before trusting a saved edit. Display
    /// conversion requires the plugin, so verify its label and position instead.
    pub(crate) fn matches_readback(&self, value: f64, display: Option<&str>) -> bool {
        self.matches(
            value,
            display,
            self.units.as_deref(),
            self.discrete,
            self.intervals,
        ) && (0.0..=1.0).contains(&self.resolved_normalized)
            && match &self.original.value {
                Value::Normalized(v) => {
                    let expected = grid_position(*v, self.discrete, self.intervals);
                    self.resolved_normalized == expected && self.quantized == (*v != expected)
                }
                Value::Display(_) => !self.quantized,
            }
    }

    /// Check the resolved position and any requested label at a readback boundary.
    pub fn verify(
        &self,
        p: &Parameter,
        value: Option<f64>,
        display: Option<&str>,
    ) -> Result<(), Diagnostic> {
        let expected = self.resolved_normalized;
        if value
            .is_some_and(|v| self.matches(v, display, p.units.as_deref(), p.discrete, p.intervals))
        {
            return Ok(());
        }
        Err(Diagnostic::invalid(
            "readback_mismatch",
            format!(
                "{}: #{} {} resolved {expected}, effective {} ({})",
                self.original.description(),
                p.id,
                p.title,
                value.map_or_else(|| "unknown".into(), |v| v.to_string()),
                display.unwrap_or("unknown")
            ),
        ))
    }
}

fn quantity(text: &str) -> Option<(f64, &str)> {
    let mut boundary = text
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, '-' | '+' | '.'))
        .unwrap_or(text.len());
    // Consume an exponent only when it has digits. "1e3" is a bare
    // number, not a reading with the inline unit "e3".
    if let Some(rest) = text[boundary..].strip_prefix(['e', 'E']) {
        let digits = rest.strip_prefix(['+', '-']).unwrap_or(rest);
        let suffix = digits.trim_start_matches(|c: char| c.is_ascii_digit());
        if digits.len() != suffix.len() {
            boundary = text.len() - suffix.len();
        }
    }
    let value = text[..boundary].parse::<f64>().ok()?;
    value.is_finite().then(|| (value, text[boundary..].trim()))
}

/// Compare effective labels, allowing the same numeric formatting and Hz/kHz
/// differences as display requests. Missing labels must agree on both sides.
pub(crate) fn same_display(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => DisplayText::new(a.trim()).equivalent(b, None),
        _ => a == b,
    }
}

/// An effective label and its plugin's separately declared unit.
#[derive(Clone, Copy, Default)]
pub(crate) struct Readback<'a> {
    pub display: Option<&'a str>,
    pub units: Option<&'a str>,
}

impl Readback<'_> {
    /// A pair needs positive evidence: absent labels cannot establish equivalence.
    pub fn equivalent(self, other: Self) -> bool {
        let Some((a, b)) = self.display.zip(other.display) else {
            return false;
        };
        let mut expected = DisplayText::new(a.trim());
        if let Some((_, unit)) = &mut expected.quantity
            && unit.is_empty()
        {
            *unit = self.units.unwrap_or("").trim().to_owned();
        }
        !expected.text.is_empty() && expected.equivalent(b, other.units)
    }
}

impl DisplayText {
    fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            quantity: quantity(text).map(|(value, unit)| (value, unit.to_owned())),
        }
    }

    // A separately declared unit qualifies the plugin's bare number, never the user's request.
    fn equivalent(&self, label: &str, units: Option<&str>) -> bool {
        let label = label.trim();
        let (Some((a, ua)), Some((b, ub))) = (&self.quantity, quantity(label)) else {
            return self.text == label;
        };
        let ub = if ub.is_empty() {
            units.unwrap_or("").trim()
        } else {
            ub
        };
        // Only a unit conversion introduces extra roundoff (e.g. 1.001 kHz vs 1001 Hz).
        let same_frequency =
            |hz: f64, khz: f64| (hz - khz * 1000.0).abs() <= 2.0 * f64::EPSILON * hz.abs();
        match (ua.as_str(), ub) {
            ("Hz", "kHz") => same_frequency(*a, b),
            ("kHz", "Hz") => same_frequency(b, *a),
            _ => ua == ub && *a == b,
        }
    }
}
