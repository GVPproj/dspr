//! Run `cargo run --example reference_tone` to measure one second of a 1 kHz
//! sine at 48 kHz. Each reading uses the full 48,000-sample buffer.
//!
//! Reference readings rounded to two decimal places:
//!
//! ```text
//! Input:  -18.00 dBFS peak, -21.01 dBFS RMS
//! Output: -18.00 dBFS peak, -21.01 dBFS RMS, 0.00 dB RMS gain
//! Output: -24.00 dBFS peak, -27.01 dBFS RMS, -6.00 dB RMS gain
//! ```
//!
//! RMS gain is the difference between output and input RMS in dBFS.
//! Halving the samples would give −6.02 dB, not −6.00 dB.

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
