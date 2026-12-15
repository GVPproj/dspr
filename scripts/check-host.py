"""Native integration tests. Build fixtures and the hosting example first."""

import json
import math
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest

import fastjsonschema


SITE = Path("docs/site")
validate = fastjsonschema.compile(json.loads((SITE / "public/host-smoke-v1.schema.json").read_text()))
SMOKE = Path("target/debug/examples/host_smoke")
FIXTURES = Path("target/fixtures")
VST3 = FIXTURES / "plughost-test-delay.vst3"
AU = FIXTURES / "plughost-test-au.component"


class NativeSmoke(unittest.TestCase):
    def run_smoke(self, bundle, *args, expected=0):
        result = subprocess.run(
            [SMOKE, "--json", *args, bundle], capture_output=True, text=True, timeout=10
        )
        self.assertEqual(result.returncode, expected, result)
        report = json.loads(result.stdout)  # extra log lines or a second document fail
        validate(report)
        if expected in (0, 1):
            self.assertEqual(report["passed"], expected == 0)
        return report, result.stderr

    def check_gain(self, bundle, latency, *, offset=0):
        report, _ = self.run_smoke(bundle, expected=1 if offset else 0)
        self.assertEqual(report["bundle"], str(bundle.resolve()))
        self.assertEqual(report["sample_rate_hz"], 48000)
        self.assertEqual(report["block_frames"], 512)
        for point, target in zip(report["renders"], [0, -6], strict=True):
            self.assertEqual(point["requested_db"], target)
            self.assertAlmostEqual(point["readback_db"], target, delta=0.01)
            self.assertEqual(point["latency_frames"], latency)
            self.assertEqual(point["removed_frames"], latency)
            self.assertEqual(point["tail_frames"], 0)
            self.assertEqual(point["window"], {"start": 0, "end": 48000})
            self.assertEqual(len(point["gain_db"]), 2)
            for gain in point["gain_db"]:
                self.assertAlmostEqual(gain, target + offset, delta=0.01)
        return report

    def test_vst3_and_au(self):
        vst = self.check_gain(VST3, 480)
        au = self.check_gain(AU, 0)
        for v, a in zip(vst["renders"], au["renders"], strict=True):
            for left, right in zip(v["gain_db"], a["gain_db"], strict=True):
                self.assertAlmostEqual(left, right, delta=0.01)
        # Same identity and control readback, different DSP. A registry lookup or
        # substituting the first binary would miss this exact factor of one half.
        half = self.check_gain(FIXTURES / "half" / AU.name, 0, offset=20 * math.log10(0.5))
        self.assertEqual(au["class_id"], half["class_id"])

    def test_latency(self):
        for name, declared, onset in [("zero", 0, 511), ("delay37", 37, 511), ("hidden37", 0, 548)]:
            with self.subTest(name=name):
                report, _ = self.run_smoke(
                    FIXTURES / name / VST3.name, "--transition", expected=int(onset != 511)
                )
                for point, target in zip(report["renders"], [0, -6], strict=True):
                    self.assertEqual(point["latency_frames"], declared)
                    self.assertEqual(point["removed_frames"], declared)
                    self.assertEqual(point["compensation"], "host")
                    self.assertEqual(point["window"], {"start": 1024, "end": 48000})
                    self.assertEqual(point["transition_frames"], [onset, onset])
                    for gain in point["gain_db"]:
                        self.assertAlmostEqual(gain, target, delta=0.01)

    def test_helper_failures(self):
        for variant, kind in [
            ("crash-in-process", "helper_crashed"),
            ("hang-in-process", "helper_timeout"),
            # Block inside the factory like a modal license prompt, without a GUI.
            ("hang-on-scan", "helper_timeout"),
        ]:
            with self.subTest(variant=variant):
                bundle = FIXTURES / f"plughost-test-{variant}.vst3"
                report, log = self.run_smoke(bundle, expected=3)
                self.assertEqual(report["error"]["kind"], kind)
                self.assertTrue(report["error"]["message"])
                pids = re.findall(r"fixture fault pid=(\d+)", log)
                self.assertEqual(len(pids), 1, log)  # exactly one attempt
                with self.assertRaises(ProcessLookupError):
                    os.kill(int(pids[0]), 0)
                self.check_gain(VST3, 480)

    def test_invalid_requests(self):
        report, _ = self.run_smoke("effect.clap", expected=2)
        guide = (SITE / "src/content/docs/guides/native-fixtures.md").read_text()
        self.assertEqual(report, json.loads(guide.split("```json\n")[1].split("```")[0]))
        with tempfile.TemporaryDirectory() as tmp:
            alias = Path(tmp) / "other.component"
            report, _ = self.run_smoke(alias, expected=2)
            self.assertEqual(report["error"]["kind"], "invalid_bundle")
            alias.symlink_to(VST3.resolve())
            report, _ = self.run_smoke(alias, expected=2)
            self.assertEqual(report["error"]["kind"], "invalid_bundle")

    def test_incompatible_binary(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundle = shutil.copytree(VST3, Path(tmp) / VST3.name)
            # A thin x86_64 Mach-O in the requested bundle, not the arm64 original.
            binary = bundle / "Contents/MacOS" / VST3.stem
            subprocess.run(
                ["cc", "-arch", "x86_64", "-bundle", "-x", "c", "-", "-o", binary],
                input=b"int fixture;", check=True,
            )
            report, _ = self.run_smoke(bundle, expected=2)
            self.assertEqual(report["error"]["kind"], "unsupported_architecture")


if __name__ == "__main__":
    unittest.main()
