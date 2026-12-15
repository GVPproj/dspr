use serde::Serialize;
use std::f64::consts::TAU;

pub const FLOOR_DBFS_PEAK: f64 = -120.0;

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unavailable {
    BelowFloor,
    IllConditioned,
    InvalidAudio,
}

/// Least-squares gain at one frequency on equal, latency-compensated windows.
/// The time origin only rotates the two fitted coefficients, not their magnitude.
pub fn fundamental_gain_db(
    input: &[f32],
    output: &[f32],
    sample_rate_hz: u32,
    frequency_hz: f64,
) -> Result<f64, Unavailable> {
    if input.is_empty() || input.len() != output.len() {
        return Err(Unavailable::InvalidAudio);
    }
    let rate = f64::from(sample_rate_hz);
    if !(frequency_hz > 0.0 && frequency_hz < rate / 2.0) {
        return Err(Unavailable::IllConditioned);
    }
    let step = TAU * frequency_hz / rate;
    let (mut s, mut c, mut ss, mut cc, mut sc) = (0.0, 0.0, 0.0, 0.0, 0.0);
    let mut projections = [[0.0; 3]; 2];
    for (i, (&x, &y)) in input.iter().zip(output).enumerate() {
        let (sin, cos) = (i as f64 * step).sin_cos();
        s += sin;
        c += cos;
        ss += sin * sin;
        cc += cos * cos;
        sc += sin * cos;
        for ([sum, sine, cosine], sample) in projections.iter_mut().zip([x, y]) {
            let value = f64::from(sample);
            *sum += value;
            *sine += value * sin;
            *cosine += value * cos;
        }
    }

    // Eliminate the fitted constant by centering *both* basis columns and
    // the signal. On fractional cycles neither column need have zero mean.
    let n = input.len() as f64;
    ss -= s * s / n;
    cc -= c * c / n;
    sc -= s * c / n;
    let det = ss * cc - sc * sc;
    // Very close to Nyquist the sampled quadratures can be nearly dependent.
    if !det.is_finite() || det <= 1e-12 * n * n {
        return Err(Unavailable::IllConditioned);
    }
    let [input_peak, output_peak] = projections.map(|[sum, sine, cosine]| {
        let a = sine - s * sum / n;
        let b = cosine - c * sum / n;
        (a * cc - b * sc).hypot(b * ss - a * sc) / det
    });
    if !input_peak.is_finite() || !output_peak.is_finite() {
        return Err(Unavailable::InvalidAudio);
    }
    if input_peak.min(output_peak) < crate::signal::amplitude(FLOOR_DBFS_PEAK) {
        return Err(Unavailable::BelowFloor);
    }
    Ok(20.0 * (output_peak / input_peak).log10())
}
