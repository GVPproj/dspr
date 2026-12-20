use dspr::impulse::{Echoes, Impulse, Kind, Length, Reason, Status};
use dspr::probe::{Layout, Plan, Probe, Settings, analyze};

const SETTINGS: Settings = Settings {
    sample_rate_hz: 48_000,
    layout: Layout::Stereo,
    block_frames: 512,
    settle_ms: 0.0,
    measure_ms: 12.0,
};
const PULSE: Impulse = Impulse {
    offset_frames: 511,
    amplitude: 0.5,
    threshold: 0.001,
    hold_frames: 16,
};

#[test]
fn raw_delay_is_compensated_once_not_aligned_to_the_peak() {
    for block_frames in [512, 127] {
        let plan = Plan::new(
            Settings {
                block_frames,
                ..SETTINGS
            },
            Probe::Impulse(PULSE),
        )
        .unwrap();
        for (declared, actual) in [(0, 0), (37, 37), (37, 44), (37, 34)] {
            let input = plan.stimulus(declared).unwrap();
            let mut expected = vec![0.0; 576];
            expected[511] = 0.5;
            assert_eq!(input, expected);
            let mut delayed = vec![0.0; 576 + declared as usize];
            delayed[511 + actual] = 0.5;
            let output = [delayed.clone(), delayed];
            let capture = analyze(&plan, &input, &output, declared as usize, 0)
                .unwrap()
                .impulse
                .unwrap();
            assert_eq!(capture.stimulus_frame, 511);
            assert_eq!(capture.capture_frames, 576);
            assert_eq!(capture.removed_frames, declared as usize);
            let residual = actual as i64 - i64::from(declared);
            for row in capture.outputs {
                assert_eq!(row.status, Status::Detected);
                for mark in [row.arrival.unwrap(), row.peak.unwrap()] {
                    assert_eq!(mark.frame as i64, 511 + residual);
                    assert_eq!(mark.delay_frames, residual);
                    assert!((mark.delay_ms - residual as f64 / 48.0).abs() < 1e-12);
                    assert_eq!(mark.amplitude, 0.5);
                }
            }
        }
    }
}

#[test]
fn signed_two_tap_fir_has_an_earlier_weaker_arrival_and_a_larger_peak() {
    let plan = Plan::new(
        Settings {
            settle_ms: 1.0,
            ..SETTINGS
        },
        Probe::Impulse(PULSE),
    )
    .unwrap();
    let input = plan.stimulus(0).unwrap();
    assert_eq!(input[559], 0.5);
    // H(z) = -0.25 z^-3 + 0.75 z^-8. Invert polarity on the right.
    let output = [1.0, -1.0].map(|sign| {
        let mut y = vec![0.0; input.len()];
        for i in 8..input.len() {
            y[i] = sign * (-0.25 * input[i - 3] + 0.75 * input[i - 8]);
        }
        y
    });
    let capture = analyze(&plan, &input, &output, 0, 0)
        .unwrap()
        .impulse
        .unwrap();
    assert_eq!(capture.stimulus_frame, 559);
    for (row, sign) in capture.outputs.iter().zip([1.0, -1.0]) {
        let first = row.arrival.unwrap();
        let peak = row.peak.unwrap();
        let tail = row.tail.as_ref().unwrap();
        assert_eq!(tail.length, Length::Complete { duration_frames: 6 });
        assert!(tail.post_peak.is_none());
        assert_eq!(
            (first.frame, first.delay_frames, first.amplitude),
            (562, 3, sign * -0.125)
        );
        assert_eq!(
            (peak.frame, peak.delay_frames, peak.amplitude),
            (567, 8, sign * 0.375)
        );
    }
}

#[test]
fn never_report_zero_delay_for_missing_or_invalid_audio() {
    let plan = Plan::new(SETTINGS, Probe::Impulse(PULSE)).unwrap();
    let input = plan.stimulus(37).unwrap();
    let mut output = [vec![0.0; 613], vec![0.0; 613]];
    output[1][0] = f32::INFINITY; // Invalid even in the discarded latency prefix.
    output[1][548] = 0.5;
    let a = analyze(&plan, &input, &output, 37, 0).unwrap();
    assert_eq!(a.first_non_finite.unwrap().frame, -37);
    let rows = a.impulse.unwrap().outputs;
    assert_eq!(rows[0].status, Status::BelowThreshold);
    assert_eq!(rows[1].status, Status::InvalidAudio);
    assert!(rows.iter().all(|r| r.arrival.is_none()
        && r.peak.is_none()
        && r.tail.is_none()
        && r.echoes.is_none()));
    output[0].pop();
    assert!(analyze(&plan, &input, &output, 37, 0).is_err());
}

#[test]
fn late_echo_after_a_quiet_hold_extends_the_tail_and_preserves_polarity() {
    let plan = Plan::new(
        SETTINGS,
        Probe::Impulse(Impulse {
            threshold: 0.0625,
            ..PULSE
        }),
    )
    .unwrap();
    let input = plan.stimulus(37).unwrap();
    let mut y = vec![0.0; 613];
    // With a 2-frame residual, echo offsets 0, 4, 46 give 47 active-span frames.
    // The final echo equals the threshold and leaves exactly 16 quiet frames.
    for (offset, amplitude) in [(0, 0.5), (4, -0.25), (46, 0.0625), (47, -0.03125)] {
        y[511 + 37 + 2 + offset] = amplitude;
    }
    let result = analyze(&plan, &input, &[y.clone(), y], 37, 0).unwrap();
    for row in result.impulse.unwrap().outputs {
        let tail = row.tail.unwrap();
        let ring = tail.post_peak.unwrap();
        assert_eq!((ring.frame, ring.amplitude), (517, -0.25));
        assert_eq!(tail.last_active.frame, 559);
        assert_eq!(tail.quiet_frames, 16);
        assert_eq!(
            tail.length,
            Length::Complete {
                duration_frames: 47
            }
        );
        assert!((tail.decay_db - (-18.06179974)).abs() < 1e-7);
    }
}

#[test]
fn exponential_decay_truncates_before_crossing_and_during_hold() {
    // |0.125 * 0.75^n| < 0.001 first at ceil(log(0.008)/log(0.75)) = 17.
    // Time zero is frame 511. The hold covers frames [528, 544).
    for (frames, active, quiet, complete) in [
        (523, 12, 0, false),
        (528, 17, 0, false),
        (543, 17, 15, false),
        (544, 17, 16, true),
        (576, 17, 48, true),
    ] {
        let settings = Settings {
            measure_ms: frames as f64 / 48.0,
            layout: Layout::Mono,
            ..SETTINGS
        };
        let plan = Plan::new(settings, Probe::Impulse(PULSE)).unwrap();
        let input = plan.stimulus(0).unwrap();
        assert_eq!(input.len(), frames);
        let mut state = 0.0;
        let y = input
            .iter()
            .map(|&x| {
                state = 0.25 * f64::from(x) + 0.75 * state;
                state as f32
            })
            .collect();
        let capture = analyze(&plan, &input, &[y], 0, 0).unwrap().impulse.unwrap();
        let tail = capture.outputs[0].tail.as_ref().unwrap();
        assert_eq!(tail.last_active.frame, 510 + active);
        assert_eq!(tail.quiet_frames, quiet);
        assert_eq!(tail.post_peak.unwrap().amplitude, 0.09375);
        let expected = 20.0 * (active - 1) as f64 * 0.75_f64.log10();
        assert!((tail.decay_db - expected).abs() < 0.000001);
        assert_eq!(
            tail.length,
            if complete {
                Length::Complete {
                    duration_frames: active,
                }
            } else {
                Length::Truncated {
                    lower_bound_frames: active,
                }
            }
        );
    }
}

#[test]
fn impulse_reports_the_float32_sample_sent_to_the_plugin() {
    for (amplitude, sample) in [(-1.0, -1.0), (1.0, 1.0), (-0.50000001, -0.5)] {
        let pulse = Impulse { amplitude, ..PULSE };
        let plan = Plan::new(SETTINGS, Probe::Impulse(pulse)).unwrap();
        assert_eq!(plan.stimulus(0).unwrap()[pulse.offset_frames], sample);
        let json = serde_json::to_value(&plan).unwrap();
        assert_eq!(json["probe"]["amplitude"], f64::from(sample));
        assert!(pulse.to_string().contains(&format!("{sample} linear")));
    }
}

#[test]
fn echoes_exclude_the_prompt_and_fit_each_channel_after_latency_removal() {
    let plan = Plan::new(
        Settings {
            settle_ms: 1.0,
            measure_ms: 1600.0,
            ..SETTINGS
        },
        Probe::Impulse(Impulse {
            amplitude: -0.5,
            ..PULSE
        }),
    )
    .unwrap();
    let input = plan.stimulus(37).unwrap();
    let pulse = 48 + 511;
    // Independent closed form. Left is dry + echoes. Right is 100% wet,
    // with a different initial delay and alternating polarity.
    let output = [0.6_f64, -0.6].map(|feedback| {
        let mut y = vec![0.0005; input.len() + 37]; // below the absolute floor
        let start = pulse + 37;
        if feedback > 0.0 {
            y[start] = input[pulse];
        }
        for i in 0..6 {
            let lag = 12000 * (i + 1) + usize::from(feedback < 0.0) * 127;
            y[start + lag] = (-0.25 * feedback.powi(i as i32)) as f32;
        }
        y
    });
    let capture = analyze(&plan, &input, &output, 37, 0)
        .unwrap()
        .impulse
        .unwrap();
    assert_eq!(capture.tap_separation_frames, 48);
    for (row, feedback) in capture.outputs.iter().zip([0.6_f64, -0.6]) {
        let echoes = row.echoes.as_ref().unwrap();
        assert!(echoes.capture_limited); // the seventh echo lies beyond 1600 ms
        assert_eq!(echoes.unavailable, None);
        let dry = usize::from(feedback > 0.0);
        assert_eq!(echoes.events.len(), 6 + dry);
        if dry == 1 {
            assert_eq!(echoes.events[0].kind, Kind::Prompt);
            assert_eq!(echoes.events[0].gain, 1.0);
        }
        let first = &echoes.events[dry];
        let lag = if dry == 1 { 12000 } else { 12127 };
        assert_eq!(first.kind, Kind::Return);
        assert_eq!(first.marker.frame, pulse + lag);
        assert_eq!(first.marker.delay_frames, lag as i64);
        assert!((first.marker.delay_ms - lag as f64 / 48.0).abs() < 1e-12);
        assert_eq!(first.marker.amplitude, -0.25);
        assert_eq!(first.gain, 0.5);
        let fit = echoes.fit.as_ref().unwrap();
        assert_eq!(fit.observations, 6);
        assert_eq!(fit.spacing_frames, 12000.0);
        assert_eq!(fit.spacing_ms, 250.0);
        assert!((fit.repeat_gain - feedback).abs() < 1e-7);
        assert!((fit.decay_db_per_repeat + 4.4369749923).abs() < 1e-6);
        assert_eq!(fit.max_error_frames, 0.0);
        assert!(fit.max_error_db < 1e-6);
    }
}

fn taps(frames: usize, samples: &[(i64, f32)]) -> Echoes {
    let plan = Plan::new(
        Settings {
            layout: Layout::Mono,
            measure_ms: frames as f64 / 48.0,
            ..SETTINGS
        },
        Probe::Impulse(PULSE),
    )
    .unwrap();
    let input = plan.stimulus(0).unwrap();
    let mut y = vec![0.0; frames];
    for &(lag, sample) in samples {
        y[(511 + lag) as usize] = sample;
    }
    analyze(&plan, &input, &[y], 0, 0)
        .unwrap()
        .impulse
        .unwrap()
        .outputs
        .remove(0)
        .echoes
        .unwrap()
}

#[test]
fn no_fit_from_ringing_early_activity_irregular_timing_or_changing_gain() {
    let dry = taps(1000, &[(0, 0.5)]);
    assert_eq!(dry.events.len(), 1);
    assert_eq!(dry.unavailable, Some(Reason::InsufficientRepeats));
    let ring = taps(1000, &[(0, 0.5), (1, -0.4), (48, 0.25), (97, 0.001)]);
    assert_eq!(ring.events.len(), 2); // 48 consecutive quiet frames, threshold inclusive
    assert!(ring.events[0].ambiguous);
    assert_eq!(ring.events[0].marker.delay_frames, 0);
    assert_eq!(ring.events[1].marker.delay_frames, 97);
    assert_eq!(ring.unavailable, Some(Reason::AmbiguousCluster));
    for (extra, reason) in [
        ((-1, 0.01), Reason::EarlyActivity),
        ((101, -0.125), Reason::AmbiguousCluster),
        ((421, 0.03125), Reason::IrregularSpacing),
        ((400, -0.03125), Reason::InconsistentGain),
        ((400, 0.02), Reason::InconsistentGain),
    ] {
        let echoes = taps(1100, &[(100, 0.25), (200, 0.125), (300, 0.0625), extra]);
        assert_eq!(echoes.unavailable, Some(reason));
        assert!(echoes.fit.is_none());
        assert_eq!(echoes.events.len(), if extra.0 == 101 { 3 } else { 4 });
    }
}

#[test]
fn ringing_in_the_excluded_prompt_does_not_disqualify_isolated_returns() {
    let echoes = taps(
        40000,
        &[
            (0, 0.5),
            (1, -0.4),
            (12000, 0.25),
            (24000, 0.15),
            (36000, 0.09),
        ],
    );
    assert!(echoes.events[0].ambiguous);
    let fit = echoes.fit.unwrap();
    assert_eq!(fit.observations, 3);
    assert_eq!(fit.spacing_frames, 12000.0);
    assert!((fit.repeat_gain - 0.6).abs() < 1e-7);
}

#[test]
fn exactly_half_a_frame_of_jitter_is_inclusive() {
    // The least-squares line is (2604 + 2607*i)/26; at i=5 the error is 13/26.
    let lags = [
        100, 200, 301, 401, 501, 602, 702, 802, 902, 1003, 1103, 1203, 1303,
    ];
    let mut train: Vec<_> = lags
        .into_iter()
        .enumerate()
        .map(|(i, lag)| (lag, 0.25 * 0.8_f32.powi(i as i32)))
        .collect();
    let fit = taps(2000, &train).fit.unwrap();
    assert_eq!(fit.spacing_frames, 2607.0 / 26.0);
    assert_eq!(fit.max_error_frames, 0.5);
    train[5].0 += 1;
    assert_eq!(
        taps(2000, &train).unavailable,
        Some(Reason::IrregularSpacing)
    );
}

#[test]
fn fit_errors_use_all_returns_and_reject_excess_jitter_or_level_drift() {
    // With three points the slope is half the endpoint difference. The
    // largest residual is 2/3 of the middle point's offset from their mean.
    let train = |lag, db: f32| {
        let middle = 0.125 * 10.0_f32.powf(db / 20.0);
        taps(1100, &[(100, 0.25), (lag, middle), (301, 0.0625)])
    };
    let fit = train(200, 0.36).fit.unwrap();
    assert_eq!(fit.spacing_frames, 100.5);
    assert!((fit.max_error_frames - 1.0 / 3.0).abs() < 1e-12);
    assert!((fit.max_error_db - 0.24).abs() < 1e-6);
    assert!((fit.decay_db_per_repeat + 6.020599913).abs() < 1e-9);
    assert_eq!(train(199, 0.0).unavailable, Some(Reason::IrregularSpacing));
    assert_eq!(train(200, 0.39).unavailable, Some(Reason::InconsistentGain));
}

#[test]
fn a_quiet_gap_or_an_open_last_cluster_does_not_complete_a_train() {
    let train = [(0, 0.5), (100, 0.25), (200, 0.125), (300, 0.0625)];
    let short = taps(780, &train[..3]); // 68 quiet frames, longer than hold and separation
    assert!(short.capture_limited);
    assert_eq!(short.unavailable, Some(Reason::InsufficientRepeats));
    let edge = taps(859, &train); // 47 quiet frames, not enough to close the last cluster
    assert!(edge.capture_limited);
    assert_eq!(edge.unavailable, Some(Reason::CaptureLimit));
    assert_eq!(edge.events.len(), 4);
    assert!(edge.fit.is_none());
    let resolved = taps(860, &train);
    assert!(resolved.capture_limited);
    // A log10 / powf round trip for exactly 1/2 costs one ULP.
    assert!((resolved.fit.unwrap().repeat_gain - 0.5).abs() <= 0.5 * f64::EPSILON);
    assert!(!taps(912, &train).capture_limited);
}

#[test]
fn placement_and_level_are_checked_before_rendering() {
    for bad in [
        Impulse {
            hold_frames: 0,
            ..PULSE
        },
        Impulse {
            offset_frames: 576,
            ..PULSE
        },
        Impulse {
            offset_frames: usize::MAX,
            ..PULSE
        },
        Impulse {
            amplitude: 0.0,
            ..PULSE
        },
        Impulse {
            amplitude: -1.01,
            ..PULSE
        },
        Impulse {
            amplitude: f64::NAN,
            ..PULSE
        },
        Impulse {
            threshold: 0.0,
            ..PULSE
        },
    ] {
        assert!(Plan::new(SETTINGS, Probe::Impulse(bad)).is_err());
    }
    let plan = Plan::new(SETTINGS, Probe::Impulse(PULSE)).unwrap();
    assert!(plan.stimulus(2_880_000 - 576 + 1).is_err());
}
