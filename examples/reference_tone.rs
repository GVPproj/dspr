//! Run `cargo run --example reference_tone` to measure one second of a 1 kHz
//! sine at 48 kHz. Each reading uses the full 48,000-sample buffer.
//!
//! See `docs/src/gain.md` for the checked readings and their interpretation.

use dspr::measurement::measure;
use dspr::signal::{apply_gain, reference_tone};

fn main() {
    let samples = reference_tone();
    let input = measure(&samples).expect("valid reference tone");
    println!(
        "Input:  {} dBFS peak, {} dBFS RMS",
        input.peak_dbfs, input.rms_dbfs
    );

    for gain_db in [0.0, -6.0] {
        let rendered = apply_gain(&samples, gain_db);
        let output = measure(&rendered).expect("valid output");
        let gain = output.rms_gain_db_from(&input).expect("non-silent input");
        println!(
            "Output: {} dBFS peak, {} dBFS RMS, {gain} dB RMS gain",
            output.peak_dbfs, output.rms_dbfs
        );
    }
}
