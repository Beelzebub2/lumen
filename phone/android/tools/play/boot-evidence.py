#!/usr/bin/env python3
"""Fixed boot-only stage/reason evidence, independently validated outside the isolated guest."""
import importlib
import json
import os
import stat

D = importlib.import_module("capture-device")
R = importlib.import_module("playback-report")
G = importlib.import_module("boot-diagnostics")
CaptureError, need = D.CaptureError, D.need
STAGES = ("namespace-launch", "namespace", "guest-setup", "namespace-recheck", "kvm-access", "acceleration",
          "sdk-image", "avdmanager", "avd-create", "adb-ports", "adb-server", "emulator-launch", "boot-completion",
          "guest-abi", "guest-api", "guest-locale", "airplane-mode", "wifi-disable", "data-disable", "offline-verification",
          "display-size", "display-density", "rotation-lock", "rotation-setting", "unlock", "guest-ready",
          "final-isolation", "cleanup", "ready")
# Only known fixed error strings become specific public codes. Unrecognized errors never cross the boundary.
EXACT = {
    "KVM is unavailable; capture not attempted":"kvm-access-unavailable",
    "emulator hardware acceleration unavailable":"acceleration-check-failed",
    "official AOSP default x86_64 image not installed":"sdk-image-not-verified",
    "official avdmanager is unavailable":"avdmanager-unavailable",
    "fresh AVD creation failed":"avd-create-failed",
    "fixed emulator port is in use":"adb-port-conflict",
    "isolated ADB server failed":"adb-server-failed",
    "emulator exited before boot":"emulator-exited-before-boot",
    "guest did not boot within five minutes":"boot-timeout",
    "unexpected guest ABI":"unexpected-abi",
    "unexpected guest API":"unexpected-api",
    "unexpected guest locale":"unexpected-locale",
    "guest is not offline":"airplane-mode-not-active",
    "guest retains an external route":"guest-default-route-present",
    "guest route evidence invalid":"guest-route-evidence-invalid",
    "guest offline state did not settle":"guest-offline-not-settled",
    "guest default route interface unsupported":"guest-default-interface-unsupported",
    "guest Ethernet setup needs stock userdebug AOSP":"guest-ethernet-not-stock",
    "guest Ethernet root unavailable":"guest-ethernet-root-unavailable",
    "guest Ethernet disable failed":"guest-ethernet-disable-failed",
    "guest Ethernet unroot failed":"guest-ethernet-unroot-failed",
    "guest shell is not unprivileged":"guest-shell-not-unprivileged",
    "guest command failed":"guest-command-failed",
    "guest cleanup failed":"cleanup-failed",
    "boot-only fixture interrupted":"interrupted",
}
COMMON = {"stage-check-failed", "tool-failed", "interrupted"}
NAMESPACE = {"namespace", "namespace-recheck", "offline-verification", "final-isolation"}
# Additional early-exit diagnostics are fixed by the reviewed bounded classifier only.
DIAGNOSTIC_CODES = {reason.value for reason in G.BootReason}


def reason(stage, error, diagnostic=None):
    value = str(error)
    if stage in NAMESPACE and value in R.NAMESPACE_ERRORS:
        return "namespace-failed"
    code = EXACT.get(value, "stage-check-failed") if isinstance(error,CaptureError) else "tool-failed"
    if stage == "boot-completion" and code == "emulator-exited-before-boot" and diagnostic in DIAGNOSTIC_CODES:
        return diagnostic
    return code if allowed(stage,code) else "stage-check-failed"


def allowed(stage, code):
    if code in COMMON: return True
    if code == "namespace-failed": return stage in NAMESPACE
    fixed = {
        "kvm-access": {"kvm-access-unavailable"}, "acceleration":{"acceleration-check-failed"},
        "sdk-image":{"sdk-image-not-verified"}, "avdmanager":{"avdmanager-unavailable"},
        "avd-create":{"avd-create-failed"}, "adb-ports":{"adb-port-conflict"}, "adb-server":{"adb-server-failed"},
        "boot-completion":{"emulator-exited-before-boot", "boot-timeout"} | DIAGNOSTIC_CODES,
        "guest-abi":{"unexpected-abi", "guest-command-failed"}, "guest-api":{"unexpected-api", "guest-command-failed"},
        "guest-locale":{"unexpected-locale", "guest-command-failed"},
        "offline-verification":{"airplane-mode-not-active", "guest-default-route-present", "guest-command-failed",
                                "guest-route-evidence-invalid", "guest-offline-not-settled", "guest-default-interface-unsupported",
                                "guest-ethernet-not-stock", "guest-ethernet-root-unavailable", "guest-ethernet-disable-failed",
                                "guest-ethernet-unroot-failed", "guest-shell-not-unprivileged"},
        "cleanup":{"cleanup-failed"},
    }
    if stage == "final-isolation":
        return code in {"airplane-mode-not-active", "guest-default-route-present", "guest-route-evidence-invalid", "guest-shell-not-unprivileged", "guest-command-failed"}
    if stage in ("airplane-mode","wifi-disable","data-disable","display-size","display-density","rotation-lock","rotation-setting","unlock"):
        return code == "guest-command-failed"
    return code in fixed.get(stage,set())


def sanitize(raw, ran):
    data = json.loads(raw, object_pairs_hook=R.unique_pairs, parse_constant=R.reject_constant)
    need(type(data) is dict and type(data.get("api")) is int and data["api"] == 35, "wrong boot evidence API")
    status, stage = data.get("status"), data.get("stage")
    need(type(status) is str and status in ("passed","failed") and ran == (status == "passed"), "incorrect boot exit status")
    need(type(stage) is str and stage in STAGES, "unknown boot evidence stage")
    if status == "passed":
        need(data.keys() == {"api","status","stage","locale","host_network"} and stage == "ready" and data["locale"] == "en-US"
             and data["host_network"] == "fresh loopback-only namespace; privileges dropped", "incomplete passing boot evidence")
        return {"api":35,"status":"passed","stage":"ready","locale":"en-US","host_network":"fresh loopback-only namespace; privileges dropped"}
    need(data.keys() == {"api","status","stage","reason_code"} and stage not in ("namespace-launch","ready"), "invalid failed boot evidence")
    code = data["reason_code"]
    need(type(code) is str and allowed(stage,code), "unexpected boot reason code")
    return {"api":35,"status":"failed","stage":stage,"reason_code":code}


def read_result(path, ran):
    invalid = {"api":35,"status":"failed","stage":"namespace-launch","reason_code":"guest-output-invalid"}
    missing = {"api":35,"status":"failed","stage":"namespace-launch","reason_code":"guest-output-missing"}
    try:
        fd=os.open(path,os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK)
    except FileNotFoundError: return missing
    except OSError: return invalid
    try:
        with os.fdopen(fd,"rb") as file:
            info=os.fstat(file.fileno())
            need(stat.S_ISREG(info.st_mode) and 0 < info.st_size < 4096,"invalid boot evidence file")
            raw=file.read(4096)
            need(len(raw)==info.st_size,"boot evidence file changed")
        return sanitize(raw,ran)
    except (OSError,ValueError,TypeError,KeyError,CaptureError,RecursionError): return invalid
