//! Local rectangular-window magnitudes. Only compare complete input/output
//! pairs. Bin zero is DC, and the last bin is Nyquist.
use super::{Feature, Kind, MIN_PROMINENCE_DB};
use rustfft::{Fft, num_complex::Complex64};

pub(super) fn gain(fft: &dyn Fft<f64>, x: &[f32], y: &[f32]) -> Vec<Option<f64>> {
    let transform = |samples: &[f32]| {
        let mut z: Vec<_> = samples
            .iter()
            .map(|&s| Complex64::new(f64::from(s), 0.))
            .collect();
        fft.process(&mut z);
        z.truncate(samples.len() / 2 + 1);
        z
    };
    let input = transform(x);
    let threshold = input.iter().map(|z| z.norm()).fold(0., f64::max) * 0.001;
    input
        .iter()
        .zip(transform(y))
        .map(|(a, b)| {
            let reference = a.norm();
            (reference > threshold.max(1e-6))
                .then(|| 20. * (b.norm() / reference).max(1e-6).log10())
        })
        .collect()
}

/// Require support on both flanks within one contiguous excited band.
/// A neighbouring turning point limits the prominence on that side.
pub(super) fn features(gain: &[Option<f64>], bin_hz: f64) -> Vec<Feature> {
    let mut found = Vec::new();
    let mut offset = 0;
    for run in gain.split(Option::is_none) {
        let db = |i: usize| run[i].unwrap();
        let mut turns = vec![0];
        for i in 1..run.len().saturating_sub(1) {
            let a = db(i) - db(i - 1);
            let b = db(i + 1) - db(i);
            if (a > 0. && b <= 0.) || (a < 0. && b >= 0.) {
                turns.push(i);
            }
        }
        turns.push(run.len().saturating_sub(1));
        for w in turns.windows(3) {
            let (l, i, r) = (w[0], w[1], w[2]);
            let prominence_db = (db(l) - db(i)).abs().min((db(r) - db(i)).abs());
            // Include shallow neighbours in the ambiguity check even if
            // they won't qualify for publication or a cycle of their own.
            if i - l < 3 || r - i < 3 || prominence_db < 0.25 {
                continue;
            }
            let kind = if db(l) > db(i) {
                Kind::Notch
            } else {
                Kind::Peak
            };
            // A two-bin tie can straddle the vertex. A longer plateau
            // (e.g. a floor-clipped null) has no localizable extremum.
            // Keep its turn as a boundary for neighbouring features.
            if db(i) == db(i + 1) && (db(i + 2) - db(i)) * (db(i - 1) - db(i)) <= 0. {
                continue;
            }
            // Power, not dB: a simple cancellation has a quadratic minimum.
            let power = |i| 10_f64.powf(db(i) / 10.);
            let a = power(i - 1) - power(i);
            let b = power(i + 1) - power(i);
            let delta = 0.5 * (a - b) / (a + b);
            found.push(Feature {
                kind,
                prominence_db,
                frequency_hz: ((offset + i) as f64 + delta) * bin_hz,
                track: None,
            });
        }
        offset += run.len() + 1;
    }
    found
}

/// Four low notches with intervening peaks. Don't average arbitrary
/// spacings or step over an unexcited frequency to complete the sequence.
pub(super) fn spacing(features: &[Feature], gain: &[Option<f64>], bin_hz: f64) -> Option<f64> {
    let start = features.iter().position(|f| f.kind == Kind::Notch)?;
    let comb = features.get(start..start + 7)?;
    let low = comb[0].frequency_hz;
    let high = comb[6].frequency_hz;
    let step = (high - low) / 3.;
    let bins = (low / bin_hz).floor() as usize..=(high / bin_hz).ceil() as usize;
    if step < 6. * bin_hz || gain[bins].iter().any(Option::is_none) {
        return None;
    }
    for (i, feature) in comb.iter().enumerate() {
        let expected = low + 0.5 * i as f64 * step;
        if feature.prominence_db < MIN_PROMINENCE_DB
            || (feature.kind == Kind::Notch) != i.is_multiple_of(2)
            || (feature.frequency_hz - expected).abs() > 0.05 * step
        {
            return None;
        }
    }
    Some(step)
}
