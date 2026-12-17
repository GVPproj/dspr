#[path = "support/contract.rs"]
mod contract;

use clap::Parser;
use dspr::cli::{Cli, Command};
use dspr::curve::{Unavailable, fundamental_gain_db};
use dspr::measurement::measure;
use dspr::probe::Probe;
use std::f64::consts::TAU;

fn tones(args: &[&str]) -> Vec<(f64, f64, usize)> {
    let args = ["dspr", "measure", "local.vst3"].iter().chain(args);
    let Command::Measure {
        settings, probe, ..
    } = Cli::try_parse_from(args).unwrap().command
    else {
        unreachable!()
    };
    probe
        .plans(settings)
        .unwrap()
        .into_iter()
        .map(|plan| {
            let Probe::Tone {
                frequency_hz,
                level_dbfs_peak,
            } = plan.probe
            else {
                unreachable!()
            };
            (frequency_hz, level_dbfs_peak, plan.measurement.len())
        })
        .collect()
}

#[test]
fn logarithmic_grid_includes_both_exact_endpoints() {
    let grid = tones(&[
        "response",
        "--from-hz",
        "20",
        "--to-hz",
        "20000",
        "--points",
        "61",
    ]);
    assert_eq!(grid.len(), 61);
    assert_eq!(grid[0], (20.0, -18.0, 24_000));
    assert_eq!(grid[60], (20_000.0, -18.0, 24_000));
    for (i, (frequency, _, _)) in grid.into_iter().enumerate() {
        assert!((frequency - 20.0 * 10_f64.powf(i as f64 / 20.0)).abs() < 1e-9);
    }
}

#[test]
fn explicit_lists_preserve_order_repeats_and_ten_cycle_minimum() {
    assert_eq!(
        tones(&[
            "response",
            "--frequencies-hz",
            "432.125,10,432.125",
            "--level-dbfs-peak",
            "-6"
        ]),
        [
            (432.125, -6.0, 24_000),
            (10.0, -6.0, 48_000),
            (432.125, -6.0, 24_000)
        ]
    );
    assert_eq!(
        tones(&[
            "transfer",
            "--levels-dbfs-peak=-6,-36,-18",
            "--frequency-hz",
            "15"
        ]),
        [
            (15.0, -6.0, 32_000),
            (15.0, -36.0, 32_000),
            (15.0, -18.0, 32_000)
        ]
    );
}

#[test]
fn full_request_is_checked_before_loading_a_plugin() {
    let schema = contract::validator(include_str!("../docs/src/curve-v1.schema.json"));
    for (args, expected) in [
        ("response --from-hz 20 --to-hz 20000", "usage"),
        ("response --frequencies-hz 100 --points 2", "usage"),
        (
            "response --from-hz 200 --to-hz 20 --points 2",
            "invalid_grid",
        ),
        (
            "response --from-hz 10 --to-hz 20 --points 1",
            "invalid_grid",
        ),
        (
            "response --from-hz 10 --to-hz 20 --points 4294967295",
            "invalid_grid",
        ),
        (
            "response --frequencies-hz 20,200,24000",
            "invalid_frequency",
        ),
        ("response --frequencies-hz 20,NaN", "invalid_frequency"),
        ("response --frequencies-hz 0,400", "invalid_frequency"),
        (
            "response --from-hz 20 --to-hz 20000 --points 61 --settle-ms 10000",
            "frame_budget",
        ),
        // Each point fits the per-render budget; the ten-cycle extensions add up.
        (
            "response --from-hz 0.18 --to-hz 0.19 --points 12",
            "frame_budget",
        ),
        ("distortion --levels-dbfs-peak=-24,1", "invalid_level"),
        // The order cap selects what to measure, not what the effect generates.
        (
            "distortion --levels-dbfs-peak=-6.0206 --frequency-hz 9600 --max-order 2",
            "overlapping_orders",
        ),
        (
            "distortion --levels-dbfs-peak=-18 --frequency-hz 997",
            "invalid_carrier",
        ),
        (
            "distortion --levels-dbfs-peak=-18 --band-to-hz 1999",
            "invalid_band",
        ),
        (
            "distortion --levels-dbfs-peak=-18 --max-order 33",
            "invalid_order",
        ),
        (
            "distortion --levels-dbfs-peak=-18 --frequency-hz 8000 --max-order 4",
            "overlapping_orders",
        ),
        (
            "distortion --levels-dbfs-peak=-18 --measure-ms 1500",
            "invalid_fft",
        ),
        (
            "distortion --levels-dbfs-peak=-18,-12,-6,-3,-1,0,-12,-18,-9,-5,-4 --settle-ms 55000",
            "frame_budget",
        ),
        ("transfer --levels-dbfs-peak=-24,1", "invalid_level"),
        ("transfer --levels-dbfs-peak=-24,-10000", "invalid_level"),
        ("transfer --levels-dbfs-peak=-24,NaN", "invalid_level"),
        (
            "transfer --levels-dbfs-peak=-24,-12 --frequency-hz 25000",
            "invalid_frequency",
        ),
    ] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_dspr"))
            .args(["measure", "not-a-bundle.vst3"])
            .args(args.split_ascii_whitespace())
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        schema.validate(&doc).unwrap();
        assert_eq!(doc["error"]["kind"], expected, "{args:?} {doc}");
    }
}

fn signal(frequency: f64, n: usize, sample: impl Fn(f64) -> f64) -> Vec<f32> {
    (0..n)
        .map(|i| sample(TAU * frequency * i as f64 / 48_000.0) as f32)
        .collect()
}

#[test]
fn settled_lowpass_matches_its_digital_response() {
    for hz in [20.0, 997.25, 2000.0, 10000.0, 20000.0] {
        let input = signal(hz, 48_000, |t| 0.125 * t.sin());
        let mut y = 0.0;
        let output = input
            .iter()
            .map(|x| {
                y = 0.25 * x + 0.75 * y;
                y
            })
            .collect::<Vec<_>>();
        let gain = fundamental_gain_db(&input[24000..], &output[24000..], 48_000, hz).unwrap();
        let w = TAU * hz / 48_000.0;
        let expected = 20.0 * (0.25 / (1.0 + 0.75_f64.powi(2) - 1.5 * w.cos()).sqrt()).log10();
        assert!(
            (gain - expected).abs() <= 0.1,
            "{hz} Hz: {gain} vs {expected}"
        );
    }
}

#[test]
fn fit_removes_dc_and_recovers_both_quadratures_over_partial_cycles() {
    let hz = 997.25;
    let input = signal(hz, 519, |t| 0.7 + 0.2 * (t + 0.5).sin());
    let output = signal(hz, 519, |t| -0.8 + 0.06 * t.sin() - 0.08 * t.cos());
    let gain = fundamental_gain_db(&input, &output, 48_000, hz).unwrap();
    assert!((gain + 6.0206).abs() < 0.001, "{gain}");
}

#[test]
fn harmonics_raise_rms_without_raising_the_fundamental() {
    let input = signal(1000.0, 480, |t| 0.25 * t.sin());
    let output = signal(1000.0, 480, |t| 0.25 * t.sin() + 0.5 * (3.0 * t).sin());
    let rms = measure(&output)
        .unwrap()
        .rms_gain_db_from(&measure(&input).unwrap())
        .unwrap();
    assert!((rms - 6.9897).abs() < 0.001);
    assert!(
        fundamental_gain_db(&input, &output, 48_000, 1000.0)
            .unwrap()
            .abs()
            < 0.001
    );
}

#[test]
fn a_vanishing_fundamental_on_either_side_is_not_a_gain() {
    let tone = signal(1000.0, 480, f64::sin);
    let quiet = signal(1000.0, 480, |t| 1e-8 * t.sin() + 0.5 * (2.0 * t).sin());
    for (input, output) in [(&tone, &quiet), (&quiet, &tone)] {
        assert_eq!(
            fundamental_gain_db(input, output, 48_000, 1000.0),
            Err(Unavailable::BelowFloor)
        );
    }
    assert_eq!(
        fundamental_gain_db(&tone, &tone, 48_000, 23_999.99999999),
        Err(Unavailable::IllConditioned)
    );
}
