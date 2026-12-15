use std::f64::consts::TAU;

fn amplitude(db: f64) -> f64 {
    10.0_f64.powf(db / 20.0)
}

/// One second of a phase-zero 1 kHz sine at 48 kHz and −18 dBFS peak.
pub fn reference_tone() -> Vec<f32> {
    const SAMPLE_RATE: u32 = 48_000;
    let radians_per_sample = TAU * 1_000.0 / f64::from(SAMPLE_RATE);
    let peak = amplitude(-18.0);
    (0..SAMPLE_RATE)
        .map(|i| (peak * (f64::from(i) * radians_per_sample).sin()) as f32)
        .collect()
}

/// Apply a constant gain without clipping the output.
pub fn apply_gain(samples: &[f32], gain_db: f64) -> Vec<f32> {
    let multiplier = amplitude(gain_db) as f32;
    samples.iter().map(|sample| sample * multiplier).collect()
}
