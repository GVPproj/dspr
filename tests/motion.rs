use dspr::delay::Side;
use dspr::motion::{Capture, Motion, Options};
use dspr::probe::analyze_channels;
use dspr::probe::{Layout, Plan, Probe, Settings, analyze};
use std::f64::consts::TAU;

const RATE: usize = 48000;
const LATENCY: usize = 37;
const WINDOW: usize = 2048;
const SETTLE_FRAMES: usize = 17 * RATE / 1000;

fn plan(window_frames: usize, measure_ms: f64) -> Plan {
    Plan::new(
        Settings {
            sample_rate_hz: RATE as u32,
            block_frames: 127,
            layout: Layout::Mono,
            settle_ms: 17.,
            measure_ms,
        },
        Probe::Motion(Motion {
            level_dbfs_peak: -12.,
            window_frames,
        }),
    )
    .unwrap()
}

fn capture(plan: Plan, render: impl FnOnce(&[f32], &mut [f32])) -> Capture {
    let x = plan.stimulus(LATENCY as u32).unwrap();
    let mut y = vec![0.; LATENCY + x.len()];
    y[..LATENCY].fill(0.9);
    render(&x, &mut y[LATENCY..]);
    analyze(&plan, &x, &[y], LATENCY, 0)
        .unwrap()
        .motion
        .unwrap()
}

fn near(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} vs {expected} ±{tolerance}"
    );
}

#[test]
fn signed_motion_requires_a_complete_nonempty_gate_before_loading() {
    for command in [
        &["measure", "missing.vst3", "motion"][..],
        &["compare", "missing.vst3", "other.vst3", "motion"],
    ] {
        for (min, max, radius) in [
            (Some("-32"), Some("96"), None),
            (None, None, Some("4")),
            (Some("12"), Some("-17"), Some("4")),
            (Some("-4"), Some("4"), Some("4")),
            (Some("-32"), Some("1536"), Some("4")),
        ] {
            let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_dspr"));
            cmd.args(command).arg("--json");
            for (flag, value) in [
                ("--min-lag-frames", min),
                ("--max-lag-frames", max),
                ("--exclude-prompt-frames", radius),
            ] {
                if let Some(v) = value {
                    cmd.args([flag, v]);
                }
            }
            let out = cmd.output().unwrap();
            assert_eq!(out.status.code(), Some(2), "{cmd:?}: {out:?}");
            let doc: serde_json::Value =
                serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{cmd:?}: {out:?}"));
            assert_eq!(doc["error"]["kind"], "invalid_gate", "{cmd:?}: {doc}");
        }
    }
}

fn signed_plan() -> Plan {
    plan(WINDOW, 100.)
        .with_motion(Options {
            min_lag_frames: Some(-32),
            max_lag_frames: Some(96),
            exclude_prompt_frames: Some(4),
            ..Default::default()
        })
        .unwrap()
}

#[test]
fn signed_returns_recover_leads_and_trails_under_a_louder_prompt() {
    let c = capture(signed_plan(), |x, y| {
        y.copy_from_slice(x);
        let first = SETTLE_FRAMES + 256;
        let second = SETTLE_FRAMES + WINDOW + 342;
        y[first - 17] = -0.5 * x[first];
        y[second + 52] = 0.25 * x[second];
    });
    let doc = serde_json::to_value(c).unwrap();
    assert_eq!(
        doc["return_gate"]["excluded_lag_frames"],
        serde_json::json!([-4, 4])
    );
    let rows = &doc["outputs"][0]["rows"];
    for (i, lag, gain, polarity) in [(0, -17, -0.5, -1), (1, 52, 0.25, 1)] {
        assert_eq!(rows[i]["routing"]["prompt_gain"], 1.);
        let r = &rows[i]["signed_return"];
        assert_eq!(r["lag_frames"], lag);
        assert!(r["unavailable"].is_null());
        let packets = r["packets"].as_array().unwrap();
        assert_eq!(packets.len(), 1);
        assert_eq!(packets[0]["peak_lag_frames"], lag);
        assert_eq!(packets[0]["strength"], gain);
        assert_eq!(packets[0]["polarity"], polarity);
    }
}

#[test]
fn signed_returns_require_real_support_for_the_requested_lead_on_every_pulse() {
    let p = signed_plan();
    let x = p.stimulus(0).unwrap();
    let mut y = x.clone();
    y[SETTLE_FRAMES + 256 + 52] = 0.5 * x[SETTLE_FRAMES + 256];
    let a = analyze(&p, &x, &[y], 0, 0).unwrap();
    let row = &a.motion.as_ref().unwrap().outputs[0].rows[0];
    let r = row.signed_return.as_ref().unwrap();
    assert_eq!(
        r.unavailable.map(|r| r.name()),
        Some("insufficient_lookahead")
    );
    assert_eq!(r.lag_frames, None);
    assert_eq!(row.gain_db.len(), 1025);

    // With 37 frames declared, the 256-frame window still has only 24
    // before the first pulse after the 8-frame quiet guard. No borrowing
    // from settling. The second staggered pulse has 34 frames available.
    let p = plan(256, 11.)
        .with_motion(Options {
            min_lag_frames: Some(-32),
            max_lag_frames: Some(-10),
            exclude_prompt_frames: Some(0),
            ..Default::default()
        })
        .unwrap();
    let c = capture(p, |x, y| {
        for (i, &v) in x.iter().enumerate().filter(|(_, v)| **v != 0.) {
            y[i - 17] = v;
        }
    });
    let rows = &c.outputs[0].rows;
    let first = rows[0].signed_return.as_ref().unwrap();
    assert_eq!(
        first.unavailable.map(|r| r.name()),
        Some("insufficient_window")
    );
    assert_eq!(first.lag_frames, None);
    assert_eq!(
        rows[1].signed_return.as_ref().unwrap().lag_frames,
        Some(-17)
    );
}

#[test]
fn signed_returns_do_not_isolate_ringing_or_clipped_packets_by_masking() {
    let observe = |taps: &[(isize, f32)]| {
        let mut c = capture(signed_plan(), |x, y| {
            let i = SETTLE_FRAMES + 256;
            y[i] = x[i];
            for &(lag, gain) in taps {
                y[i.checked_add_signed(lag).unwrap()] = gain * x[i];
            }
        });
        c.outputs[0].rows[0].signed_return.take().unwrap()
    };
    for (taps, reason) in [
        (&[(2, 0.5)][..], "prompt_only"),
        (&[(3, -0.2), (5, 0.4)], "merged_prompt"),
        (&[(-5, 0.4), (-4, -0.2)], "merged_prompt"),
        (&[(96, 0.5), (97, -0.125)], "clipped_packet"),
        (&[(-33, 0.5), (-32, 0.125)], "clipped_packet"),
        (&[(52, 0.5), (55, -0.25)], "ambiguous_packet"),
        (&[(52, 0.5), (53, 0.5)], "ambiguous_packet"),
        (&[(52, 0.5), (58, -0.015)], "ambiguous_packet"),
    ] {
        let r = observe(taps);
        assert_eq!(r.lag_frames, None, "{taps:?}");
        assert_eq!(r.unavailable.map(|r| r.name()), Some(reason), "{taps:?}");
    }
    let r = observe(&[(51, 0.125), (52, 0.5), (54, -0.05)]);
    assert_eq!(r.lag_frames, Some(52));
    assert_eq!(r.packets.len(), 1);
}

#[test]
fn a_trail_only_gate_does_not_score_or_compete_with_leading_prompt_ringing() {
    let p = plan(WINDOW, 50.)
        .with_motion(Options {
            min_lag_frames: Some(0),
            max_lag_frames: Some(52),
            exclude_prompt_frames: Some(4),
            ..Default::default()
        })
        .unwrap();
    let c = capture(p, |x, y| {
        let i = SETTLE_FRAMES + 256;
        y[i - 5] = -0.25 * x[i];
        y[i] = x[i];
        y[i + 52] = 0.25 * x[i];
    });
    let r = c.outputs[0].rows[0].signed_return.as_ref().unwrap();
    assert_eq!(r.lag_frames, Some(52));
    assert_eq!(r.packet_count, 1);
}

#[test]
fn signed_returns_keep_competitors_even_below_the_reporting_floor() {
    for (lead, trail, expected, reason) in [
        (-0.5, 0.5, None, Some("competing_packets")),
        (-0.019, 0.021, None, Some("competing_packets")),
        (-0.014, 0.021, Some(52), None),
        (-0.011, 0.019, None, Some("weak_return")),
    ] {
        let c = capture(signed_plan(), |x, y| {
            let i = SETTLE_FRAMES + 256;
            y[i] = x[i];
            y[i - 17] = lead * x[i];
            y[i + 52] = trail * x[i];
        });
        let row = &c.outputs[0].rows[0];
        let r = row.signed_return.as_ref().unwrap();
        assert_eq!(r.lag_frames, expected);
        assert_eq!(r.unavailable.map(|r| r.name()), reason);
        assert_eq!(r.packets.len(), 2);
        assert_eq!(
            r.packets[0].peak_lag_frames,
            if lead.abs() == trail { -17 } else { 52 }
        );
        assert_eq!(r.packets[0].polarity, -r.packets[1].polarity);
    }
}

#[test]
fn signed_comparison_scores_only_isolated_returns_at_the_same_pulse() {
    use dspr::compare::compare_traces;
    let read = |p: Plan, lag: isize| {
        let x = p.stimulus(LATENCY as u32).unwrap();
        let mut y = vec![0.; x.len() + LATENCY];
        y[LATENCY..].copy_from_slice(&x);
        let first = SETTLE_FRAMES + 256;
        y[(LATENCY + first).checked_add_signed(lag).unwrap()] = -0.25 * x[first];
        let second = SETTLE_FRAMES + WINDOW + 342;
        y[LATENCY + second - 17] = 0.5 * x[second];
        y[LATENCY + second + 52] = -0.5 * x[second];
        analyze(&p, &x, &[y], LATENCY, 0).unwrap()
    };
    let a = read(signed_plan(), -17);
    let b = read(signed_plan(), 52);
    let traces = compare_traces(&a, &b).unwrap();
    assert_eq!(traces.len(), 1);
    let t = &traces[0];
    assert_eq!(
        serde_json::to_value(t.metric).unwrap(),
        "motion_signed_return_lag_frames"
    );
    assert_eq!((t.eligible, t.matched, t.coverage_ok), (2, 1, false));
    assert_eq!(t.rows[0].reading.delta, Some(69.));
    assert_eq!(t.rows[1].reading.delta, None);
    assert_eq!(
        t.rows[1].reading.candidate_unavailable,
        Some("competing_packets")
    );
    assert_eq!(t.errors.as_ref().unwrap().worst_abs, 69.);
    let unsigned = read(plan(WINDOW, 100.), 52);
    let other_gate = read(
        signed_plan()
            .with_motion(Options {
                min_lag_frames: Some(-32),
                max_lag_frames: Some(96),
                exclude_prompt_frames: Some(0),
                ..Default::default()
            })
            .unwrap(),
        52,
    );
    for other in [unsigned, other_gate] {
        assert_eq!(
            compare_traces(&a, &other).unwrap_err().kind,
            "incompatible_observations"
        );
    }
}

#[test]
fn isolated_pulses_reference_the_excited_side_after_latency_removal() {
    let base = plan(WINDOW, 100.);
    for input in [Side::Left, Side::Right] {
        let options = Options {
            input: Some(input),
            ..Default::default()
        };
        assert!(base.clone().with_motion(options).is_err());
        let p = Plan::new(
            Settings {
                layout: Layout::Stereo,
                ..base.settings
            },
            base.probe,
        )
        .unwrap()
        .with_motion(options)
        .unwrap();
        assert!(p.stimulus(0).is_err());
        let mut x = p.input(LATENCY as u32).unwrap();
        let side = input as usize;
        assert!(x[1 - side].iter().all(|&s| s == 0.));
        let mut y = vec![vec![0.; x[0].len() + LATENCY]; 2];
        for (i, &v) in x[side].iter().enumerate().filter(|(_, v)| **v != 0.) {
            y[1 - side][LATENCY + i] = -v;
            y[1 - side][LATENCY + i + 97] = v * 0.25;
        }
        let c = analyze_channels(&p, &x, &y, LATENCY, 0)
            .unwrap()
            .motion
            .unwrap();
        assert_eq!(c.input, Some(input));
        let paths = &c.outputs[1 - side].rows[0].paths;
        assert_eq!(paths[0].strength, -1.);
        assert_eq!((paths[1].lag_frames, paths[1].strength), (97, 0.25));
        x.swap(0, 1);
        assert!(analyze_channels(&p, &x, &y, LATENCY, 0).is_err());
    }
}

#[test]
fn ringing_is_observed_not_tracked_and_overlap_suggests_a_longer_window() {
    let p = plan(1024, 90.)
        .with_motion(Options {
            pulse_details: true,
            ..Default::default()
        })
        .unwrap();
    let c = capture(p, |x, y| {
        let i = SETTLE_FRAMES + 128;
        y[i] = -x[i];
        y[i + 100] = 0.25 * x[i];
        y[i + 110] = -0.5 * x[i];
        y[SETTLE_FRAMES + 2047] = 0.1;
    });
    let o = &c.outputs[0];
    let coverage = o.coverage.as_ref().unwrap();
    assert_eq!((coverage.ok, coverage.overlap, coverage.silent), (1, 1, 2));
    assert_eq!(coverage.suggested_window_frames, Some(2048));
    let r = &o.rows[0];
    let route = r.routing.as_ref().unwrap();
    assert_eq!(route.prompt_gain, Some(-1.));
    assert_eq!(route.delayed, dspr::delay::Status::Unresolved);
    let path = &r.paths[1];
    assert_eq!(path.track, None);
    let obs = path.observation.as_ref().unwrap();
    assert!(obs.untracked.is_some());
    let cl = &obs.cluster;
    assert!(cl.ambiguous);
    assert_eq!(cl.gate, r.frame + 100..r.frame + 111);
    assert_eq!((cl.width_frames, cl.strength), (11, -0.5));
    near(cl.centroid_frame, (r.frame + 108) as f64, 1e-7);
    near(cl.energy, 0.3125 * 10_f64.powf(-1.2), 1e-8);
    assert_eq!(
        o.rows[1].routing.as_ref().unwrap().delayed,
        dspr::delay::Status::Unresolved
    );
    assert_eq!(
        o.rows[2].routing.as_ref().unwrap().delayed,
        dspr::delay::Status::Absent
    );
}

#[test]
fn polarity_swaps_and_subfloor_competitors_cannot_carry_a_track() {
    let p = plan(WINDOW, 180.)
        .with_motion(Options {
            pulse_details: true,
            ..Default::default()
        })
        .unwrap();
    let c = capture(p, |x, y| {
        for (n, (i, &v)) in x.iter().enumerate().filter(|(_, v)| **v != 0.).enumerate() {
            y[i + 150] = if n == 0 { v } else { -v };
            if n == 2 {
                y[i + 180] = 0.015 * v;
            }
        }
    });
    let rows = &c.outputs[0].rows;
    assert_ne!(rows[0].paths[0].track, rows[1].paths[0].track);
    assert_eq!(rows[2].paths.len(), 1);
    assert_eq!(rows[2].paths[0].track, None);
    assert_eq!(rows[3].paths[0].track, None);
    assert!(c.outputs[0].return_fraction().is_none());
}

#[test]
fn pulse_comparison_checks_competitors_below_the_reporting_floor() {
    use dspr::compare::compare_traces;

    let p = plan(960, 20.);
    let x = p.stimulus(0).unwrap();
    let i = x.iter().position(|&v| v != 0.).unwrap();
    let pair = |strong: f32, weak: f32| {
        let mut y = vec![0.; x.len()];
        y[i + 100] = strong * x[i];
        y[i + 300] = -weak * x[i];
        analyze(&p, &x, &[y], 0, 0).unwrap()
    };
    let close = pair(0.021, 0.019);
    let clear = pair(0.021, 0.014);
    for analysis in [&close, &clear] {
        let motion = analysis.motion.as_ref().unwrap();
        assert_eq!(motion.min_relative_strength, 0.02);
        assert!(motion.min_separation_frames < 200);
        let paths = &motion.outputs[0].rows[0].paths;
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].lag_frames, 100);
        near(paths[0].strength, 0.021, 1e-8);
    }

    let trace = &compare_traces(&clear, &close).unwrap()[0];
    assert_eq!((trace.eligible, trace.matched), (1, 0));
    assert!(trace.errors.is_none());
    let reading = trace.rows[0].reading;
    assert_eq!(reading.reference, Some(100.));
    assert_eq!(reading.candidate_unavailable, Some("competing_peaks"));

    let control = &compare_traces(&clear, &clear).unwrap()[0];
    assert!(control.coverage_ok);
    assert_eq!(control.rows[0].reading.delta, Some(0.));

    let weak = pair(0.019, 0.018);
    let trace = &compare_traces(&clear, &weak).unwrap()[0];
    assert_eq!(trace.rows[0].reading.candidate_unavailable, Some("no_peak"));
}

#[test]
fn chorus_follows_wet_arrival_time_separately_from_the_prompt() {
    // Scatter each sample at its arrival. Solve the output-time lag law
    // before rounding so a shrinking delay can't skip a pulse entirely.
    let lag = |i: usize| 576. + 144. * (TAU * 0.5 * i as f64 / RATE as f64).sin();
    let mut pulse_frames = Vec::new();
    let c = capture(plan(WINDOW, 8000.), |x, y| {
        pulse_frames.extend(
            x.iter()
                .enumerate()
                .filter_map(|(i, &v)| (v != 0.).then_some(i)),
        );
        for (i, &v) in x.iter().enumerate() {
            y[i] += 0.5 * v;
            let mut d = 576.;
            for _ in 0..4 {
                d = 576. + 144. * (TAU * 0.5 * (i as f64 + d) / RATE as f64).sin();
            }
            if let Some(sample) = y.get_mut(i + d.round() as usize) {
                *sample -= 0.375 * v;
            }
        }
    });
    assert_eq!(
        (c.window_frames, c.hop_frames, c.removed_frames),
        (WINDOW, WINDOW, LATENCY)
    );
    near(c.lag_step_ms, 1. / 48., 1e-12);
    let o = &c.outputs[0];
    assert_eq!(o.rows.len(), 187);
    assert_eq!(&pulse_frames[..3], &[1072, 3206, 5040]);
    for (i, row) in o.rows.iter().enumerate() {
        assert_eq!(row.frame, pulse_frames[i]);
        let [dry, wet] = row.paths.as_slice() else {
            panic!("{:?}", row.paths)
        };
        assert!(dry.prompt && !wet.prompt);
        assert_eq!(dry.lag_frames, 0);
        near(dry.strength, 0.5, 1e-6);
        near(wet.strength, -0.375, 1e-6);
        near(wet.lag_frames as f64, lag(row.frame + wet.lag_frames), 0.51);
        assert_eq!(wet.track, Some(o.delays[0].cycle.track));
    }
    assert_eq!(o.delays.len(), 1);
    let fit = &o.delays[0];
    near(fit.center_ms, 12., 0.025);
    near(fit.excursion_ms, 3., 0.025);
    near(fit.cycle.rate_hz, 0.5, 0.001);
    assert!(fit.cycle.periodicity > 0.999);
}

#[test]
fn two_voices_stop_at_a_crossing_and_a_missing_return_breaks_identity() {
    let c = capture(plan(WINDOW, 1000.), |x, y| {
        for (i, (input, output)) in x[SETTLE_FRAMES..]
            .chunks_exact(WINDOW)
            .zip(y[SETTLE_FRAMES..].chunks_exact_mut(WINDOW))
            .enumerate()
        {
            let offset = input.iter().position(|&v| v != 0.).unwrap();
            let output = &mut output[offset..];
            let pulse = input[offset];
            output[0] = pulse;
            output[60] = pulse * 0.25; // fixed return
            if i != 16 {
                output[300 + 15 * i] += pulse * 0.6;
            }
            output[600 - 15 * i] += pulse * 0.4;
        }
    });
    let o = &c.outputs[0];
    assert!(o.delays.is_empty());
    let r = &o.rows;
    assert!(
        r.iter()
            .all(|row| row.paths[1].track == r[0].paths[1].track && row.paths[1].lag_frames == 60)
    );
    let ids = |i: usize| {
        r[i].paths[2..]
            .iter()
            .filter_map(|p| p.track)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(0).len(), 2);
    assert_eq!(ids(0), ids(5));
    assert!(ids(10).is_empty());
    assert_eq!(ids(14).len(), 2);
    assert!(ids(14).iter().all(|id| !ids(5).contains(id)));
    assert_eq!(ids(16).len(), 1);
    assert_eq!(ids(15)[0], ids(17)[0]);
    assert_ne!(ids(15)[1], ids(17)[1]);
}

#[test]
fn phaser_cancellation_follows_the_allpass_phase_not_the_largest_fft_bin() {
    // Dry plus a second-order allpass. The sum's numerator has zeros
    // exactly at exp(±jω); choose a fixed pole radius independent of ω.
    let hz = |i: usize| 1500. + 500. * (TAU * 0.5 * i as f64 / RATE as f64).sin();
    let c = capture(plan(WINDOW, 8000.), |x, y| {
        let r = 0.92_f64;
        let a2 = r * r;
        for i in 2..x.len() {
            let a1 = -(1. + a2) * (TAU * hz(i) / RATE as f64).cos();
            y[i] = ((1. + a2) * 0.5 * (f64::from(x[i]) + f64::from(x[i - 2]))
                + a1 * f64::from(x[i - 1])
                - a1 * f64::from(y[i - 1])
                - a2 * f64::from(y[i - 2])) as f32;
        }
    });
    near(c.bin_hz, 23.4375, 1e-12);
    assert_eq!(c.excited_band_hz, [0., 24000.]);
    let o = &c.outputs[0];
    for r in &o.rows {
        assert_eq!(r.gain_db.len(), 1025);
        let [notch] = r.features.as_slice() else {
            panic!("{} {:?}", r.frame, r.features)
        };
        assert_eq!(notch.kind, dspr::motion::Kind::Notch);
        assert!(notch.prominence_db > 25.);
        near(notch.frequency_hz, hz(r.frame), 13.);
        assert!(r.comb_spacing_hz.is_none());
    }
    let [fit] = o.sweeps.as_slice() else {
        panic!("{:?}", o.sweeps)
    };
    near(fit.low_hz, 1000., 13.);
    near(fit.high_hz, 2000., 13.);
    near(fit.range_hz, 1000., 24.);
    near(fit.cycle.rate_hz, 0.5, 0.002);
    assert!(fit.cycle.periodicity > 0.995);
}

#[test]
fn flanger_comb_requires_resolved_extrema_and_retains_its_peaks() {
    // 1 + z^-D: destructive at (k + 1/2) Fs/D, constructive at k Fs/D.
    for (n, resolved) in [(2048, true), (256, false)] {
        let delay =
            |i: usize| (96. + 24. * (TAU * 0.5 * i as f64 / RATE as f64).sin()).round() as usize;
        let c = capture(plan(n, 1500.), |x, y| {
            for (i, &v) in x.iter().enumerate() {
                y[i] += 0.5 * v;
                if let Some(sample) = y.get_mut(i + delay(i)) {
                    *sample += 0.5 * v;
                }
            }
        });
        let o = &c.outputs[0];
        assert!(o.sweeps.is_empty());
        for row in &o.rows {
            if resolved {
                let spacing = RATE as f64 / delay(row.frame) as f64;
                near(row.comb_spacing_hz.unwrap(), spacing, 2.);
                let pair = &row.features[..2];
                assert_eq!(pair[0].kind, dspr::motion::Kind::Notch);
                assert_eq!(pair[1].kind, dspr::motion::Kind::Peak);
                near(pair[0].frequency_hz, spacing * 0.5, 1.);
                near(pair[1].frequency_hz, spacing, 1.);
            } else {
                assert!(row.features.is_empty() && row.comb_spacing_hz.is_none());
            }
        }
    }
}

#[test]
fn the_actual_source_not_a_nominal_flat_spectrum_decides_bin_validity() {
    let p = plan(WINDOW, 300.);
    let mut x = p.stimulus(0).unwrap();
    // Null every odd bin; a flat -6 dB copy should not create notches.
    let first = SETTLE_FRAMES + 256;
    x[first + WINDOW / 2] = x[first];
    x[SETTLE_FRAMES + WINDOW..SETTLE_FRAMES + 2 * WINDOW].fill(0.);
    let mut y: Vec<_> = x.iter().map(|v| 0.5 * v).collect();
    y[first + WINDOW] = 1.; // no input reference
    y[SETTLE_FRAMES + 2 * WINDOW..SETTLE_FRAMES + 3 * WINDOW].fill(0.); // silence
    y[SETTLE_FRAMES + 4 * WINDOW - 1] = 0.1; // tail not clear
    let c = analyze(&p, &x, &[y], 0, 0).unwrap().motion.unwrap();
    let rows = &c.outputs[0].rows;
    for (i, bin) in rows[0].gain_db.iter().enumerate() {
        if i % 2 == 0 {
            near(bin.unwrap(), -6.020599913, 1e-7);
        } else {
            assert_eq!(*bin, None);
        }
    }
    assert!(rows[0].features.is_empty() && rows[0].paths.is_empty());
    for (i, status) in [(1, "weak_input"), (2, "silent"), (3, "overlap")] {
        assert_eq!(serde_json::to_value(rows[i].status).unwrap(), status);
        assert!(rows[i].paths.is_empty() && rows[i].gain_db.is_empty());
    }
}

#[test]
fn a_stationary_filter_with_preringing_uses_the_whole_window_once() {
    let c = capture(plan(1024, 1500.), |x, y| {
        for (i, &v) in x.iter().enumerate().filter(|(_, v)| **v != 0.) {
            y[i - 2] += 0.25 * v;
            y[i] += 0.5 * v;
            y[i + 2] += 0.25 * v;
        }
    });
    let o = &c.outputs[0];
    assert!(o.sweeps.is_empty() && o.delays.is_empty());
    // 1/2 + cos(2ω)/2: stationary null at Fs/4, DC unity.
    for row in &o.rows {
        assert_eq!(row.status, dspr::motion::Status::Ok);
        near(row.gain_db[0].unwrap(), 0., 1e-8);
        near(row.features[0].frequency_hz, 12000., 1e-6);
        assert_eq!(row.features[0].track, o.rows[0].features[0].track);
    }
}

#[test]
fn a_notch_cannot_continue_across_an_unexcited_bin_or_a_large_jump() {
    let p = plan(1024, 80.);
    let mut x = p.stimulus(0).unwrap();
    let mut y = vec![0.; x.len()];
    // Each FIR places a pair of unit-circle zeros. The input always
    // lacks bin 256. The filter notch crosses it, then jumps 20 bins.
    for (i, k) in [252.1, 259.9, 279.9].into_iter().enumerate() {
        let window = SETTLE_FRAMES + i * 1024;
        let start = window + x[window..].iter().position(|&v| v != 0.).unwrap();
        x[start + 2] = x[start];
        let b = (-2. * (TAU * k / 1024.).cos()) as f32;
        for j in start..=start + 2 {
            y[j] += x[j];
            y[j + 1] += b * x[j];
            y[j + 2] += x[j];
        }
    }
    let c = analyze(&p, &x, &[y], 0, 0).unwrap().motion.unwrap();
    let rows = &c.outputs[0].rows;
    for row in rows {
        assert_eq!(row.gain_db[256], None);
        assert_eq!(row.features.len(), 1);
    }
    for pair in rows.windows(2) {
        let a = pair[0].features[0].track;
        assert!(a.is_none() || a != pair[1].features[0].track);
    }
}

#[test]
fn ringing_around_a_dominant_return_is_not_a_second_voice() {
    let c = capture(plan(1024, 250.), |x, y| {
        for (i, &v) in x.iter().enumerate().filter(|(_, v)| **v != 0.) {
            let j = i + 288; // 6 ms fixed delay with small interpolation side lobes
            y[j - 2] = -0.05 * v;
            y[j] = 0.5 * v;
            y[j + 1] = 0.18 * v;
            y[j + 3] = -0.04 * v;
            if (i - SETTLE_FRAMES) / 1024 == 4 {
                y[j + 11] = 0.45 * v; // competing path inside the separation limit
            }
        }
    });
    let o = &c.outputs[0];
    assert!(o.delays.is_empty());
    let track = o.rows[0].paths[0].track.unwrap();
    for row in &o.rows[..4] {
        assert_eq!(row.paths.len(), 1);
        assert_eq!(row.paths[0].lag_frames, 288);
        assert_eq!(row.paths[0].track, Some(track));
    }
    assert!(o.rows[4].paths[0].track.is_none());
    assert_ne!(o.rows[5].paths[0].track, Some(track));
}

#[test]
fn a_fast_comb_cannot_hand_a_track_to_the_next_tooth() {
    let c = capture(plan(WINDOW, 90.), |x, y| {
        for (i, &v) in x.iter().enumerate().filter(|(_, v)| **v != 0.) {
            let lag = if i < SETTLE_FRAMES + WINDOW { 96 } else { 100 };
            y[i] = v;
            y[i + lag] = v;
        }
    });
    // The old 25th notch (12,250 Hz) and the new 26th (12,240 Hz)
    // nearly coincide. The first notch really is slow enough to follow.
    let rows = &c.outputs[0].rows;
    assert_eq!(rows[0].features[0].track, rows[1].features[0].track);
    let old = rows[0].features[48].track.unwrap();
    assert!(rows[1].features.iter().all(|f| f.track != Some(old)));
}

#[test]
fn fixed_taps_exchanging_level_do_not_move() {
    // Even a tap just below the 2% reporting threshold can make a
    // neighbouring return ambiguous, within or between clusters.
    for (weak, strong, lag) in [(0.1, 0.5, 320), (0.019, 0.021, 320), (0.019, 0.021, 330)] {
        let c = capture(plan(WINDOW, 8000.), |x, y| {
            for (i, &v) in x.iter().enumerate().filter(|(_, v)| **v != 0.) {
                let swap = (i - SETTLE_FRAMES) / WINDOW % 32 >= 16;
                y[i + 300] = v * if swap { weak } else { strong };
                y[i + lag] = v * if swap { strong } else { weak };
            }
        });
        let o = &c.outputs[0];
        assert!(o.delays.is_empty(), "{:?}", o.delays);
        assert!(o.rows.iter().all(|r| r.paths.len() == 1));
        if lag == 320 {
            assert!(o.rows.iter().all(|r| r.paths[0].track.is_none()));
        }
    }
}

#[test]
fn opposite_polarities_do_not_disambiguate_a_merged_return() {
    let c = capture(plan(WINDOW, 130.), |x, y| {
        for (i, &v) in x.iter().enumerate().filter(|(_, v)| **v != 0.) {
            let shift = (i - SETTLE_FRAMES) / WINDOW * 16;
            y[i + 300 + shift] += 0.6 * v;
            y[i + 332 - shift] -= 0.4 * v;
        }
    });
    let rows = &c.outputs[0].rows;
    assert_eq!(rows[0].paths.len(), 2);
    assert_eq!(rows[1].paths.len(), 1);
    near(rows[1].paths[0].strength, 0.2, 1e-6);
    assert_eq!(rows[1].paths[0].track, None);
    assert_eq!(rows[2].paths.len(), 2);
}

#[test]
fn a_floor_clipped_notch_has_no_resolved_frequency() {
    // (1 + z^-2)^8 / 256 has magnitude |cos(ω)|^8, null at 12 kHz.
    let c = capture(plan(WINDOW, 90.), |x, y| {
        for (i, &v) in x.iter().enumerate().filter(|(_, v)| **v != 0.) {
            for (j, tap) in [1., 8., 28., 56., 70., 56., 28., 8., 1.]
                .into_iter()
                .enumerate()
            {
                y[i + 2 * j] = tap * v / 256.;
            }
        }
    });
    for row in &c.outputs[0].rows {
        assert!(row.gain_db[510..=514].iter().all(|&v| v == Some(-120.)));
        assert!(row.features.is_empty(), "{:?}", row.features);
    }
}

#[test]
fn swapping_prominence_between_stationary_notches_is_not_a_sweep() {
    let c = capture(plan(1024, 4000.), |x, y| {
        for (i, (input, output)) in x[SETTLE_FRAMES..]
            .chunks_exact(1024)
            .zip(y[SETTLE_FRAMES..].chunks_exact_mut(1024))
            .enumerate()
        {
            // Linear-phase FIR: subtract two Hann-shaped narrow bands
            // at bins 90 and 97. Only one dip exceeds 3 dB at a time.
            let pulse = input.iter().sum::<f32>();
            let (a, b) = if i % 32 < 16 { (0.5, 0.2) } else { (0.2, 0.5) };
            output[448] = pulse;
            for j in 0..512 {
                let theta = TAU * (j as f64 - 256.) / 1024.;
                let weight = (1. + (2. * theta).cos()) / 256.;
                output[192 + j] -=
                    pulse * (weight * (a * (90. * theta).cos() + b * (97. * theta).cos())) as f32;
            }
        }
    });
    let o = &c.outputs[0];
    assert_eq!(o.rows[0].features.len(), 1);
    assert_eq!(o.rows[16].features.len(), 1);
    let a = &o.rows[0].features[0];
    let b = &o.rows[16].features[0];
    near(a.frequency_hz / c.bin_hz, 90., 0.1);
    near(b.frequency_hz / c.bin_hz, 97., 0.1);
    assert!(a.track.is_none() || a.track != b.track);
    assert!(o.sweeps.is_empty());
}

#[test]
fn fast_notch_motion_must_not_pass_as_a_slow_sweep() {
    // At exactly ten pulses/s both effects would produce the same trace.
    for hz in [9.5, 0.5] {
        let c = capture(plan(4800, 10000.), |x, y| {
            for (i, &v) in x.iter().enumerate().filter(|(_, v)| **v != 0.) {
                let f = 2000. + 120. * (TAU * hz * i as f64 / 48000.).sin();
                y[i] = v;
                y[i + 1] = v * (-2. * (TAU * f / 48000.).cos()) as f32;
                y[i + 2] = v;
            }
        });
        let o = &c.outputs[0];
        assert!(o.rows.iter().all(|r| r.features.len() == 1));
        if hz > 1. {
            assert!(o.sweeps.is_empty(), "{:?}", o.sweeps);
        } else {
            near(o.sweeps[0].cycle.rate_hz, 0.5, 0.002);
        }
    }
}

#[test]
fn a_late_start_can_support_a_segment_but_not_a_whole_capture_fit() {
    let c = capture(plan(WINDOW, 9000.), |x, y| {
        for (i, &v) in x.iter().enumerate().filter(|(_, v)| **v != 0.) {
            if i < RATE {
                continue;
            }
            let lag = 576. + 144. * (TAU * 0.5 * i as f64 / RATE as f64).sin();
            y[i + lag.round() as usize] = v;
        }
    });
    let o = &c.outputs[0];
    assert_eq!(o.delays.len(), 1);
    assert_eq!(o.rows[0].status, dspr::motion::Status::Silent);
    let fit = serde_json::to_value(&o.delays[0]).unwrap();
    assert_eq!(fit["complete"], false);
    assert_eq!(
        fit["observations"],
        o.rows.iter().filter(|r| !r.paths.is_empty()).count()
    );
    near(fit["rate_hz"].as_f64().unwrap(), 0.5, 0.001);
}
