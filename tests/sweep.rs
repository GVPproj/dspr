use dspr::probe::{Layout, Plan, Probe, Settings, analyze};
use dspr::spectrum;
use dspr::sweep::{Capture, Law, Sweep, Unavailable};
use std::f64::consts::{PI, TAU};

const SETTINGS: Settings = Settings {
    sample_rate_hz: 48_000,
    block_frames: 512,
    layout: Layout::Mono,
    settle_ms: 1.,
    measure_ms: 160.,
};
const SWEEP: Sweep = Sweep {
    law: Law::Linear,
    from_hz: 375.,
    to_hz: 18_000.,
    level_dbfs_peak: -18.,
    fade_frames: 16,
    tail_frames: 768,
    regularization_db: -120.,
};

fn plan(sweep: Sweep) -> Plan {
    Plan::new(SETTINGS, Probe::Sweep(sweep)).unwrap()
}

#[test]
fn both_sines_integrate_the_requested_frequency_between_the_faded_endpoints() {
    for law in [Law::Linear, Law::Log] {
        let p = plan(Sweep { law, ..SWEEP });
        let input = p.stimulus(37).unwrap();
        assert_eq!(input.len(), 48 + 7680);
        let last = 6911;
        assert!(input[..=48].iter().all(|&x| x == 0.));
        assert!(input[48 + last..].iter().all(|&x| x == 0.));
        // Independent composite midpoint integral of instantaneous Hz.
        let frequency = |u: f64| match law {
            Law::Linear => 375. * (1. - u) + 18_000. * u,
            Law::Log => 375. * 48_f64.powf(u),
        };
        let mut cycles = 0.;
        for i in 1..=last {
            for j in 0..64 {
                let frame = (i - 1) as f64 + (j as f64 + 0.5) / 64.;
                cycles += frequency(frame / last as f64) / (64. * 48_000.);
            }
            let edge = i.min(last - i).min(16) as f64;
            let fade = (PI * edge / 32.).sin().powi(2);
            let expected = fade * 10_f64.powf(-0.9) * (TAU * cycles).sin();
            assert!(
                (f64::from(input[48 + i]) - expected).abs() < 1e-7,
                "{law:?} {i}"
            );
        }
    }
}

fn render(sweep: Sweep, taps: &[(usize, f32)]) -> Capture {
    let p = plan(sweep);
    let input = p.stimulus(37).unwrap();
    let mut output = vec![0.; input.len() + 37];
    for &(delay, gain) in taps {
        for (y, x) in output[37 + delay..].iter_mut().zip(&input) {
            *y += x * gain;
        }
    }
    analyze(&p, &input, &[output], 37, 0)
        .unwrap()
        .sweep
        .unwrap()
}

// Direct impulse filtered by the ideal two-sided rectangular band, independent
// of the sweep samples, the FFT implementation and inverse regularization.
fn pulse(lag: f64) -> f64 {
    let angle = PI * lag / 16384.;
    // 375 through 18000 Hz = bins 128..=6144, on both sides.
    if lag == 0. {
        2. * 6017. / 16384.
    } else {
        ((12289. * angle).sin() - (255. * angle).sin()) / (16384. * angle.sin())
    }
}

#[test]
fn unity_and_delayed_signed_taps_match_the_band_limited_direct_impulse() {
    // At the weakest accepted bin, -120 dB regularization versus -40 dB
    // excitation attenuates by at most 1e-8. Allow 2e-6 linear for f32 I/O.
    for law in [Law::Linear, Law::Log] {
        for taps in [&[(0, 1.)][..], &[(513, -0.75), (516, 0.25)]] {
            let capture = render(Sweep { law, ..SWEEP }, taps);
            assert_eq!(capture.origin_frame, 48);
            assert_eq!(capture.latency_removed_frames, 37);
            assert_eq!(capture.fft_length, 16384);
            assert_eq!(capture.valid_bands_hz, [[375., 18_000.]]);
            let row = &capture.outputs[0];
            assert_eq!(row.unavailable, None);
            assert_eq!(row.peak_frame, Some(taps[0].0));
            assert_eq!(row.impulse.len(), 769);
            for (lag, &sample) in row.impulse.iter().enumerate() {
                let expected: f64 = taps
                    .iter()
                    .map(|&(d, a)| f64::from(a) * pulse(lag as f64 - d as f64))
                    .sum();
                assert!(
                    (sample - expected).abs() < 2e-6,
                    "{law:?} {lag}: {sample} vs {expected}"
                );
            }
            for bin in &row.response {
                let w = TAU * bin.frequency_hz / 48_000.;
                let (re, im) = taps.iter().fold((0., 0.), |(x, y), &(d, a)| {
                    let (s, c) = (w * d as f64).sin_cos();
                    (x + f64::from(a) * c, y - f64::from(a) * s)
                });
                assert!((bin.real.unwrap() - re).hypot(bin.imaginary.unwrap() - im) < 1e-5);
                assert!((bin.gain_db.unwrap() - 20. * re.hypot(im).log10()).abs() < 0.001);
            }
        }
    }
}

#[test]
fn too_short_a_capture_never_folds_a_late_echo_onto_the_start() {
    for delay in [768, 769, 1400, 6900] {
        let capture = render(SWEEP, &[(0, 1.), (delay, -0.5)]);
        let row = &capture.outputs[0];
        assert_eq!(row.unavailable, Some(Unavailable::TruncatedTail));
        assert!(row.impulse.is_empty() && row.response.is_empty() && row.peak_frame.is_none());
    }
}

#[test]
fn a_quiet_fade_cannot_turn_an_out_of_range_peak_into_an_early_echo() {
    // The last 32 samples are below -80 dB even with the delayed sweep
    // still playing. Lag 37 must not be replaced by an earlier sidelobe.
    for law in [Law::Linear, Law::Log] {
        let p = Plan::new(
            Settings {
                measure_ms: 500.,
                ..SETTINGS
            },
            Probe::Sweep(Sweep {
                law,
                tail_frames: 32,
                fade_frames: 5600,
                ..SWEEP
            }),
        )
        .unwrap();
        let input = p.stimulus(0).unwrap();
        let mut output = vec![0.; input.len()];
        output[37..].copy_from_slice(&input[..input.len() - 37]);
        assert!(output[output.len() - 32..].iter().all(|x| x.abs() < 1.2e-5));
        let capture = analyze(&p, &input, &[output], 0, 0).unwrap().sweep.unwrap();
        let row = &capture.outputs[0];
        assert_eq!(row.unavailable, Some(Unavailable::TruncatedTail));
        assert!(row.impulse.is_empty() && row.response.is_empty() && row.peak_frame.is_none());
    }
}

#[test]
fn weak_excitation_and_silence_do_not_establish_a_delay() {
    let capture = render(
        Sweep {
            law: Law::Log,
            fade_frames: 1600,
            ..SWEEP
        },
        &[(0, 1.)],
    );
    let bins = &capture.outputs[0].response;
    assert_eq!(
        bins.last().unwrap().unavailable,
        Some(spectrum::Unavailable::BelowInputFloor)
    );
    assert!(capture.valid_bands_hz.last().unwrap()[1] < SWEEP.to_hz);
    let muted = render(SWEEP, &[]);
    assert_eq!(muted.outputs[0].peak_frame, None);
    assert!(muted.outputs[0].impulse.iter().all(|&x| x == 0.));
    let p = plan(SWEEP);
    let silent = vec![0.; p.measurement.end];
    let analysis = analyze(&p, &silent, std::slice::from_ref(&silent), 0, 0).unwrap();
    assert_eq!(
        analysis.sweep.unwrap().outputs[0].unavailable,
        Some(Unavailable::WeakExcitation)
    );
}
