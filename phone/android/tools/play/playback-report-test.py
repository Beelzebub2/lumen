#!/usr/bin/env python3
"""Adversarial parent-side public report tests, without a guest or network."""
import importlib
import json
import os
import tempfile
import unittest
from pathlib import Path

R = importlib.import_module("playback-report")
D = importlib.import_module("capture-device")
REV = {"emulator":"36.4.10", "platform_tools":"36.0.2", "system_image":"4"}
QUIET = dict(status="ok", windows=24, toneHits=0, maxRmsPpm=100, strongestPeakHz=100)
TONE = dict(status="ok", windows=24, toneHits=20, maxRmsPpm=20000, strongestPeakHz=997)


def good():
    return dict(api=35,status="passed",sdk_revisions=REV,baseline=QUIET,tone=TONE,after=QUIET,**R.FIXED)


class ParentReport(unittest.TestCase):
    def test_reconstruct_exact_passing_evidence(self):
        raw=good()
        self.assertEqual(R.sanitize(json.dumps(raw),35,REV,True), raw)
        self.assertIsNot(R.sanitize(json.dumps(raw),35,REV,True)["sdk_revisions"], REV)

    def test_failed_partial_metrics_allowed_only_fixed_reason(self):
        failed={"api":35,"status":"failed","reason_code":"tone-discrimination-failed","locale":"en-US","sdk_revisions":REV,
                "audio_denial":R.FIXED["audio_denial"],"fgs_type":32,"baseline":QUIET,"tone":QUIET}
        self.assertEqual(R.sanitize(json.dumps(failed),35,REV,False),failed)
        for bad in (dict(failed, reason_code="PIN 123456"),dict(failed, reason="123456"),dict(failed,pin=123456),
                    dict(failed,reason_code="guest-output-invalid"),dict(failed,tone={**QUIET,"pin":"123456"})):
            with self.assertRaises(D.CaptureError): R.sanitize(json.dumps(bad),35,REV,False)

    def test_exact_status_exit_api_and_const_values(self):
        for bad in (dict(good(),api=36),dict(good(),api=True),dict(good(),status="123456"),dict(good(),locale="123456"),
                    dict(good(),host_network="123456"),dict(good(),capture_scope="123456"),dict(good(),not_tested=["123456"]),
                    dict(good(),sdk_revisions={**REV,"emulator":"123456"}),dict(good(),fgs_type=160),dict(good(),pin="123456"),
                    {k:v for k,v in good().items() if k != "host_network"}):
            with self.assertRaises(D.CaptureError): R.sanitize(json.dumps(bad),35,REV,True)
        with self.assertRaises(D.CaptureError): R.sanitize(json.dumps(good()),35,REV,False)
        with self.assertRaises(D.CaptureError): R.sanitize(json.dumps({"api":35,"status":"failed","reason_code":"setup-failed"}),35,REV,True)

    def test_metric_bounds_and_threshold_rechecked(self):
        for bad in (dict(TONE,toneHits=25),dict(TONE,maxRmsPpm=2000001),dict(TONE,strongestPeakHz=3001),dict(TONE,toneHits=True),
                    dict(TONE,maxRmsPpm="123456"),dict(TONE,windows=23),dict(TONE,pin=123456),dict(TONE,strongestPeakHz=1100),QUIET):
            with self.assertRaises(D.CaptureError): R.sanitize(json.dumps(dict(good(),tone=bad)),35,REV,True)
        with self.assertRaises(D.CaptureError): R.sanitize(json.dumps(dict(good(),after=TONE)),35,REV,True)
        with self.assertRaises(D.CaptureError): R.sanitize(json.dumps({"api":35,"status":"failed","reason_code":"setup-failed","tone":TONE}),35,REV,False)

    def test_nonfinite_duplicate_and_untyped_json(self):
        for raw in ('{"api":35,"api":36,"status":"failed","reason_code":"setup-failed"}',
                    '{"api":35,"status":"failed","reason_code":"setup-failed","baseline":{"toneHits":NaN}}',
                    '[]', 'null', 'true'):
            with self.assertRaises(D.CaptureError): R.sanitize(raw,35,REV,False)

    def test_missing_symlink_fifo_oversize_malformed_and_pin_never_copied(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory); path=root/"child.json"
            self.assertEqual(R.read_public_result(path,35,REV,False)["reason_code"],"guest-output-missing")
            for raw in (b'{',b'\xff',b'x'*8192,json.dumps(dict(good(),pin="123456")).encode(),json.dumps(dict(good(),status="123456")).encode()):
                path.write_bytes(raw)
                report=R.read_public_result(path,35,REV,True)
                self.assertEqual(report,{"api":35,"status":"failed","reason_code":"guest-output-invalid"})
                self.assertNotIn("123456",json.dumps(report))
            path.unlink(); (root/"actual").write_text(json.dumps(good())); path.symlink_to(root/"actual")
            self.assertEqual(R.read_public_result(path,35,REV,True)["reason_code"],"guest-output-invalid")
            path.unlink(); os.mkfifo(path)
            self.assertEqual(R.read_public_result(path,35,REV,True)["reason_code"],"guest-output-invalid")
            path.unlink(); path.write_text(json.dumps(good()))
            self.assertEqual(R.read_public_result(path,35,REV,True),good())

    def test_reason_code_never_contains_raw_exception(self):
        self.assertEqual(R.reason_code(D.CaptureError("decoded tone/silence discrimination failed")),"tone-discrimination-failed")
        self.assertEqual(R.reason_code(D.CaptureError("guest retains unexpected supplementary groups")),"namespace-failed")
        self.assertEqual(R.reason_code(D.CaptureError("PIN=123456")),"guest-gate-failed")


if __name__ == "__main__": unittest.main()
