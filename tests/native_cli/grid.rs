use super::*;
use std::f64::consts::TAU;
use std::fs;
use std::io::{BufRead, BufReader};
use std::process::Stdio;

const EQ: &str = "target/fixtures/eq/plughost-test-delay.vst3";
const AXES: [&str; 4] = [
    "--axis",
    "normalized:Gain=1,0.5",
    "--axis",
    "Frequency=1000 Hz,5000 Hz",
];
const NOISE: [&str; 8] = [
    "--window",
    "hann",
    "--overlap-frames",
    "2400",
    "--band-from-hz",
    "990",
    "--band-to-hz",
    "1010",
];

fn grid(cmd: &mut Command, exit: i32) -> (Value, String) {
    static SCHEMA: LazyLock<Validator> =
        LazyLock::new(|| contract::validator(include_str!("../../docs/src/grid-v1.schema.json")));
    let result = output(cmd.arg("--json"), exit);
    let doc: Value = serde_json::from_slice(&result.stdout).unwrap();
    SCHEMA.validate(&doc).unwrap();
    if doc.get("error").is_none() {
        assert_eq!(doc["exit_code"], exit);
    }
    (doc, String::from_utf8(result.stderr).unwrap())
}

#[test]
#[ignore = "requires native fixtures"]
fn scalar_rows_share_one_verified_carrier_and_keep_missing_readings_explicit() {
    let (doc, log) = grid(
        Command::new(DSPR).args([
            "grid",
            VST37,
            "--axis",
            "normalized:Gain=0.5,0",
            "--scalar",
            "pitch-hz,pitch-cents,gain-db",
        ]),
        0,
    );
    assert_eq!(log.matches("exit 0").count(), 2);
    assert_eq!(doc["experiment"]["probe"]["type"], "modulation");
    assert!(doc["experiment"].get("fft").is_none());
    assert_eq!(
        doc["columns"],
        json!([
            "point_index",
            "channel",
            "metric",
            "value",
            "unavailable",
            "effective_normalized"
        ])
    );
    let rows = doc["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 12);
    for (i, channel) in ["left", "right"].into_iter().enumerate() {
        for (j, metric) in ["pitch_hz", "pitch_cents", "gain_db"]
            .into_iter()
            .enumerate()
        {
            let row = &rows[3 * i + j];
            let expected = if j == 2 { -6.020599913 } else { 0. };
            assert!((row[3].as_f64().unwrap() - expected).abs() < 1e-8);
            assert_eq!(row, &json!([1, channel, metric, row[3], null, [0.5]]));
            let reason = if j == 2 {
                "silent_output"
            } else {
                "no_deviation"
            };
            assert_eq!(
                rows[6 + 3 * i + j],
                json!([2, channel, metric, null, reason, [0.]])
            );
        }
    }
    let schema = contract::validator(include_str!("../../docs/src/grid-v1.schema.json"));
    for (path, bad) in [
        ("/rows/0/5/0", json!(1.1)),
        ("/rows/6/3", json!(0.)),
        ("/rows/6/4", json!("silent_output")),
        (
            "/points/0/observation/channels/0/pitch/valid_fraction",
            json!(0.9),
        ),
        ("/experiment/scalars/0", json!("frequency_depth_hz")),
    ] {
        let mut invalid = doc.clone();
        *invalid.pointer_mut(path).unwrap() = bad;
        assert!(!schema.is_valid(&invalid), "accepted {path}");
    }
    assert_eq!(doc["points"][0]["observation"]["latency_frames"], 37);
    assert_eq!(
        doc["points"][0]["observation"]["channels"][0]["pitch"]["valid_points"],
        243
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn scalar_table_shows_stable_readings_and_why_a_pitch_is_missing() {
    let text = run(
        Command::new(DSPR).args([
            "grid",
            VST37,
            "--axis",
            "normalized:Gain=0.5,0",
            "--scalar",
            "pitch-cents,gain-db",
        ]),
        0,
    );
    for term in [
        "+0.00000 cents",
        "-6.02060 dB",
        "no supported deviations",
        "silent output",
    ] {
        assert!(text.contains(term), "{text}");
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn scalar_resume_preserves_the_full_trace_and_rejects_a_different_carrier() {
    let dir = tempfile::tempdir().unwrap();
    let command = |hz: &str| {
        let mut cmd = Command::new(DSPR);
        cmd.args([
            "grid",
            VST37,
            "--axis",
            "normalized:Gain=1",
            "--scalar",
            "pitch-cents",
            "--frequency-hz",
            hz,
            "--checkpoint",
        ])
        .arg(dir.path());
        cmd
    };
    let (fresh, _) = grid(&mut command("997"), 0);
    let point: Value =
        serde_json::from_slice(&fs::read(dir.path().join("point-1.json")).unwrap()).unwrap();
    assert_eq!(point["data"]["id"], fresh["points"][0]["id"]);
    let capture = &point["data"]["modulation"];
    assert_eq!(capture["removed_frames"], 37);
    assert_eq!(capture["outputs"][0]["points"][0]["frame"], 24240);
    assert_eq!(
        capture["outputs"][1]["pitch"]["stable"]["cents"],
        fresh["rows"][1][3]
    );
    let (resumed, log) = grid(command("997").arg("--resume"), 0);
    assert!(log.contains("reused"));
    assert_eq!(fresh, resumed);
    assert_eq!(
        grid(command("1000").arg("--resume"), 2).0["error"]["kind"],
        "invalid_checkpoint"
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn gain_by_frequency_matches_four_independent_renders_and_the_filter_equation() {
    let empty = tempfile::tempdir().unwrap();
    let (doc, log) = grid(
        Command::new(DSPR)
            .current_dir(empty.path())
            .arg("grid")
            .arg(Path::new(EQ).canonicalize().unwrap())
            .args(AXES)
            .args(NOISE)
            .args(["--jobs", "2"]),
        0,
    );
    assert_eq!(fs::read_dir(empty.path()).unwrap().count(), 0);
    assert_eq!(log.matches("exit 0").count(), 4);
    assert_eq!(doc["points"].as_array().unwrap().len(), 4);
    assert_eq!(
        doc["experiment"]["fft"]["frames"],
        json!({"start":24000,"end":48000})
    );
    let mut rows = doc["rows"].as_array().unwrap().iter();
    let mut ids = std::collections::HashSet::new();
    for (i, (gain, frequency)) in [(1., 1000.), (1., 5000.), (0.5, 1000.), (0.5, 5000.)]
        .into_iter()
        .enumerate()
    {
        let gain_request = format!("Gain={gain}");
        let frequency_request = format!("Frequency={frequency} Hz");
        let mut single: Value = serde_json::from_str(&run(
            Command::new(DSPR)
                .args([
                    "measure",
                    EQ,
                    "noise",
                    "--set-normalized",
                    &gain_request,
                    "--set",
                    &frequency_request,
                    "--json",
                ])
                .args(NOISE),
            0,
        ))
        .unwrap();
        for field in [
            "plugin",
            "tool_version",
            "host_version",
            "settings",
            "settling",
            "measurement",
            "probe",
            "stimulus",
            "fft",
        ] {
            assert_eq!(doc["experiment"][field], single[field], "{field}");
        }
        let point = &doc["points"][i];
        assert_eq!(point["index"], i + 1);
        assert!(ids.insert(&point["id"]));
        assert_eq!(
            point["requests"],
            json!([{"mode":"normalized","request":gain_request},{"mode":"display","request":frequency_request}])
        );
        // Grid also records the declared unit, even for normalized edits.
        single["parameters"][0]["setting"]["units"] = Value::Null;
        single["parameters"][1]["setting"]["units"] = json!("Hz");
        for field in [
            "parameters",
            "latency_frames",
            "channels",
            "first_non_finite",
        ] {
            assert_eq!(point["observation"][field], single[field], "{field}");
        }
        assert_eq!(
            point["observation"]["estimator"],
            single["spectrum"]["estimator"]
        );
        for output in single["spectrum"]["outputs"].as_array().unwrap() {
            for b in output["response"].as_array().unwrap() {
                let row = rows.next().unwrap();
                assert_eq!(
                    *row,
                    json!([
                        i + 1,
                        output["channel"],
                        b["bin"],
                        b["frequency_hz"],
                        b["real"],
                        b["imaginary"],
                        b["gain_db"],
                        b["coherence"],
                        b["unavailable"]
                    ])
                );
                // 48 kHz white noise, seed 42 at -18 dBFS RMS. Nine overlapping
                // Hann segments. H(z) = gain * (1-p) / (1-p z^-1).
                if b["bin"] == 100 {
                    let p = (-TAU * frequency / 48000.).exp();
                    let (sin, cos) = (TAU / 48.).sin_cos();
                    let (a, b) = (1. - p * cos, p * sin);
                    let scale = gain * (1. - p) / (a * a + b * b);
                    assert!((row[4].as_f64().unwrap() - a * scale).abs() < 0.005);
                    assert!((row[5].as_f64().unwrap() + b * scale).abs() < 0.005);
                    assert!(
                        (row[6].as_f64().unwrap() - 20. * (scale * a.hypot(b)).log10()).abs()
                            < 0.05
                    );
                    assert!(row[7].as_f64().unwrap() > 0.999);
                }
            }
        }
    }
    assert!(rows.next().is_none());
}

#[test]
#[ignore = "requires native fixtures"]
fn interrupt_after_first_publication_resume_and_reject_incompatible_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let mut child = std::process::Command::new(DSPR)
        .args(["grid", EQ])
        .args(AXES)
        .args(NOISE)
        .arg("--checkpoint")
        .arg(dir)
        .arg("--json")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut log = BufReader::new(child.stderr.take().unwrap()).lines();
    assert!(log.any(|line| line.unwrap().contains("grid 1/4: exit 0")));
    child.kill().unwrap();
    child.wait().unwrap();
    let first = dir.join("point-1.json");
    let last = dir.join("point-4.json");
    let original = fs::read(&first).unwrap();
    assert!(!last.exists());
    let resume = |flags: &[&str], exit| {
        grid(
            Command::new(DSPR)
                .args(["grid", EQ])
                .args(AXES)
                .args(NOISE)
                .args(["--resume", "--jobs", "2", "--checkpoint"])
                .arg(dir)
                .args(flags),
            exit,
        )
    };
    let (resumed, log) = resume(&[], 0);
    assert!(log.contains("grid 1/4: reused"));
    assert!(log.contains("grid 4/4: exit 0"));
    assert_eq!(fs::read(&first).unwrap(), original);
    let saved: Value = serde_json::from_slice(&original).unwrap();
    assert_eq!(saved["data"]["id"], resumed["points"][0]["id"]);
    assert_eq!(
        saved["data"]["spectrum"]["outputs"][0]["response"][1]["real"],
        resumed["rows"][1][4]
    );
    let (fresh, _) = grid(
        Command::new(DSPR).args(["grid", EQ]).args(AXES).args(NOISE),
        0,
    );
    assert_eq!(resumed, fresh);
    for flags in [["--seed", "43"], ["--fft-length", "4000"]] {
        assert_eq!(resume(&flags, 2).0["error"]["kind"], "invalid_checkpoint");
    }
    // A missing early point must not run before a swapped or corrupt later
    // point is rejected. The swapped record still has a correct checksum.
    fs::remove_file(&first).unwrap();
    fs::write(&last, &original).unwrap();
    assert_eq!(resume(&[], 2).0["error"]["kind"], "invalid_checkpoint");
    assert!(!first.exists());
    let damaged =
        String::from_utf8(original)
            .unwrap()
            .replacen("\"exit_code\":0", "\"exit_code\":3", 1);
    fs::write(&last, damaged).unwrap();
    assert!(
        resume(&[], 2).0["error"]["message"]
            .as_str()
            .unwrap()
            .contains("checksum")
    );
    assert!(!first.exists());
}

#[test]
#[ignore = "requires native fixtures"]
fn later_axes_use_the_editability_and_units_after_earlier_edits() {
    let dir = tempfile::tempdir().unwrap();
    let command = || {
        let mut cmd = Command::new(DSPR);
        cmd.args([
            "grid",
            "target/fixtures/level-gated/plughost-test-delay.vst3",
            "--axis",
            "normalized:Output Trim=1,0.5,0.25",
            "--axis",
            "normalized:Level=0.25",
            "--band-to-hz",
            "20",
            "--checkpoint",
        ])
        .arg(dir.path());
        cmd
    };
    let (doc, _) = grid(&mut command(), 2);
    let points = &doc["points"];
    assert_eq!(points[0]["error"]["kind"], "invalid_parameter");
    assert!(
        points[0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("read-only")
    );
    for (i, units) in [(1, "dB"), (2, "units")] {
        assert_eq!(points[i]["exit_code"], 0);
        let level = parameter(&points[i]["observation"]["parameters"], 1);
        assert_eq!(level["display"], "25.000");
        assert_eq!(level["setting"]["units"], units);
    }
    assert_eq!(doc["rows"].as_array().unwrap().len(), 12);
    assert_eq!(doc["rows"][0][0], 2);
    assert_eq!(doc["rows"][6][0], 3);
    let (resumed, log) = grid(command().arg("--resume"), 2);
    assert_eq!(resumed, doc);
    assert_eq!(log.matches("reused").count(), 2);
}

#[test]
#[ignore = "requires native fixtures"]
fn human_output_reports_invalid_audio_even_when_control_drift_wins() {
    let result = output(
        Command::new(DSPR).args([
            "grid",
            "target/fixtures/drift/plughost-test-delay.vst3",
            "--axis",
            "Gain=25 units",
            "--band-to-hz",
            "20",
        ]),
        2,
    );
    let log = String::from_utf8(result.stderr).unwrap();
    assert!(log.contains("readback_mismatch"), "{log}");
    assert!(
        log.contains("non-finite sample on right at raw frame 487"),
        "{log}"
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn resume_distinguishes_missing_manifest_from_io_failure() {
    let temp = tempfile::tempdir().unwrap();
    for (path, exit, kind) in [
        (temp.path().join("absent"), 2, "invalid_checkpoint"),
        (temp.path().join("x".repeat(300)), 3, "checkpoint_io"),
    ] {
        let (doc, _) = grid(
            Command::new(DSPR)
                .args([
                    "grid",
                    EQ,
                    "--axis",
                    "normalized:Gain=1",
                    "--resume",
                    "--checkpoint",
                ])
                .arg(path),
            exit,
        );
        assert_eq!(doc["error"]["kind"], kind);
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn resume_checks_settings_class_and_in_place_rebuild_even_after_a_complete_run() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let bundle = install_delay_fixture(&temp, VST);
    let save = |plugin: &Path, name: &str, axis: &str, flags: &[&str], exit| {
        grid(
            Command::new(DSPR)
                .arg("grid")
                .arg(plugin)
                .args(["--axis", axis, "--band-to-hz", "30", "--checkpoint"])
                .arg(root.join(name))
                .args(flags),
            exit,
        )
        .0
    };
    let axis = "normalized:Gain=1";
    save(&bundle, "build", axis, &[], 0);
    assert_eq!(
        save(&bundle, "build", "normalized:Gain=0.5", &["--resume"], 2)["error"]["kind"],
        "invalid_checkpoint"
    );
    install_delay_fixture(&temp, VST37);
    assert_eq!(
        save(&bundle, "build", axis, &["--resume"], 2)["error"]["kind"],
        "invalid_checkpoint"
    );
    let multi = Path::new(MULTI);
    save(multi, "class", axis, &["--class-id", DELAY37_ID], 0);
    let other = ["--class-id", "706C7567686F737444656C6179000101", "--resume"];
    assert_eq!(
        save(multi, "class", axis, &other, 2)["error"]["kind"],
        "invalid_checkpoint"
    );
}

#[test]
#[ignore = "requires native fixtures"]
fn failed_points_never_become_success_rows_or_resume_hits() {
    let temp = tempfile::tempdir().unwrap();
    let command = || {
        let mut cmd = Command::new(DSPR);
        cmd.args([
            "grid",
            EQ,
            "--axis",
            "Frequency=1000 Hz,bad,5000 Hz",
            "--band-to-hz",
            "20",
            "--checkpoint",
        ])
        .arg(temp.path());
        cmd
    };
    let (doc, log) = grid(&mut command(), 2);
    assert_eq!(log.matches("exit 2").count(), 1);
    assert_eq!(doc["points"][1]["error"]["kind"], "invalid_parameter");
    assert_eq!(doc["points"][2]["exit_code"], 0);
    assert_eq!(doc["rows"].as_array().unwrap().len(), 12);
    assert_eq!(
        doc["rows"][6],
        json!([
            3,
            "left",
            0,
            0.0,
            null,
            null,
            null,
            null,
            "outside_source_band"
        ])
    );
    // A restart must be deliberate. A plain rerun cannot replace the evidence.
    assert_eq!(
        grid(&mut command(), 2).0["error"]["kind"],
        "invalid_checkpoint"
    );
    let (retried, log) = grid(command().arg("--resume"), 2);
    assert_eq!(doc, retried);
    assert_eq!(log.matches("reused").count(), 2);
    assert_eq!(log.matches("retrying").count(), 1);
    assert_eq!(log.matches("exit 2").count(), 2);
}

#[test]
#[ignore = "requires native fixtures"]
fn invalid_audio_and_helper_death_keep_their_own_evidence_and_highest_exit() {
    for (plugin, code) in [
        ("target/fixtures/nonfinite/plughost-test-delay.vst3", 1),
        ("target/fixtures/plughost-test-crash-in-process.vst3", 3),
    ] {
        let (doc, _) = grid(
            Command::new(DSPR).args([
                "grid",
                plugin,
                "--axis",
                "Gain=25 units,bad",
                "--band-to-hz",
                "30",
            ]),
            code.max(2),
        );
        assert_eq!(doc["points"][0]["exit_code"], code);
        assert_eq!(doc["points"][1]["exit_code"], 2);
        assert_eq!(doc["rows"], json!([]));
        let observation = &doc["points"][0]["observation"];
        assert_eq!(
            parameter(&observation["parameters"], 0)["effective_normalized"],
            0.5
        );
        if code == 1 {
            assert_eq!(observation["first_non_finite"]["raw_frame"], 0);
        } else {
            assert!(observation.get("channels").is_none());
        }
    }
}

#[test]
#[ignore = "requires native fixtures"]
fn stable_pitch_grid_distinguishes_a_detune_plateau_from_a_changed_setting() {
    let (doc, _) = grid(
        Command::new(DSPR).args([
            "grid",
            "target/fixtures/shift/plughost-test-delay.vst3",
            "--axis",
            "normalized:Detune=1,0.95,0.8",
            "--scalar",
            "pitch-hz",
        ]),
        0,
    );
    for (i, target) in [5., -5., 5., -5., 4., -4.].iter().enumerate() {
        let row = &doc["rows"][i];
        assert!((row[3].as_f64().unwrap() - target).abs() < 0.01);
        assert_eq!(row[5], json!([([1.0, 0.95, 0.8][i / 2])]));
    }
}
