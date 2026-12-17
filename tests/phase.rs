use dspr::noise::{Color, Noise};
use dspr::phase::Unavailable::{
    AmbiguousStep, BelowGainFloor, DerivativeEdge, NoTransfer, UncertainDelay,
};
use dspr::probe::{Layout, Plan, Probe, Settings, analyze};
use dspr::spectrum::{Options, ResponseBin, Unavailable::LowCoherence, Window};
use dspr::sweep::{Law, Sweep};
use std::f64::consts::{PI, TAU};

const SETTINGS: Settings = Settings {
    sample_rate_hz: 48_000,
    block_frames: 127,
    layout: Layout::Stereo,
    settle_ms: 0.,
    measure_ms: 500.,
};

fn noise_plan(settings: Settings, fft: Options) -> Plan {
    let white = Noise {
        color: Color::White,
        seed: 42,
        from_hz: 20.,
        to_hz: 20_000.,
        level_dbfs_rms: -18.,
    };
    Plan::new(settings, Probe::Noise(white))
        .unwrap()
        .with_fft(fft)
        .unwrap()
}

fn noise(ms: f64, fft: Options) -> Plan {
    noise_plan(
        Settings {
            measure_ms: ms,
            ..SETTINGS
        },
        fft,
    )
}

fn sweep(law: Law) -> Plan {
    Plan::new(
        SETTINGS,
        Probe::Sweep(Sweep {
            law,
            from_hz: 20.,
            to_hz: 20_000.,
            level_dbfs_peak: -18.,
            fade_frames: 240,
            tail_frames: 2400,
            regularization_db: -120.,
        }),
    )
    .unwrap()
}

fn near(actual: Option<f64>, expected: f64, tolerance: f64) {
    assert!(
        (actual.unwrap() - expected).abs() < tolerance,
        "{actual:?} vs {expected} ±{tolerance}"
    );
}

fn nearest(bins: &[ResponseBin], hz: f64) -> &ResponseBin {
    bins.iter()
        .min_by(|a, b| {
            (a.frequency_hz - hz)
                .abs()
                .total_cmp(&(b.frequency_hz - hz).abs())
        })
        .unwrap()
}

fn check_delay(bins: &[ResponseBin], phase_tol: f64, delay_tol: f64) {
    for hz in [500., 1200., 3900., 8200., 18_000.] {
        let b = nearest(bins, hz);
        let w = TAU * b.frequency_hz;
        near(b.timing.phase_rad, -w * 0.0005, phase_tol);
        near(b.timing.group_delay_seconds, 0.0005, delay_tol);
    }
}

fn check_filter(bins: &[ResponseBin], phase_tol: f64, delay_tol: f64) {
    // H = (1-a)/(1-a exp(-jθ)); differentiate arg(H) analytically in
    // rad/sample and divide by Fs. Negative group delay is possible here.
    let a = 0.75;
    for hz in [100., 1000., 2200., 10_000.] {
        let b = nearest(bins, hz);
        let (s, c) = (TAU * b.frequency_hz / 48_000.).sin_cos();
        let phase = -(a * s).atan2(1. - a * c);
        let delay = a * (c - a) / ((1. - 2. * a * c + a * a) * 48_000.);
        near(b.timing.phase_rad, phase, phase_tol);
        near(b.timing.group_delay_seconds, delay, delay_tol);
    }
}

#[test]
fn generated_sources_recover_multiple_wraps_and_the_digital_filter_derivative() {
    let hann = Options {
        fft_length: 4800,
        window: Window::Hann,
        overlap_frames: 2400,
        band_from_hz: 0.,
        band_to_hz: None,
    };
    for plan in [sweep(Law::Linear), sweep(Law::Log), noise(10_000., hann)] {
        let input = plan.stimulus(37).unwrap();
        let mut delay = vec![0.; 37 + 24];
        delay.extend_from_slice(&input[..input.len() - 24]);
        let mut filter = vec![0.; 37];
        let mut y = 0.;
        filter.extend(input.iter().map(|x| {
            y = 0.25 * x + 0.75 * y;
            y
        }));
        let result = analyze(&plan, &input, &[delay, filter], 37, 0).unwrap();
        if let Some(sweep) = result.sweep {
            assert_eq!(sweep.phase.latency_removed_frames, 37);
            // Exact delay ratio. Allow f32 filter roundoff and a one-bin
            // central difference on the 48000/65536 Hz grid.
            check_delay(&sweep.outputs[0].response, 1e-10, 1e-12);
            check_filter(&sweep.outputs[1].response, 2e-6, 2e-7);
        } else {
            let spectrum = result.spectrum.unwrap();
            assert_eq!(spectrum.estimator.unwrap().phase.latency_removed_frames, 37);
            // H1 mixes neighboring phases across a Hann main lobe. With
            // 199 segments allow 0.01 rad and 50 µs for the 24-frame slope,
            // 0.001 rad and 5 µs for the much shallower filter slope.
            check_delay(spectrum.outputs[0].response.as_ref().unwrap(), 0.01, 50e-6);
            check_filter(spectrum.outputs[1].response.as_ref().unwrap(), 0.001, 5e-6);
        }
    }
}

#[test]
fn default_noise_can_resolve_phase_without_resolving_a_short_delay() {
    // Five rectangular segments: high H1 coherence alone doesn't bound
    // the error after dividing the phase difference by 2 × 10 Hz.
    let plan = noise_plan(
        Settings {
            settle_ms: 500.,
            ..SETTINGS
        },
        Options {
            fft_length: 4800,
            window: Window::Rectangular,
            overlap_frames: 0,
            band_from_hz: 0.,
            band_to_hz: None,
        },
    );
    let input = plan.stimulus(0).unwrap();
    let outputs = [24, 37].map(|delay| {
        let mut y = vec![0.; input.len()];
        y[delay..].copy_from_slice(&input[..input.len() - delay]);
        y
    });
    let spectrum = analyze(&plan, &input, &outputs, 0, 0)
        .unwrap()
        .spectrum
        .unwrap();
    for output in spectrum.outputs {
        let bins = output.response.unwrap();
        let b = nearest(&bins, 1000.);
        assert!(b.coherence.unwrap() > 0.97 && b.timing.phase_rad.is_some());
        assert_eq!(b.timing.timing_unavailable, Some(UncertainDelay));
        assert!(bins.iter().all(|b| b.timing.group_delay_seconds.is_none()));
    }
}

#[test]
fn declared_delay_is_removed_once_on_both_estimators() {
    for plan in [
        sweep(Law::Log),
        noise(
            500.,
            Options {
                fft_length: 4800,
                window: Window::Rectangular,
                overlap_frames: 0,
                band_from_hz: 0.,
                band_to_hz: None,
            },
        ),
    ] {
        let input = plan.stimulus(24).unwrap();
        let mut raw = vec![0.; 24];
        raw.extend_from_slice(&input);
        let result = analyze(&plan, &input, &[raw.clone(), raw], 24, 0).unwrap();
        let bins = match (&result.sweep, &result.spectrum) {
            (Some(s), _) => &s.outputs[0].response,
            (_, Some(s)) => s.outputs[0].response.as_ref().unwrap(),
            _ => unreachable!(),
        };
        let mut checked = 0;
        for b in bins
            .iter()
            .filter(|b| b.timing.group_delay_seconds.is_some())
        {
            near(b.timing.phase_rad, 0., 1e-12);
            near(b.timing.group_delay_seconds, 0., 1e-12);
            checked += 1;
        }
        assert!(checked > 1000);
    }
}

#[test]
fn a_notch_low_coherence_and_analysis_edges_bound_independent_phase_regions() {
    let plan = noise(
        100.,
        Options {
            fft_length: 1200,
            window: Window::Rectangular,
            overlap_frames: 0,
            band_from_hz: 400.,
            band_to_hz: Some(4000.),
        },
    );
    // Four flat-spectrum impulses, 40 Hz spacing. On the delayed output
    // suppress bin 50 by 100 dB. On alternate segments flip bin 75 and
    // attenuate bin 90 by 20%: its coherence is 0.9² / mean(1, 0.8²).
    // The other channel's 400-frame delay advances 2π/3 per bin: too steep.
    let mut input = vec![0.; 4800];
    let mut left = input.clone();
    let mut right = input.clone();
    for s in 0..4 {
        let start = s * 1200;
        input[start] = 1.;
        right[start + 400] = 1.;
        for j in 0..1200 {
            let angle = TAU * (j as f64 - 24.) / 1200.;
            let notch = (1. - 1e-5) * (50. * angle).cos();
            let alternating = if s % 2 == 0 {
                0.
            } else {
                2. * (75. * angle).cos() + 0.2 * (90. * angle).cos()
            };
            left[start + j] = (f64::from(j == 24) - (notch + alternating) / 600.) as f32;
        }
    }
    let spectrum = analyze(&plan, &input, &[left, right], 0, 0)
        .unwrap()
        .spectrum
        .unwrap();
    let bins = spectrum.outputs[0].response.as_ref().unwrap();
    let bin = |k: usize| &bins[k - 10];
    assert_eq!(bin(50).timing.timing_unavailable, Some(BelowGainFloor));
    assert_eq!(bin(75).unavailable, Some(LowCoherence));
    assert_eq!(bin(75).timing.timing_unavailable, Some(NoTransfer));
    for k in [50, 75] {
        assert_eq!(bin(k).timing.phase_rad, None);
        assert_eq!(bin(k).timing.group_delay_seconds, None);
    }
    for k in [10, 49, 51, 74, 76, 100] {
        let t = &bin(k).timing;
        assert!(t.phase_rad.is_some() && t.group_delay_seconds.is_none());
        assert_eq!(t.timing_unavailable, Some(DerivativeEdge));
    }
    near(bin(51).timing.phase_rad, -0.04 * PI, 1e-6);
    near(bin(76).timing.phase_rad, 0.96 * PI, 1e-6);
    near(bin(90).coherence, 0.81 / 0.82, 1e-6);
    for k in 89..=91 {
        let t = &bin(k).timing;
        assert_eq!(t.timing_unavailable, Some(UncertainDelay));
        assert!(t.phase_rad.is_some() && t.group_delay_seconds.is_none());
    }
    for k in [11, 48, 52, 73, 77, 88, 92, 99] {
        near(bin(k).timing.group_delay_seconds, 0.0005, 1e-9);
    }
    for b in spectrum.outputs[1].response.as_ref().unwrap() {
        assert_eq!(b.timing.timing_unavailable, Some(AmbiguousStep));
        assert!(b.timing.phase_rad.is_none() && b.timing.group_delay_seconds.is_none());
    }
}
