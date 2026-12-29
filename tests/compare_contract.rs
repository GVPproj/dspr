//! Validate compare v1 as a consumer, without a plugin or host.
#[path = "support/contract.rs"]
mod contract;

use dspr::probe::Layout;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::LazyLock;

static COMPARE: LazyLock<jsonschema::Validator> =
    LazyLock::new(|| contract::validator(include_str!("../docs/src/compare-v1.schema.json")));

fn remove(object: &mut Value, key: &str) -> Value {
    object.as_object_mut().unwrap().remove(key).unwrap()
}

fn artifacts() -> Value {
    json!({"report": "report.json", "settings": "settings.json", "audio": []})
}

fn reject_mutations(report: &Value, mutations: &[(&str, Value)]) {
    for (path, value) in mutations {
        let mut bad = report.clone();
        *bad.pointer_mut(path).unwrap() = value.clone();
        assert!(!COMPARE.is_valid(&bad), "accepted invalid {path}");
    }
}

fn reject_missing(report: &Value, paths: &[&str]) {
    contract::reject_missing(&COMPARE, report, paths)
}

fn reject_extra(report: &Value, fields: &[(&str, Value)]) {
    for (path, value) in fields {
        let mut bad = report.clone();
        let (parent, key) = path.rsplit_once('/').unwrap();
        let fields = bad.pointer_mut(parent).unwrap().as_object_mut().unwrap();
        assert!(fields.insert(key.into(), value.clone()).is_none());
        assert!(!COMPARE.is_valid(&bad), "accepted extra {path}");
    }
}

fn recipe_side(recipe: &str) -> Value {
    let mut report: Value = serde_json::from_str(recipe).unwrap();
    let mut side = report["results"][0]["points"][0]["observation"].take();
    remove(&mut side, "version");
    side["frames"] = side["measurement"]["end"].clone();
    side["editable_ids"] = json!([0]);
    side["sample_sha256"] = json!("ab".repeat(32));
    side
}

fn tone() -> Value {
    let side = recipe_side(include_str!("../docs/src/recipes/response/report.json"));
    let exact_null = |channel: &str| {
        json!({"channel": channel, "residual": {
            "peak": 0, "rms": 0, "dc_offset": 0, "silent": true, "peak_dbfs": null, "rms_dbfs": null
        }, "deltas": [
            {"metric": "peak", "unit": "linear", "value": 0},
            {"metric": "rms", "unit": "linear", "value": 0},
            {"metric": "peak_dbfs", "unit": "dB", "value": 0},
            {"metric": "rms_dbfs", "unit": "dB", "value": 0},
            {"metric": "dc_offset", "unit": "linear", "value": 0},
            {"metric": "gain_db", "unit": "dB", "value": 0}
        ]})
    };
    json!({"version": 1, "reference": side, "candidate": side,
        "channels": [exact_null("left"), exact_null("right")]})
}

#[test]
fn motion_spectrum_contract_keeps_silent_routes_and_null_statistics() {
    use dspr::compare::spectrum::{self, Band};
    use dspr::motion::{Motion, Options};
    use dspr::probe::{Plan, Probe, Settings, analyze_channels};
    let plan = Plan::new(
        Settings {
            sample_rate_hz: 8000,
            block_frames: 128,
            settle_ms: 0.,
            measure_ms: 32.,
            layout: Layout::Stereo,
        },
        Probe::Motion(Motion {
            window_frames: 256,
            level_dbfs_peak: -12.,
        }),
    )
    .unwrap()
    .with_motion(Options {
        input: Some(dspr::delay::Side::Left),
        ..Default::default()
    })
    .unwrap();
    let input = plan.input(0).unwrap();
    let a = analyze_channels(&plan, &input, &input, 0, 0).unwrap();
    let mut side = tone()["reference"].take();
    for fields in [json!(plan), json!(a)] {
        side.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
    }
    side["frames"] = json!(256);
    let score = spectrum::compare(&plan, Band::default(), &a, &a).unwrap();
    let report = json!({"version":1,"reference":side,"candidate":side,"motion_spectrum":score,"error":score.error().unwrap()});
    COMPARE.validate(&report).unwrap();
    reject_missing(
        &report,
        &[
            "/error",
            "/motion_spectrum/version",
            "/motion_spectrum/outputs/0/windows/0/frame",
            "/motion_spectrum/outputs/1/errors",
            "/motion_spectrum/outputs/1/reference/exclusions",
            "/reference/motion",
        ],
    );
    reject_mutations(
        &report,
        &[
            ("/motion_spectrum/outputs/0/errors/worst/bin", json!(-1)),
            (
                "/motion_spectrum/outputs/1/errors",
                report["motion_spectrum"]["outputs"][0]["errors"].clone(),
            ),
            ("/motion_spectrum/weighting", json!("equal_windows")),
            ("/motion_spectrum/input", json!("shared")),
            ("/candidate/motion/input", json!("right")),
        ],
    );
    let mut plotted = report.clone();
    plotted["artifacts"] = artifacts();
    plotted["artifacts"]["plots"] = json!([
        {"case_index":1,"svg":"case-1-compare-motion-left.svg"},
        {"case_index":1,"svg":"case-1-compare-motion-right.svg"}
    ]);
    COMPARE.validate(&plotted).unwrap();
    reject_mutations(
        &plotted,
        &[(
            "/artifacts/plots/0/svg",
            json!("case-1-compare-motion-mono.svg"),
        )],
    );
    reject_extra(
        &report,
        &[
            ("/channels", tone()["channels"].clone()),
            ("/motion_spectrum/outputs/0/windows/0/deltas", json!([])),
        ],
    );
}

#[test]
fn delay_contract_preserves_rejected_packets_separately_from_gates() {
    use dspr::delay::{Delay, Options};
    use dspr::probe::{Settings, analyze_channels};
    let plans = Delay {
        offset_frames: 0,
        amplitude: 0.5,
        threshold: 0.001,
    }
    .plans(Settings {
        sample_rate_hz: 48000,
        layout: Layout::Stereo,
        block_frames: 127,
        settle_ms: 0.,
        measure_ms: 10.,
    })
    .unwrap();
    let mut points = vec![];
    for plan in plans {
        let plan = plan
            .with_delay_details(Options {
                gates: ["left:left:90:180", "right:left:90:180"]
                    .map(|s| s.parse().unwrap())
                    .into(),
                ..Default::default()
            })
            .unwrap();
        let mut output = vec![vec![0.; 480]; 2];
        output[0][100] = 0.25;
        output[0][101] = -0.125;
        let analysis = analyze_channels(&plan, &plan.input(0).unwrap(), &output, 0, 0).unwrap();
        let capture = analysis.delay.as_ref().unwrap();
        let delay = dspr::compare::compare_delay(capture, capture, 0).unwrap();
        let mut side = tone()["reference"].take();
        for data in [json!(plan), json!(analysis)] {
            side.as_object_mut()
                .unwrap()
                .extend(data.as_object().unwrap().clone());
        }
        side["frames"] = json!(480);
        side["latency_frames"] = json!(0);
        points.push(json!({"reference":side,"candidate":side,"delay":delay,"error":{"kind":"low_coverage","message":"unresolved"}}));
    }
    let doc = json!({"version":1,"comparison":"delay","lag_tolerance_frames":0,"points":points});
    COMPARE.validate(&doc).unwrap();
    // Current producers emit support on both sides. Earlier v1 gates omitted it.
    let mut legacy = doc.clone();
    for point in legacy["points"].as_array_mut().unwrap() {
        for side in ["reference", "candidate"] {
            let gate = &mut point[side]["delay"]["details"]["gates"][0];
            let support = gate.as_object_mut().unwrap().remove("support").unwrap();
            assert!(support.is_object());
        }
    }
    COMPARE.validate(&legacy).unwrap();
    reject_missing(
        &doc,
        &[
            "/points/0/error",
            "/lag_tolerance_frames",
            "/points/0/reference/delay/details",
            "/points/0/delay/gates/0/low_db/delta",
            "/points/0/candidate/delay/details/gates/0/support/high/magnitude",
        ],
    );
    reject_mutations(
        &doc,
        &[
            (
                "/points/0/delay/paths/0/events/0/delta",
                json!({"lag_frames":0,"peak":0,"polarity_changed":false,"peak_gain_db":0,"low_db":0,"high_db":0}),
            ),
            (
                "/points/0/delay/paths/0/events/0/reference/unavailable",
                json!("made_up"),
            ),
            ("/points/0/delay/gates/0/energy/reference", json!(0.)),
            (
                "/points/0/reference/delay/details/gates/0/support",
                Value::Null,
            ),
            (
                "/points/0/candidate/delay/details/gates/0/support/floor_source",
                json!("unknown"),
            ),
            (
                "/points/0/reference/delay/details/gates/0/support/floor",
                json!(0.),
            ),
            (
                "/points/0/candidate/delay/details/gates/0/support/high/frequency_hz",
                json!(0.),
            ),
            (
                "/points/0/reference/delay/details/gates/0/support/low/magnitude",
                json!(-1.),
            ),
            ("/points/1/delay/paths/0/channel", json!("right")),
            ("/points/0/delay/paths", Value::Null),
            (
                "/points/0/delay/paths",
                json!([
                    doc["points"][0]["delay"]["paths"][0],
                    doc["points"][0]["delay"]["paths"][1],
                    doc["points"][0]["delay"]["paths"][1]
                ]),
            ),
        ],
    );
}

#[test]
fn stereo_null_requires_complete_observations_and_ordered_results() {
    let report = tone();
    COMPARE.validate(&report).unwrap();
    reject_mutations(
        &report,
        &[
            ("/version", json!(2)),
            ("/reference/probe", json!({"type": "silence"})),
            ("/reference/sample_sha256", json!("AB".repeat(32))),
            ("/candidate/sample_sha256", json!("abc")),
            ("/candidate/frames", json!(0)),
            ("/candidate/editable_ids", json!([0, 0])),
            ("/reference/editable_ids", json!(["0"])),
            ("/channels/0/deltas/0/value", Value::Null),
            ("/channels/0/deltas/1/value", Value::Null),
            ("/channels/0/deltas/4/value", Value::Null),
            ("/candidate/settings/layout", json!("mono")),
            ("/reference/channels/1/channel", json!("left")),
            ("/channels/0/channel", json!("right")),
            ("/channels/0/residual/peak_dbfs", json!(0)),
            ("/channels/0/residual/rms", json!(0.01)),
            ("/channels/1/deltas/2/unit", json!("dBFS")),
            ("/channels/1/deltas/4/metric", json!("rms")),
            ("/channels/1/deltas/5/value", json!("0")),
        ],
    );
    for (key, value) in [("version", json!(1)), ("artifacts", artifacts())] {
        let mut bad = report.clone();
        bad["candidate"][key] = value;
        assert!(!COMPARE.is_valid(&bad), "accepted nested {key}");
    }
    reject_missing(
        &report,
        &[
            "/candidate",
            "/channels",
            "/reference/plugin",
            "/reference/frames",
            "/reference/sample_sha256",
            "/candidate/editable_ids",
            "/channels/0/deltas/0/value",
        ],
    );
    for path in ["/channels", "/channels/1/deltas"] {
        let mut bad = report.clone();
        bad.pointer_mut(path).unwrap().as_array_mut().unwrap().pop();
        assert!(!COMPARE.is_valid(&bad), "accepted short {path}");
    }
}

#[test]
fn window_contract_preserves_stereo_nulls_and_forbids_spurious_crossings() {
    let mut doc = tone();
    let silent = &doc["channels"][0]["residual"];
    let levels = &doc["reference"]["channels"][0]["output"];
    let summary = |channel| json!({"channel":channel,"first_above_frame":null,"worst_frame":24000,"worst_rms":0});
    let channel =
        |name| json!({"channel":name,"reference":levels,"candidate":levels,"residual":silent});
    let mid = json!({"mid":levels,"side":silent,"side_mid_ratio":0,"unavailable":null});
    doc["windows"] = json!({
        "window_frames":24000,"hop_frames":24000,"residual_threshold_dbfs":-60,"stereo_unavailable":null,
        "channels":[summary("left"),summary("right")],
        "rows":[{"frames":doc["reference"]["measurement"],"partial":false,
            "channels":[channel("left"),channel("right")],
            "stereo":{"reference":mid,"candidate":mid,
                "residual":{"mid":silent,"side":silent,"side_mid_ratio":null,"unavailable":"silent_mid"}}
        }]
    });
    COMPARE.validate(&doc).unwrap();
    reject_mutations(
        &doc,
        &[
            ("/windows/channels/0/first_above_frame", json!(24000)),
            ("/windows/rows/0/stereo", Value::Null),
            ("/windows/rows/0/stereo/reference/side_mid_ratio", json!(1)),
            ("/windows/rows/0/channels/1/channel", json!("left")),
        ],
    );
    reject_missing(
        &doc,
        &[
            "/windows/rows/0/partial",
            "/windows/rows/0/stereo/residual/unavailable",
        ],
    );
}

#[test]
fn signed_motion_comparison_cannot_substitute_peak_lags_or_drop_packet_evidence() {
    use dspr::compare::compare_traces;
    use dspr::motion::{Motion, Options};
    use dspr::probe::{Plan, Probe, Settings, analyze};

    let plan = Plan::new(
        Settings {
            sample_rate_hz: 8000,
            block_frames: 128,
            layout: Layout::Stereo,
            settle_ms: 0.,
            measure_ms: 32.,
        },
        Probe::Motion(Motion {
            window_frames: 256,
            level_dbfs_peak: -12.,
        }),
    )
    .unwrap()
    .with_motion(Options {
        min_lag_frames: Some(0),
        max_lag_frames: Some(96),
        exclude_prompt_frames: Some(4),
        ..Default::default()
    })
    .unwrap();
    let input = plan.stimulus(0).unwrap();
    let mut wet = input.clone();
    wet[84] = -0.5 * input[32];
    let a = analyze(&plan, &input, &[wet.clone(), wet], 0, 0).unwrap();
    let mut report = tone();
    let side = &mut report["reference"];
    for fields in [json!(plan), json!(a)] {
        side.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
    }
    side["frames"] = json!(input.len());
    report["candidate"] = report["reference"].clone();
    report["traces"] = json!(compare_traces(&a, &a).unwrap());
    COMPARE.validate(&report).unwrap();
    reject_missing(
        &report,
        &[
            "/candidate/motion/return_gate",
            "/reference/motion/outputs/0/rows/0/signed_return/packets",
        ],
    );
    reject_mutations(
        &report,
        &[
            ("/traces/0/metric", json!("motion_peak_lag_frames")),
            ("/traces/1/rows/0/reading/reference", json!(0)),
        ],
    );
}

#[test]
fn modulation_requires_shared_input_on_every_trace() {
    use dspr::compare::compare_traces;
    use dspr::modulation::Modulation;
    use dspr::probe::{Plan, Probe, Settings, analyze};

    let plan = Plan::new(
        Settings {
            sample_rate_hz: 8000,
            block_frames: 128,
            layout: Layout::Stereo,
            settle_ms: 0.,
            measure_ms: 20.,
        },
        Probe::Modulation(Modulation {
            frequency_hz: 1000.,
            level_dbfs_peak: -18.,
        }),
    )
    .unwrap();
    let input = plan.stimulus(0).unwrap();
    let outputs = vec![input.clone(); 2];
    let analysis = analyze(&plan, &input, &outputs, 0, 0).unwrap();
    let traces = compare_traces(&analysis, &analysis).unwrap();
    let mut report = tone();
    let side = &mut report["reference"];
    for fields in [json!(plan), json!(analysis)] {
        side.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
    }
    side["frames"] = json!(input.len());
    report["candidate"] = report["reference"].clone();
    report["traces"] = json!(traces);
    COMPARE.validate(&report).unwrap();
    for (i, trace) in traces.iter().enumerate() {
        let path = format!("/traces/{i}/input");
        reject_mutations(&report, &[(&path, json!(trace.channel))]);
    }
}

fn gain_endpoint() -> Value {
    json!({"mode":"normalized", "request":"Gain=1", "id":0, "units":"units"})
}

// Joining map endpoints to each side's editable IDs is a consumer check, not a schema constraint.
fn map_covers_controls(pair: &Value) -> bool {
    let rows = pair["control_map"].as_array().unwrap();
    ["reference", "candidate"].into_iter().all(|role| {
        let ids = pair[role]["editable_ids"].as_array().unwrap();
        let mut remaining: HashSet<_> = ids.iter().collect();
        rows.iter()
            .all(|row| row[role].is_null() || remaining.remove(&row[role]["id"]))
            && remaining.is_empty()
    })
}

#[test]
fn mapped_reports_distinguish_pins_from_unresolved_edits() {
    let mut report = tone();
    let gain = gain_endpoint();
    report["candidate"]["editable_ids"] = json!([0, 1]);
    report["candidate"]["parameters"].as_array_mut().unwrap().push(json!({
        "id":1, "title":"Trim", "effective_normalized":1.0, "display":null,
        "setting":{"mode":"normalized", "request":"Trim=1", "resolved_normalized":1.0, "quantized":false}
    }));
    let trim = json!({"mode":"normalized", "request":"Trim=1", "id":1, "units":null});
    report["control_map"] = json!([
        {"reference":gain, "candidate":gain},
        {"reference":null, "candidate":trim}
    ]);
    COMPARE.validate(&report).unwrap();
    assert!(map_covers_controls(&report));
    reject_mutations(
        &report,
        &[
            ("/control_map", json!([])),
            ("/control_map/0/reference/id", json!(-1)),
            ("/control_map/0/reference/mode", json!("auto")),
            ("/control_map/0/reference/units", json!(1)),
            ("/control_map/1/candidate", Value::Null),
            ("/control_map/1/candidate/request", json!("")),
        ],
    );
    report["control_map"][1]["candidate"]["id"] = Value::Null;
    assert!(!COMPARE.is_valid(&report));
    remove(&mut report, "channels");
    report["error"] = json!({"kind":"invalid_parameter","message":"map row 2: unknown Trim"});
    COMPARE.validate(&report).unwrap();
    remove(&mut report["control_map"][1], "reference");
    assert!(!COMPARE.is_valid(&report));
}

fn wav() -> Value {
    let mut report = tone();
    for name in ["reference", "candidate"] {
        let side = &mut report[name];
        side["probe"] = json!({"type": "wav"});
        side["frames"] = json!(96000);
        side["source"] = json!({"format": "float32", "frames": 96000, "encoding": "float32_le_interleaved",
            "file_sha256": "cd".repeat(32), "sample_sha256": side["sample_sha256"]});
    }
    report
}

fn schedule() -> Value {
    json!([{
        "requested_frame": 0, "dispatched_frame": 0, "id": 0, "title": "Gain",
        "setting": {"mode": "display", "request": "Gain=100 units", "resolved_normalized": 1, "quantized": false},
        "readback": {"processed_frames": 0, "effective_normalized": 1, "display": "100 units"}
    }])
}

fn pending_schedule() -> Value {
    let mut pending = schedule();
    pending[0]["dispatched_frame"] = Value::Null;
    pending[0]["readback"] = Value::Null;
    pending
}

#[test]
fn schedules_belong_to_observed_wav_sides() {
    let mut report = wav();
    report["reference"]["schedule"] = schedule();
    assert!(!COMPARE.is_valid(&report));
    report["candidate"]["schedule"] = schedule();
    COMPARE.validate(&report).unwrap();
    contract::reject_missing(
        &COMPARE,
        &report,
        &["/reference/schedule", "/candidate/schedule"],
    );
    reject_extra(&tone(), &[("/candidate/schedule", schedule())]);
    reject_extra(
        &report,
        &[
            ("/schedule", schedule()),
            ("/reference/schedule/0/extra", json!(0)),
            ("/reference/schedule/0/readback/extra", json!(0)),
            (
                "/reference/schedule/0/first_mismatch",
                schedule()[0]["readback"].clone(),
            ),
        ],
    );
    reject_mutations(
        &report,
        &[
            ("/reference/schedule", json!([])),
            ("/reference/schedule/0/requested_frame", json!(-1)),
            ("/reference/schedule/0/dispatched_frame", json!(0.5)),
            ("/reference/schedule/0/id", json!(-1)),
            ("/reference/schedule/0/setting/mode", json!("raw")),
            (
                "/reference/schedule/0/setting/resolved_normalized",
                json!(2),
            ),
            (
                "/reference/schedule/0/readback/effective_normalized",
                json!(-1),
            ),
        ],
    );
    report["candidate"]["schedule"] = pending_schedule();
    assert!(!COMPARE.is_valid(&report));
    remove(&mut report, "channels");
    let error = json!({"kind": "unsupported_automation", "message": "cannot dispatch Gain"});
    report["error"] = error.clone();
    report["candidate"]["error"] = error.clone();
    COMPARE.validate(&report).unwrap();
    report["candidate"] = json!({"error": error, "schedule": schedule()});
    assert!(!COMPARE.is_valid(&report));
}

#[test]
fn settings_keep_schedules_on_individual_wav_points_even_before_processing() {
    let settings = contract::validator(include_str!("../docs/src/settings-v1.schema.json"));
    let side = &wav()["reference"];
    let point = json!({
        "case_index": 1, "point_index": 1, "rendered": true,
        "plugin": side["plugin"], "parameters": side["parameters"], "sample_format": side["sample_format"],
        "settings": side["settings"], "probe": side["probe"], "source": side["source"],
        "settling": side["settling"], "measurement": side["measurement"], "latency_frames": side["latency_frames"]
    });
    let mut doc = json!({"version": 1, "points": [point, point]});
    doc["points"][1]["point_index"] = json!(2);
    doc["points"][1]["schedule"] = schedule();
    settings.validate(&doc).unwrap();
    doc["points"][1]["rendered"] = json!(false);
    doc["points"][1]["schedule"] = pending_schedule();
    settings.validate(&doc).unwrap();
    contract::reject_missing(&settings, &doc, &["/points/1/schedule/0/readback"]);
    let point = &mut doc["points"][1];
    point["probe"] = tone()["reference"]["probe"].take();
    remove(point, "source");
    assert!(!settings.is_valid(&doc));
    remove(&mut doc["points"][1], "schedule");
    settings.validate(&doc).unwrap();
}

#[test]
fn mono_wav_can_end_after_the_window_and_mute_has_no_db_deltas() {
    let mut report = wav();
    for name in ["reference", "candidate"] {
        let side = &mut report[name];
        side["settings"]["layout"] = json!("mono");
        side["channels"].as_array_mut().unwrap().truncate(1);
        side["channels"][0]["channel"] = json!("mono");
    }
    let output = &report["reference"]["channels"][0]["output"];
    let mut row = report["channels"][0].clone();
    row["channel"] = json!("mono");
    let silence = row["residual"].take();
    row["residual"] = output.clone();
    row["deltas"][0]["value"] = json!(-output["peak"].as_f64().unwrap());
    row["deltas"][1]["value"] = json!(-output["rms"].as_f64().unwrap());
    for i in [2, 3, 5] {
        row["deltas"][i]["value"] = Value::Null;
    }
    report["channels"] = json!([row]);
    report["candidate"]["channels"][0]["output"] = silence;
    report["candidate"]["channels"][0]["gain_db"] = Value::Null;
    COMPARE.validate(&report).unwrap();
    remove(&mut report["candidate"], "source");
    assert!(!COMPARE.is_valid(&report));
}

#[test]
fn early_helper_and_rejection_errors_never_have_results() {
    let error = json!({"kind": "invalid_frequency", "message": "expected a tone below Nyquist"});
    let mut early = json!({"version": 1, "error": error});
    COMPARE.validate(&early).unwrap();
    early["artifacts"] = json!({"report": "report.json", "settings": "settings.json", "audio": []});
    COMPARE.validate(&early).unwrap();
    early["reference"] = json!({"error": error});
    assert!(!COMPARE.is_valid(&early));

    let mut report = tone();
    let rejected = json!({"kind": "readback_mismatch", "message": "unexpected Gain position"});
    report["error"] = rejected.clone();
    assert!(!COMPARE.is_valid(&report));
    let channels = remove(&mut report, "channels");
    COMPARE.validate(&report).unwrap();
    report["candidate"]["error"] = rejected;
    COMPARE.validate(&report).unwrap();
    let mut bad = report.clone();
    remove(&mut bad, "error");
    bad["channels"] = channels;
    assert!(!COMPARE.is_valid(&bad));
    remove(&mut report["candidate"], "channels");
    remove(&mut report["candidate"], "first_non_finite");
    COMPARE.validate(&report).unwrap();

    let failed = json!({"kind": "helper_crash", "message": "helper terminated"});
    report["candidate"] = json!({"error": failed});
    report["error"] = failed;
    COMPARE.validate(&report).unwrap();
    report["candidate"]["frames"] = json!(48000);
    assert!(!COMPARE.is_valid(&report));
    remove(&mut report["candidate"], "frames");
    remove(&mut report["candidate"]["error"], "message");
    assert!(!COMPARE.is_valid(&report));
}

fn recording(point: usize) -> Value {
    json!({"case_index": 1, "point_index": point, "channels": ["left", "right"],
        "input": format!("case-1-point-{point}-input.wav"),
        "output": format!("case-1-point-{point}-output.wav")})
}

fn non_finite(side: &mut Value) {
    side["first_non_finite"] = json!({"channel": "right", "frame": 7, "raw_frame": 7});
    let right = &mut side["channels"][1];
    right["non_finite_count"] = json!(1);
    right["output"] = Value::Null;
    right["gain_db"] = Value::Null;
}

#[test]
fn failure_wavs_belong_only_to_the_non_finite_side() {
    let mut report = tone();
    report["artifacts"] = artifacts();
    COMPARE.validate(&report).unwrap();
    report["artifacts"]["audio"] = json!([recording(2)]);
    assert!(!COMPARE.is_valid(&report));
    report["artifacts"]["audio"] = json!([]);
    non_finite(&mut report["candidate"]);
    assert!(!COMPARE.is_valid(&report));
    remove(&mut report, "channels");
    report["error"] = json!({"kind": "invalid_audio", "message": "non-finite audio on right"});
    report["artifacts"]["audio"] = json!([recording(2)]);
    COMPARE.validate(&report).unwrap();
    report["artifacts"]["audio"][0]["channels"] = json!(["mono"]);
    assert!(!COMPARE.is_valid(&report));
    for point in [1, 3] {
        report["artifacts"]["audio"] = json!([recording(point)]);
        assert!(!COMPARE.is_valid(&report));
    }
    report["reference"] = report["candidate"].clone();
    report["artifacts"]["audio"] = json!([recording(1), recording(2)]);
    COMPARE.validate(&report).unwrap();
    report["artifacts"]["audio"][1]["input"] = json!("case-1-point-1-input.wav");
    assert!(!COMPARE.is_valid(&report));
}

fn series_artifacts(mode: &str) -> Value {
    let mut files = artifacts();
    files["plots"] = json!([{"case_index":1, "svg":format!("case-1-compare-{mode}.svg")}]);
    files
}

fn check_series(report: &Value) {
    COMPARE.validate(report).unwrap();
    let mut saved = report.clone();
    let mode = report["comparison"].as_str().unwrap();
    saved["artifacts"] = series_artifacts(mode);
    COMPARE.validate(&saved).unwrap();
    reject_missing(&saved, &["/artifacts/plots"]);
    let wrong = if mode == "noise" { "response" } else { "noise" };
    reject_mutations(
        &saved,
        &[
            ("/artifacts/plots/0/case_index", json!(2)),
            (
                "/artifacts/plots/0/svg",
                json!(format!("case-1-compare-{wrong}.svg")),
            ),
            ("/artifacts/plots/0/svg", json!("case-1-response.svg")),
            ("/artifacts/audio", json!([recording(1)])),
        ],
    );
    reject_extra(&tone(), &[("/artifacts", saved["artifacts"].clone())]);
    remove(&mut saved["artifacts"], "plots");
    saved["artifacts"]["error"] = json!({"kind":"artifact_io", "message":"plot write failed"});
    COMPARE.validate(&saved).unwrap();
    reject_mutations(&saved, &[("/artifacts/error/kind", json!("invalid_audio"))]);
}

fn reading(value: &Value) -> Value {
    let reason = value.is_null().then_some("below_floor");
    json!({"reference": value, "candidate": value, "delta": value.is_number().then_some(0),
        "reference_unavailable": reason, "candidate_unavailable": reason})
}

fn summary(channel: &str, total: usize, included: usize) -> Value {
    let scored = included > 0;
    json!({"channel": channel, "band_hz": [100, 100], "weighting": "equal_per_point",
        "total": total, "included": included, "rms_error_db": scored.then_some(0),
        "max_abs_error_db": scored.then_some(0), "max_abs_error_hz": scored.then_some(100)})
}

fn response() -> Value {
    let side = recipe_side(include_str!("../docs/src/recipes/response/report.json"));
    let row = |i: usize| {
        let channel = &side["channels"][i];
        json!({"channel": channel["channel"], "frequency_hz": 100, "gain_db": reading(&channel["gain_db"])})
    };
    json!({"version": 1, "comparison": "response", "points": [{
        "frequency_hz": 100, "level_dbfs_peak": -24, "reference": side, "candidate": side,
        "response": [row(0), row(1)]
    }], "summary": [summary("left", 1, 1), summary("right", 1, 1)]})
}

#[test]
fn response_requires_tone_points_and_ordered_channel_summaries() {
    let mut report = response();
    let gain = gain_endpoint();
    report["points"][0]["control_map"] = json!([{"reference":gain, "candidate":gain}]);
    check_series(&report);
    assert!(map_covers_controls(&report["points"][0]));
    reject_missing(
        &report,
        &[
            "/comparison",
            "/points",
            "/summary",
            "/points/0/reference",
            "/points/0/candidate",
            "/points/0/frequency_hz",
            "/points/0/level_dbfs_peak",
            "/points/0/response",
            "/points/0/response/0/frequency_hz",
            "/points/0/response/0/gain_db",
            "/summary/0/band_hz",
            "/summary/0/weighting",
            "/summary/0/max_abs_error_hz",
        ],
    );
    reject_mutations(
        &report,
        &[
            ("/comparison", json!("transfer")),
            ("/points", json!([])),
            ("/points/0/control_map/0/candidate/id", Value::Null),
            ("/points/0/reference/probe", json!({"type":"silence"})),
            ("/points/0/response", json!([])),
            ("/points/0/response/0/channel", json!("right")),
            ("/summary", json!([summary("mono", 1, 1)])),
            ("/summary/0/channel", json!("right")),
            ("/summary/0/weighting", json!("equal_per_bin")),
            ("/summary/0/band_hz", json!([100])),
            ("/summary/0/included", json!(0)),
            ("/summary/0/total", json!(1.5)),
            ("/summary/0/rms_error_db", Value::Null),
            ("/summary/0/max_abs_error_db", Value::Null),
        ],
    );
    let error = json!({"kind":"invalid_audio", "message":"bad audio"});
    reject_extra(
        &report,
        &[
            ("/error", error.clone()),
            ("/points/0/error", error),
            ("/reference", report["points"][0]["reference"].clone()),
            ("/points/0/channels", tone()["channels"].take()),
            ("/points/0/candidate/version", json!(1)),
            ("/points/0/response/0/bin", json!(1)),
            ("/points/0/response/0/phase_delta_rad", Value::Null),
            ("/points/0/response/0/gain_db/unit", json!("dB")),
            ("/summary/0/delta", json!(0)),
        ],
    );

    let point = &mut report["points"][0];
    point["control_map"][0]["reference"] = Value::Null;
    remove(&mut point["reference"]["parameters"][0], "setting");
    assert!(!map_covers_controls(point));
    remove(point, "response");
    point["error"] =
        json!({"kind":"invalid_map", "message":"reference: unaccounted editable control #0 Gain"});
    report["summary"] = json!([summary("left", 1, 0), summary("right", 1, 0)]);
    COMPARE.validate(&report).unwrap();
    reject_missing(&report, &["/points/0/error"]);
}

#[test]
fn unavailable_readings_retain_reasons_and_exclude_missing_pairs() {
    let mut report = response();
    let path = "/points/0/response/0/gain_db";
    for key in report.pointer(path).unwrap().as_object().unwrap().keys() {
        reject_missing(&report, &[&format!("{path}/{key}")]);
    }
    reject_mutations(
        &report,
        &[
            ("/points/0/response/0/gain_db/delta", Value::Null),
            (
                "/points/0/response/0/gain_db/reference_unavailable",
                json!("below_floor"),
            ),
        ],
    );
    let gain = report.pointer_mut(path).unwrap();
    gain["candidate"] = Value::Null;
    gain["candidate_unavailable"] = json!("below_floor");
    gain["delta"] = Value::Null;
    report["points"][0]["error"] =
        json!({"kind":"unavailable_gain", "message":"no candidate gain"});
    report["summary"][0] = summary("left", 1, 0);
    COMPARE.validate(&report).unwrap();
    reject_mutations(
        &report,
        &[
            (
                "/points/0/response/0/gain_db/candidate_unavailable",
                Value::Null,
            ),
            (
                "/points/0/response/0/gain_db/candidate_unavailable",
                json!(42),
            ),
            ("/points/0/response/0/gain_db/delta", json!(0)),
            ("/summary/0/rms_error_db", json!(0)),
            ("/summary/0/max_abs_error_db", json!(0)),
            ("/summary/0/max_abs_error_hz", json!(100)),
        ],
    );
    reject_missing(&report, &["/points/0/error"]);
    let mut bad = report.clone();
    non_finite(&mut bad["points"][0]["reference"]);
    assert!(!COMPARE.is_valid(&bad));
    let rejection = json!({"kind":"readback_mismatch", "message":"Gain"});
    reject_extra(&report, &[("/points/0/candidate/error", rejection.clone())]);
    report["points"][0]["candidate"]["error"] = rejection.clone();
    report["points"][0]["error"] = rejection;
    report["summary"][1] = summary("right", 1, 0);
    remove(&mut report["points"][0], "response");
    COMPARE.validate(&report).unwrap();
}

// Draft 2020-12 cannot join a computed point index to another array or to a filename.
// After schema validation a consumer can check those links without reading the WAVs.
fn recordings_match(report: &Value) -> bool {
    let audio = report["artifacts"]["audio"].as_array().unwrap();
    audio.iter().all(|file| {
        let n = file["point_index"].as_u64().unwrap() as usize;
        let role = ["reference", "candidate"][(n - 1) % 2];
        let side = &report["points"][(n - 1) / 2][role];
        side["first_non_finite"].is_object()
            && file["input"] == format!("case-1-point-{n}-input.wav")
            && file["output"] == format!("case-1-point-{n}-output.wav")
    })
}

#[test]
fn failed_points_stay_in_the_series_and_number_both_sides() {
    let mut report = response();
    let mut failed = report["points"][0].clone();
    failed["error"] = json!({"kind":"invalid_audio", "message":"non-finite audio"});
    non_finite(&mut failed["candidate"]);
    remove(&mut failed, "response");
    report["points"].as_array_mut().unwrap().push(failed);
    report["summary"] = json!([summary("left", 2, 1), summary("right", 2, 1)]);
    report["artifacts"] = series_artifacts("response");
    report["artifacts"]["audio"] = json!([recording(4)]);
    COMPARE.validate(&report).unwrap();
    assert!(recordings_match(&report));
    reject_mutations(
        &report,
        &[
            ("/artifacts/audio", json!([recording(3)])),
            ("/artifacts/audio/0/case_index", json!(2)),
            ("/artifacts/audio/0/point_index", json!(513)),
            (
                "/artifacts/audio/0/input",
                json!("case-2-point-4-input.wav"),
            ),
        ],
    );
    non_finite(&mut report["points"][1]["reference"]);
    report["artifacts"]["audio"] = json!([recording(3), recording(4)]);
    COMPARE.validate(&report).unwrap();
    assert!(recordings_match(&report));
    for index in [2, 6] {
        report["artifacts"]["audio"] = json!([recording(index)]);
        assert!(!recordings_match(&report));
    }
    report["artifacts"]["audio"] = json!([recording(4)]);
    report["artifacts"]["audio"][0]["input"] = recording(3)["input"].take();
    assert!(!recordings_match(&report));
}

#[test]
fn even_helper_failures_count_toward_the_point_limit() {
    let error = json!({"kind":"helper_crash", "message":"helper terminated"});
    let failure = json!({"error": error});
    let point = json!({"frequency_hz": 100, "level_dbfs_peak": -24,
        "reference": failure, "candidate": failure, "error": error});
    let mut report = json!({"version":1, "comparison":"response", "points":vec![point.clone(); 256],
        "summary":[summary("mono", 256, 0)]});
    COMPARE.validate(&report).unwrap();
    report["points"].as_array_mut().unwrap().push(point);
    assert!(!COMPARE.is_valid(&report));
}

fn noise(layout: Layout) -> Value {
    use dspr::noise::{Color, Noise};
    use dspr::probe::{Plan, Probe, Settings, analyze};
    use dspr::spectrum::{Options, Window};

    let settings = Settings {
        sample_rate_hz: 48000,
        block_frames: 512,
        layout,
        settle_ms: 0.0,
        measure_ms: 40.0,
    };
    let noise = Noise {
        color: Color::White,
        seed: 42,
        from_hz: 20.0,
        to_hz: 20000.0,
        level_dbfs_rms: -18.0,
    };
    let plan = Plan::new(settings, Probe::Noise(noise))
        .unwrap()
        .with_fft(Options {
            fft_length: 480,
            window: Window::Hann,
            overlap_frames: 0,
            band_from_hz: 900.0,
            band_to_hz: Some(1100.0),
        })
        .unwrap();
    let input = plan.stimulus(0).unwrap();
    let outputs = vec![input.clone(); layout.channels().len()];
    let analysis = analyze(&plan, &input, &outputs, 0, 0).unwrap();
    let mut side = recipe_side(include_str!("../docs/src/recipes/response/report.json"));
    for fields in [json!(plan), json!(analysis)] {
        side.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
    }
    side["frames"] = json!(input.len());
    side["sample_sha256"] = side["stimulus"]["sample_sha256"].clone();
    let mut rows = Vec::new();
    let mut summaries = Vec::new();
    for channel in layout.channels() {
        for bin in 9..=11 {
            rows.push(json!({"channel":channel, "bin":bin, "frequency_hz":bin*100, "gain_db":reading(&json!(0)),
                "phase_delta_rad":0, "group_delay_delta_seconds":(bin == 10).then_some(0)}));
        }
        summaries.push(json!({"channel":channel, "band_hz":[900,1100], "weighting":"equal_per_bin",
            "total":3, "included":3, "rms_error_db":0, "max_abs_error_db":0, "max_abs_error_hz":900}));
    }
    json!({"version":1, "comparison":"noise", "points":[{
        "reference":side, "candidate":side, "response":rows}], "summary":summaries})
}

#[test]
fn stereo_noise_requires_bins_for_both_channels() {
    let report = noise(Layout::Stereo);
    COMPARE.validate(&report).unwrap();
    let rows = report["points"][0]["response"].as_array().unwrap();
    reject_mutations(
        &report,
        &[
            ("/points/0/response", json!(rows[..3])),
            ("/points/0/response", json!(rows[3..])),
        ],
    );
}

#[test]
fn noise_timing_requires_gain_and_delay_requires_phase() {
    let mut report = noise(Layout::Mono);
    let row = &mut report["points"][0]["response"][1];
    row["phase_delta_rad"] = Value::Null;
    row["group_delay_delta_seconds"] = Value::Null;
    COMPARE.validate(&report).unwrap();
    reject_mutations(
        &report,
        &[("/points/0/response/1/group_delay_delta_seconds", json!(0))],
    );

    report["points"][0]["response"][1]["gain_db"] = reading(&Value::Null);
    report["points"][0]["error"] =
        json!({"kind":"unavailable_gain", "message":"no gain at 1000 Hz"});
    report["summary"][0]["included"] = json!(2);
    COMPARE.validate(&report).unwrap();
    reject_mutations(
        &report,
        &[
            ("/points/0/response/1/phase_delta_rad", json!(0)),
            ("/points/0/response/1/group_delay_delta_seconds", json!(0)),
        ],
    );
}

#[test]
fn noise_compares_bins_but_keeps_coherence_and_timing_reasons_on_each_side() {
    let report = noise(Layout::Mono);
    check_series(&report);
    reject_missing(
        &report,
        &[
            "/summary",
            "/points/0/reference/fft",
            "/points/0/reference/stimulus",
            "/points/0/candidate/spectrum",
            "/points/0/reference/spectrum/estimator",
            "/points/0/reference/spectrum/outputs/0/response/0/timing_unavailable",
            "/points/0/response/0/bin",
            "/points/0/response/0/phase_delta_rad",
            "/points/0/response/0/group_delay_delta_seconds",
        ],
    );
    let point = &report["points"][0];
    reject_mutations(
        &report,
        &[
            ("/points", json!([point, point])),
            ("/summary/0/weighting", json!("equal_per_point")),
            ("/points/0/response/0/bin", json!(-1)),
            ("/points/0/response/0/phase_delta_rad", json!("0")),
            (
                "/points/0/response/0/group_delay_delta_seconds",
                json!(false),
            ),
            (
                "/points/0/reference/spectrum/outputs/0/response/0/coherence",
                json!(2),
            ),
            ("/points/0/candidate/fft/fft_length", json!(3)),
        ],
    );
    reject_extra(
        &report,
        &[
            ("/points/0/frequency_hz", json!(1000)),
            ("/points/0/level_dbfs_peak", json!(-24)),
            ("/points/0/response/0/coherence", json!(1)),
            ("/points/0/response/0/timing_unavailable", Value::Null),
            ("/points/0/reference/analyze", json!(["response"])),
            ("/points/0/candidate/artifacts", artifacts()),
        ],
    );
    let side = &point["reference"];
    reject_extra(
        &response(),
        &[
            ("/points/0/reference/fft", side["fft"].clone()),
            ("/points/0/reference/spectrum", side["spectrum"].clone()),
        ],
    );
}

#[test]
fn distortion_uses_planned_tones_and_paired_harmonic_readings_without_summary() {
    let side = recipe_side(include_str!("../docs/src/recipes/distortion/report.json"));
    let row = |i: usize| {
        let output = &side["distortion"][i];
        let harmonics: Vec<_> = output["harmonics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| {
                json!({"order":h["order"], "frequency_hz":h["frequency_hz"],
                "dbfs_peak":reading(&h["dbfs_peak"]), "dbc":reading(&h["dbc"])})
            })
            .collect();
        let gain = output["fundamental_dbfs_peak"].as_f64().unwrap()
            - side["probe"]["level_dbfs_peak"].as_f64().unwrap();
        json!({"channel":output["channel"], "fundamental_gain_db":reading(&json!(gain)),
            "thd_percent":reading(&output["thd_percent"]), "thdn_percent":reading(&output["thdn_percent"]),
            "harmonics":harmonics})
    };
    let mut report = json!({"version":1, "comparison":"distortion", "points":[{
        "frequency_hz":1000, "level_dbfs_peak":-18, "reference":side, "candidate":side,
        "distortion":[row(0),row(1)]}]});
    check_series(&report);
    reject_missing(
        &report,
        &[
            "/points/0/level_dbfs_peak",
            "/points/0/reference/distortion_plan",
            "/points/0/reference/distortion",
            "/points/0/distortion/0/fundamental_gain_db",
            "/points/0/distortion/0/thd_percent",
            "/points/0/distortion/0/thdn_percent",
            "/points/0/distortion/0/harmonics/0/dbc",
        ],
    );
    reject_mutations(
        &report,
        &[
            ("/points/0/candidate", tone()["candidate"].take()),
            ("/points/0/distortion/0/channel", json!("right")),
            ("/points/0/distortion/0/thd_percent", json!(0)),
            ("/points/0/distortion/0/harmonics/0/order", json!(1)),
            (
                "/points/0/distortion/0/harmonics/0/dbfs_peak/reference_unavailable",
                Value::Null,
            ),
            ("/points/0/distortion/0/harmonics/0/dbc/delta", json!(0)),
        ],
    );
    reject_extra(
        &report,
        &[
            ("/summary", response()["summary"].take()),
            (
                "/points/0/response",
                response()["points"][0]["response"].take(),
            ),
        ],
    );
    reject_mutations(&tone(), &[("/reference", side.clone())]);
    reject_mutations(&response(), &[("/points/0/reference", side)]);
    report["points"][0]["distortion"][0]["fundamental_gain_db"] = reading(&Value::Null);
    report["points"][0]["error"] =
        json!({"kind":"unavailable_fundamental", "message":"no fundamental"});
    COMPARE.validate(&report).unwrap();
    remove(&mut report["points"][0], "distortion");
    COMPARE.validate(&report).unwrap();
}
