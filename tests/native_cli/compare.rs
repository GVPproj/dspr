use super::*;

#[path = "compare_delay.rs"]
mod delay;
#[path = "compare_distortion.rs"]
mod distortion;
#[path = "compare_grid.rs"]
mod grid;
#[path = "compare_response.rs"]
mod response;
use std::f64::consts::{PI, SQRT_2};
use wav_fixture::{HASH, PULSES, pcm};

const SCHEMA: &str = include_str!("../../docs/src/compare-v1.schema.json");
static COMPARE: LazyLock<Validator> = LazyLock::new(|| contract::validator(SCHEMA));
const CRASH: &str = "target/fixtures/plughost-test-crash-in-process.vst3";

fn pair(candidate: &str) -> Command {
    builds("zero", candidate)
}

fn builds(reference: &str, candidate: &str) -> Command {
    let mut cmd = Command::new(DSPR);
    let fixture = |name: &str| {
        Path::new(env!("CARGO_MANIFEST_DIR")).join(if name.ends_with(".vst3") {
            name.to_owned()
        } else {
            format!("target/fixtures/{name}/plughost-test-delay.vst3")
        })
    };
    cmd.arg("compare")
        .arg(fixture(reference))
        .arg(fixture(candidate));
    cmd
}

fn validated(cmd: &mut Command, exit: i32) -> Value {
    let doc: Value = serde_json::from_str(&run(cmd.arg("--json"), exit)).unwrap();
    COMPARE.validate(&doc).unwrap();
    assert_eq!(doc["version"], 1);
    doc
}

fn series(cmd: &mut Command, exit: i32) -> Value {
    let doc = validated(cmd, exit);
    let points = doc["points"].as_array().unwrap();
    assert_eq!(points.iter().any(|p| p.get("error").is_some()), exit != 0);
    doc
}

fn read(cmd: &mut Command, exit: i32) -> Value {
    let doc = validated(cmd, exit);
    assert_eq!(doc.get("channels").is_some(), exit == 0);
    doc
}

fn close(actual: &Value, expected: f64, tolerance: f64) {
    assert!(
        (actual.as_f64().unwrap() - expected).abs() <= tolerance,
        "{actual} != {expected}"
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn one_tone_distinguishes_gain_and_undeclared_delay_from_declared_latency() {
    // SHA-256 of 528 stereo frames, phase zero, 0.5*sin(2πi/48), packed as <ff.
    const TONE: &str = "b48d1c0f699a5f0611f15747aeda757cf838df042aee211fb469f30f36142c74";
    let tone = |variant| {
        read(
            pair(variant).args([
                "tone",
                "--level-dbfs-peak",
                "-6.020599913279624",
                "--settle-ms",
                "1",
                "--measure-ms",
                "10",
            ]),
            0,
        )
    };
    for (variant, latency) in [("zero", 0), ("delay37", 37)] {
        let doc = tone(variant);
        assert_eq!(doc["candidate"]["latency_frames"], latency);
        for name in ["reference", "candidate"] {
            assert_eq!(doc[name]["sample_sha256"], TONE);
            assert_eq!(doc[name]["frames"], 528);
            assert_eq!(doc[name]["measurement"], json!({"start":48,"end":528}));
        }
        assert_eq!(
            doc["reference"]["plugin"]["binary_sha256"]
                == doc["candidate"]["plugin"]["binary_sha256"],
            variant == "zero"
        );
        for row in doc["channels"].as_array().unwrap() {
            assert_eq!(row["residual"]["peak"], 0.0);
            assert!(row["residual"]["rms_dbfs"].is_null());
        }
    }
    let changed = tone("right-half");
    assert_eq!(changed["channels"][0]["residual"]["silent"], true);
    let right = &changed["channels"][1];
    assert_eq!(right["residual"]["peak"], 0.25);
    close(&right["residual"]["rms"], 0.25 / SQRT_2, 1e-7);
    close(&right["deltas"][5]["value"], -6.0206, 0.01);
    let delayed = tone("hidden37");
    assert_eq!(delayed["candidate"]["latency_frames"], 0);
    for row in delayed["channels"].as_array().unwrap() {
        close(&row["deltas"][3]["value"], 0., 1e-7);
        close(
            &row["residual"]["rms"],
            (PI * 37. / 48.).sin() / SQRT_2,
            1e-7,
        );
    }
    let human = run(pair("right-half").arg("tone"), 0);
    for text in [
        "reference:",
        "candidate:",
        "right: residual peak",
        "RMS",
        "Δgain_db",
    ] {
        assert!(human.contains(text), "{human}");
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn windowed_wav_removes_latency_once_and_retains_partial_nulls() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pulses.wav");
    pcm(&path, 2, &PULSES);
    let doc = read(
        pair("delay37")
            .arg("wav")
            .arg(&path)
            .args(["--window-frames", "3"]),
        0,
    );
    assert_eq!(doc["channels"][1]["residual"]["silent"], true);
    let windows = &doc["windows"];
    assert_eq!(windows["hop_frames"], 3);
    assert_eq!(windows["channels"][1]["first_above_frame"], Value::Null);
    let last = &windows["rows"][1];
    assert_eq!(last["frames"], json!({"start":3, "end":4}));
    assert_eq!(last["partial"], true);
    assert_eq!(last["stereo"]["reference"]["side_mid_ratio"], 1.);
    assert_eq!(last["stereo"]["residual"]["unavailable"], "silent_mid");
    assert_eq!(last["channels"][1]["residual"]["rms"], 0.);
    let mut bad = doc.clone();
    bad["windows"]["rows"][1]["stereo"]["residual"]["side_mid_ratio"] = json!(0);
    assert!(!COMPARE.is_valid(&bad));
}

#[test]
#[ignore = "requires native fixtures"]
fn mapped_modulation_preserves_derivative_edges_and_rejects_low_coverage() {
    let doc = read(
        builds("gain", "level")
            .arg("modulation")
            .args(PAIR)
            .args(HALF),
        0,
    );
    let traces = doc["traces"].as_array().unwrap();
    assert_eq!(traces.len(), 6);
    assert_eq!(traces[0]["metric"], "deviation_hz");
    assert_eq!(traces[0]["rows"][0]["eligible"], false);
    assert_eq!(traces[0]["matched"], traces[0]["eligible"]);
    close(&traces[1]["rows"][1]["reading"]["delta"], -0.03147, 0.00001);
    assert_eq!(traces[2]["metric"], "phase_rad");
    let unavailable = validated(
        pair("delay37").args(["modulation", "--set-normalized", "Gain=0"]),
        2,
    );
    assert_eq!(unavailable["error"]["kind"], "low_coverage");
    let t = &unavailable["traces"][0];
    assert_eq!(t["coverage_ok"], false);
    assert_eq!(t["matched"], 0);
    assert_eq!(t["errors"], Value::Null);
    assert_eq!(
        t["rows"][1]["reading"]["reference_unavailable"],
        "unsupported_phase"
    );
    let mut invalid = unavailable.clone();
    invalid.as_object_mut().unwrap().remove("error");
    assert!(!COMPARE.is_valid(&invalid));
}

#[test]
#[ignore = "requires native fixtures"]
fn motion_compares_peak_only_and_does_not_pass_a_silent_route() {
    let doc = read(pair("hidden37").args(["motion", "--measure-ms", "100"]), 0);
    for t in doc["traces"].as_array().unwrap() {
        assert_eq!(t["metric"], "motion_peak_lag_frames");
        assert_eq!(t["matched"], 2);
        assert_eq!(t["errors"]["median_abs"], 37.);
        assert_eq!(t["errors"]["worst_frame"], 24256);
    }
    let partial = validated(
        pair("hidden37").args(["motion", "--measure-ms", "100", "--input", "right"]),
        2,
    );
    assert_eq!(
        partial["traces"][0]["rows"][0]["reading"]["reference_unavailable"],
        "silent"
    );
    assert_eq!(partial["traces"][1]["input"], "right");
    assert_eq!(partial["traces"][1]["matched"], 2);
    let human = run(
        builds("hidden37", "zero").args(["motion", "--measure-ms", "100"]),
        0,
    );
    assert!(human.contains("Δ -37.000000"), "{human}");
}

#[test]
#[ignore = "requires native fixtures"]
fn motion_spectrum_marker_overlays_the_signed_extreme_after_downsampling() {
    let dir = tempfile::tempdir().unwrap();
    let doc = validated(
        builds("chorus", "flanger")
            .args([
                "motion",
                "--metric",
                "spectrum",
                "--input",
                "left",
                "--output",
                "left",
                "--measure-ms",
                "100",
                "--artifacts",
            ])
            .arg(dir.path()),
        0,
    );
    let worst = &doc["motion_spectrum"]["outputs"][0]["errors"]["worst"];
    assert_eq!(worst["bin"], 128);
    assert_eq!(worst["frame"], 24256);
    close(&worst["delta_db"], -56.904432, 0.001);
    let svg = std::fs::read_to_string(dir.path().join("case-1-compare-motion-left.svg")).unwrap();
    let xml = roxmltree::Document::parse(&svg).unwrap();
    let marker = xml
        .descendants()
        .find(|n| n.attribute("class") == Some("worst"))
        .unwrap();
    assert_eq!(marker.attribute("data-bin"), Some("128"));
    // Bin 128's center is just above the boundary at 32/256 of the
    // frequency axis. The lower edge of the bin is *below* that boundary.
    let blue = xml
        .descendants()
        .filter(|n| n.has_tag_name("rect"))
        .nth(1)
        .unwrap()
        .attribute("fill")
        .unwrap();
    let extreme = xml
        .descendants()
        .find(|n| n.has_tag_name("path") && n.attribute("fill") == Some(blue))
        .unwrap();
    let path = extreme.attribute("d").unwrap();
    assert!(
        path.contains("M0 446h2"),
        "negative extreme not under marker: {path}"
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn motion_spectrum_scores_only_selected_outputs_and_plots_gaps() {
    let args = [
        "motion",
        "--metric",
        "spectrum",
        "--input",
        "left",
        "--measure-ms",
        "100",
        "--band-from-hz",
        "100",
        "--band-to-hz",
        "16000",
    ];
    let doc = validated(pair("delay37").args(args).args(["--output", "left"]), 0);
    let score = &doc["motion_spectrum"];
    assert!(doc.get("traces").is_none() && doc.get("channels").is_none());
    assert_eq!(score["outputs"].as_array().unwrap().len(), 1);
    assert_eq!(score["outputs"][0]["matched"], 1356);
    assert_eq!(score["outputs"][0]["errors"]["rms_db"], 0.);
    assert_eq!(
        doc["candidate"]["motion"]["outputs"][1]["rows"][0]["status"],
        "silent"
    );
    let dir = tempfile::tempdir().unwrap();
    let all = validated(
        pair("delay37")
            .args(args)
            .arg("--artifacts")
            .arg(dir.path()),
        2,
    );
    assert_eq!(all["error"]["kind"], "low_coverage");
    let silent = &all["motion_spectrum"]["outputs"][1];
    assert_eq!(silent["errors"], Value::Null);
    assert_eq!(silent["candidate"]["exclusions"]["silent"], 1356);
    for channel in ["left", "right"] {
        let svg = std::fs::read_to_string(
            dir.path()
                .join(format!("case-1-compare-motion-{channel}.svg")),
        )
        .unwrap();
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let has = |name| {
            xml.descendants()
                .any(|n| n.attribute("class") == Some(name))
        };
        assert_eq!(has("gap"), channel == "right");
        assert_eq!(has("worst"), channel == "left");
        assert!(svg.contains("Hz") && svg.contains("dB") && svg.contains("time (s)"));
    }
    let human = run(pair("delay37").args(args), 2);
    for phrase in [
        "left → right",
        "silent",
        "1356",
        "bins 5–682",
        "worst at frame 24256",
    ] {
        assert!(human.contains(phrase), "{human}");
    }
    let shared = validated(
        pair("right-half").args(["motion", "--metric", "spectrum", "--measure-ms", "100"]),
        0,
    );
    assert_eq!(shared["motion_spectrum"]["input"], "shared");
    close(
        &shared["motion_spectrum"]["outputs"][1]["errors"]["worst"]["delta_db"],
        -6.0206,
        0.001,
    );
    let bad = validated(
        pair("nonfinite").args(["motion", "--metric", "spectrum", "--measure-ms", "100"]),
        1,
    );
    assert_eq!(bad["error"]["kind"], "invalid_audio");
    assert!(bad.get("motion_spectrum").is_none());
}

#[test]
#[ignore = "requires native fixtures"]
fn signed_motion_compares_only_returns_and_keeps_failed_rows() {
    let signed = |reference| {
        let mut cmd = builds(reference, "trail52");
        cmd.args(["motion", "--measure-ms", "100"])
            .args(motion::SIGNED);
        cmd
    };
    let report = validated(&mut signed("lead17"), 0);
    assert_eq!(report["reference"]["latency_frames"], 92);
    assert_eq!(report["candidate"]["latency_frames"], 37);
    for trace in report["traces"].as_array().unwrap() {
        assert_eq!(trace["metric"], "motion_signed_return_lag_frames");
        assert_eq!(trace["matched"], 2);
        let reading = &trace["rows"][0]["reading"];
        assert_eq!(reading["reference"], -17.);
        assert_eq!(reading["candidate"], 52.);
        assert_eq!(reading["delta"], 69.);
    }
    let text = run(&mut signed("lead17"), 0);
    assert!(text.contains("Δ +69."), "{text}");

    let failed = validated(&mut signed("delay37"), 2);
    assert_eq!(failed["error"]["kind"], "low_coverage");
    let trace = &failed["traces"][0];
    assert_eq!(trace["matched"], 0);
    assert_eq!(trace["errors"], Value::Null);
    let reading = &trace["rows"][0]["reading"];
    assert_eq!(reading["reference_unavailable"], "prompt_only");
    assert_eq!(reading["candidate"], 52.);
    let row = &failed["reference"]["motion"]["outputs"][0]["rows"][0];
    assert_eq!(row["signed_return"]["unavailable"], "prompt_only");
    assert_eq!(row["gain_db"].as_array().unwrap().len(), 1025);
    let text = run(&mut signed("delay37"), 2);
    assert!(
        text.contains("prompt_only") && text.contains("exclude prompt"),
        "{text}"
    );
    let invalid = validated(signed("delay37").args(["--metric", "spectrum"]), 2);
    assert_eq!(invalid["error"]["kind"], "invalid_metric");
}

fn signed_trajectory() -> Command {
    let mut cmd = builds("lead17", "trail52");
    cmd.arg("trajectory").args(trajectory::SIGNED_GATE);
    cmd
}

#[test]
#[ignore = "requires native fixtures"]
fn signed_trajectory_compares_lags_after_removing_unequal_latencies() {
    let args = ["--settle-ms", "50", "--measure-ms", "100"];
    let doc = read(signed_trajectory().args(args), 0);
    assert_eq!(doc["reference"]["latency_frames"], 92);
    assert_eq!(doc["candidate"]["latency_frames"], 37);
    assert_eq!(
        doc["reference"]["sample_sha256"],
        doc["candidate"]["sample_sha256"]
    );
    let trace = &doc["traces"][0];
    assert_eq!(trace["metric"], "trajectory_lag_frames");
    assert_eq!(trace["matched"], 15);
    assert_eq!(trace["rows"][0]["frame"], 2912);
    for row in trace["rows"].as_array().unwrap() {
        let reading = &row["reading"];
        close(&reading["reference"], -17., 0.01);
        close(&reading["candidate"], 52., 0.01);
        close(&reading["delta"], 69., 0.01);
    }
    let text = run(signed_trajectory().args(args), 0);
    assert!(text.contains("Δ +69."), "{text}");
}

#[test]
#[ignore = "requires native fixtures"]
fn trajectory_plot_identifies_each_reading_at_its_exact_input_frame() {
    let tmp = tempfile::tempdir().unwrap();
    let (doc, _) = artifacts::capture(
        signed_trajectory().args(["--settle-ms", "2500", "--measure-ms", "100"]),
        tmp.path(),
        0,
        SCHEMA,
    );
    let svg = std::fs::read_to_string(tmp.path().join("case-1-compare-time.svg")).unwrap();
    let plot = roxmltree::Document::parse(&svg).unwrap();
    for row in doc["traces"][0]["rows"].as_array().unwrap() {
        for role in ["reference", "candidate", "delta"] {
            let value = row["reading"][role].as_f64().unwrap();
            let title = format!("Frame {}: {role} {value:+.2} frames", row["frame"]);
            artifacts::assert_title(&plot, &title);
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn trajectory_uses_one_shared_input_and_never_scores_prompt_as_delayed() {
    let args = [
        "trajectory",
        "--seed",
        "73",
        "--input",
        "right",
        "--output",
        "right",
        "--max-lag-frames",
        "96",
        "--residual",
        "--measure-ms",
        "100",
    ];
    let doc = read(builds("hidden37", "hidden37").args(args), 0);
    let t = &doc["traces"][0];
    assert_eq!(t["metric"], "trajectory_lag_frames");
    assert_eq!(t["channel"], "right");
    assert_eq!(
        doc["reference"]["stimulus"]["sample_sha256"],
        doc["reference"]["sample_sha256"]
    );
    assert_eq!(t["matched"], 15);
    assert_eq!(t["errors"]["worst_abs"], 0.);
    close(&t["rows"][0]["reading"]["reference"], 37., 1.);
    assert_eq!(
        doc["reference"]["sample_sha256"],
        doc["candidate"]["sample_sha256"]
    );
    assert_eq!(
        doc["windows"]["rows"][0]["channels"][1]["residual"]["silent"],
        true
    );
    let missing = validated(pair("hidden37").args(args), 2);
    assert_eq!(missing["error"]["kind"], "low_coverage");
    assert_eq!(
        missing["traces"][0]["rows"][0]["reading"]["reference_unavailable"],
        "prompt_only"
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn late_inversion_and_trace_plots_use_measured_rows() {
    let temp = tempfile::tempdir().unwrap();
    let capture = |cmd: &mut Command, name: &str| {
        let dir = temp.path().join(name);
        let (doc, settings) = artifacts::capture(cmd, &dir, 0, SCHEMA);
        assert_eq!(settings["points"].as_array().unwrap().len(), 2);
        let svg = std::fs::read_to_string(dir.join("case-1-compare-time.svg")).unwrap();
        let xml = roxmltree::Document::parse(&svg).unwrap();
        let dots = xml
            .descendants()
            .filter(|n| n.attribute("class") == Some("delta"))
            .map(|n| n.attribute("d").unwrap().matches('M').count())
            .collect::<Vec<_>>();
        (doc, dots)
    };
    let (doc, counts) = capture(
        pair("invert-late").args([
            "tone",
            "--settle-ms",
            "0",
            "--measure-ms",
            "2500",
            "--window-frames",
            "4800",
            "--residual-threshold-dbfs",
            "-40",
        ]),
        "late",
    );
    assert_eq!(counts, [25, 25, 25, 25]); // L, R, mid, side
    let w = &doc["windows"];
    assert_eq!(w["channels"][0]["first_above_frame"], 96000);
    for (i, row) in w["rows"].as_array().unwrap().iter().enumerate() {
        let c = &row["channels"][0];
        if i < 20 {
            assert_eq!(c["residual"]["silent"], true);
        } else {
            close(
                &c["residual"]["rms"],
                2. * c["reference"]["rms"].as_f64().unwrap(),
                1e-10,
            );
        }
    }
    let (_, counts) = capture(
        pair("delay37").args(["modulation", "--measure-ms", "100"]),
        "pitch",
    );
    assert_eq!(counts, [43, 45, 45, 43, 45, 45]); // no deviation dots at the edges
}

#[test]
#[ignore = "requires native fixtures"]
fn rejected_time_plans_never_host_and_bad_pairs_never_get_deltas() {
    let temp = tempfile::tempdir().unwrap();
    let sentinel = temp.path().join("loaded");
    for flags in [
        &["tone", "--window-frames", "0"][..],
        &["tone", "--window-frames", "48", "--hop-frames", "49"],
        &["tone", "--window-frames", "128", "--hop-frames", "1"],
        // At the row limit, 8192 × 524288 is exactly 2^32, not zero work.
        &[
            "tone",
            "--sample-rate-hz",
            "65536",
            "--measure-ms",
            "8000",
            "--window-frames",
            "524288",
            "--hop-frames",
            "64",
        ],
        &[
            "tone",
            "--window-frames",
            "128",
            "--residual-threshold-dbfs",
            "NaN",
        ],
        &["trajectory", "--window-frames", "128"],
    ] {
        let doc = validated(
            pair("zero")
                .env("DSPR_LOAD_SENTINEL", &sentinel)
                .args(flags),
            2,
        );
        assert!(doc.get("reference").is_none());
        assert!(!sentinel.exists());
    }
    let drift = validated(
        builds("gain", "level-drift")
            .arg("modulation")
            .args(PAIR)
            .args(UNITY),
        2,
    );
    assert_eq!(drift["error"]["kind"], "readback_mismatch");
    assert!(drift.get("traces").is_none());
    let bad = validated(
        pair("infinity").args(["tone", "--window-frames", "4800"]),
        1,
    );
    assert_eq!(bad["error"]["kind"], "invalid_audio");
    assert!(bad.get("windows").is_none());
}

#[test]
#[ignore = "requires native fixtures"]
fn wav_aliases_cannot_pass_a_trajectory_self_compare() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("dry.wav");
    // A pass-through effect. At 48 kHz the 128-frame period fits the lag
    // gate exactly. The other file already has a 37-frame offset in R.
    let mut train = vec![0; 4800 * 2];
    train.iter_mut().step_by(2 * 128).for_each(|v| *v = 8192);
    let mut shifted = vec![0; 4800 * 2];
    let mut state = 42_u32;
    for i in 0..4800 {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        shifted[2 * i] = (state >> 16) as i16;
        if i >= 37 {
            shifted[2 * i + 1] = shifted[2 * (i - 37)];
        }
    }
    for (samples, effect, output, min, max, reason) in [
        (&train, "zero", "left", "1", "128", "periodic"),
        // Excluding the true lag must not validate the next repeat (37 + 128).
        (&train, "hidden37", "left", "96", "165", "periodic"),
        (&shifted, "zero", "right", "1", "128", "indistinguishable"),
    ] {
        pcm(&path, 2, samples);
        let doc = validated(
            builds(effect, effect)
                .args(["trajectory", "--wav"])
                .arg(&path)
                .args([
                    "--output",
                    output,
                    "--min-lag-frames",
                    min,
                    "--max-lag-frames",
                    max,
                    "--candidates",
                    "1",
                ]),
            2,
        );
        assert_eq!(doc["error"]["kind"], "low_coverage");
        let trace = &doc["traces"][0];
        assert_eq!(trace["eligible"], 14);
        assert_eq!(trace["matched"], 0);
        assert!(trace["errors"].is_null());
        assert_eq!(trace["rows"][1]["reading"]["reference_unavailable"], reason);
        assert_eq!(doc["channels"][0]["residual"]["silent"], true);
    }
}

fn stereo_noise(path: &Path, frames: usize) {
    let mut state = 0x32A9_u32;
    let samples: Vec<i16> = (0..2 * frames)
        .map(|_| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 16) as i16
        })
        .collect();
    pcm(path, 2, &samples);
}

#[test]
#[ignore = "requires native fixtures"]
fn signed_trajectory_excludes_both_wav_edges_from_the_delta() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("noise.wav");
    // The last 1024-frame window ends exactly at EOF. Neither latency flush is input.
    stereo_noise(&path, 4608);
    let doc = read(signed_trajectory().arg("--wav").arg(&path), 0);
    let trace = &doc["traces"][0];
    assert_eq!(trace["total"], 15);
    assert_eq!(trace["eligible"], 13);
    assert_eq!(trace["matched"], 13);
    for i in [0, 14] {
        let row = &trace["rows"][i];
        assert_eq!(row["eligible"], false);
        let reading = &row["reading"];
        assert_eq!(reading["reference_unavailable"], "truncated");
        assert_eq!(reading["candidate_unavailable"], "truncated");
        assert!(reading["delta"].is_null());
    }
    close(&trace["rows"][1]["reading"]["delta"], 69., 0.01);
}

#[test]
#[ignore = "requires native fixtures"]
fn wav_trajectory_keeps_unsupported_history_separate_from_residual_windows() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("noise.wav");
    stereo_noise(&path, 4800);
    let doc = read(
        builds("hidden37", "hidden37")
            .args(["trajectory", "--wav"])
            .arg(&path)
            .args(["--residual", "--max-lag-frames", "96"]),
        0,
    );
    assert_eq!(doc["reference"]["source"], doc["candidate"]["source"]);
    let t = &doc["traces"][0];
    assert_eq!(t["total"], 15);
    assert_eq!(t["eligible"], 14);
    assert_eq!(t["matched"], 14);
    assert_eq!(
        t["rows"][0]["reading"]["reference_unavailable"],
        "truncated"
    );
    assert_eq!(doc["windows"]["rows"][0]["frames"]["start"], 0);
    assert_eq!(doc["windows"]["rows"][18]["partial"], true);
}

#[test]
#[ignore = "requires native fixtures"]
fn scheduled_comparison_does_not_charge_peer_startup_to_render_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pulses.wav");
    pcm(&path, 2, &PULSES);
    // Slow load spends 5.5 s before processing. The peer still gets its own 5 s render budget.
    let doc = read(
        pair("target/fixtures/plughost-test-slow-load.vst3")
            .arg("wav")
            .arg(&path)
            .args([
                "--startup-timeout-ms",
                "9000",
                "--at",
                "0",
                "normalized:Gain=1",
            ]),
        0,
    );
    assert_eq!(doc["channels"][0]["residual"]["silent"], true);
}

#[test]
#[ignore = "requires native fixtures"]
fn scheduled_comparison_keeps_fixed_control_drift_before_a_later_step() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("constant.wav");
    pcm(&path, 2, &[8192; 2 * 5000]);
    let doc = read(
        builds("level", "level-drift").arg("wav").arg(&path).args([
            "--set-normalized",
            "Level=1",
            "--at",
            "4608",
            "normalized:Level=0.5",
        ]),
        2,
    );
    let control = &doc["candidate"]["parameters"][1];
    assert_eq!(control["effective_normalized"], 1.);
    assert_eq!(control["first_mismatch"]["effective_normalized"], 0.25);
    assert_eq!(control["first_mismatch"]["processed_frames"], 512);
    assert_eq!(doc["candidate"]["schedule"][0]["dispatched_frame"], 4608);
}

#[test]
#[ignore = "requires native fixtures"]
fn scheduled_wav_null_and_deliberately_different_transition_windows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("constant.wav");
    pcm(&path, 2, &[8192; 2 * 216]);
    for candidate in ["pre-gain37", "delay37"] {
        let mut cmd = if candidate == "delay37" {
            pair(candidate)
        } else {
            builds("gain", candidate)
        };
        let doc = read(
            cmd.arg("wav").arg(&path).args([
                "--block-frames",
                "48",
                "--window-frames",
                "48",
                "--settle-ms",
                "1",
                "--at",
                "0",
                "normalized:Gain=0",
                "--at",
                "96",
                "normalized:Gain=1",
                "--at",
                "144",
                "normalized:Gain=0",
            ]),
            0,
        );
        assert_eq!(doc["candidate"]["schedule"][0]["dispatched_frame"], 0);
        assert_eq!(doc["reference"]["schedule"][2]["dispatched_frame"], 144);
        // Only the post-delay gain applies transitions 37 frames earlier in compensated time.
        let peaks: Vec<_> = doc["windows"]["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["channels"][0]["residual"]["peak"].as_f64().unwrap())
            .collect();
        if candidate == "delay37" {
            assert_eq!(peaks, [0.25, 0.25, 0., 0.]);
        } else {
            assert_eq!(peaks, [0.; 4]);
            assert_eq!(doc["channels"][0]["residual"]["silent"], true);
        }
    }
}

const PAIR: [&str; 3] = ["--map", "Gain=25 units", "Level=25 units"];
const UNITY: [&str; 3] = ["--map", "-", "normalized:Output Trim=1"];
const HALF: [&str; 3] = ["--map", "-", "normalized:Output Trim=0.5"];

#[test]
#[ignore = "requires native fixtures"]
fn mapped_schedule_uses_the_initial_pair_and_checks_both_before_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("constant.wav");
    pcm(&path, 2, &[8192; 2 * 144]);
    let step = |target: &str, exit| {
        read(
            builds("gain", "level")
                .arg("wav")
                .arg(&path)
                .args(PAIR)
                .args(UNITY)
                .args([
                    "--block-frames",
                    "64",
                    "--map-at",
                    "64",
                    "Gain=100 units",
                    target,
                ]),
            exit,
        )
    };
    let doc = step("normalized:id:1=1", 0);
    for (side, id) in [("reference", 0), ("candidate", 1)] {
        let event = &doc[side]["schedule"][0];
        assert_eq!(event["id"], id);
        assert_eq!(event["readback"]["display"], "100.000 units");
        assert_eq!(doc[side]["parameters"][id]["display"], "25.000 units");
    }
    // The candidate scales after its 37-frame delay. It changes 37 compensated frames sooner.
    close(
        &doc["channels"][0]["residual"]["rms"],
        0.125 * (37_f64 / 144.).sqrt(),
        1e-12,
    );
    for target in [
        "normalized:Level=0.25",
        "normalized:Output Trim=1",
        "Missing=100 units",
    ] {
        let failed = step(target, 2);
        assert_eq!(
            failed.pointer("/reference/schedule/0/dispatched_frame"),
            Some(&Value::Null),
            "{failed}"
        );
        assert!(failed["reference"].get("channels").is_none());
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn mapped_gain_and_level_cancel_at_different_positions_on_tone_and_wav() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pulses.wav");
    pcm(&path, 2, &PULSES);
    for wav in [false, true] {
        let input = |cmd: &mut Command| {
            if wav {
                cmd.arg("wav").arg(&path).args(["--block-frames", "3"]);
            } else {
                cmd.args([
                    "tone",
                    "--level-dbfs-peak",
                    "-6.020599913279624",
                    "--settle-ms",
                    "1",
                    "--measure-ms",
                    "10",
                ]);
            }
        };
        let mut strict = builds("gain", "level");
        input(&mut strict);
        let failed = read(&mut strict, 2);
        assert_eq!(failed["error"]["kind"], "readback_mismatch");
        assert!(failed.get("control_map").is_none());

        for trim in [UNITY, HALF] {
            let mut cmd = builds("gain", "level");
            cmd.args(PAIR);
            input(&mut cmd);
            let doc = read(cmd.args(trim), 0);
            let a = &doc["reference"];
            let b = &doc["candidate"];
            assert_ne!(a["plugin"]["class_id"], b["plugin"]["class_id"]);
            assert_eq!(a["latency_frames"], 0);
            assert_eq!(b["latency_frames"], 37);
            assert_eq!(a["sample_sha256"], b["sample_sha256"]);
            assert_eq!(a["measurement"], b["measurement"]);
            if wav {
                assert_eq!(a["sample_sha256"], HASH);
                assert_eq!(a["measurement"], json!({"start":0,"end":4}));
            } else {
                assert_eq!(a["measurement"], json!({"start":48,"end":528}));
            }
            let map = &doc["control_map"];
            for (side, id, position, request) in [
                ("reference", 0, 0.5, PAIR[1]),
                ("candidate", 1, 0.25, PAIR[2]),
            ] {
                assert_eq!(
                    map[0][side],
                    json!({"mode":"display","request":request,"id":id,"units":"units"})
                );
                let p = &doc[side]["parameters"][id];
                assert_eq!(p["id"], id);
                assert_eq!(p["setting"]["request"], request);
                assert_eq!(p["setting"]["resolved_normalized"], position);
                assert_eq!(p["effective_normalized"], position);
                assert_eq!(p["display"], "25.000 units");
            }
            assert!(map[1]["reference"].is_null());
            assert_eq!(map[1]["candidate"]["id"], 0);
            assert_eq!(map[1]["candidate"]["mode"], "normalized");
            let gain = if trim == UNITY { 1.0 } else { 0.5 };
            assert_eq!(b["parameters"][0]["effective_normalized"], gain);
            for (i, row) in doc["channels"].as_array().unwrap().iter().enumerate() {
                let r = &row["residual"];
                if trim == UNITY {
                    assert_eq!(r["silent"], true);
                    assert_eq!(r["peak"], 0.);
                } else {
                    // Reference = 0.5 x, candidate = 0.25 x. Right WAV pulse is negative.
                    let peak = if wav && i == 1 { 0.0625 } else { 0.125 };
                    assert_eq!(r["peak"], peak);
                    if wav {
                        assert_eq!(r["rms"], peak / 2.);
                        assert_eq!(r["dc_offset"], if i == 1 { peak / 4. } else { -peak / 4. });
                    } else {
                        close(&r["rms"], peak / SQRT_2, 1e-7);
                    }
                    close(&row["deltas"][5]["value"], -6.0206, 0.01);
                }
            }
        }
    }
    let human = run(
        builds("level", "gain").args([
            "tone",
            "--map",
            "normalized:id:1=0.25",
            "normalized:Gain=0.5",
            "--map",
            "normalized:Output Trim=1",
            "-",
        ]),
        0,
    );
    for text in [
        "map row 1:",
        "pin reference #0",
        "effective 0.25",
        "25.000 units",
        "residual peak 0.000000e0",
    ] {
        assert!(human.contains(text), "{human}");
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn invalid_maps_keep_both_observations_and_never_subtract() {
    for (args, reason) in [
        (&PAIR[..], "unaccounted editable control #0 Output Trim"),
        (
            &["--map", "Gain=25 units", "Missing=25 units"],
            "unknown control",
        ),
        (
            &[
                "--map",
                "Gain=25 units",
                "Level=25 units",
                "--map",
                "-",
                "normalized:id:1=1",
            ],
            "multiple edits for #1",
        ),
        (
            &[
                "--map",
                "normalized:Gain=0.5",
                "normalized:Level=0.5",
                "--map",
                "-",
                "normalized:Output Trim=1",
            ],
            "incompatible displays",
        ),
        (
            &[
                "--map",
                "Gain=25 units",
                "normalized:Output Trim=1",
                "--map",
                "-",
                "Level=25 units",
            ],
            "incompatible displays",
        ),
    ] {
        let doc = read(builds("gain", "level").arg("tone").args(args), 2);
        let error = doc["error"]["message"].as_str().unwrap();
        assert!(error.contains(reason), "{error}");
        assert!(
            error.contains("map row") || error.contains("unaccounted"),
            "{error}"
        );
        assert!(doc["control_map"].is_array());
        assert_eq!(
            doc["reference"]["sample_sha256"],
            doc["candidate"]["sample_sha256"]
        );
        assert_eq!(
            doc["reference"]["parameters"][0]["effective_normalized"],
            0.5
        );
        assert_eq!(doc["candidate"]["parameters"][1]["title"], "Level");
        if reason == "incompatible displays" {
            assert!(doc["candidate"]["channels"].is_array());
            assert!(doc["reference"]["channels"].is_array());
        }
    }

    let doc = read(
        builds("gain", "level-drift")
            .arg("tone")
            .args(PAIR)
            .args(UNITY),
        2,
    );
    assert_eq!(doc["error"]["kind"], "readback_mismatch");
    assert!(
        doc["error"]["message"]
            .as_str()
            .unwrap()
            .contains("candidate: map row 1")
    );
    let level = &doc["candidate"]["parameters"][1];
    assert_eq!(level["effective_normalized"], 0.25);
    assert_eq!(level["first_mismatch"]["effective_normalized"], 0.0625);
    assert_eq!(level["first_mismatch"]["processed_frames"], 512);
    assert!(doc["reference"]["channels"].is_array());
    assert!(doc["candidate"]["channels"].is_array());
}

#[test]
#[ignore = "requires native fixtures"]
fn strict_comparison_rejects_transient_display_drift_even_at_a_stable_position() {
    for edited in [true, false] {
        let mut cmd = builds("level", "level-display-drift");
        cmd.args(["response", "--frequencies-hz", "1000"]);
        if edited {
            cmd.args(["--set-normalized", "Level=0.25"]);
        }
        let doc = series(&mut cmd, 2);
        let point = &doc["points"][0];
        assert_eq!(point["error"]["kind"], "readback_mismatch");
        let message = point["error"]["message"].as_str().unwrap();
        assert!(message.contains("Level") && message.contains("512 processed frames"));
        assert!(point.get("response").is_none());
        assert_eq!(doc["summary"][0]["included"], 0);
        let level = &point["candidate"]["parameters"][1];
        if edited {
            assert_eq!(level["display"], "25.000 units");
            assert_eq!(level["first_mismatch"]["display"], "50.000 units");
            assert_eq!(level["first_mismatch"]["effective_normalized"], 0.25);
        } else {
            assert_eq!(level["display"], "100.000 units");
            assert!(message.contains("200.000 units"));
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn missing_primary_on_finite_audio_outranks_an_independent_non_finite_channel() {
    for (args, kind) in [
        (
            &["distortion", "--levels-dbfs-peak=-130"][..],
            "unavailable_fundamental",
        ),
        (
            &[
                "response",
                "--frequencies-hz",
                "1000",
                "--level-dbfs-peak=-130",
            ],
            "unavailable_gain",
        ),
        (
            &["noise", "--band-from-hz", "0", "--band-to-hz", "40"],
            "unavailable_gain",
        ),
    ] {
        let doc = series(pair("infinity").args(args), 2);
        let point = &doc["points"][0];
        assert_eq!(point["error"]["kind"], kind);
        assert_eq!(point["candidate"]["first_non_finite"]["channel"], "right");
        assert!(point.get("response").is_none());
        assert!(point.get("distortion").is_none());
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn mapped_normalized_edits_reject_display_or_editability_drift_even_if_position_is_stable() {
    for (fixture, reason) in [
        ("level-display-drift", "50.000 units"),
        ("level-readonly", "read-only"),
    ] {
        let doc = read(
            builds("gain", fixture).arg("tone").args(UNITY).args([
                "--map",
                "Gain=25 units",
                "normalized:Level=0.25",
            ]),
            2,
        );
        let message = doc["error"]["message"].as_str().unwrap();
        for fragment in [
            "candidate: map row 2",
            "Level",
            "512 processed frames",
            reason,
        ] {
            assert!(message.contains(fragment), "{message}");
        }
        let level = &doc["candidate"]["parameters"][1];
        assert_eq!(level["effective_normalized"], 0.25);
        assert_eq!(level["display"], "25.000 units");
        if fixture == "level-display-drift" {
            assert_eq!(level["first_mismatch"]["effective_normalized"], 0.25);
            assert_eq!(level["first_mismatch"]["display"], reason);
        }
        assert!(doc["reference"]["channels"].is_array());
        assert!(doc["candidate"]["channels"].is_array());
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn mapped_controls_use_current_units_and_detect_changes_from_later_edits() {
    let pair = ["--map", "Gain=25 units", "normalized:Level=0.25"];
    for (first, second, row, reason) in [
        (HALF, pair, 1, "incompatible displays"),
        (pair, HALF, 0, "units changed"),
    ] {
        let doc = read(
            builds("gain", "level-units")
                .arg("tone")
                .args(first)
                .args(second),
            2,
        );
        assert_eq!(doc["control_map"][row]["candidate"]["units"], "dB");
        assert_eq!(doc["candidate"]["parameters"][1]["display"], "25.000");
        assert_eq!(doc["reference"]["parameters"][0]["display"], "25.000 units");
        let message = doc["error"]["message"].as_str().unwrap();
        assert!(
            message.contains(&format!("map row {}", row + 1)),
            "{message}"
        );
        assert!(message.contains(reason), "{message}");
    }
    // The second edit must resolve against the new unit, not the startup unit.
    let doc = read(
        builds("level-units", "level-units").arg("tone").args([
            "--map",
            "normalized:Output Trim=0.5",
            "-",
            "--map",
            "-",
            "normalized:Output Trim=0.5",
            "--map",
            "normalized:Level=0.25",
            "normalized:Level=0.25",
        ]),
        0,
    );
    assert_eq!(doc["control_map"][2]["reference"]["units"], "dB");
    assert_eq!(doc["control_map"][2]["candidate"]["units"], "dB");
}

#[test]
#[ignore = "requires native fixtures"]
fn explicit_classes_and_shared_controls_are_visible_on_both_sides() {
    let mut cmd = Command::new(DSPR);
    let doc = read(
        cmd.args([
            "compare",
            MULTI,
            MULTI,
            "--reference-class-id",
            DELAY37_ID,
            "--set-normalized",
            "Gain=0.5",
            "tone",
            "--candidate-class-id",
            DELAY37_ID,
        ]),
        0,
    );
    for name in ["reference", "candidate"] {
        assert_eq!(doc[name]["plugin"]["class_id"], DELAY37_ID);
        let editable = doc[name]["editable_ids"].as_array().unwrap();
        assert!(editable.contains(&json!(0))); // Gain
        assert!(!editable.contains(&json!(5))); // Processed frames
        let gain = &doc[name]["parameters"][0];
        assert_eq!(gain["setting"]["request"], "Gain=0.5");
        assert_eq!(gain["effective_normalized"], 0.5);
        close(&doc[name]["channels"][0]["gain_db"], -6.0206, 0.01);
    }
    let drift = read(
        pair("drift").args(["tone", "--set-normalized", "Gain=1"]),
        2,
    );
    assert_eq!(drift["candidate"]["error"]["kind"], "readback_mismatch");
    assert!(drift["candidate"]["parameters"][0]["first_mismatch"].is_object());
    // Drift is transient, and must outrank the infinity even without a request.
    let unedited = read(pair("drift").arg("tone"), 2);
    let candidate = &unedited["candidate"];
    assert_eq!(candidate["parameters"][0]["effective_normalized"], 1.0);
    assert!(candidate["parameters"][0].get("setting").is_none());
    assert_eq!(candidate["error"]["kind"], "readback_mismatch");
    assert!(
        candidate["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Gain")
    );
    assert!(candidate["first_non_finite"].is_object());
    let mismatch = read(pair("lowpass").arg("tone"), 2);
    assert_eq!(mismatch["error"]["kind"], "readback_mismatch");
    let failure = read(
        Command::new(DSPR).args(["compare", CRASH, MULTI, "tone"]),
        3,
    );
    assert_eq!(failure["reference"]["error"]["kind"], "helper_crashed");
    assert_eq!(failure["candidate"]["error"]["kind"], "ambiguous_class");
}

#[test]
#[ignore = "requires native fixtures"]
fn wav_is_read_once_even_if_the_first_plugin_replaces_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.wav");
    for block in ["3", "512"] {
        for variant in ["delay37", "right-half"] {
            pcm(&path, 2, &PULSES);
            // bundleEntry overwrites this path before the first render begins.
            let doc = read(
                pair(variant)
                    .current_dir(dir.path())
                    .env("DSPR_LOAD_SENTINEL", &path)
                    .arg("wav")
                    .arg(&path)
                    .args(["--block-frames", block]),
                0,
            );
            assert_eq!(std::fs::read(&path).unwrap(), b"loaded\n");
            assert_eq!(doc["reference"]["source"], doc["candidate"]["source"]);
            for name in ["reference", "candidate"] {
                assert_eq!(doc[name]["sample_sha256"], HASH);
                assert_eq!(doc[name]["source"]["sample_sha256"], HASH);
                assert_eq!(doc[name]["channels"][0]["input"]["peak"], 0.5);
                assert_eq!(doc[name]["channels"][1]["input"]["dc_offset"], -0.0625);
            }
            assert_eq!(doc["channels"][0]["residual"]["silent"], true);
            let residual = &doc["channels"][1]["residual"];
            if variant == "delay37" {
                assert_eq!(residual["silent"], true);
            } else {
                assert_eq!(residual["peak"], 0.125);
                assert_eq!(residual["rms"], 0.0625);
                assert_eq!(residual["dc_offset"], 0.03125);
            }
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn evidence_preserves_the_window_and_only_records_nonfinite_audio() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.wav");
    pcm(&path, 2, &PULSES);
    let (doc, settings) = artifacts::capture(
        pair("right-half")
            .arg("wav")
            .arg(&path)
            .args(["--measure-ms", "0.0625"]),
        &dir.path().join("window"),
        0,
        SCHEMA,
    );
    assert_eq!(doc["channels"][1]["residual"]["silent"], true);
    assert!(doc["channels"][1]["deltas"][5]["value"].is_null());
    assert_eq!(doc["artifacts"]["audio"], json!([]));
    for (i, side) in ["reference", "candidate"].into_iter().enumerate() {
        let point = &settings["points"][i];
        assert_eq!(point["plugin"], doc[side]["plugin"]);
        assert_eq!(point["source"]["sample_sha256"], HASH);
        assert_eq!(point["source"]["frames"], 4);
        assert_eq!(point["measurement"], json!({"start":0,"end":3}));
    }
    let (bad, _) = artifacts::capture(
        pair("nonfinite").arg("wav").arg(&path),
        &dir.path().join("bad"),
        1,
        SCHEMA,
    );
    assert_eq!(bad["artifacts"]["audio"][0]["point_index"], 2);
    assert_eq!(bad["error"]["kind"], "invalid_audio");
    assert!(bad.get("channels").is_none());
    let (failed, settings) = artifacts::capture(
        pair(CRASH)
            .arg("wav")
            .arg(&path)
            .args(["--set-normalized", "Gain=0.5"]),
        &dir.path().join("crash"),
        3,
        SCHEMA,
    );
    assert!(failed.get("channels").is_none());
    let crashed = &failed["candidate"];
    assert_eq!(crashed["sample_sha256"], HASH);
    assert_eq!(
        crashed["plugin"]["bundle"],
        std::fs::canonicalize(CRASH).unwrap().to_str().unwrap()
    );
    assert_ne!(
        crashed["plugin"]["binary_sha256"],
        failed["reference"]["plugin"]["binary_sha256"]
    );
    assert_eq!(crashed["parameters"][0]["effective_normalized"], 0.5);
    assert!(crashed.get("channels").is_none());
    let point = &settings["points"][1];
    assert_eq!(point["plugin"], crashed["plugin"]);
    assert_eq!(point["rendered"], false);
    assert_eq!(point["parameters"], crashed["parameters"]);
    assert_eq!(failed["reference"]["sample_sha256"], HASH);
    assert_eq!(failed["candidate"]["error"]["kind"], "helper_crashed");
}
