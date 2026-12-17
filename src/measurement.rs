#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Levels {
    pub peak: f64,
    pub rms: f64,
    pub silent: bool,
    pub peak_dbfs: f64,
    pub rms_dbfs: f64,
    /// Signed mean in linear sample units.
    pub dc_offset: f64,
}

impl Levels {
    /// RMS gain relative to a measured input, undefined for a silent input.
    pub fn rms_gain_db_from(&self, input: &Self) -> Option<f64> {
        input
            .rms_dbfs
            .is_finite()
            .then_some(self.rms_dbfs - input.rms_dbfs)
    }
}

/// Measure an entire channel window, with sample magnitude 1 as full scale.
/// Silence reads as −∞ dBFS. Empty or non-finite windows return `None`.
pub fn measure(samples: &[f32]) -> Option<Levels> {
    measure_f64(samples.iter().copied().map(f64::from))
}

/// Also used for differences, which can exceed the float32 range.
pub(crate) fn measure_f64(samples: impl ExactSizeIterator<Item = f64>) -> Option<Levels> {
    let count = samples.len();
    if count == 0 {
        return None;
    }

    let mut peak = 0.0_f64;
    let mut sum = 0.0;
    let mut sum_squares = 0.0;
    for x in samples {
        if !x.is_finite() {
            return None;
        }
        peak = peak.max(x.abs());
        sum += x;
        sum_squares += x * x;
    }

    let count = count as f64;
    let rms = (sum_squares / count).sqrt();
    Some(Levels {
        peak,
        rms,
        silent: peak == 0.0,
        peak_dbfs: 20.0 * peak.log10(),
        rms_dbfs: 20.0 * rms.log10(),
        dc_offset: sum / count,
    })
}
