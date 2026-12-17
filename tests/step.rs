use dspr::probe::{Layout, Plan, Probe, Settings, analyze};
use dspr::step::{Capture, Status, Step};

const SETTINGS: Settings = Settings {
    sample_rate_hz: 48_000,
    layout: Layout::Stereo,
    block_frames: 512,
    settle_ms: 1.0,
    measure_ms: 20.0,
};
const STEP: Step = Step {
    from: -0.25,
    to: 0.25,
    offset_frames: 463,
    band: 0.0001,
    hold_frames: 48,
};

#[test]
fn signed_unity_and_biased_half_gain_straddle_block_boundaries_in_input_time() {
    for block_frames in [127, 512] {
        for transition in [block_frames - 1, block_frames + 1] {
            for sign in [1., -1.] {
                let step = Step {
                    from: -0.25 * sign,
                    to: 0.25 * sign,
                    offset_frames: transition as usize - 48,
                    ..STEP
                };
                let plan = Plan::new(
                    Settings {
                        block_frames,
                        ..SETTINGS
                    },
                    Probe::Step(step),
                )
                .unwrap();
                let input = plan.stimulus(37).unwrap();
                assert_eq!(input.len(), 1008);
                let transition = transition as usize;
                assert!(
                    input[..transition]
                        .iter()
                        .all(|&x| f64::from(x) == step.from)
                );
                assert!(input[transition..].iter().all(|&x| f64::from(x) == step.to));

                // Both declare 37 frames. The right output has seven more frames
                // of actual delay and an additive bias larger than its response.
                let mut left = vec![0.; input.len() + 37];
                let mut right = left.clone();
                left[37..].copy_from_slice(&input);
                for (y, &x) in right[44..].iter_mut().zip(&input) {
                    *y = 0.5 * x + 0.375;
                }
                let capture = analyze(&plan, &input, &[left, right], 37, 0)
                    .unwrap()
                    .step
                    .unwrap();
                assert_eq!(capture.removed_frames, 37);
                assert_eq!(capture.transition_frame, transition);
                assert_eq!(capture.pre_roll_frames, 48);
                assert_eq!(capture.capture_frames, 960);
                assert_eq!(capture.from_frames, transition - 48);
                assert_eq!(capture.to_frames, 1008 - transition);
                assert_eq!(capture.baseline_frames, 48);
                assert_eq!(capture.input_change, sign * 0.5);
                for (name, gain, bias, delay) in [("left", 1., 0., 0), ("right", 0.5, 0.375, 7)] {
                    let row = capture.output(name).unwrap();
                    assert_eq!(row.status, Status::Settled);
                    assert_eq!(row.baseline, Some(bias - sign * 0.25 * gain));
                    assert_eq!(row.steady, Some(bias + sign * 0.25 * gain));
                    assert_eq!(row.change, Some(sign * 0.5 * gain));
                    assert_eq!(row.residual_ratio, Some(gain));
                    let db = if gain == 1. { 0. } else { 6.020599913279624 };
                    assert!((row.rejection_db.unwrap() - db).abs() < 1e-12);
                    assert_eq!(row.overshoot, Some(0.));
                    assert_eq!(row.settling_frames, Some(delay));
                    assert_eq!(row.settling_ms, Some(delay as f64 / 48.));
                }
            }
        }
    }
}

#[test]
fn dc_blocker_keeps_state_across_blocks_and_returns_to_zero_in_both_directions() {
    // H(z) = (1 - z^-1)/(1 - 0.75 z^-1). After the initial transient,
    // |y[n]| = 0.5 * 0.75^n, first <= 0.0001 at n = 30. The last 48
    // samples round to zero in float32. Zero change has no direction.
    for block_frames in [127, 512] {
        for (from, to) in [(-0.25, 0.25), (0.25, -0.25)] {
            let step = Step { from, to, ..STEP };
            let settings = Settings {
                block_frames,
                layout: Layout::Mono,
                ..SETTINGS
            };
            let plan = Plan::new(settings, Probe::Step(step)).unwrap();
            let input = plan.stimulus(0).unwrap();
            let (mut last, mut state) = (0., 0.);
            let mut output = Vec::new();
            for block in input.chunks(block_frames as usize) {
                for &x in block {
                    state = f64::from(x - last) + 0.75 * state;
                    last = x;
                    output.push(state as f32);
                }
            }
            assert_eq!(f64::from(output[511]), to - from);
            let capture = analyze(&plan, &input, &[output], 0, 0)
                .unwrap()
                .step
                .unwrap();
            let row = capture.output("mono").unwrap();
            assert_eq!(row.status, Status::Settled);
            assert_eq!(row.baseline, Some(0.));
            assert_eq!(row.steady, Some(0.));
            assert_eq!(row.change, Some(0.));
            assert_eq!(row.residual_ratio, Some(0.));
            assert_eq!(row.rejection_db, None);
            assert_eq!(row.overshoot, None);
            assert_eq!(row.settling_frames, Some(30));
            assert_eq!(row.settling_ms, Some(0.625));
        }
    }
}

fn observe(step: Step, samples: &[f32]) -> Capture {
    let settings = Settings {
        layout: Layout::Mono,
        settle_ms: 0.,
        measure_ms: samples.len() as f64 / 48.,
        ..SETTINGS
    };
    let plan = Plan::new(settings, Probe::Step(step)).unwrap();
    let input = plan.stimulus(0).unwrap();
    analyze(&plan, &input, &[samples.to_vec()], 0, 0)
        .unwrap()
        .step
        .unwrap()
}

const SHORT: Step = Step {
    offset_frames: 4,
    hold_frames: 3,
    band: 0.0625,
    ..STEP
};

#[test]
fn rejection_uses_the_rendered_levels_not_the_higher_precision_request() {
    let step = Step {
        from: 0.1,
        to: 0.3,
        ..SHORT
    };
    let capture = observe(step, &[0.1, 0.1, 0.1, 0.1, 0.3, 0.3, 0.3]);
    assert_eq!(
        capture.input_change,
        f64::from(0.3_f32) - f64::from(0.1_f32)
    );
    assert_eq!(capture.output("mono").unwrap().rejection_db, Some(0.));
}

#[test]
fn startup_delay_invalidates_the_baseline_but_not_a_stable_final_hold() {
    let step = Step {
        from: 0.25,
        to: -0.25,
        offset_frames: 48,
        ..STEP
    };
    // An undeclared 37-frame delay leaves only 11 nonzero pre-step frames.
    // The final hold is respectively stable, mixed, or too short.
    for (frames, steady) in [(48, Some(-0.25)), (47, None), (0, None)] {
        let mut samples = vec![0.; 37];
        samples.extend([step.from as f32; 48]);
        samples.extend(std::iter::repeat_n(step.to as f32, frames));
        let capture = observe(step, &samples);
        let row = capture.output("mono").unwrap();
        assert_eq!(row.status, Status::UnstableBaseline);
        assert_eq!(row.baseline, None);
        assert_eq!(row.steady, steady);
        assert!(row.change.is_none() && row.residual_ratio.is_none() && row.rejection_db.is_none());
        assert!(
            row.overshoot.is_none() && row.settling_frames.is_none() && row.settling_ms.is_none()
        );
    }
}

#[test]
fn overshoot_follows_output_polarity_and_the_last_recrossing_wins() {
    // Ignore the first pre-step sample. The last three span both band edges.
    // The opposite excursion is larger than the directional overshoot. Neither
    // the brief visit nor the complete early hold survives a later crossing.
    for sign in [1., -1.] {
        let samples = [
            1., 0.0625, 0.125, 0.1875, -0.5, 0.5, 0.75, 0.5, 0.5, 0.5, 0.375, 0.4375, 0.5625, 0.5,
        ]
        .map(|y| sign * y);
        let capture = observe(SHORT, &samples);
        let row = capture.output("mono").unwrap();
        let sign = f64::from(sign);
        assert_eq!(row.baseline, Some(sign * 0.125));
        assert_eq!(row.steady, Some(sign * 0.5));
        assert_eq!(row.change, Some(sign * 0.375));
        assert_eq!(row.overshoot, Some(0.25));
        assert_eq!(row.settling_frames, Some(7)); // Both band edges count.
    }
}

#[test]
fn nonzero_bias_is_not_a_residual_response_to_the_step() {
    let step = Step {
        offset_frames: 1,
        ..SHORT
    };
    let capture = observe(step, &[0.125, 0.75, 0.125, 0.125, 0.125]);
    assert_eq!(capture.baseline_frames, 1);
    let row = capture.output("mono").unwrap();
    assert_eq!(row.steady, Some(0.125));
    assert_eq!(row.change, Some(0.));
    assert_eq!(row.residual_ratio, Some(0.));
    assert_eq!(row.settling_frames, Some(1));
    assert!(row.rejection_db.is_none() && row.overshoot.is_none());
}

#[test]
fn constant_input_measures_steady_bias_and_drift_without_a_step_reference() {
    let step = Step {
        from: -0.5,
        to: -0.5,
        ..SHORT
    };
    let plan = Plan::new(SETTINGS, Probe::Step(step)).unwrap();
    assert_eq!(plan.stimulus(0).unwrap(), vec![-0.5; 1008]);
    let capture = observe(step, &[0.25, 0.25, 0.25, 0.25, 0.375, 0.375, 0.375]);
    let row = capture.output("mono").unwrap();
    assert_eq!(row.status, Status::Constant);
    assert_eq!(row.steady, Some(0.375));
    assert_eq!(row.change, Some(0.125));
    assert!(row.residual_ratio.is_none() && row.rejection_db.is_none());
    assert!(row.overshoot.is_none() && row.settling_frames.is_none() && row.settling_ms.is_none());
}

#[test]
fn short_or_unstable_final_plateau_is_not_a_steady_measurement() {
    for after in [&[0.5, 0.5][..], &[0.5, 0.5, 0.5, 0.75, 0.5, 0.5]] {
        let samples = [&[0.125; 4][..], after].concat();
        let capture = observe(SHORT, &samples);
        let row = capture.output("mono").unwrap();
        assert_eq!(row.status, Status::InsufficientFinalPlateau);
        assert_eq!(row.baseline, Some(0.125));
        assert!(row.steady.is_none() && row.change.is_none());
        assert!(row.residual_ratio.is_none() && row.rejection_db.is_none());
        assert!(
            row.overshoot.is_none() && row.settling_frames.is_none() && row.settling_ms.is_none()
        );
    }
}

#[test]
fn invalid_raw_prefix_disqualifies_only_its_channel_and_tail_cannot_extend_the_hold() {
    let step = Step {
        offset_frames: 959,
        ..STEP
    };
    let plan = Plan::new(SETTINGS, Probe::Step(step)).unwrap();
    let input = plan.stimulus(37).unwrap();
    let mut left = vec![0.25; input.len() + 37 + 48];
    let right = left.clone();
    left[0] = f32::NAN;
    let capture = analyze(&plan, &input, &[left, right], 37, 48)
        .unwrap()
        .step
        .unwrap();
    let invalid = capture.output("left").unwrap();
    assert_eq!(invalid.status, Status::InvalidAudio);
    assert!(invalid.baseline.is_none() && invalid.steady.is_none());
    assert_eq!(
        capture.output("right").unwrap().status,
        Status::InsufficientFinalPlateau
    );
}

#[test]
fn bad_levels_placement_band_and_hold_are_rejected_before_rendering() {
    for step in [
        Step {
            from: f64::NAN,
            ..STEP
        },
        Step { to: -1.01, ..STEP },
        Step {
            offset_frames: 0,
            ..STEP
        },
        Step {
            offset_frames: 960,
            ..STEP
        },
        Step {
            offset_frames: usize::MAX,
            ..STEP
        },
        Step {
            band: f64::INFINITY,
            ..STEP
        },
        Step { band: 0., ..STEP },
        Step {
            hold_frames: 0,
            ..STEP
        },
    ] {
        assert!(Plan::new(SETTINGS, Probe::Step(step)).is_err());
    }
}
