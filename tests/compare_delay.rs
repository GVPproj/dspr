//! Known answers in impulse-relative frames, independent of the native host.
use dspr::compare::compare_delay;
use dspr::delay::{Capture, Delay, Options, Reason, Side};
use dspr::probe::{Layout, Settings, analyze_channels};

const SETTINGS: Settings = Settings {
    sample_rate_hz: 48_000,
    layout: Layout::Stereo,
    block_frames: 127,
    settle_ms: 2.,
    measure_ms: 40.,
};
const PULSE: Delay = Delay {
    offset_frames: 31,
    amplitude: 0.5,
    threshold: 0.00001,
};

fn capture(input: Side, latency: usize, taps: &[(usize, usize, f32)]) -> Capture {
    observe(input, latency, taps, &[])
}

fn observe(input: Side, latency: usize, taps: &[(usize, usize, f32)], gates: &[&str]) -> Capture {
    let plan = PULSE.plans(SETTINGS).unwrap()[input as usize]
        .clone()
        .with_delay_details(Options {
            gates: gates.iter().map(|s| s.parse().unwrap()).collect(),
            ..Default::default()
        })
        .unwrap();
    let stimulus = plan.input(latency as u32).unwrap();
    let mut audio = vec![vec![0.; 2016 + latency]; 2];
    let at = 127 + latency; // 96 settling + 31 offset
    audio[input as usize][at] = 0.75;
    for &(channel, lag, peak) in taps {
        audio[channel][at + lag] = peak;
    }
    analyze_channels(&plan, &stimulus, &audio, latency, 0)
        .unwrap()
        .delay
        .unwrap()
}

#[test]
fn isolated_bipolar_packet_keeps_its_rejection_but_supports_gated_readings() {
    // A 65-frame bipolar FIR, 32 frames between coefficients. Its power
    // response relative to the 0.5 input is (21 - 20 cos(w) + 8 cos(2w))/64.
    let band = |start: f64, step: f64| {
        (0..9)
            .map(|i| {
                let w = std::f64::consts::TAU * 32. * (start + i as f64 * step) / 48000.;
                10. * ((21. - 20. * w.cos() + 8. * (2. * w).cos()) / 64.).log10()
            })
            .sum::<f64>()
            / 9.
    };
    let ring = |latency, gain: f32| {
        observe(
            Side::Left,
            latency,
            &[
                (1, 300, -0.25 * gain),
                (1, 332, 0.125 * gain),
                (1, 364, -0.0625 * gain),
            ],
            &["left:right:290:380"],
        )
    };
    let a = ring(37, 1.);
    let b = ring(0, 0.5);
    assert_eq!(a.returns[0].unavailable, Some(Reason::AmbiguousCluster));
    assert!(a.returns[0].low_db.is_none() && a.fit.is_none());
    let gate = &a.details.as_ref().unwrap().gates[0];
    assert_eq!(gate.lag_frames, 290..380);
    assert_eq!(gate.energy, Some(21. / 256.));
    assert!((gate.low_db.unwrap() - band(750., 93.75)).abs() < 1e-9);
    assert!((gate.high_db.unwrap() - band(12000., 750.)).abs() < 1e-9);
    let result = compare_delay(&a, &b, 0).unwrap();
    assert!(!result.complete);
    assert_eq!(result.paths[1].matched, 0);
    assert!(result.paths[1].events[0].delta.is_none());
    let gated = &result.gates[0];
    assert_eq!(gated.energy.delta, Some(-63. / 1024.));
    for db in [gated.low_db.delta, gated.high_db.delta] {
        assert!((db.unwrap() + 6.02059991328).abs() < 1e-9);
    }
}

#[test]
fn gates_withhold_unsupported_readings_without_silently_shortening_the_window() {
    let one = [(0, 300, 0.25)];
    for (taps, gate, problem) in [
        (&one[..], "left:left:400:500", "no_return"),
        (&one, "left:left:290:2000", "capture_limit"),
        (
            &[(0, 300, 0.25), (0, 304, -0.25)],
            "left:left:290:303",
            "truncated",
        ),
        (
            &[(0, 300, 0.25), (1, 310, 0.25)],
            "left:left:290:320",
            "overlap",
        ),
        (
            &[(0, 300, 0.25), (0, 400, 0.25)],
            "left:left:290:420",
            "overlap",
        ),
        (&[(0, 300, 0.00002)], "left:left:290:320", "weak"),
        (&[(0, 300, f32::NAN)], "left:left:290:320", "invalid_audio"),
    ] {
        let a = observe(Side::Left, 0, taps, &[gate]);
        let reading = &a.details.as_ref().unwrap().gates[0];
        assert_eq!(
            serde_json::to_value(reading).unwrap()["unavailable"],
            problem
        );
        assert!(reading.energy.is_none() && reading.low_db.is_none() && reading.high_db.is_none());
        if problem == "invalid_audio" {
            assert_eq!(compare_delay(&a, &a, 0).err().unwrap().exit, 1);
        } else {
            let result = compare_delay(&a, &a, 0).unwrap();
            assert!(!result.complete);
            assert!(result.gates[0].energy.delta.is_none());
        }
    }
    // 1 - z^-4 has a notch at 12 kHz, not in the low band.
    let a = observe(
        Side::Left,
        0,
        &[(0, 300, 0.25), (0, 304, -0.25)],
        &["left:left:290:320"],
    );
    let g = &compare_delay(&a, &a, 0).unwrap().gates[0];
    assert_eq!(g.energy.reference, Some(0.125));
    assert_eq!(g.low_db.delta, Some(0.));
    assert_eq!(g.high_db.reference_unavailable, Some("weak_band"));
    assert!(g.high_db.delta.is_none());
}

#[test]
fn invalid_audio_does_not_mask_an_independently_missing_gate() {
    let gates = ["left:left:290:320"];
    let a = observe(Side::Left, 0, &[], &gates);
    let b = observe(Side::Left, 0, &[(0, 300, f32::NAN)], &gates);
    let error = compare_delay(&a, &b, 0).err().unwrap();
    assert_eq!((error.kind, error.exit), ("unavailable_gate", 2));
}

#[test]
fn a_gate_inside_a_ringing_prompt_is_contaminated_even_without_a_delayed_packet() {
    // The prompt at lag 0 and its next 20 samples form one cluster at 48 kHz.
    let taps: Vec<_> = (1..=20).map(|lag| (0, lag, 0.25)).collect();
    let a = observe(Side::Left, 0, &taps, &["left:left:5:15"]);
    assert!(a.returns.is_empty());
    assert_eq!(
        a.gates()[0].unavailable,
        Some(dspr::delay::GateProblem::Overlap)
    );
    assert!(a.gates()[0].energy.is_none());
}

#[test]
fn an_early_cluster_spilling_into_the_gate_contaminates_an_otherwise_isolated_return() {
    let [plan, _] = PULSE.plans(SETTINGS).unwrap();
    let plan = plan
        .with_delay_details(Options {
            gates: vec!["left:left:1:120".parse().unwrap()],
            ..Default::default()
        })
        .unwrap();
    let mut audio = vec![vec![0.; 2016]; 2];
    for frame in [126, 137, 227] {
        audio[0][frame] = 0.25;
    }
    let a = analyze_channels(&plan, &plan.input(0).unwrap(), &audio, 0, 0)
        .unwrap()
        .delay
        .unwrap();
    assert_eq!(a.unavailable, Some(Reason::EarlyActivity));
    let gate = &a.details.unwrap().gates[0];
    assert_eq!(gate.unavailable, Some(dspr::delay::GateProblem::Overlap));
    assert!(gate.energy.is_none());
}

#[test]
fn overlapping_gate_requests_on_the_same_path_are_invalid() {
    for bad in [
        "left:left:0:2",
        "left:right:4:3",
        "left:right:1:1",
        "mono:left:1:2",
    ] {
        assert!(bad.parse::<dspr::delay::Gate>().is_err());
    }
    let [plan, _] = PULSE.plans(SETTINGS).unwrap();
    let options = Options {
        gates: ["left:right:290:380", "left:right:350:450"]
            .map(|s| s.parse().unwrap())
            .into(),
        ..Default::default()
    };
    assert_eq!(
        plan.with_delay_details(options).unwrap_err().kind,
        "invalid_gate"
    );
}

#[test]
fn missing_extra_swapped_and_tied_taps_never_shift_later_pairs() {
    let left = |lags: &[usize]| {
        capture(
            Side::Left,
            0,
            &lags.iter().map(|&lag| (0, lag, 0.25)).collect::<Vec<_>>(),
        )
    };
    let a = left(&[200, 400, 600, 900]);
    let b = left(&[200, 570, 630, 903, 1100]);
    for (reference, candidate, shift) in [(&a, &b, 3), (&b, &a, -3)] {
        let result = compare_delay(reference, candidate, 30).unwrap();
        assert!(!result.complete);
        let path = &result.paths[0];
        assert_eq!((path.matched, path.events.len()), (2, 7));
        let shifts: Vec<_> = path
            .events
            .iter()
            .filter_map(|e| e.delta.as_ref().map(|d| d.lag_frames))
            .collect();
        assert_eq!(shifts, [0, shift]);
        let rows = serde_json::to_value(path).unwrap();
        for row in rows["events"].as_array().unwrap() {
            let lag = row["reference"]["lag_frames"]
                .as_u64()
                .or(row["candidate"]["lag_frames"].as_u64())
                .unwrap();
            match lag {
                400 | 1100 => assert_eq!(row["status"], "unmatched"),
                570 | 600 | 630 => assert_eq!(row["status"], "ambiguous"),
                _ => assert_eq!(row["status"], "matched"),
            }
        }
    }
    let swapped = capture(Side::Left, 0, &[(1, 200, 0.25)]);
    let result = compare_delay(&left(&[200]), &swapped, 1000).unwrap();
    assert!(!result.complete);
    assert!(
        result
            .paths
            .iter()
            .all(|p| p.matched == 0 && p.events.len() == 1)
    );
}

#[test]
fn onset_level_and_polarity_are_independent_of_prompts_and_declared_latency() {
    for input in [Side::Left, Side::Right] {
        let channel = 1 - input as usize;
        let a = capture(input, 37, &[(channel, 300, 0.25)]);
        for (lag, peak, shift, linear, db, flipped) in [
            (300, 0.25, 0, 0., 0., false),
            (303, 0.25, 3, 0., 0., false),
            (300, 0.125, 0, -0.125, -6.02059991328, false),
            (300, -0.25, 0, -0.5, 0., true),
        ] {
            let b = capture(input, 0, &[(channel, lag, peak)]);
            let result = compare_delay(&a, &b, 3).unwrap();
            assert!(result.complete);
            assert!(result.paths[input as usize].events.is_empty());
            let path = &result.paths[channel];
            assert_eq!((path.matched, path.events.len()), (1, 1));
            let row = &path.events[0];
            assert_eq!(row.reference.as_ref().unwrap().lag_frames, 300);
            assert_eq!(row.candidate.as_ref().unwrap().peak, peak);
            let delta = row.delta.as_ref().unwrap();
            assert_eq!(delta.lag_frames, shift);
            assert_eq!(delta.peak, linear);
            assert_eq!(delta.polarity_changed, flipped);
            for value in [
                delta.peak_gain_db,
                delta.low_db.unwrap(),
                delta.high_db.unwrap(),
            ] {
                assert!((value - db).abs() < 1e-9, "{value} vs {db} dB");
            }
        }
    }
}
