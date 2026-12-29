#!/usr/bin/env python3
"""Orchestrate the optional offline Play capture; all command output stays private."""
import importlib
import json
import os
import re
import secrets
import shutil
import signal
import sys
import tempfile
import time
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

device = importlib.import_module("capture-device")
APP, ANDROID, WIDTH, HEIGHT = (device.APP, device.ANDROID, device.WIDTH, device.HEIGHT)
CaptureError, Guest, need, run, digest, listing_safe = (
    device.CaptureError, device.Guest, device.need, device.run, device.digest, device.listing_safe)


def build_apk(aab, tool, scratch, code):
    verifier = Path(__file__).with_name("verify_bundle.py")
    run([sys.executable, verifier, aab, "--bundletool", tool, "--version-code", code, "--unsigned"],
        "unsigned Play AAB verification failed", 90)
    xml = ET.fromstring(run(["java", "-jar", tool, "dump", "manifest", f"--bundle={aab}", "--module=base"],
                            "bundle manifest unavailable", 30))
    version = xml.get(ANDROID + "versionName", "")
    need(re.fullmatch(r"[0-9]+(?:\.[0-9]+){1,3}(?:[-+][A-Za-z0-9.-]+)?", version), "unexpected version name")
    password = secrets.token_hex(24)
    pwdfile, key, archive = scratch / "password", scratch / "emulator-only.p12", scratch / "device.apks"
    pwdfile.write_text(password, encoding="utf-8")
    env = dict(device.clean_env(), PDS_CAPTURE_LOCAL_KEY_PASSWORD=password)
    run(["keytool", "-genkeypair", "-keystore", key, "-storetype", "PKCS12", "-alias", "emulator",
         "-keyalg", "RSA", "-keysize", "2048", "-validity", "2", "-dname", "CN=Disposable emulator validation",
         "-storepass:env", "PDS_CAPTURE_LOCAL_KEY_PASSWORD", "-keypass:env", "PDS_CAPTURE_LOCAL_KEY_PASSWORD"],
        "disposable emulator signing key creation failed", 30, env)
    run(["java", "-jar", tool, "build-apks", f"--bundle={aab}", f"--output={archive}", "--mode=universal",
         f"--ks={key}", "--ks-key-alias=emulator", f"--ks-pass=file:{pwdfile}", f"--key-pass=file:{pwdfile}"],
        "disposable emulator APK build failed", 120)
    apk = scratch / "emulator-only.apk"
    with zipfile.ZipFile(archive) as z:
        apk.write_bytes(z.read("universal.apk"))
    return apk, version


def open_app(guest, apk, version, code):
    guest.offline()
    importlib.import_module("guest-network").normal_shell(guest)
    guest.adb(["install", str(apk)], "disposable APK installation failed", 60)
    installed = guest.shell("dumpsys", "package", APP)
    need(re.search(rf"\bversionCode={code}(?:\s|$)", installed)
         and re.search(rf"\bversionName={re.escape(version)}(?:\s|$)", installed),
         "installed app version not as reviewed")
    guest.shell("am", "start", "-W", "-n", f"{APP}/{device.MAIN_ACTIVITY}", seconds=20)
    time.sleep(3)
    # A fresh OS may ask for notification delivery. Only the exact stock prompt may be declined.
    if guest.foreground("com.android.permissioncontroller"):
        _, evidence = guest.frame()
        need(evidence.has("PhoneDeskSync", "notifications", "Don't allow"), "unexpected system prompt")
        guest.tap(evidence, "Don't allow")


def store_page(guest, stage, name, anchors):
    guest.offline()
    image, evidence = guest.app_frame(*anchors)
    listing_safe(evidence)
    path = stage / f"{name}.png"
    image.save(path, format="PNG")
    need(0 < path.stat().st_size < 8 * 1024 * 1024, "encoded screenshot outside policy")
    return {"file": path.name, "page": anchors[0], "sha256": digest(path)}


ROOT_ANCHORS = ("Settings", "Notifications", "Clipboard", "Files and photos")


def listing(guest, stage, pages):
    _, home = guest.app_frame("PhoneDeskSync", "Home", "PCs", "Settings")
    guest.tap(home, "Settings", (0, 1550, WIDTH, 1880))
    _, root = guest.app_frame(*ROOT_ANCHORS)
    guest.tap(root, "Screen sharing")
    pages.append(store_page(guest, stage, "01-screen-sharing", ("Screen sharing", "Resolution", "Frame rate", "Top quality", "Phone sound")))
    guest.back()
    _, root = guest.app_frame(*ROOT_ANCHORS)
    guest.tap(root, "Notifications")
    pages.append(store_page(guest, stage, "02-notifications", ("Notifications", "Send notifications", "Choose apps", "Show private content")))
    need(pages[0]["sha256"] != pages[1]["sha256"], "captures not distinct")
    guest.back()
    guest.app_frame(*ROOT_ANCHORS)


def consent_smoke(guest, status):
    _, root = guest.app_frame(*ROOT_ANCHORS)
    guest.tap(root, "Control from your PC")
    _, control = guest.app_frame("Control from your PC", "Let your PC control this phone", "Set up")
    guest.tap(control, "Set up")
    _, access = guest.app_frame("Accessibility access", "Open Android's settings")
    guest.tap(access, "Open Android's settings")
    _, disclosure = guest.app_frame("Allow remote screen control", "Agree and open settings", "No thanks")
    guest.tap(disclosure, "No thanks")
    _, access = guest.app_frame("Accessibility access", "Open Android's settings")
    need(APP not in guest.shell("settings", "get", "secure", "enabled_accessibility_services"),
         "service unexpectedly enabled after decline")
    status["decline"] = "passed; local disclosure dismissed and service disabled"
    guest.tap(access, "Open Android's settings")
    _, disclosure = guest.app_frame("Allow remote screen control", "Agree and open settings", "No thanks")
    guest.tap(disclosure, "Agree and open settings")
    need(guest.foreground("com.android.settings"), "consent did not lead to Android settings")
    need(APP not in guest.shell("settings", "get", "secure", "enabled_accessibility_services"),
         "consent alone unexpectedly enabled service")
    status["agree"] = "passed; opened Android settings without enabling service"
    # No system permission granted; no paired device; not a declaration video.


def main():
    os.umask(0o077)
    output = Path(os.environ["PDS_CAPTURE_DIR"])
    need(output.is_absolute() and not output.is_symlink(), "capture output must be a fresh absolute directory")
    if not output.exists():
        output.mkdir(mode=0o700)
    need(output.is_dir() and not any(output.iterdir()), "capture output must be fresh")
    output.chmod(0o700)
    summary = {"status": "incomplete", "screenshots": [], "consent_smoke": {
        "decline": "not verified", "agree": "not verified", "remote_control_video": "not attempted"},
        "screenshot_review": "private visual review required; not publication approved"}
    try:
        aab, tool = Path(os.environ["AAB"]), Path(os.environ["BUNDLETOOL"])
        code = int(os.environ["VERSION_CODE"])
        sdk = Path(os.environ.get("ANDROID_SDK_ROOT") or os.environ["ANDROID_HOME"])
        api = int(os.environ.get("PDS_CAPTURE_API", "35"))
        need(aab.is_absolute() and tool.is_absolute() and code > 0 and api in (35, 36),
             "invalid capture inputs")
        need(aab.is_file() and tool.is_file(), "reviewed bundle/tool not found")
        bundle_sha = digest(aab)
        expected = os.environ.get("AAB_SHA256")
        need(expected is None or expected.lower() == bundle_sha, "reviewed bundle hash mismatch")
        summary.update(bundle_sha256=bundle_sha, version_code=code, package=APP, variant="play",
                       sdk_api=api, abi="x86_64", resolution=f"{WIDTH}x{HEIGHT}",
                       signing="disposable emulator-only APK key; not production signing")
        reviewed = os.environ.get("PDS_CAPTURE_COMMIT") or os.environ.get("REVIEWED_SHA")
        if reviewed:
            need(re.fullmatch(r"[a-f0-9]{40}", reviewed), "invalid reviewed commit")
            repository = Path(__file__).resolve().parents[4]
            actual = run(["git", "-C", repository, "rev-parse", "HEAD"], "could not verify reviewed commit")
            need(actual.decode().strip() == reviewed, "capture checkout not the reviewed commit")
            summary["commit"] = reviewed
        with tempfile.TemporaryDirectory(prefix="pds-capture-") as directory:
            scratch = Path(directory)
            guest = Guest(scratch, sdk, api)
            try:
                # Check acceleration before any build or capture; a missing KVM guest is a normal failure.
                need(os.access("/dev/kvm", os.R_OK | os.W_OK), "KVM unavailable; no capture")
                apk, version = build_apk(aab, tool, scratch, code)
                summary.update(apk_sha256=digest(apk), version_name=version, image=guest.image)
                summary["sdk_package_revisions"] = guest.package_revisions()
                summary["locale"] = guest.boot()
                summary["host_network"] = "fresh loopback-only namespace; privileges dropped"
                open_app(guest, apk, version, code)
                listing(guest, scratch, summary["screenshots"])
                guest.offline()
                for page in summary["screenshots"]:
                    source, destination = scratch / page["file"], output / page["file"]
                    shutil.copyfile(source, destination)
                    need(digest(destination) == page["sha256"], "capture copy digest changed")
                consent_smoke(guest, summary["consent_smoke"])
                guest.offline()
                summary["status"] = "captured; consent disclosure smoke passed; private review required"
            finally:
                guest.close()
    except CaptureError as exc:
        summary["failure"] = str(exc)
    except (OSError, ValueError, KeyError, ET.ParseError, zipfile.BadZipFile):
        summary["failure"] = "invalid input, tooling or image data"
    finally:
        # Incomplete listing sets are never exposed. A separate consent smoke failure may leave two real images.
        if len(summary["screenshots"]) != 2 or not all((output / p["file"]).is_file() for p in summary["screenshots"]):
            for page in summary["screenshots"]:
                (output / page["file"]).unlink(missing_ok=True)
            summary["screenshots"] = []
        (output / "capture-provenance.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    return 0 if "failure" not in summary else 1


if __name__ == "__main__":
    def interrupted(*_):
        raise CaptureError("capture interrupted")
    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGINT, interrupted)
    try:
        raise SystemExit(main())
    except (CaptureError, OSError, ValueError, KeyError):
        raise SystemExit(1) from None
