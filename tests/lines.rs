use dspr::foldback::{Class, Foldback, Waveform};
use dspr::imd::{Imd, Preset, Status};
use dspr::probe::{Layout, Plan, Probe, Settings, analyze};
use std::f64::consts::TAU;

fn plan(probe: Probe, rate: u32, block_frames: u32) -> Plan {
    Plan::new(
        Settings {
            sample_rate_hz: rate,
            block_frames,
            layout: Layout::Stereo,
            settle_ms: 1.375,
            measure_ms: 100.,
        },
        probe,
    )
    .unwrap()
}

fn db(peak: f64) -> f64 {
    20. * peak.log10()
}

fn close(v: Option<f64>, expected: f64) {
    let v = v.unwrap();
    assert!((v - expected).abs() < 0.001, "{v} vs {expected}");
}

fn imd(preset: Preset, phase_a_deg: f64, phase_b_deg: f64) -> Probe {
    Probe::Imd(Imd {
        preset,
        level_dbfs_peak: db(0.375),
        phase_a_deg,
        phase_b_deg,
    })
}

#[test]
fn actual_two_tone_signal_and_quadratic_products_at_96k() {
    let a = 0.375;
    for (preset, f, g, b) in [
        (Preset::Smpte, 60., 7000., a / 4.),
        (Preset::Ccif, 19000., 20000., a),
    ] {
        for (block, pa, pb) in [(512, 0., 0.), (127, -33., 76.)] {
            let plan = plan(imd(preset, pa, pb), 96000, block);
            let input = plan.stimulus(37).unwrap();
            let mut unity = vec![0.; 37];
            let mut quadratic = unity.clone();
            let k = -0.25;
            for (i, &x) in input.iter().enumerate() {
                let t = TAU * i as f64 / 96000.;
                let expected =
                    a * (f * t + pa.to_radians()).sin() + b * (g * t + pb.to_radians()).sin();
                assert!((f64::from(x) - expected).abs() < 4e-8);
                assert!(x.abs() <= (a + b) as f32 && x.abs() < 1.);
                unity.push(x);
                quadratic.push(x + k * x * x);
            }
            let analysis = analyze(&plan, &input, &[quadratic, unity], 37, 0).unwrap();
            assert_eq!(
                analysis.channels[0].input.peak,
                input.iter().map(|x| f64::from(x.abs())).fold(0., f64::max)
            );
            let imd = analysis.imd.unwrap();
            let out = &imd.outputs[0];
            let product = f64::from(k.abs()) * a * b;
            let (reference, selected) = match preset {
                Preset::Smpte => (b, &[6940., 7060.][..]),
                Preset::Ccif => (a.hypot(b), &[1000.][..]),
            };
            close(out.reference_dbfs_peak, db(reference));
            close(
                out.aggregate_percent,
                100. * product * (selected.len() as f64).sqrt() / reference,
            );
            for hz in selected {
                let p = out.products.iter().find(|p| p.frequency_hz == *hz).unwrap();
                close(p.dbfs_peak, db(product));
                close(p.dbc, db(product / reference));
            }
            let clean = &imd.outputs[1];
            assert!(clean.aggregate_percent.is_none());
            assert!(
                clean
                    .products
                    .iter()
                    .all(|p| p.status == Status::BelowFloor && p.dbc.is_none())
            );
        }
    }
}

#[test]
fn headroom_uses_the_actual_combined_sample_peak() {
    let plan = plan(
        Probe::Imd(Imd {
            preset: Preset::Ccif,
            level_dbfs_peak: -6.,
            phase_a_deg: 0.,
            phase_b_deg: 0.,
        }),
        48000,
        127,
    );
    let peak = plan
        .stimulus(0)
        .unwrap()
        .into_iter()
        .map(f32::abs)
        .fold(0., f32::max);
    // 48 samples span a full cycle of the 19 + 20 kHz pair.
    assert!((peak - 0.96422386).abs() < 1e-7);
}

#[test]
fn fourth_order_folds_are_flagged_without_claiming_a_cubic_origin() {
    let probe = Probe::Imd(Imd {
        preset: Preset::Ccif,
        level_dbfs_peak: db(0.25),
        phase_a_deg: 0.,
        phase_b_deg: 0.,
    });
    for rate in [96000, 192000] {
        let plan = plan(probe, rate, 127);
        let input = plan.stimulus(0).unwrap();
        let quartic = input.iter().map(|x| x + x.powi(4)).collect();
        let imd = analyze(&plan, &input, &[quartic, input.clone()], 0, 0)
            .unwrap()
            .imd
            .unwrap();
        assert_eq!(imd.collision_guard_max_order, 3);
        let line = imd.outputs[0]
            .products
            .iter()
            .find(|p| p.frequency_hz == 18000.)
            .unwrap();
        if rate == 96000 {
            // 2A+2B = 78 kHz folds to 18 kHz. 3A+B and 4A hit the references.
            assert_eq!(imd.fourth_order_overlaps_hz, [18000, 19000, 20000]);
            close(line.dbfs_peak, db(0.75 * 0.25_f64.powi(4)));
        } else {
            assert!(imd.fourth_order_overlaps_hz.is_empty());
            assert_eq!(line.status, Status::BelowFloor);
        }
    }
}

#[test]
fn cubic_sidebands_are_referenced_to_the_changed_output_carriers() {
    let a = 0.375;
    for (preset, b, sidebands) in [
        (Preset::Smpte, a / 4., [6880., 7120.]),
        (Preset::Ccif, a, [18000., 21000.]),
    ] {
        let plan = plan(imd(preset, 12., 80.), 96000, 257);
        let input = plan.stimulus(0).unwrap();
        let cubic = input.iter().map(|x| x + x.powi(3)).collect();
        let muted = vec![0.; input.len()];
        let imd = analyze(&plan, &input, &[cubic, muted], 0, 0)
            .unwrap()
            .imd
            .unwrap();
        let out = &imd.outputs[0];
        let b_out = b + 0.75 * b * b * b + 1.5 * a * a * b;
        let reference = match preset {
            Preset::Ccif => b_out * 2_f64.sqrt(),
            Preset::Smpte => b_out,
        };
        close(out.reference_dbfs_peak, db(reference));
        // The two CCIF amplitudes are equal. SMPTE selects only 2A ± B.
        let sideband = 0.75 * a * a * b;
        for hz in sidebands {
            let p = out.products.iter().find(|p| p.frequency_hz == hz).unwrap();
            close(p.dbfs_peak, db(sideband));
            close(p.dbc, db(sideband / reference));
        }
        assert_eq!(imd.outputs[1].reference_status, Status::BelowFloor);
        assert!(imd.outputs[1].aggregate_percent.is_none());
    }
}

#[test]
fn missing_reference_keeps_absolute_products_and_leakage_cannot_pass_as_a_line() {
    let plan = plan(imd(Preset::Ccif, 0., 0.), 96000, 128);
    let input = plan.stimulus(0).unwrap();
    let tone = |i: usize, hz: f64| (TAU * i as f64 * hz / 96000.).sin() as f32;
    // One strong reference tone cannot compensate for the missing one.
    let missing = (0..input.len())
        .map(|i| 0.25 * tone(i, 20000.) + 0.01 * tone(i, 1000.))
        .collect();
    let leaking = input
        .iter()
        .enumerate()
        .map(|(i, x)| x + 0.01 * tone(i, 1005.))
        .collect();
    let outputs = analyze(&plan, &input, &[missing, leaking], 0, 0)
        .unwrap()
        .imd
        .unwrap()
        .outputs;
    assert_eq!(outputs[0].reference_status, Status::BelowFloor);
    close(outputs[0].products[0].dbfs_peak, -40.);
    assert!(outputs[0].products[0].dbc.is_none());
    assert_eq!(outputs[1].reference_status, Status::Resolved);
    assert_eq!(outputs[1].products[0].status, Status::Unresolved);
    assert!(outputs.iter().all(|o| o.aggregate_percent.is_none()));
}

#[test]
fn collisions_and_invalid_audio_never_supply_ratios() {
    // At 58 kHz, 3A = 57 kHz folds onto B-A; A+B folds onto A.
    let plan = plan(imd(Preset::Ccif, 0., 0.), 58000, 512);
    let input = plan.stimulus(0).unwrap();
    let quadratic = input.iter().map(|x| x + x * x).collect();
    let mut invalid = input.clone();
    invalid[0] = f32::NAN;
    let outputs = analyze(&plan, &input, &[quadratic, invalid], 0, 0)
        .unwrap()
        .imd
        .unwrap()
        .outputs;
    assert_eq!(outputs[0].reference_status, Status::Collision);
    assert_eq!(outputs[0].products[0].status, Status::Collision);
    assert!(outputs[0].products[0].dbfs_peak.is_none());
    assert!(outputs[0].aggregate_percent.is_none());
    assert_eq!(outputs[1].reference_status, Status::InvalidAudio);
    assert!(outputs[1].products.is_empty());
}

fn foldback(
    waveform: Waveform,
    frequency_hz: f64,
    cutoff_hz: Option<f64>,
    max_order: usize,
) -> Probe {
    Probe::Foldback(Foldback {
        waveform,
        frequency_hz,
        cutoff_hz,
        max_order,
        level_dbfs_peak: db(0.5),
    })
}

#[test]
fn band_limited_waveforms_match_direct_fourier_series_and_unity_adds_nothing() {
    for shape in [Waveform::Square, Waveform::Triangle, Waveform::Sawtooth] {
        let plan = plan(foldback(shape, 1000., Some(5500.), 8), 48000, 113);
        let input = plan.stimulus(0).unwrap();
        let cycle: Vec<_> = (0..48)
            .map(|i| {
                let t = TAU * f64::from(i) / 48.;
                let odd = t.sin() + (3. * t).sin() / 3. + (5. * t).sin() / 5.;
                match shape {
                    Waveform::Square => odd,
                    Waveform::Triangle => t.sin() - (3. * t).sin() / 9. + (5. * t).sin() / 25.,
                    Waveform::Sawtooth => odd + (2. * t).sin() / 2. + (4. * t).sin() / 4.,
                    Waveform::Sine => unreachable!(),
                }
            })
            .collect();
        let scale = 0.5 / cycle.iter().map(|x| x.abs()).fold(0., f64::max);
        for (x, y) in input.iter().zip(cycle.iter().cycle()) {
            assert!((f64::from(*x) - y * scale).abs() < 2e-8);
        }
        let analysis = analyze(&plan, &input, &[input.clone(), input.clone()], 0, 0).unwrap();
        assert_eq!(analysis.channels[0].input.peak, 0.5);
        for bin in &analysis.spectrum.unwrap().input.bins {
            if bin.frequency_hz > 5500. {
                assert!(
                    bin.peak_dbfs.is_none_or(|db| db < -140.),
                    "{} Hz",
                    bin.frequency_hz
                );
            }
        }
        for out in analysis.foldback.unwrap().outputs {
            assert!(out.unclassified_rms_dbfs.is_none());
            assert!(out.lines.iter().all(|l| l.dbfs_peak == l.input_dbfs_peak
                && (l.class == Class::Source || l.dbfs_peak.is_none())));
        }
    }
}

#[test]
fn same_cubic_line_moves_from_a_possible_alias_to_an_in_band_harmonic() {
    for (rate, hz, class) in [
        (48000, 18000., Class::PossibleAlias),
        (96000, 30000., Class::Harmonic),
    ] {
        let plan = plan(foldback(Waveform::Sine, 10000., None, 3), rate, 128);
        let input = plan.stimulus(0).unwrap();
        let cubic = input.iter().map(|x| x + x.powi(3)).collect();
        let out = analyze(&plan, &input, &[cubic, input.clone()], 0, 0)
            .unwrap()
            .foldback
            .unwrap()
            .outputs;
        let line = out[0].lines.iter().find(|l| l.frequency_hz == hz).unwrap();
        assert_eq!(line.orders, [3]);
        assert_eq!(line.class, class);
        assert!(line.input_dbfs_peak.is_none());
        close(line.dbfs_peak, db(0.5_f64.powi(3) / 4.));
        assert!(out[0].unclassified_rms_dbfs.is_none());
    }
}

#[test]
fn collisions_keep_one_bin_and_unrelated_power_counts_once() {
    let plan = plan(foldback(Waveform::Square, 6000., None, 8), 48000, 127);
    let input = plan.stimulus(0).unwrap();
    let output = input
        .iter()
        .enumerate()
        .map(|(i, x)| x + (0.02 * (TAU * 1230. * i as f64 / 48000.).sin()) as f32)
        .collect();
    let capture = analyze(&plan, &input, &[output, input.clone()], 0, 0)
        .unwrap()
        .foldback
        .unwrap();
    let out = &capture.outputs[0];
    for (hz, source, orders) in [(6000., 1, vec![7]), (18000., 3, vec![3, 5])] {
        let mut matches = out.lines.iter().filter(|l| l.frequency_hz == hz);
        let line = matches.next().unwrap();
        assert!(matches.next().is_none());
        assert_eq!(line.class, Class::Collision);
        assert_eq!(line.source_order, Some(source));
        assert_eq!(line.orders, orders);
    }
    let spur = out.lines.iter().find(|l| l.frequency_hz == 1230.).unwrap();
    assert_eq!(spur.class, Class::Unclassified);
    close(spur.dbfs_peak, db(0.02));
    close(out.unclassified_rms_dbfs, db(0.02 / 2_f64.sqrt()));
    assert!(capture.outputs[1].unclassified_rms_dbfs.is_none());
}
