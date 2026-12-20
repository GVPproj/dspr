use dspr::modulation::{Capture, Modulation};
use dspr::probe::{Layout, Plan, Probe, Settings, analyze};
use std::f64::consts::{FRAC_PI_2, PI, TAU};

const LATENCY: usize = 37;
const CARRIER: f64 = 997.3;

// Independent synthesis: linear peak and phase added to the input oscillator.
fn capture(rate: u32, ms: f64, motion: impl Fn(usize, f64) -> (f64, f64)) -> Capture {
    let plan = Plan::new(
        Settings {
            sample_rate_hz: rate,
            block_frames: 127,
            layout: Layout::Stereo,
            settle_ms: 7.25,
            measure_ms: ms,
        },
        Probe::Modulation(Modulation {
            frequency_hz: CARRIER,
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
                (peak * (TAU * CARRIER * t + phase).sin()) as f32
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
