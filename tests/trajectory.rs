//! Known delays use input-time coordinates, never analyzer estimates.
use dspr::probe::{Layout, Plan, Settings, analyze_channels};
use dspr::trajectory::{Capture, Options, Request};

fn plan(rate: u32, block: u32, options: Options) -> Plan {
    Request {
        options,
        ..Default::default()
    }
    .plan(
        Settings {
            sample_rate_hz: rate,
            block_frames: block,
            layout: Layout::Stereo,
            settle_ms: 50.,
            measure_ms: 400.,
        }
        .into(),
    )
    .unwrap()
}

fn observe(plan: Plan, sample: impl Fn(&[f32], usize) -> f32) -> Capture {
    let input = plan.input(37).unwrap();
    let mut output = vec![vec![0.; input[0].len() + 37]; 2];
    for (i, y) in output[0][37..].iter_mut().enumerate() {
        *y = sample(&input[0], i);
    }
    analyze_channels(&plan, &input, &output, 37, 0)
        .unwrap()
        .trajectory
        .unwrap()
}

fn signed_plan() -> Plan {
    plan(
        48000,
        127,
        Options {
            min_lag_frames: -64,
            max_lag_frames: 96,
            ..Default::default()
        },
    )
}

struct Delay {
    declared: usize,
    physical: usize,
}

const LEAD: Delay = Delay {
    declared: 92,
    physical: 75,
};
const TRAIL: Delay = Delay {
    declared: 37,
    physical: 89,
};

impl Delay {
    // Raw host time; no negative indexing or synthetic future samples.
    fn render(&self, source: &[f32]) -> Vec<Vec<f32>> {
        let mut output = vec![vec![0.; source.len() + self.declared]; 2];
        for (y, &x) in output[0][self.physical..].iter_mut().zip(source) {
            *y = x;
        }
        output
    }

    fn analyze(&self, p: &Plan) -> dspr::probe::Analysis {
        let input = p.input(self.declared as u32).unwrap();
        let output = self.render(&input[0]);
        analyze_channels(p, &input, &output, self.declared, 0).unwrap()
    }
}

#[test]
fn causal_lead_uses_real_input_after_the_window_not_the_latency_flush() {
    let p = signed_plan();
    let c = LEAD.analyze(&p).trajectory.unwrap();
    assert_eq!((c.removed_frames, c.supported, c.total), (92, 71, 72));
    for (i, r) in c.rows.iter().enumerate() {
        assert_eq!(r.frame, 2912 + 256 * i);
        if i == 71 {
            assert_eq!(r.status, dspr::trajectory::Status::Truncated);
            assert!(r.candidates.is_empty() && r.lag_frames.is_none());
        } else {
            assert!((r.lag_frames.unwrap() + 17.).abs() < 0.25, "{r:?}");
            assert!(r.prompt.is_none());
        }
    }
}

#[test]
fn a_sweep_through_prompt_preserves_the_gap_not_a_splice_or_a_continuous_fit() {
    let p = signed_plan();
    let input = p.input(92).unwrap();
    let x = &input[0];
    let lag = |i: usize| (i as f64 - 10080.) / 200.;
    for dry in [0., 0.6] {
        let mut output = vec![vec![0.; x.len() + 92]; 2];
        for (i, sample) in output[0][92..].iter_mut().enumerate() {
            let t = i as f64 - lag(i);
            let j = t.floor() as usize;
            *sample = dry * x[i] + x[j] + t.fract() as f32 * (x[j + 1] - x[j]);
        }
        let c = analyze_channels(&p, &input, &output, 92, 0)
            .unwrap()
            .trajectory
            .unwrap();
        assert!(c.supported >= 65, "{dry}: {}", c.supported);
        let center = &c.rows[28];
        assert_eq!(center.frame, 10080);
        assert!(
            center.prompt.is_some() && center.lag_frames.is_none(),
            "{center:?}"
        );
        assert!(c.resets.is_empty());
        assert_eq!(c.ramps.len(), 2, "{:?}", c.ramps);
        assert!(c.ramps[0].last_frame < center.frame && c.ramps[1].first_frame > center.frame);
        for r in &c.rows[..71] {
            if lag(r.frame).abs() >= 4. {
                assert!((r.lag_frames.unwrap() - lag(r.frame)).abs() <= 1., "{r:?}");
            }
        }
    }
}

#[test]
fn competing_returns_on_opposite_sides_of_prompt_are_not_a_supported_trace() {
    let c = observe(signed_plan(), |x, i| {
        x.get(i + 17).copied().unwrap_or_default() + x[i.saturating_sub(52)]
    });
    assert_eq!(c.supported, 0);
    assert!(c.ramps.is_empty() && c.resets.is_empty());
    for r in &c.rows[..71] {
        assert!(r.coexisting && r.lag_frames.is_none(), "{r:?}");
        for expected in [-17., 52.] {
            assert!(
                r.candidates
                    .iter()
                    .any(|p| (p.lag_frames - expected).abs() <= 1.)
            );
        }
    }
}

#[test]
fn unequal_returns_one_frame_either_side_of_zero_do_not_resolve_a_winner() {
    let c = observe(signed_plan(), |x, i| {
        x.get(i + 1).copied().unwrap_or_default() + 0.65 * x[i.saturating_sub(1)]
    });
    for r in &c.rows[..71] {
        assert!(r.lag_frames.is_none() && r.candidates.len() >= 2, "{r:?}");
        assert!(r.candidates[..2].iter().all(|p| p.lag_frames.abs() == 1.));
    }
    assert!(c.ramps.is_empty() && c.resets.is_empty());
}

#[test]
fn overlapping_prompt_and_leading_lobes_keep_both_readings_but_no_identity() {
    for (dry, wet) in [(0.5, 1.), (1., 0.5)] {
        let c = observe(signed_plan(), |x, i| {
            dry * x[i] + wet * x.get(i + 1).copied().unwrap_or_default()
        });
        for r in &c.rows[..71] {
            assert!(r.prompt.is_some() && r.lag_frames.is_none(), "{r:?}");
            assert_eq!(r.status, dspr::trajectory::Status::Crossing, "{r:?}");
            assert_eq!(r.candidates[0].lag_frames, -1.);
        }
        assert!(c.ramps.is_empty() && c.resets.is_empty());
    }
}

fn signed_blocks() -> Plan {
    plan(
        48000,
        127,
        Options {
            min_lag_frames: -64,
            max_lag_frames: 96,
            window_frames: 256,
            hop_frames: 256,
            ..Default::default()
        },
    )
}

#[test]
fn signed_prompt_collision_cannot_bound_a_reset() {
    let p = signed_blocks();
    let start = p.measurement.start;
    let c = observe(p, |x, i| {
        let block = i.saturating_sub(start) / 256;
        match block {
            0..=3 => x[i + 6 - block],
            4 => x[i] + x[i + 1] + x[i + 20],
            5..=8 => x[i + 24 - block],
            _ => 0.,
        }
    });
    assert_eq!(c.ramps.len(), 2);
    let collision = &c.rows[4];
    assert!(collision.prompt.is_some() && collision.coexisting);
    assert!(c.resets.is_empty(), "{:?}", c.resets);
    assert_eq!(collision.status, dspr::trajectory::Status::Crossing);
}

#[test]
fn signed_close_competitors_leave_a_gap_when_they_merge() {
    let p = signed_blocks();
    let start = p.measurement.start;
    let c = observe(p, |x, i| match i.saturating_sub(start) / 256 {
        0 | 2 => x[i + 18] + x[i + 16],
        1 => 2. * x[i + 17],
        _ => 0.,
    });
    for i in [0, 2] {
        assert!(!c.rows[i].coexisting && c.rows[i].candidates.len() >= 2);
    }
    assert_eq!(c.supported, 0, "{:?}", c.rows[1]);
    assert_eq!(c.rows[1].status, dspr::trajectory::Status::Crossing);
    assert!((c.rows[1].candidates[0].lag_frames + 17.).abs() < 0.01);
}

#[test]
fn a_sign_change_between_centers_cannot_establish_motion_or_a_reset_across_prompt() {
    let p = signed_blocks();
    let start = p.measurement.start;
    let crossing = start + 32 * 256;
    for jump in [4, 12] {
        let c = observe(p.clone(), |x, i| {
            let step = i.saturating_sub(start) as isize / 256;
            let lag = step - 34 + if i >= crossing { jump } else { 0 };
            0.5 * x[i]
                + x.get(i.wrapping_add_signed(-lag))
                    .copied()
                    .unwrap_or_default()
        });
        assert!(c.resets.is_empty(), "{:?}", c.resets);
        assert_eq!(c.ramps.len(), 2, "{:?}", c.ramps);
        assert!(c.ramps[0].last_frame < crossing && c.ramps[1].first_frame > crossing);
    }
}

#[test]
fn signed_comparison_pairs_only_supported_centers_after_each_latency_removal() {
    use dspr::compare::compare_traces;
    let p = signed_plan();
    let a = LEAD.analyze(&p);
    let mut b = TRAIL.analyze(&p);
    let pairs = &compare_traces(&a, &b).unwrap()[0];
    assert_eq!((pairs.total, pairs.eligible, pairs.matched), (72, 71, 71));
    assert!(pairs.coverage_ok);
    for (i, row) in pairs.rows[..71].iter().enumerate() {
        assert_eq!(row.frame, 2912 + i * 256);
        assert!((row.reading.delta.unwrap() - 69.).abs() <= 0.25);
    }
    assert!(!pairs.rows[71].eligible && pairs.rows[71].reading.delta.is_none());
    b.trajectory.as_mut().unwrap().rows.drain(2..7);
    let sparse = &compare_traces(&a, &b).unwrap()[0];
    assert!(!sparse.coverage_ok);
    assert_eq!(sparse.matched, 66);
    for r in &sparse.rows[2..7] {
        assert_eq!(r.reading.candidate_unavailable, Some("missing_timestamp"));
        assert!(r.reading.delta.is_none());
    }
}

#[test]
fn signed_lookahead_distinguishes_an_exact_match_from_a_fractional_overrun() {
    let p = signed_plan();
    let input = p.input(8).unwrap();
    let x = &input[0];
    for fraction in [0., 0.35] {
        let mut output = vec![vec![0.; x.len() + 8]; 2];
        for (y, pair) in output[0].iter_mut().zip(x.windows(2)) {
            *y = pair[0] + fraction * (pair[1] - pair[0]);
        }
        let c = analyze_channels(&p, &input, &output, 8, 0)
            .unwrap()
            .trajectory
            .unwrap();
        for row in &c.rows[..71] {
            if fraction == 0. {
                assert!((row.lag_frames.unwrap() + 8.).abs() < 0.01);
            } else {
                assert_eq!(
                    row.status,
                    dspr::trajectory::Status::InsufficientLookahead,
                    "{row:?}"
                );
            }
        }
    }
}

#[test]
fn a_match_beyond_declared_lookahead_is_evidence_not_a_supported_route() {
    // Simulate an impossible observation by pairing a 17-frame advance
    // with only 8 frames of latency. Do not clamp the lag or score it.
    let p = signed_plan();
    let input = p.input(8).unwrap();
    let mut output = vec![vec![0.; input[0].len() + 8]; 2];
    output[0][..input[0].len() - 9].copy_from_slice(&input[0][9..]);
    let a = analyze_channels(&p, &input, &output, 8, 0).unwrap();
    let c = a.trajectory.as_ref().unwrap();
    assert_eq!(c.supported, 0);
    assert!((c.rows[0].candidates[0].lag_frames + 17.).abs() < 0.25);
    let trace = &dspr::compare::compare_traces(&a, &a).unwrap()[0];
    assert_eq!(
        trace.rows[0].reading.reference_unavailable,
        Some("insufficient_lookahead")
    );
    assert!(!trace.coverage_ok && trace.errors.is_none());
}

#[test]
fn isolated_noise_requires_the_channel_interface_and_measured_stimulus() {
    let p = plan(
        48000,
        512,
        Options {
            input: Some(dspr::trajectory::Channel::Right),
            ..Default::default()
        },
    );
    assert_eq!(p.stimulus(0).unwrap_err().kind, "invalid_layout");
    let mut input = p.input(0).unwrap();
    assert!(input[0].iter().all(|&v| v == 0.));
    input[1][123] += 0.01;
    assert!(analyze_channels(&p, &input, &input, 0, 0).is_err());
}

#[test]
fn signed_delayed_copy_is_distinct_from_the_dry_contribution() {
    let p = plan(48000, 127, Options::default());
    let start = p.measurement.start;
    let c = observe(p, |x, i| x[i] * 0.5 - 0.75 * x[i.saturating_sub(321)]);
    assert_eq!(c.rows[0].frame, start + 512);
    assert!(c.rows.len() > 60);
    for r in &c.rows {
        assert!((r.lag_frames.unwrap() - 321.).abs() < 0.25);
        assert!((r.prompt.as_ref().unwrap().gain - 0.5).abs() < 0.1);
        let first = &r.candidates[0];
        assert!((first.gain + 0.75).abs() < 0.1);
        assert_eq!(first.support_frames, 1024);
        assert!(first.correlation < -0.65);
    }
}

fn interpolate(x: &[f32], i: usize, lag: f64) -> f32 {
    let j = i.saturating_sub(lag as usize);
    x[j] + lag.fract() as f32 * (x[j.saturating_sub(1)] - x[j])
}

#[test]
fn one_hop_reset_in_a_filtered_ramp_has_signed_size_and_slope() {
    for (rate, block) in [(44100, 127), (48000, 512), (96000, 257)] {
        let p = plan(rate, block, Options::default());
        let start = p.measurement.start;
        let reset = start + 9600;
        let lag = |i: usize| {
            1200. - (i as f64 - start as f64) * 0.005 - if i >= reset { 960. } else { 0. }
        };
        let c = observe(p, |x, i| {
            0.8 * interpolate(x, i, lag(i)) + 0.2 * interpolate(x, i, lag(i) + 1.)
        });
        assert_eq!(c.ramps.len(), 2, "{:?}", c.ramps);
        for ramp in &c.ramps {
            assert!((ramp.ratio - 1.005).abs() < 0.0001);
            assert!(ramp.rms_error_frames < 0.5);
        }
        assert_eq!(c.resets.len(), 1, "{:?}", c.resets);
        assert!(c.resets[0].frame.abs_diff(reset) <= 256);
        assert!((c.resets[0].jump_frames + 960.).abs() <= 2.);
        let good = c
            .rows
            .iter()
            .filter(|r| r.frame.abs_diff(reset) >= 512)
            .collect::<Vec<_>>();
        let found = good
            .iter()
            .filter_map(|r| r.lag_frames.map(|d| (r.frame, d)))
            .collect::<Vec<_>>();
        assert!(
            found.len() as f64 >= 0.95 * good.len() as f64,
            "{} of {} windows",
            found.len(),
            good.len()
        );
        for (frame, d) in found {
            assert!(
                (d - lag(frame)).abs() <= 1.,
                "{frame}: {d} vs {}",
                lag(frame)
            );
        }
    }
}

#[test]
fn exchanging_two_taps_is_not_a_reset_even_with_only_one_reported_candidate() {
    for candidates in [1, 3] {
        let c = observe(
            plan(
                48000,
                512,
                Options {
                    candidates,
                    ..Default::default()
                },
            ),
            |x, i| {
                let mix = ((i as f32 - 6000.) / 8000.).clamp(0., 1.);
                x[i.saturating_sub(160)] * (1. - mix) + x[i.saturating_sub(1120)] * mix
            },
        );
        let together = c
            .rows
            .iter()
            .filter(|r| (9000..11000).contains(&r.frame))
            .collect::<Vec<_>>();
        assert!(
            together
                .iter()
                .all(|r| r.lag_frames.is_none() && r.candidates.len() <= candidates)
        );
        assert!(c.resets.is_empty());
        assert!(
            c.coexistence
                .iter()
                .any(|span| span.first_frame <= 10000 && span.last_frame >= 10000)
        );
    }
}

#[test]
fn route_requires_distinct_inputs_in_the_delayed_source_window() {
    let noise = plan(48000, 127, Options::default()).input(0).unwrap();
    let x = &noise[0][..8192];
    let mut y = noise[0][8192..16384].to_vec();
    y[..1433].copy_from_slice(&x[..1433]);
    let c = stereo_wav(x, &y);
    // Center 1024 covers frames [512,1536); lag 103 reads [409,1433).
    assert_eq!(
        c.rows[2].status,
        dspr::trajectory::Status::Indistinguishable
    );
    assert!(c.rows[2].lag_frames.is_none());
    assert!((c.rows.last().unwrap().lag_frames.unwrap() - 103.).abs() < 1.);
}

#[test]
fn dry_repeating_pulses_are_not_an_echo_at_the_lag_limit() {
    use dspr::trajectory::Status;
    // 48 kHz, eight periods per 1024-frame window. At the upper bound the
    // delayed dot product is perfect, but so is the zero-lag explanation.
    let train = (0..8192)
        .map(|i| if i % 128 == 0 { 0.25 } else { 0. })
        .collect::<Vec<_>>();
    let c = wav_capture(&[0.; 8192], &train, 128, 0);
    assert_eq!(c.supported, 0);
    assert!(c.ramps.is_empty() && c.resets.is_empty());
    for r in &c.rows[1..] {
        assert_eq!(r.status, Status::Periodic);
        assert!(r.lag_frames.is_none());
        assert_eq!(r.prompt.as_ref().unwrap().correlation, 1.);
    }
}

#[test]
fn routing_checks_both_prompt_and_shifted_copies_on_the_other_input() {
    use dspr::trajectory::Status;
    let generated = plan(48000, 127, Options::default()).input(0).unwrap();
    let right = &generated[0][..8192];
    // A 37-frame R→L match can also be direct L, or a polarity-inverted
    // scaled copy of L at another lag. Only complete windows are scored.
    for (shift, gain) in [(37, 1.), (14, -0.5), (-43, 0.25)] {
        let left = (0..right.len())
            .map(|i| gain * right[(i as isize - shift).rem_euclid(right.len() as isize) as usize])
            .collect::<Vec<_>>();
        let c = wav_capture(&left, right, 128, 37);
        assert_eq!(c.supported, 0);
        assert!(c.ramps.is_empty() && c.resets.is_empty());
        for r in &c.rows[1..] {
            assert_eq!(r.status, Status::Indistinguishable);
            assert!(r.lag_frames.is_none());
            assert!((r.candidates[0].lag_frames - 37.).abs() < 0.25);
        }
    }
}

#[test]
fn quarter_rate_carrier_cannot_be_a_two_frame_inverted_echo() {
    let x = plan(48000, 127, Options::default()).input(0).unwrap();
    let tone = [0., 1., 0., -1.].repeat(2048);
    let c = wav_capture(&x[0][..8192], &tone, 2, 0);
    assert!(
        c.rows[1..]
            .iter()
            .all(|r| r.status == dspr::trajectory::Status::Periodic && r.lag_frames.is_none())
    );
}

fn stereo_wav(left: &[f32], right: &[f32]) -> Capture {
    wav_capture(left, right, 512, 103)
}

fn wav_capture(left: &[f32], right: &[f32], max_lag_frames: usize, lag: usize) -> Capture {
    wav_route(
        left,
        right,
        Options {
            max_lag_frames,
            ..Default::default()
        },
        Delay {
            declared: 0,
            physical: lag,
        },
    )
}

fn wav_route(left: &[f32], right: &[f32], gate: Options, delay: Delay) -> Capture {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ref.wav");
    let mut writer = hound::WavWriter::create(
        &file,
        hound::WavSpec {
            channels: 2,
            sample_rate: 48000,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    )
    .unwrap();
    for (&a, &b) in left.iter().zip(right) {
        writer.write_sample(a).unwrap();
        writer.write_sample(b).unwrap();
    }
    writer.finalize().unwrap();
    let p = Request {
        wav: Some(file),
        options: Options {
            input: Some(dspr::trajectory::Channel::Right),
            ..gate
        },
        ..Default::default()
    }
    .plan(dspr::probe::Options {
        block_frames: 73,
        layout: None,
        sample_rate_hz: None,
        settle_ms: None,
        measure_ms: None,
    })
    .unwrap();
    let mut inputs = p.input(0).unwrap();
    assert_eq!(inputs[1], right);
    let latency = delay.declared;
    let output = delay.render(right);
    let c = analyze_channels(&p, &inputs, &output, latency, 0)
        .unwrap()
        .trajectory
        .unwrap();
    inputs[1][1] += 0.1;
    assert!(analyze_channels(&p, &inputs, &output, latency, 0).is_err());
    c
}

#[test]
fn signed_prompt_only_wav_does_not_score_an_autocorrelation_lobe() {
    let mut x = [0.; 1536];
    x[768] = 1.;
    x[776] = 0.5;
    let gate = Options {
        min_lag_frames: -64,
        max_lag_frames: 4,
        ..Default::default()
    };
    let c = wav_route(
        &[0.; 1536],
        &x,
        gate,
        Delay {
            declared: 92,
            physical: 92,
        },
    );
    let r = &c.rows[1];
    assert_eq!(r.prompt.as_ref().unwrap().correlation, 1.);
    assert_eq!(r.candidates[0].lag_frames, -8.);
    assert_eq!(r.status, dspr::trajectory::Status::PromptOnly);
    assert_eq!(c.supported, 0);
}

#[test]
fn signed_wav_needs_both_edges_and_a_unique_source_on_either_side() {
    use dspr::trajectory::Status;
    let noise = signed_plan().input(0).unwrap();
    let x = &noise[0][..8192];
    let y = &noise[0][8192..16384];
    let silence = [0.; 8192];
    // Repeated blocks offer a second leading lag at -145, not a
    // positive one inside this asymmetric gate.
    let periodic = x[..128].repeat(64);
    for (left, right, status) in [
        (x, y, Status::Supported),
        (y, y, Status::Indistinguishable),
        (x, &periodic[..], Status::Periodic),
        (x, &silence[..], Status::Silent),
    ] {
        let gate = Options {
            min_lag_frames: -160,
            max_lag_frames: 64,
            ..Default::default()
        };
        let c = wav_route(left, right, gate, LEAD);
        assert_eq!(c.total, 29);
        assert_eq!(c.rows[0].status, Status::Truncated);
        assert_eq!(c.rows[28].status, Status::Truncated);
        for r in &c.rows[1..28] {
            assert_eq!(r.status, status, "{r:?}");
            if status == Status::Supported {
                assert!((r.lag_frames.unwrap() + 17.).abs() <= 0.25);
            } else {
                assert!(r.lag_frames.is_none());
            }
        }
    }
}

#[test]
fn wav_preserves_routing_but_rejects_identical_channels_single_carriers_and_silence() {
    use dspr::trajectory::Status;
    let generated = plan(48000, 127, Options::default()).input(0).unwrap();
    let x = &generated[0][..8192];
    let y = &generated[0][8192..16384];
    let tone = (0..8192)
        .map(|i| (std::f64::consts::TAU * 997. * f64::from(i) / 48000.).sin() as f32)
        .collect::<Vec<_>>();
    let c = stereo_wav(x, y);
    assert_eq!((c.input, c.output), ("right", "left"));
    assert_eq!(c.rows[0].status, Status::Truncated);
    assert!(
        c.rows[2..]
            .iter()
            .all(|r| (r.lag_frames.unwrap() - 103.).abs() <= 1.)
    );
    for (signal, status) in [
        (x, Status::Indistinguishable),
        (&tone, Status::Periodic),
        (&[0.; 8192], Status::Silent),
    ] {
        let c = stereo_wav(x, signal);
        assert!(
            c.rows[2..]
                .iter()
                .all(|r| r.status == status && r.lag_frames.is_none())
        );
        assert!(c.resets.is_empty() && c.ramps.is_empty());
    }
}

#[test]
fn unresolved_crossing_does_not_create_a_new_voice_in_the_middle() {
    let c = observe(plan(48000, 257, Options::default()), |x, i| {
        let delta = (i as f64 - 10080.) * 0.005;
        0.5 * (interpolate(x, i, 600. - delta) + interpolate(x, i, 600. + delta))
    });
    assert!(c.resets.is_empty());
    let center = c.rows.iter().find(|r| r.frame == 10080).unwrap();
    assert!(center.lag_frames.is_none(), "{center:?}");
}

#[test]
fn a_turn_without_a_jump_supports_two_ramps_but_no_reset() {
    let c = observe(plan(48000, 127, Options::default()), |x, i| {
        interpolate(x, i, 700. - i.abs_diff(12000) as f64 * 0.005)
    });
    assert_eq!(c.ramps.len(), 2, "{:?}", c.ramps);
    for (r, slope) in c.ramps.iter().zip([0.005, -0.005]) {
        assert!((r.slope - slope).abs() < 0.0001);
        assert!(r.rms_error_frames <= 0.5);
    }
    assert!(c.resets.is_empty());
}

#[test]
fn suite_requires_compatible_layout_and_observed_output() {
    let schema = jsonschema::validator_for(
        &serde_json::from_str(include_str!("../docs/src/suite-v1.schema.json")).unwrap(),
    )
    .unwrap();
    let suite: serde_json::Value =
        yaml_serde::from_str(include_str!("../examples/trajectory.yaml")).unwrap();
    schema.validate(&suite).unwrap();
    let mut bad = suite.clone();
    bad["tests"][0]["expect"]["trajectory_jump_frames"]["channel"] = "right".into();
    assert!(!schema.is_valid(&bad));
    bad["tests"][0]["trajectory"]["output"] = "right".into();
    schema.validate(&bad).unwrap();
    bad["tests"][0]["analyze"] = serde_json::json!(["trajectory", "response"]);
    bad["tests"][0]["fft"] =
        serde_json::json!({"fft_length":4800,"window":"hann","overlap_frames":0});
    assert!(!schema.is_valid(&bad));
    bad["layout"] = "mono".into();
    assert!(!schema.is_valid(&bad));
    bad["tests"][0]["trajectory"] = serde_json::json!({});
    bad["tests"][0]["expect"]["trajectory_jump_frames"]["channel"] = "mono".into();
    schema.validate(&bad).unwrap();
}

#[test]
fn multiple_individually_valid_searches_share_the_suite_budget() {
    let mut suite: serde_json::Value =
        yaml_serde::from_str(include_str!("../examples/trajectory.yaml")).unwrap();
    let case = &mut suite["tests"][0];
    case["settle_ms"] = 5.into();
    case["measure_ms"] = 200.into();
    case["trajectory"] =
        serde_json::json!({"window_frames":256,"hop_frames":1,"max_lag_frames":96});
    let mut next = case.clone();
    next["id"] = "second".into();
    suite["tests"].as_array_mut().unwrap().push(next);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("suite.yaml");
    std::fs::write(&path, suite.to_string()).unwrap();
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_dspr"))
        .arg("test")
        .arg(path)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
    let doc: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(doc["error"]["kind"], "invalid_trajectory");
}

#[test]
fn compare_charges_both_searches_before_loading_either_build() {
    // 450 windows × two 65536-point FFTs fit once but not twice.
    let flags = [
        "trajectory",
        "--min-lag-frames",
        "-32768",
        "--max-lag-frames",
        "96",
        "--window-frames",
        "256",
        "--measure-ms",
        "2400",
        "--json",
    ];
    for (command, over_budget) in [
        (&["measure", "missing.vst3"][..], false),
        (&["compare", "a.vst3", "b.vst3"][..], true),
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_dspr"))
            .args(command)
            .args(flags)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            doc["error"]["kind"] == "invalid_trajectory",
            over_budget,
            "{doc}"
        );
    }
}

#[test]
fn invalid_searches_fail_before_both_host_paths() {
    for flags in [
        &["--input", "mono"][..],
        &["--candidates", "9"],
        &["--window-frames", "0"],
        &["--hop-frames", "0"],
        &["--max-lag-frames", "32769"],
        &["--min-lag-frames", "-32769"],
        // Window 0 lacks history. The next needs input through 1441,
        // one frame beyond the end, though both sides fit separately.
        &[
            "--settle-ms",
            "0",
            "--measure-ms",
            "30",
            "--min-lag-frames",
            "-161",
            "--max-lag-frames",
            "96",
        ],
        // The leading side alone takes both FFTs to 65536 points.
        &[
            "--min-lag-frames",
            "-32768",
            "--max-lag-frames",
            "96",
            "--window-frames",
            "256",
            "--measure-ms",
            "4000",
        ],
        &["--hop-frames", "1", "--measure-ms", "8000"],
        // 750 windows × 65536 FFT points fits for the seed search alone,
        // not with the extra full-window check for aliases.
        &[
            "--max-lag-frames",
            "32768",
            "--window-frames",
            "256",
            "--measure-ms",
            "4000",
        ],
        &[
            "--window-frames",
            "8192",
            "--hop-frames",
            "48",
            "--candidates",
            "8",
            "--measure-ms",
            "3000",
        ],
    ] {
        for command in [
            &["measure", "missing.vst3"][..],
            &["compare", "a.vst3", "b.vst3"],
        ] {
            let output = std::process::Command::new(env!("CARGO_BIN_EXE_dspr"))
                .args(command)
                .arg("trajectory")
                .args(flags)
                .arg("--json")
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(2));
            let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(
                doc["error"]["kind"], "invalid_trajectory",
                "{flags:?}: {doc}"
            );
        }
    }
}
