use super::*;
use roxmltree::Document;

#[test]
fn plots_share_the_verdict_and_render_count_and_only_mark_asserted_channels() {
    for (source, exit) in [
        (RESPONSE.replace("max: -12.6", "channel: right, min: 0"), 0),
        (RESPONSE.to_owned(), 1),
        (TRANSFER.to_owned(), 1),
    ] {
        let run = |artifacts: &mut Artifacts| {
            let mut renders = 0;
            let report = parse(&source).execute(
                |_, _, plan, _| {
                    renders += 1;
                    let (mut report, audio) = synthetic(plan, 1.0);
                    report.plugin.name = "A & B <script>\u{1}".into();
                    Ok((report, audio))
                },
                artifacts,
            );
            artifacts.save_settings(report.resolved());
            let doc = document(report, exit);
            assert_eq!(
                renders,
                doc["results"][0]["points"].as_array().unwrap().len()
            );
            doc
        };
        let dir = tempfile::tempdir().unwrap();
        let mut artifacts = Artifacts::new(dir.path().into());
        let mut doc = run(&mut artifacts);
        assert_eq!(doc, run(&mut Artifacts::default()));
        doc["artifacts"] = serde_json::to_value(artifacts).unwrap();
        REPORT.validate(&doc).unwrap();
        let case = &doc["results"][0];
        let link = &doc["artifacts"]["plots"][0];
        assert_eq!(link["case_index"], 1);
        let svg = std::fs::read_to_string(dir.path().join(link["svg"].as_str().unwrap())).unwrap();
        let xml = Document::parse(&svg).unwrap();
        assert!(
            xml.descendants()
                .any(|n| n.is_text() && n.text().unwrap().contains("A & B <script>"))
        );
        let points = case["points"].as_array().unwrap();
        for channel in ["left", "right"] {
            let panel = xml
                .descendants()
                .find(|n| n.attribute("data-channel") == Some(channel))
                .unwrap();
            let samples: Vec<_> = panel
                .descendants()
                .filter(|n| n.has_attribute("data-point-index"))
                .collect();
            assert_eq!(samples.len(), points.len());
            for node in samples {
                let i = node
                    .attribute("data-point-index")
                    .unwrap()
                    .parse::<usize>()
                    .unwrap()
                    - 1;
                let point = &points[i];
                let check = point["assertions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|a| a["channel"] == channel);
                assert_eq!(
                    node.attribute("data-status"),
                    check.and_then(|a| a["status"].as_str())
                );
                assert_eq!(
                    node.descendants().any(|n| n.has_tag_name("circle")),
                    check.is_some()
                );
                if let Some(check) = check {
                    assert_eq!(
                        node.attribute("data-gain-db")
                            .unwrap()
                            .parse::<f64>()
                            .unwrap(),
                        check["actual"].as_f64().unwrap()
                    );
                    let expected = check["expected"].as_object().unwrap();
                    for (name, value) in expected {
                        assert_eq!(
                            node.attribute(format!("data-{name}").as_str())
                                .unwrap()
                                .parse::<f64>()
                                .unwrap(),
                            value.as_f64().unwrap()
                        );
                    }
                }
            }
        }
        doc["artifacts"]["plots"][0]["svg"] = json!("../unsafe.svg");
        assert!(!REPORT.is_valid(&doc));
    }
}

#[test]
fn response_places_decades_equally_and_keeps_the_original_failure_index() {
    let source = RESPONSE
        .replace("[100, 1000, 10000]", "[1000, 10000, 100]")
        .replace(
            "expect_points:",
            "expect_points:\n      - {frequency_hz: 1000, gain_db: {max: -1}}",
        );
    let dir = tempfile::tempdir().unwrap();
    let mut artifacts = Artifacts::new(dir.path().into());
    let report = parse(&source).execute(|_, _, plan, _| Ok(synthetic(plan, 1.0)), &mut artifacts);
    assert_eq!(report.exit_code, 1);
    let svg = std::fs::read_to_string(dir.path().join("case-1-response.svg")).unwrap();
    let xml = Document::parse(&svg).unwrap();
    let panel = xml
        .descendants()
        .find(|n| n.attribute("data-channel") == Some("left"))
        .unwrap();
    let dots: Vec<_> = panel
        .descendants()
        .filter(|n| n.has_tag_name("circle"))
        .collect();
    let x = |i: usize| dots[i].attribute("cx").unwrap().parse::<f64>().unwrap();
    assert!(x(0) < x(1) && x(1) < x(2));
    assert_eq!(x(1) - x(0), x(2) - x(1));
    let middle = dots[1].parent().unwrap();
    assert_eq!(middle.attribute("data-point-index"), Some("1"));
    assert!(
        middle
            .children()
            .any(|n| n.has_tag_name("text") && n.text() == Some("#1"))
    );
}

#[test]
fn failed_one_sided_limits_stay_inside_the_panel() {
    for (rule, edge) in [("max: -12.6", 172.0), ("min: 12.6", 0.0)] {
        let source = RESPONSE.replace("max: -12.6", rule);
        let dir = tempfile::tempdir().unwrap();
        let mut artifacts = Artifacts::new(dir.path().into());
        let report =
            parse(&source).execute(|_, _, plan, _| Ok(synthetic(plan, 1.0)), &mut artifacts);
        assert_eq!(report.exit_code, 1);
        let svg = std::fs::read_to_string(dir.path().join("case-1-response.svg")).unwrap();
        let xml = Document::parse(&svg).unwrap();
        let failed = xml
            .descendants()
            .find(|n| n.attribute("data-status") == Some("fail"))
            .unwrap();
        let cap = failed
            .children()
            .filter_map(|n| n.attribute("d"))
            .find_map(|path| path.strip_suffix("h18"))
            .unwrap();
        let y = cap.split_once(' ').unwrap().1.parse::<f64>().unwrap();
        assert!(
            (y - edge).abs() < 1e-9,
            "{rule}: cap at y={y}, expected {edge}"
        );
    }
}

#[test]
fn a_host_failure_breaks_the_sorted_trace_at_the_attempted_stimulus() {
    let source = RESPONSE.replace("[100, 1000, 10000]", "[100, 10000, 1000]");
    let dir = tempfile::tempdir().unwrap();
    let mut artifacts = Artifacts::new(dir.path().into());
    let report = parse(&source).execute(
        |_, _, plan, _| match plan.probe {
            Probe::Tone {
                frequency_hz: 1000.0,
                ..
            } => Err(Diagnostic::invalid("no_host", "not rendered")),
            _ => Ok(synthetic(plan, 1.0)),
        },
        &mut artifacts,
    );
    assert_eq!(report.exit_code, 2);
    let svg = std::fs::read_to_string(dir.path().join("case-1-response.svg")).unwrap();
    let xml = Document::parse(&svg).unwrap();
    assert_eq!(
        xml.descendants()
            .filter(|n| n.has_attribute("data-point-index"))
            .count(),
        4
    );
    assert!(
        !xml.descendants()
            .any(|n| n.attribute("class") == Some("segment"))
    );
}

#[test]
fn long_control_labels_direct_readers_to_the_complete_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut artifacts = Artifacts::new(dir.path().into());
    let report = parse(RESPONSE).execute(
        |_, _, plan, requests| {
            let (mut report, audio) = synthetic(plan, 1.0);
            report.parameters.push(probe::EffectiveParameter {
                id: 1,
                editable: true,
                title: "Gain".into(),
                effective_normalized: Some(1.0),
                display: Some("<&>".repeat(30)),
                setting: Some(crate::controls::Setting {
                    original: requests[0].clone(),
                    units: None,
                    discrete: false,
                    intervals: 0,
                    resolved_normalized: 1.0,
                    quantized: false,
                }),
                first_mismatch: None,
            });
            Ok((report, audio))
        },
        &mut artifacts,
    );
    artifacts.save_settings(report.resolved());
    let svg = std::fs::read_to_string(dir.path().join("case-1-response.svg")).unwrap();
    let xml = Document::parse(&svg).unwrap();
    assert!(
        xml.descendants()
            .any(|n| n.is_text() && n.text().unwrap().contains("settings.json"))
    );
}

#[test]
fn plot_collision_preserves_the_file_and_omits_the_link() {
    let dir = tempfile::tempdir().unwrap();
    let mut artifacts = Artifacts::new(dir.path().into());
    let file = dir.path().join("case-1-response.svg");
    std::fs::write(&file, "other writer").unwrap();
    let report = parse(RESPONSE).execute(|_, _, plan, _| Ok(synthetic(plan, 1.0)), &mut artifacts);
    assert_eq!(report.exit_code, 1);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "other writer");
    let manifest = serde_json::to_value(artifacts).unwrap();
    assert_eq!(manifest["error"]["kind"], "artifact_io");
    assert!(manifest.get("plots").is_none());
}

#[test]
fn unavailable_gain_breaks_only_its_channel_trace() {
    let dir = tempfile::tempdir().unwrap();
    let mut artifacts = Artifacts::new(dir.path().into());
    let report = parse(RESPONSE).execute(
        |_, _, plan, _| {
            let muted = matches!(
                plan.probe,
                Probe::Tone {
                    frequency_hz: 1000.0,
                    ..
                }
            );
            Ok(synthetic(plan, if muted { 0.0 } else { 1.0 }))
        },
        &mut artifacts,
    );
    assert_eq!(report.exit_code, 2);
    let svg = std::fs::read_to_string(dir.path().join("case-1-response.svg")).unwrap();
    let xml = Document::parse(&svg).unwrap();
    for (channel, segments) in [("right", 0), ("left", 2)] {
        let panel = xml
            .descendants()
            .find(|n| n.attribute("data-channel") == Some(channel))
            .unwrap();
        assert_eq!(
            panel
                .descendants()
                .filter(|n| n.attribute("class") == Some("segment"))
                .count(),
            segments
        );
    }
}
