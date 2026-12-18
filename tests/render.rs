#[path = "support/contract.rs"]
mod contract;

use hound::{SampleFormat, WavSpec, WavWriter};
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;

static SCHEMA: LazyLock<jsonschema::Validator> =
    LazyLock::new(|| contract::validator(include_str!("../docs/src/render-v1.schema.json")));

fn render(plugin: &str, input: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_dspr"));
    cmd.args(["render", plugin]).arg(input);
    cmd
}

fn report(cmd: &mut Command, exit: i32) -> Value {
    let result = cmd.arg("--json").output().unwrap();
    assert_eq!(result.status.code(), Some(exit), "{cmd:?}: {result:?}");
    let doc: Value = serde_json::from_slice(&result.stdout).unwrap();
    SCHEMA.validate(&doc).unwrap();
    assert_eq!(doc["version"], 1);
    assert_eq!(doc.get("output").is_some(), exit == 0);
    assert_eq!(doc.get("error").is_some(), exit != 0);
    doc
}

fn float(path: &Path, channels: u16, samples: &[f32]) {
    let mut writer = WavWriter::create(
        path,
        WavSpec {
            channels,
            sample_rate: 44_100,
            bits_per_sample: 32,
            sample_format: SampleFormat::Float,
        },
    )
    .unwrap();
    for &sample in samples {
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
}

#[test]
fn requires_a_new_destination_even_for_aliases_and_dangling_links() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("dry.wav");
    float(&input, 1, &[1.25]);
    let original = fs::read(&input).unwrap();
    let cmd = || render("missing.vst3", &input);
    assert_eq!(report(&mut cmd(), 2)["error"]["kind"], "usage");
    assert_eq!(
        report(cmd().args(["--output", ""]), 2)["error"]["kind"],
        "usage"
    );
    let other = dir.path().join("wet.wav");
    fs::write(&other, b"keep me").unwrap();
    let alias = dir.path().join("alias.wav");
    fs::hard_link(&input, &alias).unwrap();
    let check = |path: &Path| {
        let doc = report(cmd().arg("--output").arg(path), 2);
        assert_eq!(doc["error"]["kind"], "output_exists");
    };
    for path in [&input, &other, &alias, dir.path()] {
        check(path);
    }
    #[cfg(unix)]
    {
        let link = dir.path().join("link.wav");
        let missing = dir.path().join("not-there.wav");
        std::os::unix::fs::symlink(&missing, &link).unwrap();
        check(&link);
        assert_eq!(fs::read_link(link).unwrap(), missing);
        assert!(!missing.exists());
    }
    assert_eq!(fs::read(&input).unwrap(), original);
    assert_eq!(fs::read(&alias).unwrap(), original);
    assert_eq!(fs::read(other).unwrap(), b"keep me");
}

#[test]
fn rejects_invalid_sources_controls_and_analysis_flags_before_loading() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("dry.wav");
    let output = dir.path().join("wet.wav");
    let reject = |flags: &[&str], exit, kind| {
        let doc = report(
            render("missing.vst3", &input)
                .arg("--output")
                .arg(&output)
                .args(flags),
            exit,
        );
        assert_eq!(doc["error"]["kind"], kind, "{doc}");
        assert!(!output.exists());
    };
    fs::write(&input, b"not a WAV").unwrap();
    reject(&[], 2, "invalid_wav");
    float(&input, 1, &[0.0, f32::INFINITY]);
    reject(&[], 1, "non_finite_input");
    float(&input, 1, &[0.25]);
    reject(&["--layout", "stereo"], 2, "source_mismatch");
    reject(&["--sample-rate-hz", "48000"], 2, "source_mismatch");
    reject(&["--set-normalized", "Gain=2"], 2, "invalid_parameter");
    for flag in ["--settle-ms", "--measure-ms", "--artifacts"] {
        reject(&[flag, "1"], 2, "usage");
    }
    #[cfg(not(all(feature = "hosting", target_os = "macos", target_arch = "aarch64")))]
    reject(&[], 2, "no_host");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
