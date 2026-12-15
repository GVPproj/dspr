use dspr::measurement::measure;
use dspr::signal::{apply_gain, reference_tone};

fn assert_db(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= 0.01,
        "expected {expected} ± 0.01 dB, got {actual}"
    );
}

#[test]
fn one_second_of_phase_zero_1_khz_at_48_khz() {
    let samples = reference_tone();
    assert_eq!(samples.len(), 48_000);
    // Each of the 1,000 cycles starts at zero and reaches both extrema.
    for cycle in samples.as_chunks::<48>().0 {
        assert!(cycle[0].abs() < 1e-6);
        assert!((cycle[12] - 0.12589254).abs() < 1e-6);
        assert!(cycle[24].abs() < 1e-6);
        assert!((cycle[36] + 0.12589254).abs() < 1e-6);
        assert!((cycle[47] + 0.016432274).abs() < 1e-6);
    }
    let input = measure(&samples).unwrap();
    assert_db(input.peak_dbfs, -18.0);
    assert_db(input.rms_dbfs, -21.01);
    assert!(input.dc_offset.abs() <= 0.00001);
}

#[test]
fn unity_and_minus_six_db_over_the_full_buffer() {
    let samples = reference_tone();
    let input = measure(&samples).unwrap();
    for (gain, peak, rms) in [(0.0, -18.0, -21.01), (-6.0, -24.0, -27.01)] {
        let output = measure(&apply_gain(&samples, gain)).unwrap();
        assert_db(output.peak_dbfs, peak);
        assert_db(output.rms_dbfs, rms);
        assert_db(output.rms_gain_db_from(&input).unwrap(), gain);
    }
}

#[test]
fn muting_half_the_output_reduces_rms_gain_but_not_peak() {
    let samples = reference_tone();
    let input = measure(&samples).unwrap();
    let mut rendered = apply_gain(&samples, -6.0);
    rendered[24_000..].fill(0.0);
    let output = measure(&rendered).unwrap();
    assert_db(output.peak_dbfs, -24.0);
    assert_db(output.rms_gain_db_from(&input).unwrap(), -9.01);
}

#[test]
fn negative_impulse_has_unsigned_peak_and_signed_dc() {
    let levels = measure(&[-1.0, 0.0, 0.0, 0.0]).unwrap();
    assert_db(levels.peak_dbfs, 0.0);
    assert_db(levels.rms_dbfs, -6.02);
    assert_eq!(levels.dc_offset, -0.25);
}

#[test]
fn invalid_windows_and_gain_from_silence_are_unavailable() {
    assert!(measure(&[]).is_none());
    assert!(measure(&[1.0, f32::NAN]).is_none());
    assert!(measure(&[f32::INFINITY]).is_none());
    let silence = measure(&[0.0]).unwrap();
    let output = measure(&[1.0]).unwrap();
    assert!(output.rms_gain_db_from(&silence).is_none());
}
