use dspr::curve::Measurement;
use dspr::probe::{Layout, Plan, Settings, analyze};
use std::f64::consts::TAU;

fn plans(levels: &[f64], frequency_hz: f64, max_order: usize, band_to_hz: f64) -> Vec<Plan> {
    Measurement::Distortion(dspr::curve::Distortion {
        frequency_hz,
        levels_dbfs_peak: levels.to_vec(),
        band_from_hz: 0.,
        band_to_hz: Some(band_to_hz),
        max_order,
    })
    .plans(Settings {
        sample_rate_hz: 48_000,
        block_frames: 127,
        layout: Layout::Stereo,
        settle_ms: 1.25,
        measure_ms: 500.,
    })
    .unwrap()
}

fn db(peak: f64) -> f64 {
    20. * peak.log10()
}

fn close(value: Option<f64>, expected: f64) {
    let actual = value.unwrap();
    assert!((actual - expected).abs() < 0.01, "{actual} vs {expected}");
}

#[test]
fn cubic_and_unity_on_the_same_latency_compensated_window() {
    let levels = [db(0.5), db(0.25)];
    for (plan, a) in plans(&levels, 1000., 5, 20000.).iter().zip([0.5_f64, 0.25]) {
        let input = plan.stimulus(37).unwrap();
        let mut cubic = vec![1.; 37];
        cubic.extend(input.iter().map(|&x| x + x.powi(3) + 0.125));
        let mut unity = vec![1.; 37];
        unity.extend_from_slice(&input);
        let analysis = analyze(plan, &input, &[cubic, unity], 37, 0).unwrap();
        let outputs = analysis.distortion.unwrap();
        let left = &outputs[0];
        let h1 = a + 0.75 * a.powi(3);
        let h3 = a.powi(3) / 4.;
        close(left.fundamental_dbfs_peak, db(h1));
        let third = left.harmonics.iter().find(|h| h.order == 3).unwrap();
        assert_eq!(third.frequency_hz, 3000.);
        close(third.dbfs_peak, db(h3));
        close(third.dbc, db(h3 / h1));
        let percent = if a == 0.5 { 100. / 19. } else { 100. / 67. };
        close(left.thd_percent, percent);
        close(left.thdn_percent, percent);
        assert!(
            left.harmonics
                .iter()
                .any(|h| h.order == 2 && h.dbfs_peak.is_none())
        );
        let right = &outputs[1];
        close(right.fundamental_dbfs_peak, db(a));
        assert!(right.thd_percent.is_none() && right.thdn_percent.is_none());
        assert!(right.harmonics.iter().all(|h| h.dbc.is_none()));
    }
}

#[test]
fn off_bin_spur_does_not_turn_into_a_harmonic() {
    let plan = &plans(&[db(0.5)], 1000., 5, 20000.)[0];
    let input = plan.stimulus(0).unwrap();
    // Halfway between H3 and the next 2 Hz bin; test both quadratures.
    let spur = |phase: f64| {
        input
            .iter()
            .enumerate()
            .map(|(i, x)| x + (0.01 * (TAU * 3001. * i as f64 / 48000. + phase).sin()) as f32)
            .collect()
    };
    let outputs = analyze(plan, &input, &[spur(0.), spur(TAU / 4.)], 0, 0)
        .unwrap()
        .distortion
        .unwrap();
    for output in outputs {
        close(output.fundamental_dbfs_peak, db(0.5));
        close(output.thdn_percent, 2.);
        assert!(output.thd_percent.is_none(), "{output:?}");
        assert!(
            output
                .harmonics
                .iter()
                .all(|h| h.dbfs_peak.is_none() && h.dbc.is_none())
        );
    }
}

#[test]
fn leakage_cannot_supply_a_missing_reference_or_hide_at_the_band_edge() {
    let plan = &plans(&[db(0.5)], 1000., 3, 3000.)[0];
    let input = plan.stimulus(0).unwrap();
    let tone = |hz: f64, i: usize| (TAU * hz * i as f64 / 48000.).sin() as f32;
    let missing = (0..input.len())
        .map(|i| 0.1 * tone(1001., i) + 0.02 * tone(2000., i))
        .collect();
    let edge = input
        .iter()
        .enumerate()
        .map(|(i, x)| x + 0.02 * tone(2000., i) + 0.01 * tone(3000.45, i))
        .collect();
    let outputs = analyze(plan, &input, &[missing, edge], 0, 0)
        .unwrap()
        .distortion
        .unwrap();
    assert!(outputs[0].fundamental_dbfs_peak.is_none());
    assert!(outputs[0].thd_percent.is_none() && outputs[0].thdn_percent.is_none());
    // H2 remains measurable; H3 must consider the neighbor outside the band.
    close(outputs[1].thd_percent, 4.);
    assert!(outputs[1].thdn_percent.unwrap() > 4.);
    assert!(
        outputs[1]
            .harmonics
            .iter()
            .any(|h| h.order == 3 && h.dbfs_peak.is_none())
    );
}

#[test]
fn folded_third_is_residual_not_a_harmonic_marker() {
    let plan = &plans(&[db(0.5)], 10100., 3, 24000.)[0];
    let input = plan.stimulus(0).unwrap();
    let cubic = input.iter().map(|&x| x + x.powi(3)).collect();
    let outputs = analyze(plan, &input, &[cubic, input.clone()], 0, 0)
        .unwrap()
        .distortion
        .unwrap();
    // H3 folds to 17.7 kHz, not H2 (20.2 kHz). No H4–H32 collision either.
    assert_eq!(outputs[0].harmonics.len(), 1);
    assert_eq!(outputs[0].harmonics[0].frequency_hz, 20200.);
    assert!(outputs[0].thd_percent.is_none());
    close(outputs[0].thdn_percent, 100. / 19.);
}

#[test]
fn nyquist_is_not_an_order_and_no_reference_is_invented() {
    // Put H32 at Nyquist without folding any supported order onto H1–H31.
    let plan = &plans(&[-6.], 750., 32, 24000.)[0];
    let input = plan.stimulus(0).unwrap();
    let weak = (0..input.len())
        .map(|i| {
            let t = TAU * i as f64 / 64.;
            (1e-7 * t.sin() + 0.1 * (2. * t).sin() + 0.25 * (32. * t).cos()) as f32
        })
        .collect();
    let mut bad = input.clone();
    bad[0] = f32::INFINITY;
    let outputs = analyze(plan, &input, &[weak, bad], 0, 0)
        .unwrap()
        .distortion
        .unwrap();
    assert_eq!(outputs[0].harmonics.len(), 30);
    assert!(outputs[0].harmonics.iter().all(|h| h.order < 32));
    assert!(outputs[0].fundamental_dbfs_peak.is_none());
    let second = outputs[0].harmonics.iter().find(|h| h.order == 2).unwrap();
    close(second.dbfs_peak, -20.);
    assert!(second.dbc.is_none());
    assert!(outputs[1].harmonics.is_empty());
    for o in outputs {
        assert!(o.thd_percent.is_none() && o.thdn_percent.is_none());
    }
}

#[test]
fn residual_counts_in_band_power_once_including_lines_above_order_limit() {
    let plan = &plans(&[db(0.5)], 1000., 3, 5000.)[0];
    let input = plan.stimulus(0).unwrap();
    let with_spurs = input
        .iter()
        .enumerate()
        .map(|(i, &x)| {
            let t = TAU * i as f64 / 48000.;
            x + x.powi(3)
                + (0.02 * (1234. * t).cos() + 0.03 * (5000. * t).sin() + 0.4 * (5002. * t).sin())
                    as f32
        })
        .collect();
    let two_harmonics = input
        .iter()
        .enumerate()
        .map(|(i, x)| {
            let t = TAU * i as f64 / 48.;
            x + (0.03 * (2. * t).sin() + 0.04 * (3. * t).cos()) as f32
        })
        .collect();
    let outputs = analyze(plan, &input, &[with_spurs, two_harmonics], 0, 0)
        .unwrap()
        .distortion
        .unwrap();
    close(outputs[0].thd_percent, 100. / 19.);
    close(
        outputs[0].thdn_percent,
        100. * 0.03125_f64.hypot(0.02).hypot(0.03) / 0.59375,
    );
    // H2 and H3 give sqrt(0.03² + 0.04²) / 0.5 = 10%, not 14%.
    close(outputs[1].thd_percent, 10.);
    close(outputs[1].thdn_percent, 10.);
}

#[test]
fn seeded_noise_matches_time_domain_residual_and_nyquist_is_single_sided() {
    let plan = &plans(&[db(0.5)], 1000., 3, 24000.)[0];
    let input = plan.stimulus(0).unwrap();
    let mut seed = 19_u32;
    let mut power = 0.;
    let noisy = input
        .iter()
        .enumerate()
        .map(|(i, &x)| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = 0.01 * (seed as i32 as f64 / 2147483648.);
            if plan.measurement.contains(&i) {
                power += noise * noise;
            }
            x + noise as f32
        })
        .collect();
    let nyquist = input
        .iter()
        .enumerate()
        .map(|(i, x)| x + if i % 2 == 0 { 0.01 } else { -0.01 })
        .collect();
    let outputs = analyze(plan, &input, &[noisy, nyquist], 0, 0)
        .unwrap()
        .distortion
        .unwrap();
    // DC and the carrier account for <0.01 percentage point here.
    let scale = 100. * 2_f64.sqrt() / 0.5;
    close(outputs[0].thdn_percent, scale * (power / 24000.).sqrt());
    close(outputs[1].thdn_percent, scale * 0.01);
    assert!(outputs[1].thd_percent.is_none());
}
