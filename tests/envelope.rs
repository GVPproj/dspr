use dspr::envelope::Edge::{Attack, Release};
use dspr::envelope::{Capture, Envelope, Unavailable};
use dspr::probe::{Layout, Plan, Probe, Settings, analyze};
use std::f64::consts::TAU;

const ENV: Envelope = Envelope {
    frequency_hz: 1000.,
    low_dbfs_peak: -36.,
    high_dbfs_peak: -12.,
    repetitions: 1,
    burst: false,
    window_frames: 48,
};
const SETTINGS: Settings = Settings {
    sample_rate_hz: 48_000,
    layout: Layout::Stereo,
    block_frames: 127,
    settle_ms: 1.125,
    measure_ms: 450.,
};

fn close(actual: Option<f64>, expected: f64, tolerance: f64) {
    assert!(
        (actual.unwrap() - expected).abs() <= tolerance,
        "{actual:?} vs {expected}"
    );
}

fn capture(plan: &Plan, input: &[f32], output: &[Vec<f32>], latency: usize) -> Capture {
    analyze(plan, input, output, latency, 0)
        .unwrap()
        .envelope
        .unwrap()
}

#[test]
fn phase_runs_through_settling_blocks_steps_and_silent_gaps() {
    // 54 settling frames, then 29,427 divided by five. No boundary is
    // constrained to a carrier cycle or a processing block.
    let boundaries = [54, 5939, 11824, 17710, 23595, 29481];
    for burst in [false, true] {
        let probe = Envelope {
            repetitions: 2,
            burst,
            ..ENV
        };
        for block_frames in [127, 512] {
            let settings = Settings {
                block_frames,
                measure_ms: 613.0625,
                ..SETTINGS
            };
            let plan = Plan::new(settings, Probe::Envelope(probe)).unwrap();
            let input = plan.stimulus(37).unwrap();
            assert_eq!(input.len(), boundaries[5]);
            for (frame, &x) in input.iter().enumerate() {
                let high = (5939..11824).contains(&frame) || (17710..23595).contains(&frame);
                let peak = if high {
                    10_f64.powf(-0.6)
                } else if burst {
                    0.
                } else {
                    10_f64.powf(-1.8)
                };
                let expected = peak * (TAU * (frame % 48) as f64 / 48.).sin();
                assert!((f64::from(x) - expected).abs() < 2e-8, "frame {frame}");
            }
            let output = [1., 0.5].map(|gain| {
                let mut raw = vec![0.; 37];
                for block in input.chunks(block_frames as usize) {
                    raw.extend(block.iter().map(|&s| s * gain));
                }
                raw
            });
            let c = capture(&plan, &input, &output, 37);
            assert_eq!((c.removed_frames, c.settle_frames), (37, 54));
            assert_eq!(c.phase_rad, 0.);
            assert_eq!(c.segments.len(), 5);
            assert_eq!(c.detector.resolution_ms, 1.);
            assert_eq!(c.detector.hop_frames, 48);
            for (i, s) in c.segments.iter().enumerate() {
                assert_eq!(s.frames, boundaries[i]..boundaries[i + 1]);
                assert_eq!(s.duration_frames, s.frames.len());
                let end = s.frames.start + 122 * 48;
                assert_eq!(s.plateau_frames, end - 240..end);
                let gap = burst && i % 2 == 0;
                let peak = if i % 2 == 0 { -36. } else { -12. };
                assert_eq!(s.level_dbfs_peak, (!gap).then_some(peak));
                for (row, expected) in c.outputs.iter().zip([0., -6.0206]) {
                    let points = row
                        .trace
                        .iter()
                        .filter(|p| s.frames.contains(&(p.center_frame as usize)))
                        .collect::<Vec<_>>();
                    assert!(!points.is_empty());
                    assert_eq!(points[0].center_frame, (s.frames.start + 24) as f64);
                    for p in points {
                        assert!(p.center_frame + 24. <= s.frames.end as f64);
                        if gap {
                            assert!(p.input_dbfs_rms.is_none() && p.gain_db.is_none());
                            assert_eq!(p.unavailable, Some(Unavailable::BelowInputFloor));
                        } else {
                            close(p.input_dbfs_rms, peak - 3.0103, 0.01);
                            close(p.output_dbfs_rms, peak - 3.0103 + expected, 0.01);
                            close(p.gain_db, expected, 0.01);
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn known_ramps_through_the_detector_from_unity_and_existing_reduction() {
    // 150 ms per segment. Both repetitions have a 50 ms attack, a
    // 100 ms release and one whole cycle of overshoot in each direction.
    let plan = Plan::new(
        Settings {
            measure_ms: 750.,
            ..SETTINGS
        },
        Probe::Envelope(Envelope {
            repetitions: 2,
            ..ENV
        }),
    )
    .unwrap();
    let input = plan.stimulus(37).unwrap();
    let output = [0., -4.].map(|base| {
        let mut raw = vec![0.; 37];
        for (i, x) in input.iter().enumerate() {
            let frame = i.saturating_sub(54);
            let ms = (frame % 7200) as f64 / 48.;
            let gain = base
                + match frame / 7200 {
                    0 => 0.,
                    1 | 3 if (52.0..53.0).contains(&ms) => -13.,
                    1 | 3 => -10. * (ms / 50.).min(1.),
                    _ if (104.0..105.0).contains(&ms) => 2.,
                    _ => -10. + 10. * (ms / 100.).min(1.),
                };
            raw.push(x * 10_f64.powf(gain / 20.) as f32);
        }
        raw
    });
    let c = capture(&plan, &input, &output, 37);
    assert!(c.transition("mono", 1, Attack).is_none());
    assert!(c.transition("left", 0, Attack).is_none());
    assert!(c.transition("left", 3, Attack).is_none());
    for (channel, base) in [("left", 0.), ("right", -4.)] {
        for rep in 1..=2 {
            for (edge, before, after, ms, overshoot) in [
                (Attack, base, base - 10., 50., 3.),
                (Release, base - 10., base, 100., 2.),
            ] {
                let t = c.transition(channel, rep, edge).unwrap();
                assert_eq!(t.unavailable, None);
                assert_eq!(
                    t.step_frame,
                    54 + 7200 * (2 * rep - usize::from(edge == Attack))
                );
                close(t.before_db, before, 0.01);
                close(t.after_db, after, 0.01);
                close(t.crossing_10_ms, 0.1 * ms, 1.);
                close(t.crossing_90_ms, 0.9 * ms, 1.);
                close(t.duration_ms, 0.8 * ms, 1.);
                close(t.overshoot_db, overshoot, 0.01);
            }
        }
    }

    // The same audio at 2 ms resolution should preserve the ramp timing but
    // average the 1 ms excursion with one cycle of settled power.
    let wide = Plan::new(
        plan.settings,
        Probe::Envelope(Envelope {
            repetitions: 2,
            window_frames: 96,
            ..ENV
        }),
    )
    .unwrap();
    assert_eq!(wide.stimulus(37).unwrap(), input);
    let c = capture(&wide, &input, &output, 37);
    assert_eq!(c.detector.resolution_ms, 2.);
    assert_eq!(c.detector.hop_frames, 96);
    let attack = c.transition("left", 1, Attack).unwrap();
    close(attack.duration_ms, 40., 2.);
    close(
        attack.overshoot_db,
        -10. * ((1. + 10_f64.powf(-0.3)) / 2.).log10(),
        0.01,
    );
    close(
        c.transition("right", 2, Release).unwrap().duration_ms,
        80.,
        2.,
    );
}

#[test]
fn weak_or_missing_reference_is_a_gap_even_with_output_signal() {
    for burst in [false, true] {
        let env = Envelope {
            burst,
            low_dbfs_peak: -130.,
            ..ENV
        };
        let plan = Plan::new(SETTINGS, Probe::Envelope(env)).unwrap();
        let input = plan.stimulus(0).unwrap();
        let output = [vec![0.1; input.len()], input.clone()];
        let c = capture(&plan, &input, &output, 0);
        for row in &c.outputs {
            assert_eq!(row.trace.len(), 450);
            for (i, p) in row.trace.iter().enumerate() {
                assert_eq!(p.gain_db.is_some(), (150..300).contains(&i));
            }
            for t in &row.transitions {
                assert_eq!(t.unavailable, Some(Unavailable::BelowInputFloor));
                assert_eq!(t.before_db.is_none(), t.edge == Attack);
                assert_eq!(t.after_db.is_none(), t.edge == Release);
                assert!(t.duration_ms.is_none() && t.overshoot_db.is_none());
            }
        }
        let json = serde_json::to_value(&c).unwrap();
        assert_eq!(json["detector"]["floor_dbfs_rms"], -120.);
        assert_eq!(json["detector"]["resolution_ms"], 1.);
        assert_eq!(
            json["outputs"][0]["trace"][0]["unavailable"],
            "below_input_floor"
        );
        assert!(json["outputs"][0]["trace"][0]["gain_db"].is_null());
    }
}

#[test]
fn weak_input_cannot_supply_a_whole_capture_gain() {
    let plan = Plan::new(
        SETTINGS,
        Probe::Envelope(Envelope {
            low_dbfs_peak: -140.,
            high_dbfs_peak: -130.,
            ..ENV
        }),
    )
    .unwrap();
    let x = plan.stimulus(0).unwrap();
    let analysis = analyze(&plan, &x, &[x.clone(), x.clone()], 0, 0).unwrap();
    for channel in &analysis.channels {
        assert!(channel.input.rms > 0.);
        assert_eq!(channel.gain_db, None);
    }
}

#[test]
fn a_delayed_instantaneous_gain_jump_is_not_a_resolved_ramp() {
    let plan = Plan::new(
        Settings {
            settle_ms: 0.,
            ..SETTINGS
        },
        Probe::Envelope(ENV),
    )
    .unwrap();
    let x = plan.stimulus(0).unwrap();
    let mut y = x.clone();
    // A jump 1.5 ms into each segment mixes two gains in one RMS window.
    // Interpolating to either side of that window alone gives a spurious 1.48 ms attack.
    for s in &mut y[7200 + 72..14400 + 72] {
        *s *= 10_f32.powf(-0.5);
    }
    let c = capture(&plan, &x, &[y.clone(), y], 0);
    for t in &c.outputs[0].transitions {
        assert_eq!(t.duration_ms, None);
        assert_eq!(t.unavailable, Some(Unavailable::BelowResolution));
        close(t.overshoot_db, 0., 0.001);
    }
}

#[test]
fn missing_or_unresolved_timing_never_becomes_zero_ms() {
    let plan = Plan::new(SETTINGS, Probe::Envelope(ENV)).unwrap();
    let x = plan.stimulus(37).unwrap();
    for reason in [
        Unavailable::InvalidAudio,
        Unavailable::SilentOutput,
        Unavailable::InsufficientChange,
        Unavailable::UnstablePlateau,
        Unavailable::BelowResolution,
    ] {
        let mut raw = vec![0.; 37];
        raw.extend_from_slice(&x);
        match reason {
            Unavailable::InvalidAudio => raw[0] = f32::NAN, // discarded prefix
            Unavailable::SilentOutput => raw.fill(0.),
            Unavailable::InsufficientChange => (),
            Unavailable::UnstablePlateau => {
                for (i, s) in raw[37 + 54 + 7200..37 + 54 + 14400].iter_mut().enumerate() {
                    *s *= 10_f32.powf(-0.5 * i as f32 / 9600.);
                }
            }
            Unavailable::BelowResolution => {
                for s in &mut raw[37 + 54 + 7200..37 + 54 + 14400] {
                    *s *= 0.5;
                }
            }
            _ => unreachable!(),
        }
        let c = capture(&plan, &x, &[raw.clone(), raw], 37);
        for t in &c.outputs[0].transitions {
            assert_eq!(t.unavailable, Some(reason));
            assert!(
                t.duration_ms.is_none() && t.crossing_10_ms.is_none() && t.crossing_90_ms.is_none()
            );
        }
    }
}

#[test]
fn invalid_stimulus_and_impossible_analysis_are_rejected_before_render() {
    let reject = |bad| {
        assert!(
            Plan::new(SETTINGS, Probe::Envelope(bad)).is_err(),
            "{bad:?}"
        )
    };
    for frequency_hz in [0., f64::NAN, 24_000., 999.] {
        reject(Envelope {
            frequency_hz,
            ..ENV
        });
    }
    for high_dbfs_peak in [f64::NAN, 0.01, -36., -42.] {
        reject(Envelope {
            high_dbfs_peak,
            ..ENV
        });
    }
    reject(Envelope {
        low_dbfs_peak: -1000.,
        ..ENV
    });
    for window_frames in [0, 47, usize::MAX] {
        reject(Envelope {
            window_frames,
            ..ENV
        });
    }
    for repetitions in [0, 33, usize::MAX] {
        reject(Envelope { repetitions, ..ENV });
    }
    for measure_ms in [14.97, 60_000.] {
        assert!(
            Plan::new(
                Settings {
                    measure_ms,
                    ..SETTINGS
                },
                Probe::Envelope(ENV)
            )
            .is_err()
        );
    }
    let plan = Plan::new(
        Settings {
            measure_ms: 15.,
            ..SETTINGS
        },
        Probe::Envelope(ENV),
    )
    .unwrap();
    assert!(plan.stimulus(2_880_000 - 54 - 720 + 1).is_err());
}

#[test]
fn full_frame_budget_bounds_evidence_without_decimating_timing() {
    let env = Envelope {
        repetitions: 32,
        ..ENV
    };
    let plan = Plan::new(
        Settings {
            settle_ms: 0.,
            measure_ms: 60_000.,
            layout: Layout::Mono,
            ..SETTINGS
        },
        Probe::Envelope(env),
    )
    .unwrap();
    let x = plan.stimulus(0).unwrap();
    let mut y = x.clone();
    let step = 2_880_000 / 65;
    for (i, s) in y[step..2 * step].iter_mut().enumerate() {
        *s *= 10_f32.powf(-0.5 * (i as f32 / 2400.).min(1.));
    }
    let c = capture(&plan, &x, &[y], 0);
    assert!(c.detector.trace_bucket_windows > 50);
    assert!(c.outputs[0].trace.len() <= 2304);
    assert!(serde_json::to_vec(&c).unwrap().len() < 500_000);
    close(
        c.transition("mono", 1, Attack).unwrap().duration_ms,
        40.,
        1.,
    );
}
