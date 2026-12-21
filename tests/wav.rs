#[path = "support/wav.rs"]
mod wav;

use dspr::probe::{Layout, Options, Plan, analyze_channels};
use hound::{SampleFormat, WavSpec};
use std::fs;
use std::path::Path;
use std::process::Command;
use wav::{HASH, PULSES, float, pcm};

const OPTIONS: Options = Options {
    sample_rate_hz: None,
    layout: None,
    block_frames: 512,
    settle_ms: None,
    measure_ms: None,
};

#[test]
fn mono_preserves_float_bits_and_whole_file_at_44100() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mono.wav");
    let values = [-0.0, 1.25, -0.25, 0.0];
    float(&path, 1, &values);
    let plan = Plan::wav(&path, OPTIONS).unwrap();
    assert!(matches!(plan.settings.layout, Layout::Mono));
    assert_eq!(plan.settings.sample_rate_hz, 44100);
    assert_eq!(plan.measurement, 0..4);
    let x = plan.input(0).unwrap();
    assert_eq!(
        x[0].iter().map(|s| s.to_bits()).collect::<Vec<_>>(),
        values.map(f32::to_bits)
    );
    let analysis = analyze_channels(&plan, &x, &x, 0, 0).unwrap();
    let row = &analysis.channels[0];
    assert_eq!(row.gain_db, Some(0.0));
    let y = row.output.unwrap();
    assert_eq!(y.peak, 1.25);
    assert_eq!(y.rms, (1.625_f64 / 4.0).sqrt());
    assert_eq!(y.dc_offset, 0.25);
}

#[test]
fn pcm_identity_covers_every_sample_but_not_the_path_header_or_flush() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pulses.wav");
    pcm(&path, 2, &PULSES);
    let plan = Plan::wav(&path, OPTIONS).unwrap();
    let source = plan.source.as_ref().unwrap();
    assert_eq!(source.frames, 4);
    assert_eq!(source.sample_sha256, HASH);
    let renamed = dir.path().join("moved.wav");
    fs::rename(&path, &renamed).unwrap();
    let other = Plan::wav(
        &renamed,
        Options {
            block_frames: 3,
            ..OPTIONS
        },
    )
    .unwrap();
    assert_eq!(other.source.as_ref().unwrap().sample_sha256, HASH);
    assert_eq!(other.source.unwrap().file_sha256, source.file_sha256);
    let values = PULSES.map(|s| f32::from(s) / 32768.);
    float(&renamed, 2, &values);
    let other = Plan::wav(&renamed, OPTIONS).unwrap().source.unwrap();
    assert_eq!(other.sample_sha256, HASH);
    assert_ne!(other.file_sha256, source.file_sha256);
    let mut changed = PULSES;
    changed[1] = 1;
    pcm(&renamed, 2, &changed);
    assert_ne!(
        Plan::wav(&renamed, OPTIONS)
            .unwrap()
            .source
            .unwrap()
            .sample_sha256,
        HASH
    );
    let x = plan.input(37).unwrap();
    assert_eq!(x, [[0.5, 0., 0., 0.], [0., 0., 0., -0.25]]);
    assert!(plan.input(2_880_000 - 3).is_err());
    let mut altered = x.clone();
    altered[1][1] = -0.0;
    assert!(analyze_channels(&plan, &altered, &x, 0, 0).is_err());
    assert!(analyze_channels(&plan, &x[..1], &x, 0, 0).is_err());
    assert!(analyze_channels(&plan, &x, &x, 37, 0).is_err());
}

#[test]
fn exact_frame_boundaries_round_trip_but_any_extra_time_rounds_up() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("boundary.wav");
    for (sample_rate, frames) in [(50_000, 7), (44_100, 3)] {
        let spec = WavSpec {
            channels: 1,
            sample_rate,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        wav::write(&path, spec, &vec![1_i16; frames]);
        let ms = Plan::wav(&path, OPTIONS).unwrap().settings.measure_ms;
        let options = Options {
            measure_ms: Some(ms),
            ..OPTIONS
        };
        assert_eq!(Plan::wav(&path, options).unwrap().measurement, 0..frames);
        let longer = Options {
            measure_ms: Some(ms.next_up()),
            ..OPTIONS
        };
        assert_eq!(
            Plan::wav(&path, longer).err().unwrap().kind,
            "unavailable_window"
        );

        wav::write(&path, spec, &vec![1_i16; frames * 2]);
        let options = Options {
            settle_ms: Some(ms),
            ..options
        };
        assert_eq!(
            Plan::wav(&path, options).unwrap().measurement,
            frames..2 * frames
        );
    }
}

#[test]
fn window_changes_readings_without_trimming_or_padding_input() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("window.wav");
    pcm(&path, 1, &[i16::MIN, 8192, 8192, i16::MAX]);
    let plan = Plan::wav(
        &path,
        Options {
            settle_ms: Some(0.02),
            measure_ms: Some(0.04),
            ..OPTIONS
        },
    )
    .unwrap();
    assert_eq!(plan.settling, 0..1);
    assert_eq!(plan.measurement, 1..3);
    let x = plan.input(0).unwrap();
    assert_eq!(x[0], [-1., 0.25, 0.25, 32767. / 32768.]);
    let analysis = analyze_channels(&plan, &x, &x, 0, 0).unwrap();
    let y = analysis.channels[0].output.unwrap();
    assert_eq!((y.peak, y.rms, y.dc_offset), (0.25, 0.25, 0.25));
}

fn reject(path: &Path, flags: &[&str], kind: &str) {
    for args in [
        &["measure", "missing.vst3", "wav"][..],
        &["compare", "a.vst3", "b.vst3", "wav"],
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_dspr"))
            .args(args)
            .arg(path)
            .args(flags)
            .arg("--json")
            .output()
            .unwrap();
        let exit = if kind == "non_finite_input" { 1 } else { 2 };
        assert_eq!(result.status.code(), Some(exit), "{result:?}");
        let doc: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(doc["version"], 1);
        assert_eq!(doc["error"]["kind"], kind, "{doc}");
        assert!(doc.get("reference").is_none());
    }
}

#[test]
fn bad_files_and_requests_fail_before_loading_a_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bad.wav");
    reject(&path, &[], "invalid_wav");
    pcm(&path, 2, &PULSES);
    for (flag, value, kind) in [
        ("--layout", "mono", "source_mismatch"),
        ("--sample-rate-hz", "44100", "source_mismatch"),
        ("--settle-ms", "1", "unavailable_window"),
        ("--measure-ms", "0", "invalid_duration"),
        ("--measure-ms", "NaN", "invalid_duration"),
        ("--measure-ms", "0.09", "unavailable_window"),
        ("--fft-length", "4", "usage"),
    ] {
        reject(&path, &[flag, value], kind);
    }
    let original = fs::read(&path).unwrap();
    for offset in [0, 4, 16, 20, 22, 32, 36, 40] {
        let mut corrupt = original.clone();
        corrupt[offset] ^= 1;
        fs::write(&path, corrupt).unwrap();
        reject(&path, &[], "invalid_wav");
    }
    fs::write(&path, &original[..original.len() - 1]).unwrap();
    reject(&path, &[], "invalid_wav");
    pcm(&path, 1, &[]);
    reject(&path, &[], "invalid_wav");
    pcm(&path, 3, &[0; 3]);
    reject(&path, &[], "invalid_wav");
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        float(&path, 1, &[0., 0., bad]);
        reject(&path, &["--measure-ms", "0.02"], "non_finite_input");
    }
    // Invalid requests take precedence over non-finite samples.
    let result = Command::new(env!("CARGO_BIN_EXE_dspr"))
        .args(["compare", "a.vst3", "b.vst3", "wav"])
        .arg(&path)
        .args(["--set-normalized", "Gain=2", "--json"])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
    let doc: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(doc["error"]["kind"], "invalid_parameter");
    reject(&path, &["--layout", "stereo"], "source_mismatch");
    reject(&path, &["--sample-rate-hz", "48000"], "source_mismatch");
    reject(&path, &["--measure-ms", "1"], "unavailable_window");
    fs::File::create(&path)
        .unwrap()
        .set_len(24_000_000)
        .unwrap();
    reject(&path, &[], "frame_budget");
}

#[test]
fn rejects_unsupported_float_metadata_with_the_chunk_id_and_offset() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("float.wav");
    float(&path, 1, &[0.1; 48]);
    let mut bytes = fs::read(&path).unwrap();
    let at = bytes.windows(4).position(|c| c == b"data").unwrap();
    bytes.splice(at..at, *b"fact\x04\0\0\0\x30\0\0\0");
    let size = (bytes.len() - 8) as u32;
    bytes[4..8].copy_from_slice(&size.to_le_bytes());
    fs::write(&path, bytes).unwrap();
    let err = Plan::wav(&path, OPTIONS).unwrap_err();
    assert_eq!(err.kind, "invalid_wav");
    assert!(
        err.message.contains("fact") && err.message.contains(&at.to_string()),
        "{}",
        err.message
    );
}
