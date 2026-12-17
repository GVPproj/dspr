use dspr::measurement::measure;
use dspr::probe::{Layout, Plan, Probe, Settings, analyze};
use dspr::spectrum::{Options, Spectrum, Trace, Window};

fn fft() -> Options {
    Options {
        fft_length: 4800,
        window: Window::Rectangular,
        overlap_frames: 0,
        band_from_hz: 0.0,
        band_to_hz: None,
    }
}

fn plan(options: Options, hz: f64) -> Plan {
    Plan::new(
        Settings {
            sample_rate_hz: 48_000,
            layout: Layout::Stereo,
            block_frames: 512,
            settle_ms: 0.0,
            measure_ms: 1000.0,
        },
        Probe::Tone {
            frequency_hz: hz,
            level_dbfs_peak: -18.0,
        },
    )
    .unwrap()
    .with_fft(options)
    .unwrap()
}

fn spectrum(plan: &Plan, input: &[f32]) -> Spectrum {
    let mut delayed = vec![0.99; 37];
    delayed.extend(input.iter().map(|&s| s * 0.5));
    // A fault even in the latency prefix invalidates just this output channel.
    let mut bad = delayed.clone();
    bad[0] = f32::NAN;
    let a = analyze(plan, input, &[delayed, bad], 37, 0).unwrap();
    assert_eq!(a.first_non_finite.unwrap().frame, -37);
    let result = a.spectrum.unwrap();
    assert!(result.outputs[1].spectrum.is_none());
    result
}

fn close(db: Option<f64>, expected: f64) {
    assert!(
        (db.unwrap() - expected).abs() < 0.01,
        "{db:?} vs {expected}"
    );
}

fn integrated(trace: &Trace, spacing: f64) -> f64 {
    trace
        .bins
        .iter()
        .filter_map(|b| b.density_dbfs_per_hz)
        .map(|db| 10.0_f64.powf(db / 10.0) * spacing)
        .sum()
}

#[test]
fn reference_tone_recovers_bin_amplitude_density_and_rms_after_one_latency_shift() {
    let input = dspr::signal::reference_tone();
    for (length, k) in [(4800, 100), (9600, 200)] {
        let p = plan(
            Options {
                fft_length: length,
                ..fft()
            },
            1000.0,
        );
        let grid = p.fft.as_ref().unwrap();
        assert_eq!(grid.frames, 0..48_000);
        assert_eq!(grid.segments, 48_000 / length);
        let s = spectrum(&p, &input);
        for (trace, gain) in [
            (&s.input, 0.0),
            (s.outputs[0].spectrum.as_ref().unwrap(), -6.0206),
        ] {
            let bin = &trace.bins[k];
            assert_eq!((bin.bin, bin.frequency_hz), (k, 1000.0));
            close(bin.peak_dbfs, -18.0 + gain);
            close(
                bin.density_dbfs_per_hz,
                -21.0103 + gain - 10.0 * grid.bin_spacing_hz.log10(),
            );
            close(trace.band_rms_dbfs, -21.0103 + gain);
        }
    }
}

#[test]
fn off_bin_power_spreads_but_still_integrates_to_time_domain_mean_square() {
    let p = plan(fft(), 1005.0);
    let input = p.stimulus(0).unwrap();
    let trace = spectrum(&p, &input).input;
    for k in [100, 101] {
        assert!((-22.1..-21.8).contains(&trace.bins[k].peak_dbfs.unwrap()));
    }
    let power = measure(&input).unwrap().rms.powi(2);
    assert!((integrated(&trace, 10.0) - power).abs() < 1e-12);
}

#[test]
fn periodic_hann_folds_a_centered_tone_into_three_bins_and_omits_incomplete_segments() {
    let mut p = plan(fft(), 1000.0);
    p.measurement = 13..47_999;
    let p = p
        .with_fft(Options {
            window: Window::Hann,
            overlap_frames: 2400,
            band_from_hz: 990.0,
            band_to_hz: Some(1010.0),
            ..fft()
        })
        .unwrap();
    let grid = p.fft.as_ref().unwrap();
    assert_eq!(grid.frames, 13..45_613);
    assert_eq!(grid.segments, 18);
    assert_eq!((grid.coherent_gain, grid.noise_bandwidth_hz), (0.5, 15.0));
    let mut input = p.stimulus(0).unwrap();
    input[..13].fill(1.0);
    input[45_613..].fill(-1.0);
    let trace = spectrum(&p, &input).input;
    assert_eq!(trace.bins.len(), 3);
    assert_eq!(trace.bins[0].bin, 99);
    for (bin, peak) in trace.bins.iter().zip([-24.0206, -18.0, -24.0206]) {
        close(bin.peak_dbfs, peak);
    }
    close(
        trace.bins[1].density_dbfs_per_hz,
        -21.0103 - 10.0 * 15.0_f64.log10(),
    );
    close(trace.band_rms_dbfs, -21.0103);
}

#[test]
fn dc_and_nyquist_are_not_doubled_and_unequal_segments_average_as_power() {
    let p = plan(fft(), 1000.0);
    let mut input = vec![0.0; 48_000];
    for pair in input[..24_000].chunks_mut(2) {
        // DC = 0.5 and Nyquist = 0.25, followed by five silent segments.
        pair.copy_from_slice(&[0.75, 0.25]);
    }
    let trace = spectrum(&p, &input).input;
    close(trace.bins[0].peak_dbfs, -9.0309);
    close(trace.bins[2400].peak_dbfs, -15.0515);
    assert!((integrated(&trace, 10.0) - 0.15625).abs() < 1e-12);
    input.fill(0.0);
    let zero = spectrum(&p, &input).input;
    assert!(zero.band_rms_dbfs.is_none());
    assert!(
        zero.bins
            .iter()
            .all(|b| b.peak_dbfs.is_none() && b.density_dbfs_per_hz.is_none())
    );
}
