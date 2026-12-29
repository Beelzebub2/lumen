#!/usr/bin/env python3
"""Deterministic capture safety tests; synthetic pixels never leave the test process."""
import importlib
import io
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch
from PIL import Image, ImageDraw

device = importlib.import_module("capture-device")
capture = importlib.import_module("capture-android")
HEADER = ("level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\t"
          "width\theight\tconf\ttext\n")


def evidence(*entries):
    """Build OCR rows as isolated phrase lines with known positions and confidence."""
    rows = []
    for line, (phrase, y, confidence) in enumerate(entries, 1):
        for i, word in enumerate(phrase.split(), 1):
            rows.append(f"5\t1\t1\t1\t{line}\t{i}\t{60+i*60}\t{y}\t55\t40\t{confidence}\t{word}")
    return device.Evidence(HEADER + "\n".join(rows))


def test_png(size=device.SIZE, alpha=255, blank=False):
    im = Image.new("RGBA", size, (20, 20, 20, alpha))
    if not blank:
        ImageDraw.Draw(im).rectangle((0, 0, size[0]//2, size[1]//2), fill=(200, 200, 200, alpha))
    out = io.BytesIO()
    im.save(out, format="PNG")
    return out.getvalue()


class CaptureSafety(unittest.TestCase):
    def test_open_app_uses_play_package_and_stable_launcher_alias(self):
        guest = Mock()
        guest.shell.side_effect = ["versionCode=21 versionName=1.17.0", ""]
        guest.foreground.return_value = False
        with patch.object(capture.time, "sleep"), patch.object(capture.importlib, "import_module", return_value=Mock()):
            capture.open_app(guest, Path("synthetic.apk"), "1.17.0", 21)
        guest.shell.assert_any_call("am", "start", "-W", "-n",
                                    "uk.rrmtools.phonedesksync/dev.lumen.screencast.MainActivity", seconds=20)

    def test_exact_page_anchors_and_unique_tap(self):
        frame = evidence(("Screen sharing", 250, 95), ("Frame rate", 400, 94), ("Settings", 1750, 96))
        self.assertTrue(frame.has("Screen sharing", "Frame rate"))
        self.assertFalse(frame.has("Share screen"))
        self.assertEqual(frame.tap_point("Settings", (0, 1550, 1080, 1880)), (147, 1770))

    def test_ambiguous_label_rejected(self):
        frame = evidence(("Settings", 1500, 96), ("Settings", 1700, 99))
        with self.assertRaises(device.CaptureError):
            frame.tap_point("Settings", (0, 1000, 1080, 1900))

    def test_low_confidence_or_wrong_region_never_taps(self):
        frame = evidence(("Settings", 1750, 65), ("Settings", 500, 94))
        with self.assertRaises(device.CaptureError):
            frame.tap_point("Settings", (0, 1550, 1080, 1880))

    def test_quality_values_not_confused_with_ip(self):
        frame = evidence(("Frame rate 30 60 90 120", 250, 96))
        device.listing_safe(frame)

    def test_prompt_pairing_endpoint_rejected(self):
        for phrase in ("Allow remote screen control", "Agree and open settings",
                       "Pairing code 123456", "http 192.0.2.1", "192.0.2.1", "Remote Link"):
            with self.subTest(phrase=phrase), self.assertRaises(device.CaptureError):
                device.listing_safe(evidence((phrase, 600, 98)))

    def test_nonblank_opaque_exact_portrait(self):
        image = device.check_image(test_png())
        self.assertEqual(image.mode, "RGB")
        self.assertEqual(image.size, device.SIZE)
        for raw in (test_png(size=(1920, 1080)), test_png(alpha=100), test_png(blank=True)):
            with self.assertRaises(device.CaptureError):
                device.check_image(raw)

    def test_missing_kvm_exports_only_failure_provenance(self):
        with tempfile.TemporaryDirectory() as path:
            root = Path(path)
            output = root / "out"
            output.mkdir()
            aab, tool = root / "test-not-a-bundle", root / "test-not-bundletool"
            aab.write_bytes(b"synthetic test; never install")
            tool.touch()
            with patch.dict(os.environ, {"PDS_CAPTURE_DIR": str(output), "AAB": str(aab),
                                         "BUNDLETOOL": str(tool), "VERSION_CODE": "20",
                                         "ANDROID_HOME": str(root)}, clear=True):
                with patch.object(device.os, "access", return_value=False):
                    self.assertNotEqual(capture.main(), 0)
            self.assertEqual([p.name for p in output.iterdir()], ["capture-provenance.json"])
            state = json.loads((output / "capture-provenance.json").read_text())
            self.assertEqual(state["screenshots"], [])
            self.assertIn("KVM", state["failure"])
            self.assertNotIn(str(aab), json.dumps(state))


if __name__ == "__main__":
    unittest.main()
