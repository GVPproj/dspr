use hound::{Sample, SampleFormat, WavSpec, WavWriter};
use std::path::Path;

pub fn pcm(path: &Path, channels: u16, samples: &[i16]) {
    write(
        path,
        WavSpec {
            channels,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        },
        samples,
    );
}

pub fn float(path: &Path, channels: u16, samples: &[f32]) {
    write(
        path,
        WavSpec {
            channels,
            sample_rate: 44_100,
            bits_per_sample: 32,
            sample_format: SampleFormat::Float,
        },
        samples,
    );
}

pub fn write<T: Sample + Copy>(path: &Path, spec: WavSpec, samples: &[T]) {
    let mut writer = WavWriter::create(path, spec).unwrap();
    for sample in samples {
        writer.write_sample(*sample).unwrap();
    }
    writer.finalize().unwrap();
}

// +0.5 on the first left frame, −0.25 on the last right frame.
pub const PULSES: [i16; 8] = [16384, 0, 0, 0, 0, 0, 0, -8192];
// SHA-256 of struct.pack('<8f', .5, 0, 0, 0, 0, 0, 0, -.25).
pub const HASH: &str = "728f888c823ea97b1922f9c8b9425ab139565afcbbc804745d3fa770b5691075";
