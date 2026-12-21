use dspr::modulation::{Capture, Modulation};
use dspr::probe::{Layout, Plan, Probe, Settings, analyze};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

const LATENCY: usize = 37;
const CARRIER: f64 = 997.3;

// Independent synthesis: linear peak and phase added to the input oscillator.
fn capture(rate: u32, ms: f64, motion: impl Fn(usize, f64) -> (f64, f64)) -> Capture {
    capture_at(rate, ms, 7.25, CARRIER, motion)
}

fn capture_at(
    rate: u32,
    ms: f64,
    settle_ms: f64,
    carrier: f64,
    motion: impl Fn(usize, f64) -> (f64, f64),
) -> Capture {
    let plan = Plan::new(
        Settings {
            sample_rate_hz: rate,
            block_frames: 127,
            layout: Layout::Stereo,
            settle_ms,
            measure_ms: ms,
        },
        Probe::Modulation(Modulation {
            frequency_hz: carrier,
            level_dbfs_peak: -18.0,
        }),
    )
    .unwrap();
    let input = plan.stimulus(LATENCY as u32).unwrap();
    let output: Vec<_> = (0..2)
        .map(|channel| {
            let mut raw = vec![0.9; LATENCY];
            raw.extend((0..input.len()).map(|i| {
                let t = i as f64 / f64::from(rate);
                let (peak, phase) = motion(channel, t);
                (peak * (TAU * carrier * t + phase).sin()) as f32
            }));
            raw
        })
        .collect();
    analyze(&plan, &input, &output, LATENCY, 0)
        .unwrap()
        .modulation
        .unwrap()
}

fn near(actual: f64, target: f64, tolerance: f64) {
    assert!(
        (actual - target).abs() <= tolerance,
        "{actual} vs {target} ±{tolerance}"
    );
}

#[test]
fn pitch_requires_the_planned_carrier_even_for_identical_channels() {
    let plan = |frequency_hz| {
        Plan::new(
            Settings {
                sample_rate_hz: 48000,
                block_frames: 127,
                layout: Layout::Stereo,
                settle_ms: 0.,
                measure_ms: 200.,
            },
            Probe::Modulation(Modulation {
                frequency_hz,
                level_dbfs_peak: -18.,
            }),
        )
        .unwrap()
    };
    // Unchanged 1010 Hz input and output cannot prove a +10 Hz shift.
    let actual = plan(1010.).stimulus(0).unwrap();
    let output = vec![actual.clone(); 2];
    let wrong = analyze(&plan(1000.), &actual, &output, 0, 0);
    assert_eq!(wrong.err().unwrap().kind, "invalid_stimulus");
    let correct = analyze(&plan(1010.), &actual, &output, 0, 0).unwrap();
    for channel in correct.modulation.unwrap().outputs {
        near(channel.pitch.stable.unwrap().hz, 0., 0.001);
    }
}

#[test]
fn opposite_steady_shifts_need_no_periodic_fit() {
    let c = capture_at(48000, 8000., 500., 1000., |ch, t| {
        (0.125, TAU * [5., -5.][ch] * t)
    });
    for (o, (hz, cents)) in c.outputs.iter().zip([(5., 8.6346), (-5., -8.678)]) {
        assert!(o.frequency.is_none() && o.phase.is_none());
        assert_eq!(o.points[0].frame, 24240);
        let p = &o.pitch;
        assert_eq!(p.carrier_hz, 1000.);
        assert_eq!(
            (p.valid_points, p.total_points, p.longest_run_points),
            (3993, 3995, 3993)
        );
        near(p.valid_fraction.unwrap(), 3993. / 3995., 1e-12);
        near(p.median_hz.unwrap(), hz, 0.01);
        near(p.median_cents.unwrap(), cents, 0.02);
        near(p.mad_hz.unwrap(), 0., 0.01);
        let shift = p.stable.unwrap();
        near(shift.hz, hz, 0.01);
        near(shift.cents, cents, 0.02);
    }
}

#[test]
fn stable_shift_requires_coverage_continuity_and_bounded_drift() {
    // Unity vs a 0.2 Hz/s linear drift: low MAD alone is not enough.
    let c = capture_at(96000, 1000., 0., 1000., |ch, t| {
        (0.4, TAU * ch as f64 * 0.1 * t * t)
    });
    near(c.outputs[0].pitch.stable.unwrap().hz, 0., 0.001);
    let drift = &c.outputs[1].pitch;
    near(drift.median_hz.unwrap(), 0.1, 0.002);
    assert!(drift.stable.is_none());

    let c = capture_at(48000, 500., 0., 1000., |ch, t| {
        // Both tracks shift +5 Hz, one has a 100 ms dropout, one is continuous.
        let silent = ch == 0 && (0.2..0.3).contains(&t);
        (if silent { 0. } else { 0.4 }, TAU * 5. * t)
    });
    let gap = &c.outputs[0].pitch;
    near(gap.median_hz.unwrap(), 5., 0.01);
    near(gap.valid_fraction.unwrap(), 0.78, 0.02);
    assert!(gap.longest_run_points < 100 && gap.stable.is_none());
    assert!(c.outputs[1].pitch.stable.is_some());

    let short = capture(44100, 105., |_, _| (0.4, 0.));
    let p = &short.outputs[0].pitch;
    assert!(p.valid_fraction.unwrap() > 0.95 && p.stable.is_none());
}

#[test]
fn slow_opposing_amplitude_away_from_spectrum_bins() {
    let motion = |ch: usize, t: f64| {
        (
            0.4 + [0.2, -0.2][ch] * (TAU * 0.47 * t + 1.1_f64).sin(),
            -0.37,
        )
    };
    let c = capture(44100, 8300.0, motion);
    assert_eq!(
        (c.removed_frames, c.window_frames, c.hop_frames),
        (37, 443, 88)
    );
    for (ch, o) in c.outputs.iter().enumerate() {
        let am = o.amplitude.as_ref().unwrap();
        near(am.rate_hz, 0.47, 1e-5);
        near(am.cycles_observed, 3.895, 0.002);
        near(am.depth, 50.0, 0.001);
        assert!(am.periodicity > 0.9999);
        assert!(o.phase.is_none() && o.frequency.is_none());
        for (i, p) in o.points.iter().enumerate() {
            assert_eq!(p.frame, 320 + 221 + 88 * i);
            near(
                p.amplitude_peak,
                motion(ch, p.frame as f64 / 44100.0).0,
                2e-6,
            );
            near(p.phase_rad.unwrap(), -0.37, 2e-6);
            if i > 0 && i + 1 < o.points.len() {
                near(p.deviation_hz.unwrap(), 0.0, 0.0001);
            } else {
                assert!(p.deviation_hz.is_none());
            }
        }
    }
    near(c.stereo.amplitude_rad.unwrap().abs(), PI, 1e-5);
    assert!(c.stereo.frequency_rad.is_none() && c.stereo.phase_rad.is_none());
}

#[test]
fn vibrato_unwraps_multiple_turns_without_spurious_amplitude_cycles() {
    let hz = 3.7;
    let c = capture(48000, 1350., |ch, t| {
        (0.25, 5.0 * (TAU * hz * t + ch as f64 * FRAC_PI_2).sin())
    });
    for (ch, o) in c.outputs.iter().enumerate() {
        assert!(o.amplitude.is_none());
        let fm = o.frequency.as_ref().unwrap();
        near(fm.rate_hz, hz, 0.0001);
        near(fm.depth, 18.5, 0.02);
        assert!(o.pitch.mad_hz.unwrap() > 10. && o.pitch.stable.is_none());
        let pm = o.phase.as_ref().unwrap();
        near(pm.rate_hz, hz, 0.0001);
        near(pm.depth, 5., 0.004);
        for p in &o.points {
            let theta = TAU * hz * p.frame as f64 / 48000.0 + ch as f64 * FRAC_PI_2;
            near(p.amplitude_peak, 0.25, 0.00001);
            near(
                p.phase_rad.unwrap() + ch as f64 * TAU,
                5. * theta.sin(),
                0.002,
            );
            if let Some(value) = p.deviation_hz {
                near(value, 18.5 * theta.cos(), 0.015);
            }
        }
    }
    near(c.stereo.frequency_rad.unwrap(), FRAC_PI_2, 0.0001);
    near(c.stereo.phase_rad.unwrap(), FRAC_PI_2, 0.0001);
}

#[test]
fn folded_shape_retains_triangle_and_independent_rates_have_no_stereo_phase() {
    let triangle = |cycles: f64| 0.2 + 0.4 * (2. * cycles.fract() - 1.).abs();
    let c = capture(8000, 2400., |ch, t| (triangle(t * [2., 2.03][ch]), 0.));
    for (o, hz) in c.outputs.iter().zip([2., 2.03]) {
        let am = o.amplitude.as_ref().unwrap();
        near(am.rate_hz, hz, 0.0001);
        let start = o.points[0].frame as f64 / 8000.;
        assert_eq!(am.shape.len(), 32);
        for (i, &peak) in am.shape.iter().enumerate() {
            near(peak, triangle(start * hz + i as f64 / 32.), 0.003);
        }
        assert!(o.frequency.is_none() && o.phase.is_none());
    }
    assert!(c.stereo.amplitude_rad.is_none());
}

#[test]
fn fades_to_silence_break_phase_not_amplitude_and_do_not_join_derivatives() {
    let c = capture(16000, 4000., |_, t| {
        let peak = ((TAU * t).cos() * 0.3).max(0.);
        (peak, 2.9 + 0.5 * t.round())
    });
    let o = &c.outputs[0];
    let am = o.amplitude.as_ref().unwrap();
    near(am.rate_hz, 1., 1e-5);
    near(am.depth, 100., 1e-5);
    assert!(o.phase.is_none() && o.frequency.is_none());
    for (i, p) in o.points.iter().enumerate() {
        let t = p.frame as f64 / 16000.;
        if (0.26..0.74).contains(&t.fract()) {
            assert_eq!(p.amplitude_peak, 0.);
            assert!(p.phase_rad.is_none());
        }
        if (0.9..1.1).contains(&t) {
            near(p.phase_rad.unwrap(), 3.4 - TAU, 1e-5);
        }
        if p.phase_rad.is_none() {
            for q in &o.points[i - 1..=i + 1] {
                assert!(q.deviation_hz.is_none());
            }
        }
    }
}

#[test]
fn a_silent_hop_breaks_phase_even_between_window_centers() {
    let c = capture_at(48000, 30., 0., 1000., |ch, t| {
        // Shift the gap by a quarter hop on the right.
        let frame = (t * 48000.).round() as usize;
        let start = 432 + ch * 24;
        if frame < start {
            (0.4, 0.)
        } else if frame < start + 96 {
            (0., 0.)
        } else {
            (0.4, 0.6)
        }
    });
    for output in c.outputs {
        let points = output.points;
        assert_eq!((points[2].frame, points[3].frame), (432, 528));
        assert!(points[2..=3].iter().any(|p| p.phase_rad.is_none()));
        assert!(points[2..=3].iter().all(|p| p.deviation_hz.is_none()));
        assert!(points[2..=3].iter().all(|p| p.amplitude_peak > 0.));
        near(points[0].phase_rad.unwrap(), 0., 0.001);
        near(points.last().unwrap().phase_rad.unwrap(), 0.6, 0.001);
    }
}

#[test]
fn fast_motion_does_not_alias_into_a_slow_cycle() {
    // Sampling at 500 Hz alone makes both sidebands look like 5 Hz motion.
    let c = capture_at(48000, 1000., 500., 1000., |ch, t| {
        if ch == 0 {
            (0.4 + 0.32 * (TAU * 495. * t).sin(), 0.)
        } else {
            (0.4, 0.5 * (TAU * 505. * t).sin())
        }
    });
    for o in c.outputs {
        assert!(o.amplitude.is_none() && o.phase.is_none() && o.frequency.is_none());
    }
}

#[test]
fn out_of_band_vibrato_is_not_tremolo() {
    // A constant peak with ±160 Hz deviation leaves the trackable band
    // twice per cycle. The resulting filter droop isn't a gain change.
    let c = capture_at(48000, 1000., 0., 1000., |_, t| {
        (0.4, 32. * (TAU * 5. * t).sin())
    });
    let o = &c.outputs[0];
    assert!(o.points.iter().any(|p| p.phase_rad.is_some()));
    assert!(o.points.iter().any(|p| p.phase_rad.is_none()));
    assert!(o.amplitude.is_none() && o.frequency.is_none() && o.phase.is_none());
}

#[test]
fn upper_rate_includes_twenty_hz_but_not_faster_motion() {
    let c = capture_at(44100, 250., 500., 1000., |ch, t| {
        let hz = [20., 20.01][ch];
        (0.4 + 0.2 * (TAU * hz * t).sin(), 0.)
    });
    let fit = c.outputs[0].amplitude.as_ref().unwrap();
    assert!(fit.rate_hz <= 20.);
    near(fit.rate_hz, 20., 0.001);
    assert!(c.outputs[1].amplitude.is_none());
}

#[test]
fn weak_and_out_of_band_carriers_have_no_phase_or_derivative() {
    let c = capture(48000, 500., |ch, t| {
        if ch == 0 {
            (1e-6, 0.)
        } else {
            (0.25, TAU * 160. * t)
        }
    });
    for o in c.outputs {
        assert!(
            o.points
                .iter()
                .all(|p| p.phase_rad.is_none() && p.deviation_hz.is_none())
        );
        assert!(o.frequency.is_none() && o.phase.is_none());
        assert_eq!(o.pitch.valid_points, 0);
        assert_eq!(o.pitch.valid_fraction, Some(0.));
        assert!(o.pitch.median_hz.is_none() && o.pitch.stable.is_none());
    }
}

#[test]
fn flat_short_irregular_or_unsupported_motion_supplies_no_cycle() {
    for c in [
        capture(48000, 2000., |ch, _| ([0., 0.15][ch], 0.6)),
        capture(48000, 1150., |_, t| (0.4 + 0.2 * (TAU * 2.5 * t).sin(), 0.)),
        capture(8000, 5000., |_, t| (0.4 + 0.2 * (TAU * t * t).sin(), 0.)),
        capture(48000, 10.1, |_, _| (0.5, 0.)),
    ] {
        for o in c.outputs {
            assert!(o.amplitude.is_none() && o.frequency.is_none() && o.phase.is_none());
            assert!(!o.points.is_empty());
        }
    }
}
