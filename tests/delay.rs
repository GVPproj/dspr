//! Known-answer stereo impulse experiments, independent of the native host.
use dspr::delay::{Capture, Delay, Reason, Status};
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
    amplitude: -0.5,
    threshold: 0.00001,
};
const LATENCY: usize = 37;

fn close(actual: Option<f64>, expected: f64) {
    let actual = actual.unwrap();
    assert!(
        (actual - expected).abs() < 0.00001,
        "{actual} vs {expected} dB"
    );
}

#[test]
fn one_sided_input_survives_latency_flush_and_wrong_stimuli_are_rejected() {
    for (index, plan) in PULSE.plans(SETTINGS).unwrap().into_iter().enumerate() {
        let mut input = plan.input(LATENCY as u32).unwrap();
        assert_eq!(input[index][127], -0.5);
        input[index][127] = 0.;
        assert_eq!(input, vec![vec![0.; 2016]; 2]);
        let output = vec![vec![0.; 2016 + LATENCY]; 2];
        assert!(analyze_channels(&plan, &input, &output, LATENCY, 0).is_err());
        input[0][127] = -0.5;
        input[1][127] = -0.5;
        assert!(analyze_channels(&plan, &input, &output, LATENCY, 0).is_err());
        assert!(plan.stimulus(0).is_err());
    }
}

#[test]
fn delay_cannot_use_a_shared_fft_reference() {
    let fft = dspr::spectrum::Options {
        fft_length: 256,
        window: dspr::spectrum::Window::Hann,
        overlap_frames: 0,
        band_from_hz: 0.,
        band_to_hz: None,
    };
    for plan in PULSE.plans(SETTINGS).unwrap() {
        assert_eq!(plan.with_fft(fft).unwrap_err().kind, "invalid_fft");
    }
}

#[test]
fn compare_cascaded_and_fixed_fir_against_their_closed_form_in_both_directions() {
    // FIR H = (3 + z^-1)/4. Analytic |H|² = (10 + 6 cos(w))/16.
    let loss = |a: f64, b: f64| {
        (0..=8)
            .map(|i| {
                let w = std::f64::consts::TAU * (a + (b - a) * i as f64 / 8.) / 48000.;
                10. * ((10. + 6. * w.cos()) / 16.).log10()
            })
            .sum::<f64>()
            / 9.
    };
    let low = loss(750., 1500.);
    let high = loss(12000., 18000.);
    let decay = 20. * 0.6_f64.log10();
    for (alternating, fixed, crossed) in [
        (true, false, false),
        (false, false, false),
        (true, true, true),
    ] {
        for (side, plan) in PULSE.plans(SETTINGS).unwrap().into_iter().enumerate() {
            let input = plan.input(LATENCY as u32).unwrap();
            let mut output = vec![vec![0.; plan.measurement.end + LATENCY]; 2];
            let raw = 127 + LATENCY;
            output[side][raw] = 0.875; // A louder, opposite polarity prompt isn't a repeat.
            let route =
                |n: usize| side ^ usize::from(crossed) ^ (usize::from(alternating) * (n % 2));
            let order = |n: usize| if fixed { 1 } else { n };
            // Binomial coefficients for H^n, not a recursive delay simulation.
            for n in 0..6 {
                let mut c = -0.25 * 0.6_f64.powi(n as i32) * 0.75_f64.powi(order(n) as i32);
                for k in 0..=order(n) {
                    output[route(n)][raw + 300 * (n + 1) + k] = c as f32;
                    c *= (order(n) - k) as f64 / (3. * (k + 1) as f64);
                }
            }
            let analysis = analyze_channels(&plan, &input, &output, LATENCY, 0).unwrap();
            let delay = analysis.delay.unwrap();
            assert_eq!(delay.stimulus_frame, 127);
            assert_eq!(delay.removed_frames, LATENCY);
            assert_eq!(delay.low_hz, [750., 1500.]);
            assert_eq!(delay.high_hz, [12000., 18000.]);
            assert_eq!(delay.returns.len(), 6);
            assert_eq!(
                delay.outputs[1 - side].status,
                if alternating {
                    Status::Detected
                } else {
                    Status::Absent
                }
            );
            let fit = delay.fit.unwrap();
            assert_eq!(fit.alternating, alternating);
            assert_eq!(fit.first_crossed, crossed);
            assert_eq!(fit.spacing_frames, 300.);
            assert_eq!(fit.spacing_ms, 6.25);
            assert_eq!(fit.max_error_frames, 0.);
            for (n, echo) in delay.returns.iter().enumerate() {
                let at = 127 + 300 * (n + 1);
                assert_eq!(echo.channel.name(), Layout::Stereo.channels()[route(n)]);
                assert_eq!(echo.onset_frame, at);
                assert_eq!(echo.gate, Some(at - 24..at + order(n) + 1 + 24));
                assert_eq!(echo.delay_frames, 300 * (n + 1));
                let gain = 20. * 0.5_f64.log10() + decay * n as f64;
                close(echo.low_db, gain + order(n) as f64 * low);
                close(echo.high_db, gain + order(n) as f64 * high);
                if n == 0 {
                    assert_eq!(echo.low_change_db, None);
                    assert_eq!(echo.high_change_db, None);
                } else {
                    close(echo.low_change_db, decay + if fixed { 0. } else { low });
                    close(echo.high_change_db, decay + if fixed { 0. } else { high });
                }
            }
            close(fit.low_db_per_repeat, decay + if fixed { 0. } else { low });
            close(
                fit.high_db_per_repeat,
                decay + if fixed { 0. } else { high },
            );
        }
    }
}

// Frame offsets here are relative to the impulse, not raw or capture indices.
fn observe(taps: &[(usize, i32, f32)]) -> Capture {
    let [plan, _] = PULSE.plans(SETTINGS).unwrap();
    let input = plan.input(0).unwrap();
    let mut output = vec![vec![0.; plan.measurement.end + LATENCY]; 2];
    for &(ch, lag, y) in taps {
        output[ch][(127 + lag + LATENCY as i32) as usize] = y;
    }
    analyze_channels(&plan, &input, &output, LATENCY, 0)
        .unwrap()
        .delay
        .unwrap()
}

#[test]
fn threshold_preview_shows_merged_ringing_without_rescoring_the_reference() {
    let [plan, _] = Delay {
        threshold: 0.001,
        ..PULSE
    }
    .plans(SETTINGS)
    .unwrap();
    let details = |list| dspr::delay::Options {
        pulse_details: true,
        preview_thresholds: list,
        ..Default::default()
    };
    for invalid in [vec![0.], vec![f32::NAN], vec![0.01; 5], vec![0.1, 0.1]] {
        assert!(plan.clone().with_delay_details(details(invalid)).is_err());
    }
    let plan = plan
        .with_delay_details(details(vec![0.00001, 0.5]))
        .unwrap();
    let x = plan.input(0).unwrap();
    let mut y = vec![vec![0.; plan.measurement.end]; 2];
    y[0][127] = 0.125;
    y[1][127] = -0.125;
    y[0][227] = -0.25;
    y[0][251] = 0.0001;
    let d = analyze_channels(&plan, &x, &y, 0, 0)
        .unwrap()
        .delay
        .unwrap();
    let info = d.details.as_ref().unwrap();
    assert_eq!(info.supported_lag_frames, Some([17, 1840]));
    assert_eq!(info.overlap, 0);
    assert_eq!(d.outputs[0].prompt.as_ref().unwrap().strength, -0.25);
    assert_eq!(d.outputs[1].prompt.as_ref().unwrap().strength, 0.25);
    assert_eq!(d.outputs[1].status, Status::Absent);
    assert_eq!(d.outputs[0].status, Status::Detected);
    assert_eq!(d.returns.len(), 1);
    assert_eq!(d.returns[0].cluster.as_ref().unwrap().gate, 227..228);
    let low = &info.previews[0];
    assert_eq!(low.threshold, 0.00001);
    assert_eq!(low.outputs[0].status, Status::Unresolved);
    assert!(low.returns[0].cluster.ambiguous);
    assert_eq!(low.returns[0].cluster.gate, 227..252);
    assert_eq!(low.returns[0].cluster.strength, 0.5);
    assert_eq!(info.previews[1].outputs[0].status, Status::Absent);
    assert!(d.fit.is_none());
}

#[test]
fn alternating_loss_balances_both_directions_even_with_an_odd_number_of_steps() {
    // Flat 0.6 feedback. Only the right output has a fixed [0.99, 0.01] FIR.
    // Four returns give two steps in one direction and one in the other.
    let decay = 20. * 0.6_f64.log10();
    for first in [0, 1] {
        let mut taps = Vec::new();
        for n in 0..4 {
            let lag = 300 * (n + 1);
            let y = 0.25 * 0.6_f32.powi(n);
            if n % 2 == first {
                taps.push((0, lag, y));
            } else {
                taps.extend([(1, lag, y * 0.99), (1, lag + 1, y * 0.01)]);
            }
        }
        let d = observe(&taps);
        let fit = d.fit.unwrap();
        close(fit.low_db_per_repeat, decay);
        close(fit.high_db_per_repeat, decay);
        // Keep the actual measured changes, including the output EQ difference.
        let direction = if first == 0 { -1. } else { 1. };
        close(d.returns[1].high_change_db, decay + direction * 0.11952622);
        close(d.returns[2].high_change_db, decay - direction * 0.11952622);
    }
}

#[test]
fn a_fault_on_either_output_breaks_adjacency_but_keeps_valid_packet_levels() {
    for bad in [0, 1] {
        let good = 1 - bad;
        let d = observe(&[
            (bad, -140, f32::NAN), // settling, before the capture
            (good, 100, 0.5),
            (bad, 200, 0.25),
            (good, 300, 0.125),
        ]);
        assert_eq!(d.unavailable, Some(Reason::InvalidAudio));
        assert_eq!(d.returns.len(), 2);
        let last = &d.returns[1];
        close(last.low_db, 20. * 0.25_f64.log10());
        close(last.high_db, 20. * 0.25_f64.log10());
        assert!(last.low_change_db.is_none() && last.high_change_db.is_none());
    }
}

#[test]
fn reject_partial_overlapping_weak_or_unresolved_packets_without_bridging_the_gap() {
    let merged = observe(&[(0, 0, 0.5), (0, 40, 0.25)]);
    assert_eq!(merged.outputs[0].status, Status::Unresolved);
    assert_eq!(merged.unavailable, Some(Reason::UnresolvedReturn));
    let last = 2016 - 127 - 1;
    let complete = observe(&[(0, last - 48, 0.1)]);
    assert_eq!(complete.returns[0].unavailable, None);
    for (taps, reason) in [
        (vec![(0, last - 47, 0.1)], Reason::CaptureLimit),
        (vec![(0, 1, 0.1)], Reason::CaptureLimit),
        (vec![(0, 90, 0.1), (1, 90, 0.1)], Reason::Overlap),
        (vec![(0, 90, 0.1), (1, 138, 0.1)], Reason::Overlap),
        (vec![(0, 90, 0.1), (0, 135, 0.05)], Reason::AmbiguousCluster),
        (
            vec![(0, 90, 0.1), (0, 91, 0.01), (0, 92, 0.02)],
            Reason::AmbiguousCluster,
        ),
        (vec![(1, 90, 0.00003)], Reason::Weak),
    ] {
        let d = observe(&taps);
        assert_eq!(d.unavailable, Some(Reason::UnresolvedReturn));
        for r in d.returns {
            assert_eq!(r.unavailable, Some(reason));
            assert!(r.gate.is_none() && r.low_db.is_none() && r.high_db.is_none());
        }
    }
    let d = observe(&[(0, 100, 0.5), (1, 200, 0.00001), (0, 300, 0.125)]);
    assert_eq!(d.outputs[1].status, Status::Unresolved);
    assert!(d.returns[2].high_change_db.is_none());
    assert!(d.fit.is_none());
}

#[test]
fn weak_frequency_evidence_rejects_coherent_padding_and_roundoff_at_a_null() {
    let mut samples = vec![(0, 100, 0.0001)];
    samples.extend((101..=124).map(|frame| (0, frame, 0.000009)));
    let d = observe(&samples);
    assert!(d.returns[0].gate.is_some());
    assert!(d.returns[0].low_db.is_none() && d.returns[0].high_db.is_none());

    let [plan, _] = Delay {
        threshold: 1e-30,
        ..PULSE
    }
    .plans(SETTINGS)
    .unwrap();
    let input = plan.input(0).unwrap();
    let mut output = input.clone();
    output[0][227..231].fill(0.125);
    let d = analyze_channels(&plan, &input, &output, 0, 0)
        .unwrap()
        .delay
        .unwrap();
    assert!(d.returns[0].low_db.is_some());
    assert!(d.returns[0].high_db.is_none());
}

#[test]
fn observations_survive_missing_unstable_and_incomparable_returns() {
    let a = (0, 100, 0.5);
    let b = (1, 200, 0.25);
    let c = (0, 300, 0.125);
    for (events, reason) in [
        (vec![a, b], Reason::InsufficientRepeats),
        (vec![a, b, (1, 300, 0.125)], Reason::InconsistentRoute),
        (vec![a, b, (0, 310, 0.125)], Reason::IrregularSpacing),
        (vec![a, b, (0, 300, 0.26)], Reason::Unstable),
        (vec![a, b, (0, 300, -0.125)], Reason::Unstable),
        (vec![(0, -1, 0.125), a, b, c], Reason::EarlyActivity),
        (vec![(1, -140, f32::NAN), a, b, c], Reason::InvalidAudio),
    ] {
        let d = observe(&events);
        assert_eq!(d.unavailable, Some(reason));
        assert!(d.fit.is_none());
        assert_eq!(d.returns[0].delay_frames, 100);
    }
    let d = observe(&[a, b, (0, 300, 0.19)]);
    let fit = d.fit.unwrap();
    assert!(fit.alternating && fit.low_db_per_repeat.is_none() && fit.high_db_per_repeat.is_none());
    // An equal four-sample packet has a null at Fs/4, inside the high band.
    let mut taps = Vec::new();
    for (ch, start, y) in [a, b, c] {
        taps.extend((0..4).map(|i| (ch, start + i, y)));
    }
    let d = observe(&taps);
    assert!(d.returns.iter().all(|r| r.high_db.is_none()));
    let fit = d.fit.unwrap();
    assert!(fit.high_db_per_repeat.is_none());
    close(fit.low_db_per_repeat, 20. * 0.5_f64.log10());
}
