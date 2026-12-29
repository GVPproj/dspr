//! Scores use absolute input frames, not the nominal pulse hop or path tracks.
use dspr::compare::spectrum::{Band, compare};
use dspr::motion::Motion;
use dspr::probe::{self, Layout, Plan, Probe, Settings};

fn plan(pulses: usize) -> Plan {
    Plan::new(
        Settings {
            sample_rate_hz: 8000,
            layout: Layout::Mono,
            block_frames: 128,
            settle_ms: 10.,
            measure_ms: 32. * pulses as f64,
        },
        Probe::Motion(Motion {
            window_frames: 256,
            level_dbfs_peak: -12.,
        }),
    )
    .unwrap()
}

fn identity(plan: &Plan) -> probe::Analysis {
    let input = plan.stimulus(0).unwrap();
    probe::analyze(plan, &input, std::slice::from_ref(&input), 0, 0).unwrap()
}

fn rows(a: &mut probe::Analysis) -> &mut Vec<dspr::motion::Row> {
    &mut a.motion.as_mut().unwrap().outputs[0].rows
}

#[test]
fn score_cells_not_window_averages_and_join_on_staggered_frames() {
    let plan = plan(3);
    let (mut a, mut b) = (identity(&plan), identity(&plan));
    for row in rows(&mut a) {
        row.gain_db.fill(Some(0.));
    }
    let candidate = rows(&mut b);
    candidate[0].gain_db[..3].copy_from_slice(&[Some(0.), Some(0.), Some(3.)]);
    candidate.remove(1);
    let frame = candidate[1].frame;
    candidate[1].gain_db[..3].copy_from_slice(&[None, Some(-4.), None]);
    candidate.reverse();
    let band = Band {
        band_to_hz: Some(62.5),
        ..Default::default()
    };
    let result = compare(&plan, band, &a, &b).unwrap();
    let out = &result.outputs[0];
    assert_eq!((out.matched, out.planned), (4, 9));
    assert_eq!((out.matched_windows, out.full_windows), (2, 1));
    assert_eq!(out.windows[1].rms_db, None);
    assert_eq!(out.windows[2].rms_db, Some(4.));
    assert_eq!(out.candidate.exclusions["missing_row"], 3);
    assert_eq!(out.candidate.exclusions["missing_gain"], 2);
    let e = out.errors.as_ref().unwrap();
    assert_eq!(
        (e.rms_db, e.median_abs_db, e.p95_abs_db, e.worst_abs_db),
        (2.5, 1.5, 4., 4.)
    );
    assert_eq!(
        (e.worst.frame, e.worst.bin, e.worst.delta_db),
        (frame, 1, -4.)
    );
}

#[test]
fn coverage_counts_floor_hits_but_not_missing_or_non_finite_gains() {
    let plan = plan(1);
    let (mut a, mut b) = (identity(&plan), identity(&plan));
    rows(&mut a)[0].gain_db[0] = Some(-120.);
    let band = Band {
        band_to_hz: Some(3093.75),
        ..Default::default()
    };
    for (supported, exit) in [(95, 0), (94, 2), (0, 2)] {
        let gains = &mut rows(&mut b)[0].gain_db;
        gains[supported..].fill(None);
        gains[99] = Some(f64::NAN);
        let result = compare(&plan, band, &a, &b).unwrap();
        let out = &result.outputs[0];
        assert_eq!((out.matched, out.planned), (supported, 100));
        assert_eq!(out.reference.floor_hits, 1);
        assert_eq!(out.candidate.floor_hits, 0);
        assert_eq!(out.candidate.exclusions["non_finite_gain"], 1);
        assert_eq!(out.errors.is_some(), supported > 0);
        assert_eq!(out.coverage_ok, exit == 0);
        assert_eq!(result.error().map_or(0, |e| e.exit), exit);
    }
}

#[test]
fn incompatible_observations_and_invalid_audio_cannot_score() {
    let plan = plan(2);
    let a = identity(&plan);
    let mut b = identity(&plan);
    b.motion.as_mut().unwrap().window_frames *= 2;
    assert!(compare(&plan, Band::default(), &a, &b).is_err());
    let mut b = identity(&plan);
    rows(&mut b)[1].frame = rows(&mut b)[0].frame;
    assert!(compare(&plan, Band::default(), &a, &b).is_err());
    let input = plan.stimulus(0).unwrap();
    let mut invalid = input.clone();
    invalid[0] = f32::NAN; // before the measurement
    let b = probe::analyze(&plan, &input, &[invalid], 0, 0).unwrap();
    assert_eq!(compare(&plan, Band::default(), &a, &b).unwrap_err().exit, 1);
}

#[test]
fn ten_second_example_uses_every_selected_cell_and_keeps_ambiguous_returns() {
    use dspr::trajectory::Channel;
    let plan = Plan::new(
        Settings {
            sample_rate_hz: 48000,
            layout: Layout::Stereo,
            block_frames: 512,
            settle_ms: 500.,
            measure_ms: 10000.,
        },
        Probe::Motion(Motion {
            window_frames: 2048,
            level_dbfs_peak: -12.,
        }),
    )
    .unwrap()
    .with_motion(dspr::motion::Options {
        input: Some(dspr::delay::Side::Left),
        ..Default::default()
    })
    .unwrap();
    let input = plan.input(0).unwrap();
    let mut wave = input.clone();
    // Equal prompt and moving return: no unambiguous dominant peak.
    for (i, &s) in input[0].iter().enumerate().filter(|(_, s)| **s != 0.) {
        wave[0][i + 8 + i % 5] = s;
    }
    let a = probe::analyze_channels(&plan, &input, &wave, 0, 0).unwrap();
    let band = Band {
        output: Some(Channel::Left),
        band_from_hz: Some(100.),
        band_to_hz: Some(16000.),
    };
    let same = compare(&plan, band, &a, &a).unwrap();
    assert_eq!(same.outputs.len(), 1);
    assert_eq!((same.first_bin, same.last_bin), (5, 682));
    assert_eq!(same.outputs[0].matched, 158652);
    let e = same.outputs[0].errors.as_ref().unwrap();
    assert_eq!(e.rms_db, 0.);
    assert_eq!((e.worst.frame, e.worst.bin), (24256, 5));
    let b = probe::analyze_channels(&plan, &input, &input, 0, 0).unwrap();
    let result = compare(&plan, band, &a, &b).unwrap();
    let independent = a.motion.as_ref().unwrap().outputs[0]
        .rows
        .iter()
        .flat_map(|r| &r.gain_db[5..=682])
        .map(|g| g.unwrap().powi(2))
        .sum::<f64>();
    assert!(
        (result.outputs[0].errors.as_ref().unwrap().rms_db - (independent / 158652.).sqrt()).abs()
            < 1e-6
    );
}

#[test]
fn half_gain_reverses_sign_and_preserves_absolute_error() {
    let plan = plan(4);
    let input = plan.stimulus(0).unwrap();
    let render = |scale| {
        probe::analyze(
            &plan,
            &input,
            &[input.iter().map(|x| x * scale).collect()],
            0,
            0,
        )
        .unwrap()
    };
    let (a, b) = (render(1_f32), render(0.5_f32));
    for (reference, candidate, sign) in [(&a, &b, -1.), (&b, &a, 1.)] {
        let result = compare(&plan, Band::default(), reference, candidate).unwrap();
        let out = &result.outputs[0];
        assert_eq!((out.matched, out.planned), (516, 516));
        let errors = out.errors.as_ref().unwrap();
        assert!((errors.rms_db - 6.0206).abs() < 0.001);
        assert!((errors.worst.delta_db - sign * 6.0206).abs() < 0.001);
    }
}
