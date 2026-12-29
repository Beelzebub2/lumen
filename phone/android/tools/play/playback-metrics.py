#!/usr/bin/env python3
"""Pure, fail-closed synthetic playback thresholds and private PIN parsing; no IO."""
import importlib
import json
import re
D=importlib.import_module("capture-device")
CaptureError, need = D.CaptureError, D.need
RESULT_FIELDS = {"status", "windows", "toneHits", "maxRmsPpm", "strongestPeakHz"}

def apis(selection):
    if selection == "api35": return (35,)
    if selection == "api35-34-36": return (35, 34, 36)
    raise CaptureError("unknown playback fixture selection")


def parse_pin(raw):
    # PIN is ephemeral synthetic fixture data. Never print it, save OCR, or include it in reports.
    candidates = set()
    for line in raw.splitlines():
        if re.fullmatch(r"\s*(?:[0-9]\s*){6}", line):
            candidates.add(re.sub(r"\s+", "", line))
    need(len(candidates) == 1, "fixture PIN not uniquely recognized")
    return candidates.pop()


def parse_result(value):
    data = json.loads(value)
    need(isinstance(data, dict) and set(data) == RESULT_FIELDS and data["status"] == "ok", "audio measurement unavailable")
    need(all(type(data[k]) is int for k in RESULT_FIELDS - {"status"}), "invalid measurement types")
    need(data["windows"] == 24 and 0 <= data["toneHits"] <= 24, "invalid sample windows")
    need(0 <= data["maxRmsPpm"] <= 2_000_000 and 0 <= data["strongestPeakHz"] <= 3000, "invalid measurement range")
    return data


def passed_tone(baseline, tone, after):
    return baseline["toneHits"] == 0 and after["toneHits"] == 0 and tone["toneHits"] >= 12 and \
        tone["maxRmsPpm"] >= 5000 and abs(tone["strongestPeakHz"] - 997) <= 35
