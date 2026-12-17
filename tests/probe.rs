use dspr::probe::{Layout, Plan, Probe, Settings, analyze};

fn settings() -> Settings {
    Settings {
        sample_rate_hz: 48_000,
        layout: Layout::Stereo,
        block_frames: 64,
        settle_ms: 0.25,
        measure_ms: 0.5,
    }
}

#[test]
fn exact_frame_durations_do_not_add_a_frame_to_generated_probes() {
    let plan = Plan::new(
        Settings {
            sample_rate_hz: 50_000,
            settle_ms: 0.14,
            measure_ms: 0.14,
            ..settings()
        },
        Probe::Silence,
    )
    .unwrap();
    assert_eq!(plan.settling, 0..7);
    assert_eq!(plan.measurement, 7..14);
}

#[test]
fn one_continuous_tone_and_one_latency_shift() {
    let plan = Plan::new(
        settings(),
        Probe::Tone {
            frequency_hz: 1000.0,
            level_dbfs_peak: -18.0,
        },
    )
    .unwrap();
    assert_eq!(plan.measurement, 12..492);
    assert!(plan.stimulus(u32::MAX).is_err());
    let input = plan.stimulus(37).unwrap();
    assert_eq!(input[0], 0.0);
    // Settling lasts a quarter cycle: resetting the sine would give zero here.
    assert!((input[12] - 0.12589254).abs() < 1e-7);
    let output = [1.0, 0.5].map(|gain| {
        let mut channel = vec![1.0; 37];
        channel.extend(input.iter().map(|x| x * gain));
        channel.extend([1.0; 3]);
        channel
    });
    let analysis = analyze(&plan, &input, &output, 37, 3).unwrap();
    assert!(analysis.first_non_finite.is_none());
    for (row, expected) in analysis.channels.iter().zip([0.0, -6.0206]) {
        assert!((row.gain_db.unwrap() - expected).abs() < 0.01);
    }
    assert!(analyze(&plan, &input, &output, 37, 4).is_err());
}

#[test]
fn silence_measures_signed_offset_and_does_not_round_a_quiet_signal_to_zero() {
    let plan = Plan::new(settings(), Probe::Silence).unwrap();
    let input = plan.stimulus(0).unwrap();
    assert_eq!(input, vec![0.0; 36]);
    let mut offset = vec![1.0; 12];
    offset.extend([-0.125; 24]);
    let analysis = analyze(&plan, &input, &[offset, vec![1e-9; 36]], 0, 0).unwrap();
    let left = analysis.channels[0].output.unwrap();
    assert_eq!(
        (left.peak, left.rms, left.dc_offset),
        (0.125, 0.125, -0.125)
    );
    let right = analysis.channels[1].output.unwrap();
    assert!(!right.silent);
    assert!((right.rms_dbfs + 180.0).abs() < 0.01);
    for row in analysis.channels {
        assert!(row.input.silent && row.gain_db.is_none());
    }
}

#[test]
fn faults_are_ordered_by_frame_not_channel_and_include_the_returned_tail() {
    let plan = Plan::new(settings(), Probe::Silence).unwrap();
    let input = plan.stimulus(2).unwrap();
    let mut output = [vec![0.0; 40], vec![0.0; 40]];
    output[0][38] = f32::NAN;
    output[0][39] = f32::INFINITY;
    output[1][11] = f32::NEG_INFINITY;
    let analysis = analyze(&plan, &input, &output, 2, 2).unwrap();
    let first = analysis.first_non_finite.unwrap();
    assert_eq!(
        (first.channel, first.frame, first.raw_frame),
        ("right", 9, 11)
    );
    assert_eq!(analysis.channels[0].non_finite_count, 2);
    assert_eq!(analysis.channels[1].non_finite_count, 1);
    assert!(analysis.channels.iter().all(|row| row.output.is_none()));
}

#[test]
fn a_muted_tone_has_valid_linear_zeros_but_no_finite_gain() {
    let plan = Plan::new(
        Settings {
            layout: Layout::Mono,
            ..settings()
        },
        Probe::Tone {
            frequency_hz: 1000.0,
            level_dbfs_peak: -18.0,
        },
    )
    .unwrap();
    let input = plan.stimulus(0).unwrap();
    let analysis = analyze(&plan, &input, &[vec![0.0; input.len()]], 0, 0).unwrap();
    let doc = serde_json::to_value(analysis).unwrap();
    let row = &doc["channels"][0];
    assert_eq!(row["channel"], "mono");
    assert_eq!(row["output"]["peak"], 0.0);
    assert_eq!(row["output"]["silent"], true);
    assert!(row["output"]["peak_dbfs"].as_f64().is_none());
    assert!(row["gain_db"].as_f64().is_none());
}
