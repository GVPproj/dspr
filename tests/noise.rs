use std::f64::consts::{LOG10_2, TAU};

use dspr::noise::{Color, Noise};
use dspr::probe::{Layout, Plan, Probe, Settings};

const NOISE: Noise = Noise {
    color: Color::White,
    seed: 42,
    from_hz: 20.0,
    to_hz: 20_000.0,
    level_dbfs_rms: -18.0,
};

const SHORT: Settings = Settings {
    sample_rate_hz: 48_000,
    block_frames: 512,
    layout: Layout::Mono,
    settle_ms: 5.0,
    measure_ms: 15.0,
};

fn render(settings: Settings, noise: Noise) -> Vec<f32> {
    Plan::new(settings, Probe::Noise(noise))
        .unwrap()
        .stimulus(0)
        .unwrap()
}

// Full-record rectangular window. Goertzel gives one two-sided DFT bin's
// mean-square contribution |X[k]/N|², independently of the generator's FFT.
fn bin_power(samples: &[f32], k: usize) -> f64 {
    let n = samples.len() as f64;
    let (sin, cos) = (TAU * k as f64 / n).sin_cos();
    let coefficient = 2.0 * cos;
    let (mut prev, mut older) = (0.0, 0.0);
    for &sample in samples {
        let next = f64::from(sample) + coefficient * prev - older;
        older = prev;
        prev = next;
    }
    ((prev - cos * older).powi(2) + (sin * older).powi(2)) / n.powi(2)
}

#[test]
fn full_record_including_settling_has_zero_dc_requested_rms_and_color_slope() {
    let settings = Settings {
        settle_ms: 2_000.0,
        measure_ms: 8_000.0,
        ..SHORT
    };
    for (color, exponent) in [(Color::White, 0.0), (Color::Pink, 1.0), (Color::Brown, 2.0)] {
        let samples = render(settings, Noise { color, ..NOISE });
        assert_eq!(samples.len(), 480_000);
        let mut sum = 0.0;
        let mut sum_squares = 0.0;
        for &sample in &samples {
            let x = f64::from(sample);
            sum += x;
            sum_squares += x * x;
        }
        let dc = sum / samples.len() as f64;
        let rms_dbfs = 10.0 * (sum_squares / samples.len() as f64).log10();
        // DC is zero in exact arithmetic; allow -140 dBFS for roundoff.
        assert!(dc.abs() <= 1e-7, "{color:?}: DC {dc} FS");
        assert!(
            (rms_dbfs - NOISE.level_dbfs_rms).abs() <= 0.01,
            "{color:?}: {rms_dbfs} dBFS RMS"
        );

        // Average linear power, not dB, in 11 bins (0.1 Hz spacing, centers
        // ±0.5 Hz) per octave from 62.5 Hz to 16 kHz. For p = 0, 1, 2 the
        // ratios of sums of k^-p differ from 2^-p by <0.000251 dB. Even the
        // weakest band holds >8.58e-8 of total power, so f32 rounding alone
        // costs at most 20 log10((1+e)/(1-e)) < 0.0036 dB, e=2^-24/√8.58e-8.
        // Allow 0.01 dB/octave including transform and estimator roundoff.
        let band_power = |center: usize| {
            (center - 5..=center + 5)
                .map(|k| bin_power(&samples, k))
                .sum::<f64>()
                / 11.0
        };
        let expected = -10.0 * exponent * LOG10_2;
        let mut lower = band_power(625);
        for center in [1250, 2500, 5000, 10_000, 20_000, 40_000, 80_000, 160_000] {
            let upper = band_power(center);
            let slope = 10.0 * (upper / lower).log10();
            assert!(
                (slope - expected).abs() <= 0.01,
                "{color:?}: {slope} dB/octave ending at {} Hz, expected {expected}",
                center / 10
            );
            lower = upper;
        }
    }
}

#[test]
fn white_noise_populates_exactly_the_bin_pairs_with_centers_in_the_closed_band() {
    // 20 ms gives 50 Hz spacing. Both bands contain exactly bins 20..=30;
    // the second catches rounding either edge to the nearest bin.
    for (from_hz, to_hz) in [(1000.0, 1500.0), (951.0, 1549.0)] {
        let samples = render(
            SHORT,
            Noise {
                from_hz,
                to_hz,
                ..NOISE
            },
        );
        assert_eq!(samples.len(), 960);
        let per_bin = 10.0_f64.powf(NOISE.level_dbfs_rms / 10.0) / (2.0 * 11.0);
        for k in 0..=samples.len() / 2 {
            let relative = bin_power(&samples, k) / per_bin;
            if (20..=30).contains(&k) {
                assert!(
                    (10.0 * relative.log10()).abs() <= 0.01,
                    "bin {k}: {relative} of expected power"
                );
            } else {
                // Including DC and Nyquist: at least 80 dB below a populated bin.
                assert!(
                    relative <= 1e-8,
                    "bin {k}: unexpected relative power {relative}"
                );
            }
        }
    }
}

#[test]
fn samples_repeat_across_block_sizes_but_change_with_seed() {
    for color in [Color::White, Color::Pink, Color::Brown] {
        let noise = Noise { color, ..NOISE };
        let reference = render(SHORT, noise);
        let smaller_blocks = render(
            Settings {
                block_frames: 127,
                ..SHORT
            },
            noise,
        );
        assert_eq!(reference.len(), smaller_blocks.len());
        for (i, (a, b)) in reference.iter().zip(smaller_blocks).enumerate() {
            assert_eq!(a.to_bits(), b.to_bits(), "{color:?}: sample {i}");
        }
        let changed = render(SHORT, Noise { seed: 43, ..noise });
        assert!(reference != changed, "{color:?}: seed had no effect");
    }
}

#[test]
fn plan_rejects_invalid_bands_levels_and_a_band_between_bins() {
    for noise in [
        Noise {
            from_hz: 21_000.0,
            ..NOISE
        },
        Noise {
            to_hz: 24_001.0,
            ..NOISE
        },
        Noise {
            level_dbfs_rms: 1.0,
            ..NOISE
        },
        Noise {
            level_dbfs_rms: f64::NAN,
            ..NOISE
        },
        Noise {
            from_hz: 1001.0,
            to_hz: 1049.0,
            ..NOISE
        },
    ] {
        assert!(
            Plan::new(SHORT, Probe::Noise(noise)).is_err(),
            "accepted {noise:?}"
        );
    }
}

#[test]
fn over_full_scale_peak_is_an_error_not_clipping_or_attenuation() {
    // Only 1 kHz fits. At 48 samples/cycle even the worst phase has peak
    // >= sqrt(2) * 10^(-1/20) * cos(pi/48) > 1 at -1 dBFS RMS.
    let noise = Noise {
        from_hz: 999.0,
        to_hz: 1001.0,
        level_dbfs_rms: -1.0,
        ..NOISE
    };
    let plan = Plan::new(SHORT, Probe::Noise(noise)).unwrap();
    assert!(plan.stimulus(0).is_err());
}
