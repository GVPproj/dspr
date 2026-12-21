//! Descriptive evidence only. A cluster need not represent a single echo.
use serde::Serialize;
use std::ops::Range;

#[derive(Debug, Serialize)]
pub struct Cluster {
    /// First through last crossing (exclusive end), in compensated input time.
    pub gate: Range<usize>,
    pub width_frames: usize,
    pub peak_frame: usize,
    /// Signed peak divided by the actual stimulus sample.
    pub strength: f64,
    pub centroid_frame: f64,
    /// Sum of squared linear samples, including any subthreshold interior.
    pub energy: f64,
    pub ambiguous: bool,
}

impl Cluster {
    pub(crate) fn measure(
        start: usize,
        samples: &[f32],
        peak_frame: usize,
        strength: f64,
        ambiguous: bool,
    ) -> Self {
        // Both detectors provide at least one finite, nonzero crossing.
        let mut energy = 0.;
        let mut moment = 0.;
        for (i, &sample) in samples.iter().enumerate() {
            let power = f64::from(sample).powi(2);
            energy += power;
            moment += i as f64 * power;
        }
        Self {
            gate: start..start + samples.len(),
            width_frames: samples.len(),
            peak_frame,
            strength,
            centroid_frame: start as f64 + moment / energy,
            energy,
            ambiguous,
        }
    }
}
