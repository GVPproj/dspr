use dspr::controls::{Mode, Overrides, Request};
use dspr::host::{Choice, Diagnostic, Parameter, Support};

fn parse(mode: Mode, values: &[&str]) -> Result<Vec<Request>, Diagnostic> {
    Overrides(
        values
            .iter()
            .map(|&value| (mode, value.to_owned()))
            .collect(),
    )
    .requests()
}

fn selector(id: u64) -> Parameter {
    let choices = ["0.7", "1.0", "1.5", "2.3", "3.5", "5.6"]
        .into_iter()
        .enumerate()
        .map(|(i, label)| Choice {
            normalized: i as f64 / 5.0,
            label: Some(label.into()),
        })
        .collect();
    Parameter {
        id,
        title: "Mid Frequency".into(),
        units: Some("kHz".into()),
        normalized: Some(0.0),
        display: Some("0.7".into()),
        default_normalized: None,
        discrete: true,
        intervals: 5,
        editable: true,
        automatable: true,
        bypass: false,
        hidden: false,
        list: true,
        program_change: false,
        format_value: Support::Supported,
        parse_display: Support::Supported,
        choices,
        choices_complete: true,
    }
}

#[test]
fn numeric_titles_and_ids_must_select_one_control() {
    let items = parse(
        Mode::Normalized,
        &["7=0.2", "id:7=0.3", "title:7=0.4", "title:id:7=0.5"],
    )
    .unwrap();
    let controls = [(7, "Gain"), (8, "7"), (9, "id:7")];
    let error = items[0].select(controls.into_iter()).unwrap_err();
    assert!(error.message.contains("ambiguous"));
    assert_eq!(items[0].select([(8, "7")].into_iter()).unwrap(), 8);
    assert_eq!(items[0].select([(7, "7")].into_iter()).unwrap(), 7);
    for (request, id) in items[1..].iter().zip([7, 8, 9]) {
        assert_eq!(request.select(controls.into_iter()).unwrap(), id);
    }
    assert!(items[1].select([(8, "7")].into_iter()).is_err());
    assert!(items[2].select([(7, "Gain")].into_iter()).is_err());
    for invalid in ["id:=x", "id:Gain=x", "id:-1=x", "title: =x"] {
        assert!(parse(Mode::Display, &[invalid]).is_err(), "{invalid}");
    }
}

#[test]
fn original_request_survives_parsing_and_serialization() {
    let text = " title:Mid Frequency = 0.29 ";
    let items = parse(Mode::Normalized, &[text]).unwrap();
    assert_eq!(
        items[0].select([(3, "Mid Frequency")].into_iter()).unwrap(),
        3
    );
    let setting = items[0].resolve(&selector(3), |_| unreachable!()).unwrap();
    assert_eq!(
        serde_json::to_value(setting).unwrap(),
        serde_json::json!({
            "mode": "normalized", "request": text,
            "resolved_normalized": 0.2, "quantized": true
        })
    );
}

#[test]
fn only_cross_unit_frequency_conversions_allow_roundoff() {
    let mut p = selector(3);
    p.choices[1].label = Some("1.001".into());
    let items = parse(Mode::Display, &["3=1001 Hz", "3=1.001 kHz"]).unwrap();
    let setting = items[0].resolve(&p, |_| unreachable!()).unwrap();
    setting.verify(&p, Some(0.2), Some("1.001")).unwrap();
    assert!(
        setting
            .verify(&p, Some(0.2), Some("1.001000000001 kHz"))
            .is_err()
    );
    assert!(
        setting
            .verify(&p, Some(0.2), Some("1001.0000000000001 Hz"))
            .is_err()
    );
    p.choices[1].label = Some("1001 Hz".into());
    let setting = items[1].resolve(&p, |_| unreachable!()).unwrap();
    setting.verify(&p, Some(0.2), Some("1001 Hz")).unwrap();
    assert!(
        setting
            .verify(&p, Some(0.2), Some("1001.000000001 Hz"))
            .is_err()
    );
}

#[test]
fn trustworthy_choices_beat_two_misleading_parsers_on_different_classes() {
    for (id, misleading, wrong, label) in [(3, "1000 Hz", 1.0, "5.6"), (10, "1.0 kHz", 0.0, "0.7")]
    {
        let mut p = selector(id);
        let convert = |text: &str| {
            if text == misleading {
                Ok((wrong, Some(label.to_owned())))
            } else {
                Ok((0.2, Some("1.0".to_owned())))
            }
        };
        for text in ["1000 Hz", "1.0 kHz"] {
            let request = parse(Mode::Display, &[&format!("Mid Frequency={text}")])
                .unwrap()
                .remove(0);
            assert_eq!(
                request
                    .select([(p.id, p.title.as_str())].into_iter())
                    .unwrap(),
                id
            );
            let setting = request.resolve(&p, convert).unwrap();
            assert_eq!(setting.resolved_normalized, 0.2);
            setting.verify(&p, Some(0.2), Some("1.0")).unwrap();
            assert!(setting.verify(&p, Some(wrong), Some(label)).is_err());
            assert!(setting.verify(&p, Some(0.2), Some(label)).is_err());
        }
        p.choices.clear();
        p.choices_complete = false;
        let requests = parse(
            Mode::Display,
            &[&format!("{id}={misleading}"), &format!("{id}=1.0")],
        )
        .unwrap();
        for request in requests {
            let error = request.resolve(&p, convert).unwrap_err();
            assert_eq!(error.exit, 2);
            assert!(error.message.contains("--set-normalized"));
        }
    }
}

#[test]
fn ambiguous_read_only_and_unverifiable_edits_fail_closed() {
    let mut p = selector(3);
    let requests = parse(Mode::Display, &["Mid Frequency=nonsense", "3=1 kHz"]).unwrap();
    assert!(
        requests[0]
            .select([(3, "Mid Frequency"), (4, "Mid Frequency")].into_iter())
            .is_err()
    );
    assert_eq!(
        requests[1]
            .select([(3, "Mid Frequency"), (4, "Mid Frequency")].into_iter())
            .unwrap(),
        3
    );
    p.editable = false;
    assert!(requests[1].resolve(&p, |_| unreachable!()).is_err());
    p.editable = true;
    p.choices[4].label = Some("1 kHz".into());
    assert!(requests[1].resolve(&p, |_| unreachable!()).is_err());
    p.discrete = false;
    p.choices.clear();
    p.units = Some("dB".into());
    let nonsense = &requests[0];
    assert!(
        nonsense
            .resolve(&p, |_| Ok((0.5, Some("0 dB".into()))))
            .is_err()
    );
    assert!(
        nonsense
            .resolve(&p, |_| Err(Diagnostic::invalid(
                "conversion",
                "unsupported"
            )))
            .is_err()
    );
    let db = parse(Mode::Display, &["3=-6 dB"]).unwrap();
    let setting = db[0]
        .resolve(&p, |_| Ok((0.351, Some("-6.00".into()))))
        .unwrap();
    setting.verify(&p, Some(0.35100001), Some("-6 dB")).unwrap();
    assert!(setting.verify(&p, None, None).is_err());
    assert!(setting.verify(&p, Some(0.352), Some("-6 dB")).is_err());
}

#[test]
fn normalized_edits_respect_steps_and_readback() {
    let p = selector(3);
    for v in ["NaN", "inf", "-1", "1.01", "", "0.2 kHz"] {
        assert!(parse(Mode::Normalized, &[&format!("3={v}")]).is_err());
    }
    let requests = parse(Mode::Normalized, &["3=0.29", "Mid Frequency=0.2"]).unwrap();
    for (i, request) in requests.iter().enumerate() {
        let setting = request.resolve(&p, |_| unreachable!()).unwrap();
        assert_eq!(setting.quantized, i == 0);
        assert_eq!(setting.resolved_normalized, 0.2);
        setting.verify(&p, Some(0.2), None).unwrap();
        assert!(setting.verify(&p, Some(0.4), None).is_err());
    }
}
