use std::f64::consts::TAU;

use dspr::noise::{Color, Noise};
use dspr::probe::{Layout, Plan, Probe, Settings, analyze};
use dspr::spectrum::{Options, ResponseBin, Spectrum, Unavailable, Window};

const WHITE: Noise = Noise {
    color: Color::White,
    seed: 42,
    from_hz: 20.0,
    to_hz: 20_000.0,
    level_dbfs_rms: -18.0,
};

fn plan(layout: Layout, measure_ms: f64, noise: Noise) -> Plan {
    let settings = Settings {
        sample_rate_hz: 48_000,
        block_frames: 512,
        layout,
        settle_ms: 0.0,
        measure_ms,
    };
    Plan::new(settings, Probe::Noise(noise))
        .unwrap()
        .with_fft(Options {
            fft_length: 4800,
            window: Window::Hann,
            overlap_frames: 2400,
            band_from_hz: 0.0,
            band_to_hz: None,
        })
        .unwrap()
}

fn spectrum(p: &Plan, input: &[f32], raw: &[Vec<f32>], latency: usize) -> Spectrum {
    analyze(p, input, raw, latency, 0)
        .unwrap()
        .spectrum
        .unwrap()
}

fn bin(s: &Spectrum, channel: usize, k: usize) -> &ResponseBin {
    let b = &s.outputs[channel].response.as_ref().unwrap()[k];
    assert_eq!((b.bin, b.frequency_hz), (k, k as f64 * 10.0));
    b
}

fn unavailable(b: &ResponseBin, reason: Unavailable) {
    assert_eq!(b.unavailable, Some(reason), "{b:?}");
    assert!(
        b.real.is_none() && b.imaginary.is_none() && b.gain_db.is_none(),
        "{b:?}"
    );
    if reason == Unavailable::LowCoherence {
        assert!((0.0..0.9).contains(&b.coherence.unwrap()), "{b:?}");
    } else {
        assert!(b.coherence.is_none(), "{b:?}");
    }
}

fn exact_transfer(b: &ResponseBin, real: f64, imaginary: f64, db: f64) {
    assert_eq!(b.unavailable, None, "{b:?}");
    assert!(
        (b.real.unwrap() - real).hypot(b.imaginary.unwrap() - imaginary) <= 1e-6,
        "{b:?}"
    );
    assert!((b.gain_db.unwrap() - db).abs() <= 0.01, "{b:?}");
    assert!((b.coherence.unwrap() - 1.0).abs() <= 1e-6, "{b:?}");
}

#[test]
fn four_matched_segments_recover_unity_and_half_gain_per_channel() {
    let p = plan(Layout::Stereo, 250.0, WHITE);
    assert_eq!(p.fft.as_ref().unwrap().segments, 4);
    let input = p.stimulus(0).unwrap();
    let half = input.iter().map(|x| x * 0.5).collect();
    let s = spectrum(&p, &input, &[input.clone(), half], 0);
    for k in 2..=2000 {
        exact_transfer(bin(&s, 0, k), 1.0, 0.0, 0.0);
        exact_transfer(bin(&s, 1, k), 0.5, 0.0, -6.0206);
    }
}

#[test]
fn three_segments_are_insufficient_even_for_unity() {
    let p = plan(Layout::Mono, 200.0, WHITE);
    assert_eq!(p.fft.as_ref().unwrap().segments, 3);
    let input = p.stimulus(0).unwrap();
    let s = spectrum(&p, &input, std::slice::from_ref(&input), 0);
    unavailable(bin(&s, 0, 100), Unavailable::TooFewSegments);
}

#[test]
fn only_the_unreported_delay_contributes_negative_phase() {
    // At 4 Hz source spacing only 1 kHz fits. A periodic delay of 12 frames
    // is exactly a quarter cycle: conj(X) * Y / |X|² = -i, not +i.
    let p = plan(
        Layout::Mono,
        250.0,
        Noise {
            from_hz: 999.0,
            to_hz: 1001.0,
            ..WHITE
        },
    );
    let input = p.stimulus(37).unwrap();
    let mut raw = vec![0.0; 37];
    raw.extend_from_slice(&input);
    raw[37..].rotate_right(12);
    let s = spectrum(&p, &input, &[raw], 37);
    exact_transfer(bin(&s, 0, 100), 0.0, -1.0, 0.0);
}

#[test]
fn h1_weights_unequal_segments_by_input_power_and_accepts_point_nine_coherence() {
    let p = plan(Layout::Stereo, 250.0, WHITE);
    // Each Hann sees only its center impulse (weight 1); the preceding one
    // has weight 0. Up to common factors X=(1,2,1,2), Y=(1,1,1,1).
    let pulses = |a, b| {
        let mut samples = vec![0.0; p.measurement.end];
        for (i, x) in [a, b, a, b].into_iter().enumerate() {
            samples[(i + 1) * 2400] = x;
        }
        samples
    };
    let input = pulses(0.25, 0.5);
    let raw = [pulses(0.25, 0.25), pulses(0.253, 0.25)];
    let s = spectrum(&p, &input, &raw, 0);
    // H1 = 6/10, not mean(Y/X) = 0.75 or sqrt(Syy/Sxx) = sqrt(0.4).
    let b = bin(&s, 0, 1200);
    assert_eq!(b.unavailable, None, "{b:?}");
    assert!((b.coherence.unwrap() - 36.0 / 40.0).abs() < 1e-12);
    assert!((b.real.unwrap() - 0.6).abs() < 1e-12 && b.imaginary.unwrap().abs() < 1e-12);
    assert!((b.gain_db.unwrap() - 20.0 * 0.6_f64.log10()).abs() <= 0.01);
    let below = bin(&s, 1, 1200);
    unavailable(below, Unavailable::LowCoherence);
    assert!(below.coherence.unwrap() > 0.89);
}

#[test]
fn a_spectral_notch_and_weak_excitation_are_gaps_even_with_perfect_matching() {
    let p = plan(Layout::Mono, 250.0, WHITE);
    // Periodic Hann spreads each centered line by one bin, leaving a null
    // at 1 kHz. At line center density = peak² / (2 * 15 Hz ENBW).
    let peak = |db: f64| 30.0_f64.sqrt() * 10.0_f64.powf(db / 20.0);
    let input: Vec<_> = (0..p.measurement.end)
        .map(|i| {
            let t = TAU * i as f64 / 48_000.0;
            (0.125 * ((980.0 * t).sin() + (1020.0 * t).sin())
                + peak(-119.9) * (2000.0 * t).sin()
                + peak(-120.1) * (3000.0 * t).sin()) as f32
        })
        .collect();
    let half = input.iter().map(|x| x * 0.5).collect();
    let s = spectrum(&p, &input, &[half], 0);
    for k in [99, 101, 200] {
        exact_transfer(bin(&s, 0, k), 0.5, 0.0, -6.0206);
    }
    for k in [100, 300] {
        unavailable(bin(&s, 0, k), Unavailable::BelowInputFloor);
    }
}

#[test]
fn silence_and_unrelated_noise_have_distinct_reasons_for_missing_gain() {
    let p = plan(Layout::Stereo, 1000.0, WHITE);
    let input = p.stimulus(0).unwrap();
    let other = plan(Layout::Stereo, 1000.0, Noise { seed: 43, ..WHITE })
        .stimulus(0)
        .unwrap();
    let s = spectrum(&p, &input, &[vec![0.0; input.len()], other], 0);
    for k in [10, 100, 220, 1000] {
        unavailable(bin(&s, 0, k), Unavailable::SilentOutput);
        unavailable(bin(&s, 1, k), Unavailable::LowCoherence);
    }
}

const HZ: [usize; 4] = [100, 1000, 2200, 10_000];
// From the digital response below, moving ±20 Hz (Hann's first nulls)
// changes gain by <0.039 dB and H by <0.008 at these four centers. Allow
// 0.05 dB and 0.01 complex distance for finite-record H1, including f32 I/O.
const H1_DB: f64 = 0.05;

fn one_pole(hz: usize) -> (f64, f64, f64) {
    // H = 0.25 / (1 - 0.75 exp(-jω)); -2.98488 dB at 2.2 kHz, -12.73888 at 10 kHz.
    let (sin, cos) = (TAU * hz as f64 / 48_000.0).sin_cos();
    let (a, b) = (1.0 - 0.75 * cos, 0.75 * sin);
    let scale = 0.25 / (a * a + b * b);
    (scale * a, -scale * b, 20.0 * (0.25 / a.hypot(b)).log10())
}

#[test]
fn colored_noise_recovers_the_complex_digital_lowpass_response() {
    for color in [Color::White, Color::Pink, Color::Brown] {
        let p = plan(Layout::Mono, 1000.0, Noise { color, ..WHITE });
        let input = p.stimulus(0).unwrap();
        let mut y = 0.0;
        let output = input
            .iter()
            .map(|x| {
                y = 0.25 * x + 0.75 * y;
                y
            })
            .collect();
        let s = spectrum(&p, &input, &[output], 0);
        for hz in HZ {
            let b = bin(&s, 0, hz / 10);
            let (real, imaginary, db) = one_pole(hz);
            assert_eq!(b.unavailable, None, "{color:?} {b:?}");
            assert!(
                (0.9..=1.0).contains(&b.coherence.unwrap()),
                "{color:?} {b:?}"
            );
            assert!(
                (b.real.unwrap() - real).hypot(b.imaginary.unwrap() - imaginary) <= 0.01,
                "{color:?} {b:?} vs ({real}, {imaginary})"
            );
            assert!(
                (b.gain_db.unwrap() - db).abs() <= H1_DB,
                "{color:?} {b:?} vs {db} dB"
            );
        }
    }
}
