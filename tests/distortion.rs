use dspr::curve::Measurement;
use dspr::probe::{Layout, Plan, Settings, analyze};
use std::f64::consts::TAU;

fn plans(levels: &[f64], frequency_hz: f64, max_order: usize, band_to_hz: f64) -> Vec<Plan> {
    Measurement::Distortion {
        frequency_hz,
        levels_dbfs_peak: levels.to_vec(),
        band_from_hz: 0.,
        band_to_hz: Some(band_to_hz),
        max_order,
    }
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
        assert_eq!(left.harmonics[1].order, 3);
        assert_eq!(left.harmonics[1].frequency_hz, 3000.);
        close(left.harmonics[1].dbfs_peak, db(h3));
        close(left.harmonics[1].dbc, db(h3 / h1));
        let percent = if a == 0.5 { 100. / 19. } else { 100. / 67. };
        close(left.thd_percent, percent);
        close(left.thdn_percent, percent);
        assert!(left.harmonics[0].dbfs_peak.is_none());
        let right = &outputs[1];
        close(right.fundamental_dbfs_peak, db(a));
        assert!(right.thd_percent.is_none() && right.thdn_percent.is_none());
        assert!(right.harmonics.iter().all(|h| h.dbc.is_none()));
    }
}

#[test]
fn folded_third_is_residual_not_a_harmonic_marker() {
    let plan = &plans(&[db(0.5)], 10000., 3, 24000.)[0];
    let input = plan.stimulus(0).unwrap();
    let cubic = input.iter().map(|&x| x + x.powi(3)).collect();
    let outputs = analyze(plan, &input, &[cubic, input.clone()], 0, 0)
        .unwrap()
        .distortion
        .unwrap();
    // The 30 kHz component appears at 18 kHz, not at H2 (20 kHz).
    assert_eq!(outputs[0].harmonics.len(), 1);
    assert_eq!(outputs[0].harmonics[0].frequency_hz, 20000.);
    assert!(outputs[0].thd_percent.is_none());
    close(outputs[0].thdn_percent, 100. / 19.);
}

#[test]
fn nyquist_is_not_an_order_and_no_reference_is_invented() {
    let plan = &plans(&[-6.], 6000., 4, 24000.)[0];
    let input = plan.stimulus(0).unwrap();
    let weak = (0..input.len())
        .map(|i| {
            let t = TAU * i as f64 / 8.;
            (1e-7 * t.sin() + 0.1 * (2. * t).sin() + 0.25 * (4. * t).cos()) as f32
        })
        .collect();
    let mut bad = input.clone();
    bad[0] = f32::INFINITY;
    let outputs = analyze(plan, &input, &[weak, bad], 0, 0)
        .unwrap()
        .distortion
        .unwrap();
    assert_eq!(outputs[0].harmonics.len(), 2);
    assert!(outputs[0].fundamental_dbfs_peak.is_none());
    close(outputs[0].harmonics[0].dbfs_peak, -20.);
    assert!(outputs[0].harmonics[0].dbc.is_none());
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
