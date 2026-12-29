//! One mapped control row varies; each position is a standalone comparison.
//! Keep the full side observations, including unresolved maps and partial scores.

use super::{Comparison, Input, Point, Results, Side};
use crate::artifacts::Artifacts;
use crate::compare::spectrum::retained_gains;
use crate::controls::{Mode, Origin, Overrides, Request};
use crate::host::Diagnostic;
use clap::{ArgMatches, Args, Command, FromArgMatches};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Args)]
#[group(skip)]
pub(super) struct Axis {
    /// Compare one control across fixed positions with --metric spectrum.
    /// Give one CONTROL=VALUE,... list for both builds or two parallel lists
    /// (reference then candidate). Prefix with normalized: for positions in [0,1].
    /// Map the other controls with --map before motion to edit them first,
    /// or after motion to edit them last.
    ///
    /// Up to 256 distinct positions, 28,800,000 input frames per build and
    /// 6,000,000 retained gains across both builds and every output. Use --json
    /// for full reports; --artifacts is unavailable for grids.
    #[arg(long, num_args = 1..=2, action = clap::ArgAction::Set, value_name = "CONTROL=VALUE,...")]
    axis: Vec<String>,
    /// Mark these one-based positions as held out; all others are calibration.
    #[arg(
        long,
        requires = "axis",
        value_delimiter = ',',
        value_name = "INDEX,..."
    )]
    held_out: Vec<usize>,
}

// Clap checks conflicts before propagating global flags from the parent.
// Check the final matches so --artifacts on either side of `motion` fails
// before the CLI reserves an output directory.
#[derive(Default)]
pub(super) struct Options(pub(super) Option<Axis>);

impl Args for Options {
    fn augment_args(cmd: Command) -> Command {
        Axis::augment_args(cmd)
    }

    fn augment_args_for_update(cmd: Command) -> Command {
        Axis::augment_args_for_update(cmd)
    }
}

impl FromArgMatches for Options {
    fn from_arg_matches(matches: &ArgMatches) -> Result<Self, clap::Error> {
        if !matches.contains_id("axis") {
            return Ok(Self::default());
        }
        if matches.contains_id("artifacts") {
            return Err(clap::Error::raw(
                clap::error::ErrorKind::ArgumentConflict,
                "--axis cannot be used with --artifacts; use --json for grid reports",
            ));
        }
        Ok(Self(Some(Axis::from_arg_matches(matches)?)))
    }

    fn update_from_arg_matches(&mut self, matches: &ArgMatches) -> Result<(), clap::Error> {
        *self = Self::from_arg_matches(matches)?;
        Ok(())
    }
}

#[derive(Serialize)]
pub(super) struct Report {
    comparison: &'static str,
    axis_row: usize,
    points: Vec<Position>,
}

#[derive(Serialize)]
struct Position {
    index: usize,
    id: String,
    role: Role,
    exit_code: u8,
    report: Pair,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    Calibration,
    HeldOut,
}

#[derive(Serialize)]
struct Pair {
    version: u8,
    #[serde(flatten)]
    point: Box<Point>,
}

impl Report {
    pub(super) fn points(&self) -> impl Iterator<Item = &Point> {
        self.points.iter().map(|p| p.report.point.as_ref())
    }

    pub(super) fn print(&self) {
        let total = self.points.len();
        for p in &self.points {
            let role = match p.role {
                Role::Calibration => "calibration",
                Role::HeldOut => "held out",
            };
            println!("Point {}/{total} · {role} · exit {}", p.index, p.exit_code);
            p.report.point.print();
        }
        let complete = self.points.iter().filter(|p| p.exit_code == 0).count();
        println!(
            "Grid · map row {} · {complete}/{total} complete",
            self.axis_row
        );
    }
}

fn invalid(message: impl Into<String>) -> Diagnostic {
    Diagnostic::invalid("invalid_grid", message)
}

fn edits(list: &str) -> Result<Vec<String>, Diagnostic> {
    let (control, values) = list
        .split_once('=')
        .ok_or_else(|| invalid("expected --axis CONTROL=VALUE,..."))?;
    let mut edits = Vec::new();
    let mut parsed = Vec::<Request>::new();
    for value in values.split(',') {
        if edits.len() == 256 {
            return Err(invalid("--axis exceeds 256 positions"));
        }
        let edit = format!("{}={}", control.trim(), value.trim());
        let (mode, text) = Mode::inline(&edit);
        if text.len() > 4096 {
            return Err(invalid("each control request must fit in 4096 bytes"));
        }
        let request = Request::parse(mode, text.into(), Origin::Axis)?;
        if parsed.iter().any(|earlier| request.same_value(earlier)) {
            return Err(invalid(format!("duplicate --axis value: {edit}")));
        }
        parsed.push(request);
        edits.push(edit);
    }
    Ok(edits)
}

// A failed helper cannot supply a binary or stimulus fingerprint. Keep the
// requested path and class in the base hash even when neither side loaded.
fn identity(side: &Side) -> Option<(&str, &str, &str)> {
    match side {
        Side::Observed {
            sample_sha256,
            report,
            ..
        } => Some((
            &report.plugin.binary_sha256,
            &report.plugin.class_id,
            sample_sha256,
        )),
        Side::Failed { .. } => None,
    }
}

pub(super) fn verify_identity(
    first: &crate::probe::Report,
    current: &crate::probe::Report,
) -> Result<(), Diagnostic> {
    if first.plugin != current.plugin {
        return Err(Diagnostic::invalid(
            "plugin_changed",
            "plugin differs from the first rendered grid position",
        ));
    }
    // Every editable control is explicitly mapped. Only its identity is
    // invariant; evaluate the requested value and readback at this position.
    verify_editable(&first.parameters, &current.parameters)
}

fn verify_editable(
    first: &[crate::probe::EffectiveParameter],
    current: &[crate::probe::EffectiveParameter],
) -> Result<(), Diagnostic> {
    fn identity(p: &crate::probe::EffectiveParameter) -> (u64, &str) {
        (p.id, &p.title)
    }
    let first = crate::probe::editable_controls(first)?;
    let current = crate::probe::editable_controls(current)?;
    if !first
        .into_values()
        .map(identity)
        .eq(current.into_values().map(identity))
    {
        return Err(Diagnostic::invalid(
            "readback_mismatch",
            "editable control IDs or titles differ from the first rendered grid position",
        ));
    }
    Ok(())
}

#[test]
fn mapped_controls_can_move_but_cannot_change_identity_between_positions() {
    let position = |id, title: &str, value| crate::probe::EffectiveParameter {
        id,
        editable: true,
        title: title.into(),
        effective_normalized: Some(value),
        display: None,
        first_mismatch: None,
        setting: None,
    };
    let first = [position(7, "Gain", 1.)];
    verify_editable(&first, &[position(7, "Gain", 0.5)]).unwrap();
    for changed in [position(7, "Mix", 0.5), position(8, "Gain", 0.5)] {
        assert_eq!(
            verify_editable(&first, &[changed]).unwrap_err().kind,
            "readback_mismatch"
        );
    }
}

pub(super) fn run(
    comparison: Comparison,
    grid: Axis,
    artifacts: &mut Artifacts,
) -> Result<super::Report, Diagnostic> {
    let Input::Motion {
        motion,
        options,
        spectral,
        mapping,
        ..
    } = comparison.input
    else {
        unreachable!("axis is a motion option")
    };
    let band = spectral.select(options.signed())?.ok_or_else(|| {
        Diagnostic::invalid("invalid_metric", "--axis requires --metric spectrum")
    })?;
    if !comparison.controls.0.is_empty() {
        return Err(Diagnostic::invalid(
            "invalid_map",
            "--axis uses mapped controls; replace --set or --set-normalized with --map",
        ));
    }
    let reference = edits(&grid.axis[0])?;
    let candidate = match grid.axis.get(1) {
        Some(list) => edits(list)?,
        None => reference.clone(),
    };
    if reference.len() != candidate.len() {
        return Err(invalid(
            "--axis lists must have the same number of positions",
        ));
    }
    let mut held_out = std::collections::BTreeSet::new();
    for index in grid.held_out {
        if !(1..=reference.len()).contains(&index) || !held_out.insert(index) {
            return Err(invalid(format!(
                "--held-out expects distinct positions from 1 through {}",
                reference.len()
            )));
        }
    }
    let mut plan = (crate::probe::Single::Motion { motion, options }).plan(comparison.settings)?;
    band.prepare(&plan)?;
    if reference.len() > 6_000_000 / retained_gains(&plan) {
        return Err(Diagnostic::invalid(
            "spectrum_budget",
            "grid exceeds 6,000,000 gains across both builds and all outputs; shorten --measure-ms or split --axis into smaller runs",
        ));
    }
    if reference.len() > 28_800_000 / plan.measurement.end {
        return Err(invalid(
            "grid exceeds 28,800,000 input frames per build; reduce --settle-ms, --measure-ms or the number of positions",
        ));
    }
    let mut base = Sha256::new_with_prefix(b"dspr motion spectrum grid v1\0");
    serde_json::to_writer(
        &mut base,
        &(
            comparison.builds.reference.as_os_str().as_encoded_bytes(),
            comparison.builds.candidate.as_os_str().as_encoded_bytes(),
            &comparison.builds.reference_class_id,
            &comparison.builds.candidate_class_id,
            &plan,
            band.output,
            band.band_from_hz,
            band.band_to_hz,
        ),
    )
    .expect("serializable comparison plan");
    plan.prepare_shared()?;
    let mut rendered = Vec::with_capacity(reference.len());
    let mut axis_row = 0;
    for (a, b) in reference.into_iter().zip(candidate) {
        let mut prefix = comparison.mapping.clone();
        axis_row = prefix.push_pair([a, b]);
        let (requests, rows) = prefix.prepare(mapping.clone(), Overrides::default())?;
        rendered.push(comparison.builds.point(
            super::Mode::Spectrum(band),
            plan.clone(),
            &super::ControlPlan {
                requests,
                rows,
                changes: Default::default(),
            },
            &rendered,
            artifacts,
        )?);
    }
    let mut points = Vec::with_capacity(rendered.len());
    for (i, point) in rendered.into_iter().enumerate() {
        let index = i + 1;
        let mut digest = base.clone();
        serde_json::to_writer(
            &mut digest,
            &(
                &point.control_map,
                identity(&point.reference),
                identity(&point.candidate),
            ),
        )
        .expect("serializable control and build identities");
        points.push(Position {
            index,
            id: format!("{:x}", digest.finalize()),
            role: if held_out.contains(&index) {
                Role::HeldOut
            } else {
                Role::Calibration
            },
            exit_code: point.error.as_ref().map_or(0, |error| error.exit),
            report: Pair {
                version: 1,
                point: Box::new(point),
            },
        });
    }
    Ok(super::Report(Results::Grid(Report {
        comparison: "motion_spectrum_grid",
        axis_row,
        points,
    })))
}
