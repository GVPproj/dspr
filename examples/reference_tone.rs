//! Measure one second of a 1 kHz sine at 48 kHz. Use `--rounded` for the handbook.

use dspr::measurement::measure;
use dspr::signal::{apply_gain, reference_tone};

fn main() {
    let rounded = std::env::args().any(|arg| arg == "--rounded");
    let db = |value: f64| {
        if rounded {
            format!("{value:.2}")
        } else {
            value.to_string()
        }
    };
    let samples = reference_tone();
    let input = measure(&samples).expect("valid reference tone");
    println!(
        "Input:  {} dBFS peak, {} dBFS RMS",
        db(input.peak_dbfs),
        db(input.rms_dbfs)
    );

    for gain_db in [0.0, -6.0] {
        let rendered = apply_gain(&samples, gain_db);
        let output = measure(&rendered).expect("valid output");
        let gain = output.rms_gain_db_from(&input).expect("non-silent input");
        println!(
            "Output: {} dBFS peak, {} dBFS RMS, {} dB RMS gain",
            db(output.peak_dbfs),
            db(output.rms_dbfs),
            db(gain)
        );
    }
}
