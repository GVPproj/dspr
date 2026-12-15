use std::f64::consts::TAU;

pub(crate) fn amplitude(db: f64) -> f64 {
    10.0_f64.powf(db / 20.0)
}

/// One second of a phase-zero 1 kHz sine at 48 kHz and −18 dBFS peak.
pub fn reference_tone() -> Vec<f32> {
    sine(48_000, 48_000, 1_000.0, -18.0)
}

pub(crate) fn sine(frames: usize, rate: u32, frequency: f64, level_dbfs_peak: f64) -> Vec<f32> {
    let radians_per_sample = TAU * frequency / f64::from(rate);
    let peak = amplitude(level_dbfs_peak);
    (0..frames)
        .map(|i| (peak * (i as f64 * radians_per_sample).sin()) as f32)
        .collect()
}

/// Apply a constant gain without clipping the output.
pub fn apply_gain(samples: &[f32], gain_db: f64) -> Vec<f32> {
    let multiplier = amplitude(gain_db) as f32;
    samples.iter().map(|sample| sample * multiplier).collect()
}
