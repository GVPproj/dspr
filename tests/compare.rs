use dspr::compare::{Channel, ChannelComparison, Observation, compare};
use dspr::probe::{self, Layout, Plan, Probe, Settings};
use sha2::{Digest, Sha256};
use std::f64::consts::{PI, SQRT_2};

const RATE: u32 = 48_000;
const HZ: f64 = 1_000.0;
const PEAK: f64 = 0.5;

struct Capture {
    plan: Plan,
    sample_sha256: String,
    output: Vec<Vec<f32>>,
    metrics: Vec<probe::Channel>,
}

impl Capture {
    // One cycle of settling followed by ten complete cycles.
    fn tone(layout: Layout, render: impl FnOnce(&[f32]) -> Vec<Vec<f32>>) -> Self {
        let capture = Self::duration(layout, 10., render);
        assert_eq!(capture.plan.measurement, 48..528);
        capture
    }

    fn duration(
        layout: Layout,
        measure_ms: f64,
        render: impl FnOnce(&[f32]) -> Vec<Vec<f32>>,
    ) -> Self {
        let plan = Plan::new(
            Settings {
                sample_rate_hz: RATE,
                block_frames: 64,
                layout,
                settle_ms: 1.0,
                measure_ms,
            },
            Probe::Tone {
                frequency_hz: HZ,
                level_dbfs_peak: 20.0 * PEAK.log10(),
            },
        )
        .unwrap();
        let input = plan.stimulus(0).unwrap();
        assert_eq!(plan.measurement.start, 48);
        let mut hash = Sha256::new();
        for sample in &input {
            for _ in layout.channels() {
                hash.update(sample.to_le_bytes());
            }
        }
        let output = render(&input);
        let metrics = probe::analyze(&plan, &input, &output, 0, 0)
            .unwrap()
            .channels;
        Self {
            plan,
            sample_sha256: format!("{:x}", hash.finalize()),
            output,
            metrics,
        }
    }

    fn observation(&self) -> Observation<'_> {
        Observation {
            sample_sha256: &self.sample_sha256,
            sample_rate_hz: self.plan.settings.sample_rate_hz,
            layout: self.plan.settings.layout,
            frames: self.plan.measurement.end,
            settling: self.plan.settling.clone(),
            measurement: self.plan.measurement.clone(),
            channels: self
                .output
                .iter()
                .zip(&self.metrics)
                .map(|(output, metrics)| Channel { output, metrics })
                .collect(),
        }
    }
}

fn close(actual: f64, expected: f64, tolerance: f64) {
    assert!(
        (actual - expected).abs() <= tolerance,
        "{actual} != {expected} ± {tolerance}"
    );
}

fn delta(row: &ChannelComparison, metric: &str, unit: &str) -> Option<f64> {
    let reading = row.deltas.iter().find(|d| d.metric == metric).unwrap();
    assert_eq!(reading.unit, unit);
    reading.value
}

fn assert_null(row: &ChannelComparison) {
    let r = row.residual;
    assert!(r.silent);
    assert_eq!((r.peak, r.rms), (0.0, 0.0));
    assert_eq!(
        (r.peak_dbfs, r.rms_dbfs),
        (f64::NEG_INFINITY, f64::NEG_INFINITY)
    );
}

#[test]
fn identical_samples_null_and_a_gain_change_is_local_to_one_channel() {
    let unity = Capture::tone(Layout::Stereo, |x| vec![x.to_vec(), x.to_vec()]);
    let half = Capture::tone(Layout::Stereo, |x| {
        vec![x.to_vec(), x.iter().map(|s| s * 0.5).collect()]
    });
    let a = unity.observation();
    let b = half.observation();
    for row in compare(&a, &a).unwrap() {
        assert_null(&row);
        assert!(row.deltas.iter().all(|d| d.value == Some(0.0)));
    }
    let peak = 0.5 * PEAK;
    let rms = peak / SQRT_2;
    for (reference, candidate, sign) in [(&a, &b, -1.0), (&b, &a, 1.0)] {
        let rows = compare(reference, candidate).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].channel, rows[1].channel), ("left", "right"));
        assert_null(&rows[0]);
        let right = &rows[1];
        close(right.residual.peak, peak, 1e-7);
        close(right.residual.rms, rms, 1e-7);
        close(right.residual.peak_dbfs, 20.0 * peak.log10(), 0.01);
        close(right.residual.rms_dbfs, 20.0 * rms.log10(), 0.01);
        close(delta(right, "peak", "linear").unwrap(), sign * peak, 1e-7);
        close(delta(right, "rms", "linear").unwrap(), sign * rms, 1e-7);
        for metric in ["gain_db", "peak_dbfs", "rms_dbfs"] {
            close(delta(right, metric, "dB").unwrap(), sign * 6.0206, 0.01);
        }
    }
}

#[test]
fn late_polarity_change_at_equal_rms_starts_at_plus_96000_not_at_zero() {
    use dspr::compare::{WindowSpec, compare_windows};
    let spec = WindowSpec {
        window_frames: 4800,
        hop_frames: 4800,
        residual_threshold_dbfs: -60.,
    };
    let a = Capture::duration(Layout::Mono, 2201., |x| vec![vec![0.25; x.len()]]);
    let b = Capture::duration(Layout::Mono, 2201., |x| {
        let mut out = vec![0.25; x.len()];
        out[48 + 96000..].fill(-0.25);
        vec![out]
    });
    let a = a.observation();
    let b = b.observation();
    let exact = compare_windows(&a, &a, spec).unwrap();
    assert_eq!(exact.channels[0].first_above_frame, None);
    assert!(exact.rows.iter().all(|r| r.channels[0].residual.silent));
    let changed = compare_windows(&a, &b, spec).unwrap();
    assert_eq!(changed.channels[0].first_above_frame, Some(96048));
    assert_eq!(changed.channels[0].worst_frame, 96048);
    assert_eq!(changed.rows.len(), 23);
    for (i, row) in changed.rows.iter().enumerate() {
        assert_eq!(row.frames.start, 48 + i * 4800);
        assert_eq!(row.partial, i == 22);
        let c = &row.channels[0];
        assert_eq!(c.reference.rms, c.candidate.rms);
        assert_eq!(
            c.residual.rms,
            if i < 20 { 0. } else { 2. * c.reference.rms }
        );
        assert_eq!(c.residual.dc_offset, if i < 20 { 0. } else { -0.5 });
    }
    assert_eq!(changed.rows[22].frames.len(), 48);
}

#[test]
fn stereo_windows_distinguish_pure_mid_side_and_undefined_ratios() {
    use dspr::compare::{WindowSpec, compare_windows};
    let spec = WindowSpec {
        window_frames: 480,
        hop_frames: 240,
        residual_threshold_dbfs: 0.,
    };
    let mid = Capture::tone(Layout::Stereo, |x| vec![vec![0.5; x.len()]; 2]);
    let side = Capture::tone(Layout::Stereo, |x| {
        vec![vec![0.5; x.len()], vec![-0.5; x.len()]]
    });
    let result = compare_windows(&mid.observation(), &side.observation(), spec).unwrap();
    assert_eq!(result.channels[1].first_above_frame, None); // exactly at threshold
    assert_eq!(result.rows[1].frames, 288..528);
    let s = result.rows[0].stereo.as_ref().unwrap();
    assert_eq!(s.reference.mid.rms, 0.5);
    assert!(s.reference.side.silent);
    assert_eq!(s.reference.side_mid_ratio, Some(0.));
    assert!(s.candidate.mid.silent);
    assert_eq!(s.candidate.side.rms, 0.5);
    assert_eq!(s.candidate.side_mid_ratio, None);
    assert_eq!(s.candidate.unavailable, Some("silent_mid"));
    assert_eq!(s.residual.side_mid_ratio, Some(1.));
    let mono = Capture::tone(Layout::Mono, |x| vec![x.to_vec()]);
    let result = compare_windows(&mono.observation(), &mono.observation(), spec).unwrap();
    assert!(result.rows[0].stereo.is_none());
    assert_eq!(result.stereo_unavailable, Some("mono"));
}

#[test]
fn modulation_joins_identical_frames_and_keeps_gaps_out_of_the_errors() {
    use dspr::compare::{TraceMetric, compare_traces};
    let plan = Plan::new(
        Settings {
            sample_rate_hz: RATE,
            block_frames: 512,
            layout: Layout::Mono,
            settle_ms: 10.,
            measure_ms: 200.,
        },
        Probe::Modulation(dspr::modulation::Modulation {
            frequency_hz: HZ,
            level_dbfs_peak: -18.,
        }),
    )
    .unwrap();
    let x = plan.stimulus(0).unwrap();
    let shifted = |hz: f64| {
        let y: Vec<f32> = (0..x.len())
            .map(|i| (0.1 * (2. * PI * hz * i as f64 / RATE as f64).sin()) as f32)
            .collect();
        probe::analyze(&plan, &x, &[y], 0, 0).unwrap()
    };
    let a = shifted(1005.);
    let mut b = shifted(995.);
    b.modulation.as_mut().unwrap().outputs[0].points.remove(10);
    let traces = compare_traces(&a, &b).unwrap();
    let t = traces
        .iter()
        .find(|t| t.metric == TraceMetric::DeviationHz)
        .unwrap();
    assert_eq!((t.matched, t.eligible, t.total), (92, 93, 95));
    assert!(t.coverage_ok);
    assert_eq!(t.rows[10].frame, 1680);
    assert_eq!(
        t.rows[10].reading.candidate_unavailable,
        Some("missing_timestamp")
    );
    assert_eq!(t.rows[10].reading.delta, None);
    close(t.rows[11].reading.delta.unwrap(), -10., 0.01);
    let e = t.errors.as_ref().unwrap();
    for v in [e.median_abs, e.p95_abs, e.worst_abs] {
        close(v, 10., 0.01);
    }
    assert_ne!(e.worst_frame, 1680);
}

#[test]
fn peak_only_pulse_comparison_ignores_track_ids_but_not_competing_paths() {
    use dspr::compare::compare_traces;
    let p = Plan::new(
        Settings {
            sample_rate_hz: RATE,
            block_frames: 64,
            layout: Layout::Mono,
            settle_ms: 0.,
            measure_ms: 80.,
        },
        Probe::Motion(dspr::motion::Motion {
            window_frames: 960,
            level_dbfs_peak: -12.,
        }),
    )
    .unwrap();
    let x = p.stimulus(0).unwrap();
    // Equal peaks inside one 24-frame cluster still compete.
    let mut merged = vec![0.; x.len()];
    for (i, &v) in x.iter().enumerate().filter(|(_, v)| **v != 0.) {
        merged[i + 100] = v;
        merged[i + 110] = -v;
    }
    let merged = probe::analyze(&p, &x, &[merged], 0, 0).unwrap();
    let trace = &compare_traces(&merged, &merged).unwrap()[0];
    assert_eq!(trace.matched, 0);
    assert!(
        trace
            .rows
            .iter()
            .all(|r| r.reading.reference_unavailable == Some("competing_peaks"))
    );

    let capture = |lags: [usize; 4]| {
        let mut y = vec![0.; x.len()];
        for (i, &v) in x.iter().enumerate().filter(|(_, v)| **v != 0.) {
            y[i + lags[i / 960]] = -v;
            if i >= 2880 {
                y[i + 300] = v;
            }
        }
        probe::analyze(&p, &x, &[y], 0, 0).unwrap()
    };
    let a = capture([100; 4]);
    let mut b = capture([103, 98, 108, 100]);
    for row in &mut b.motion.as_mut().unwrap().outputs[0].rows {
        row.paths[0].track = None;
    }
    let traces = compare_traces(&a, &b).unwrap();
    let t = &traces[0];
    assert_eq!((t.total, t.matched, t.coverage_ok), (4, 3, false));
    assert_eq!(t.rows[1].reading.delta, Some(-2.));
    assert_eq!(
        t.rows[3].reading.candidate_unavailable,
        Some("competing_peaks")
    );
    let e = t.errors.as_ref().unwrap();
    assert_eq!(
        (e.median_abs, e.p95_abs, e.worst_abs, e.worst_frame),
        (3., 8., 8., t.rows[2].frame)
    );
}

#[test]
fn continuous_sine_delay_survives_without_realignment() {
    const DELAY: usize = 7;
    let reference = Capture::tone(Layout::Mono, |x| vec![x.to_vec()]);
    let candidate = Capture::tone(Layout::Mono, |x| {
        let mut delayed = vec![0.0; x.len()];
        delayed[DELAY..].copy_from_slice(&x[..x.len() - DELAY]);
        vec![delayed]
    });
    let rows = compare(&reference.observation(), &candidate.observation()).unwrap();
    let expected = SQRT_2 * PEAK * (PI * HZ * DELAY as f64 / f64::from(RATE)).sin().abs();
    close(rows[0].residual.rms, expected, 1e-7);
    close(delta(&rows[0], "gain_db", "dB").unwrap(), 0.0, 0.01);
}

#[test]
fn subtraction_is_signed_and_excludes_settling() {
    let reference = Capture::tone(Layout::Mono, |x| vec![vec![0.25; x.len()]]);
    let candidate = Capture::tone(Layout::Mono, |x| {
        let mut output = vec![0.125; x.len()];
        output[47] = 1.0;
        vec![output]
    });
    let rows = compare(&reference.observation(), &candidate.observation()).unwrap();
    assert_eq!(rows[0].residual.dc_offset, -0.125);
    assert_eq!(rows[0].residual.peak, 0.125);
    assert_eq!(delta(&rows[0], "dc_offset", "linear"), Some(-0.125));
}

#[test]
fn missing_gain_and_silent_levels_do_not_become_zero_db_deltas() {
    let unity = Capture::tone(Layout::Mono, |x| vec![x.to_vec()]);
    let mute = Capture::tone(Layout::Mono, |x| vec![vec![0.0; x.len()]]);
    let a = unity.observation();
    let b = mute.observation();
    for (reference, candidate) in [(&a, &b), (&b, &a), (&b, &b)] {
        let rows = compare(reference, candidate).unwrap();
        for metric in ["gain_db", "peak_dbfs", "rms_dbfs"] {
            assert_eq!(delta(&rows[0], metric, "dB"), None);
        }
        assert!(delta(&rows[0], "rms", "linear").is_some());
    }
}

#[test]
fn unavailable_gain_is_not_inferred_from_finite_levels() {
    let reference = Capture::tone(Layout::Mono, |x| vec![x.to_vec()]);
    let mut candidate = Capture::tone(Layout::Mono, |x| vec![x.to_vec()]);
    for unavailable in [None, Some(f64::NAN)] {
        candidate.metrics[0].gain_db = unavailable;
        let rows = compare(&reference.observation(), &candidate.observation()).unwrap();
        assert_eq!(delta(&rows[0], "gain_db", "dB"), None);
        assert_eq!(delta(&rows[0], "rms_dbfs", "dB"), Some(0.0));
    }
}

#[test]
fn stale_readings_cannot_contradict_an_exact_null() {
    let unity = Capture::tone(Layout::Mono, |x| vec![x.to_vec()]);
    let half = Capture::tone(Layout::Mono, |x| vec![x.iter().map(|s| s * 0.5).collect()]);
    let a = unity.observation();
    let mut b = a.clone();
    b.channels[0].metrics = &half.metrics[0];
    assert_eq!(compare(&a, &b).unwrap_err().kind, "inconsistent_metrics");

    let mut stale = Capture::tone(Layout::Mono, |x| vec![x.to_vec()]);
    stale.metrics[0].input = half.metrics[0].output.unwrap();
    assert_eq!(
        compare(&a, &stale.observation()).unwrap_err().kind,
        "incompatible_observations"
    );
    stale.metrics[0].input = unity.metrics[0].input;
    stale.metrics[0].gain_db = half.metrics[0].gain_db;
    assert_eq!(
        compare(&a, &stale.observation()).unwrap_err().kind,
        "inconsistent_metrics"
    );
}

#[test]
fn missing_frames_take_precedence_over_non_finite_audio_in_either_observation() {
    let capture = Capture::tone(Layout::Stereo, |x| vec![x.to_vec(), x.to_vec()]);
    let mut invalid = capture.observation();
    let mut short = invalid.clone();
    let mut samples = invalid.channels[0].output.to_vec();
    samples[0] = f32::NAN;
    invalid.channels[0].output = &samples;
    short.channels[1].output = &[];
    for (a, b) in [(&invalid, &short), (&short, &invalid)] {
        let error = compare(a, b).unwrap_err();
        assert_eq!((error.kind, error.exit), ("unavailable_window", 2));
    }
}

#[test]
fn incompatible_observations_are_rejected_before_subtraction() {
    let capture = Capture::tone(Layout::Mono, |x| vec![x.to_vec()]);
    let a = capture.observation();
    let other = format!("{:x}", Sha256::digest(vec![0; a.frames * 4]));
    for b in [
        Observation {
            sample_sha256: &other,
            ..a.clone()
        },
        Observation {
            sample_rate_hz: 44_100,
            ..a.clone()
        },
        Observation {
            layout: Layout::Stereo,
            ..a.clone()
        },
        Observation {
            frames: a.frames + 1,
            ..a.clone()
        },
        Observation {
            settling: 0..47,
            ..a.clone()
        },
        Observation {
            measurement: 48..527,
            ..a.clone()
        },
        Observation {
            settling: 0..47,
            measurement: 47..527,
            ..a.clone()
        },
    ] {
        assert_eq!(
            compare(&a, &b).unwrap_err().kind,
            "incompatible_observations"
        );
    }
}

#[test]
fn matching_metadata_does_not_make_invalid_or_missing_audio_usable() {
    let capture = Capture::tone(Layout::Stereo, |x| vec![x.to_vec(), x.to_vec()]);
    let a = capture.observation();
    for bad in [
        Observation {
            sample_sha256: "",
            ..a.clone()
        },
        Observation {
            sample_rate_hz: 0,
            ..a.clone()
        },
        Observation {
            measurement: 48..48,
            ..a.clone()
        },
        Observation {
            measurement: 48..529,
            ..a.clone()
        },
        Observation {
            settling: 0..49,
            ..a.clone()
        },
        Observation {
            channels: vec![a.channels[0]],
            ..a.clone()
        },
        Observation {
            channels: vec![a.channels[1], a.channels[0]],
            ..a.clone()
        },
    ] {
        assert!(compare(&bad, &bad).is_err());
    }
    let mut b = a.clone();
    let mut extra = a.channels[1].output.to_vec();
    extra.push(0.0);
    for len in [0, a.frames - 1, a.frames + 1] {
        b.channels[1].output = &extra[..len];
        assert_eq!(compare(&a, &b).unwrap_err().kind, "unavailable_window");
    }
    for (frame, value) in [(0, f32::NAN), (48, f32::INFINITY), (527, f32::NEG_INFINITY)] {
        let mut invalid = a.channels[0].output.to_vec();
        invalid[frame] = value;
        let mut bad = a.clone();
        bad.channels[0].output = &invalid;
        let error = compare(&bad, &a).unwrap_err();
        assert_eq!((error.kind, error.exit), ("invalid_audio", 1));
    }
}
