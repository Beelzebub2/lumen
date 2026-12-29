#!/usr/bin/env python3
"""Independent parent-side allowlist for the public aggregate playback report."""
import importlib
import json
import os
import stat

M = importlib.import_module("playback-metrics")
D = importlib.import_module("capture-device")
CaptureError, need = D.CaptureError, D.need
FIXED = {"locale":"en-US", "fgs_type":32, "capture_scope":"whole display requested in system UI",
         "audio_denial":"actual video-only stream; stopped", "audio_grant":"actual third-app decoded tone; stopped",
         "host_network":"fresh loopback-only namespace; privileges dropped",
         "not_tested":["physical OEM microphone", "one-app projection", "system-level revoke", "desktop hardware/network", "Google signing"]}
METRICS = ("baseline", "tone", "after")
REQUIRED = {"api", "status"}
SUCCESS = REQUIRED | set(FIXED) | set(METRICS) | {"sdk_revisions"}
REASONS = {"guest-gate-failed", "namespace-failed", "setup-failed", "interrupted", "tone-discrimination-failed",
           "permission-evidence-failed"}
# Translate only exact reviewed failure messages to fixed public codes. All other errors are generic;
# no exception, OCR output, endpoint, Android dump, or PIN is ever copied to the public report.
NAMESPACE_ERRORS = {"guest is not in a separate network namespace", "guest runner identity not dropped",
                    "guest retains unexpected supplementary groups", "guest retains Linux capabilities",
                    "guest may reacquire privileges", "guest namespace is not loopback-only",
                    "guest namespace has an unexpected address interface", "guest namespace has a non-loopback or missing address",
                    "guest namespace contains a non-loopback route", "guest namespace route evidence unavailable",
                    "loopback-only guest namespace could not run", "loopback-only guest namespace evidence unavailable",
                    "cannot inspect guest namespace", "guest KVM groups not minimal or device changed",
                    "no safe KVM supplementary group", "KVM read/write access unavailable"}
PERMISSION_ERRORS = {"actual capture/audio consent not observed", "installed audio permission state differs from user choice",
                     "user-consented capture did not start", "audio permission button not recognized", "projection confirmation unavailable"}


def reason_code(error):
    value = str(error)
    if value in NAMESPACE_ERRORS: return "namespace-failed"
    if value in PERMISSION_ERRORS: return "permission-evidence-failed"
    if value == "decoded tone/silence discrimination failed": return "tone-discrimination-failed"
    if value == "fixture interrupted": return "interrupted"
    return "guest-gate-failed"


def unique_pairs(pairs):
    data = {}
    for key, value in pairs:
        need(key not in data, "duplicate guest evidence field")
        data[key] = value
    return data


def reject_constant(_):
    raise CaptureError("non-finite guest evidence value")


def sanitize(raw, api, revisions, ran):
    """Reconstruct output from validated data, never copy an untrusted guest dictionary."""
    data = json.loads(raw, object_pairs_hook=unique_pairs, parse_constant=reject_constant)
    need(type(data) is dict and REQUIRED <= data.keys(), "missing guest evidence fields")
    need(type(data["api"]) is int and data["api"] == api and api in (34,35,36), "wrong guest evidence API")
    status = data["status"]
    need(type(status) is str and status in ("passed", "failed"), "unknown guest evidence status")
    passed = status == "passed"
    need(passed == ran, "guest exit disagrees with evidence")
    if passed:
        need(data.keys() == SUCCESS, "incomplete or unexpected passing guest fields")
    else:
        need("reason_code" in data and data.keys() <= SUCCESS | {"reason_code"}, "unexpected failed guest fields")
    safe = {"api":api, "status":"passed" if passed else "failed"}
    if "reason_code" in data:
        need(type(data["reason_code"]) is str and data["reason_code"] in REASONS, "unknown guest reason code")
        safe["reason_code"] = data["reason_code"]
    for key, expected in FIXED.items():
        if key in data:
            need(type(data[key]) is type(expected) and data[key] == expected, "unexpected fixed guest evidence value")
            safe[key] = expected
    if "sdk_revisions" in data:
        need(type(data["sdk_revisions"]) is dict and data["sdk_revisions"] == revisions, "guest SDK metadata mismatch")
        safe["sdk_revisions"] = dict(revisions)  # independently read from the installed official SDK, not guest output
    for key in METRICS:
        if key in data:
            # Exact schema and bounded integer values, no strings, booleans or unknown fields.
            safe[key] = M.parse_result(json.dumps(data[key], allow_nan=False))
    dependency = {"locale":"sdk_revisions", "sdk_revisions":"locale", "audio_denial":"locale", "fgs_type":"audio_denial",
                  "baseline":"fgs_type", "tone":"baseline", "after":"tone", "audio_grant":"after", "host_network":"audio_grant"}
    need(all(key not in safe or previous in safe for key, previous in dependency.items()), "inconsistent staged guest evidence")
    if passed:
        need(M.passed_tone(*(safe[key] for key in METRICS)), "passing guest failed tone thresholds")
    return safe


def read_public_result(path, api, revisions, ran):
    # The worker is stopped before inspection. Open only one bounded regular file; do not follow
    # links/FIFOs, display raw input, or copy any fields if *any* validation fails.
    absent = {"api":api, "status":"failed", "reason_code":"guest-output-missing"}
    invalid = {"api":api, "status":"failed", "reason_code":"guest-output-invalid"}
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except FileNotFoundError:
        return absent
    except OSError:
        return invalid
    try:
        with os.fdopen(fd, "rb") as stream:
            info = os.fstat(stream.fileno())
            need(stat.S_ISREG(info.st_mode) and 0 < info.st_size < 8192, "invalid guest evidence file")
            raw = stream.read(8192)
            need(len(raw) == info.st_size, "guest evidence file changed")
        return sanitize(raw, api, revisions, ran)
    except (OSError, ValueError, TypeError, KeyError, CaptureError, RecursionError):
        return invalid
