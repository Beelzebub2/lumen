#!/usr/bin/env python3
"""Verify a Play AAB before signing, or with the Console-registered upload cert before submission."""
import argparse
import hashlib
import json
import re
import struct
import subprocess
import sys
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

from play_identity import (DIRECT_APPLICATION_ID, DEBUG_APPLICATION_ID, PLAY_APPLICATION_ID,
                           JAVA_NAMESPACE, MAIN_ACTIVITY, SHARE_SERVICE)

ABI_MACHINE = {"arm64-v8a": 183, "armeabi-v7a": 40, "x86_64": 62}
DENIED = {"android.permission.REQUEST_INSTALL_PACKAGES", "android.permission.WRITE_SECURE_SETTINGS",
          "android.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS",
          "android.permission.FOREGROUND_SERVICE_MICROPHONE"}
ANDROID = "{http://schemas.android.com/apk/res/android}"
# These are private emulator fixtures, never distributable application code or assets.
FIXTURE_TOKENS = ("dev.phonedesksync.playfixture", "dev/phonedesksync/playfixture",
                  "PdsPlaybackProbe", "__pdsFixtureMetrics")
FIXTURE_MARKERS = tuple(token.encode(encoding) for token in FIXTURE_TOKENS
                        for encoding in ("utf-8", "utf-16-le", "utf-16-be"))
FIXTURE_ASSET_NAMES = {"probe.js", "viewer-probe.js", "tone-fixture.apk", "viewer-fixture.apk"}


def required(ok, reason):
    if not ok:
        raise ValueError(reason)


def check_fixture_markers(blob):
    required(not any(marker in blob for marker in FIXTURE_MARKERS),
             "private Play test fixture marker in bundle")


def check_fixture_stream(stream):
    # Bound memory for large assets and keep an overlap for split marker bytes.
    overlap = max(map(len, FIXTURE_MARKERS)) - 1
    tail = b""
    while chunk := stream.read(65536):
        data = tail + chunk
        check_fixture_markers(data)
        tail = data[-overlap:]


def check_application_identity(root, application_id):
    """Check the final manifest's installed ID and independently stable class namespace."""
    required(application_id in (DIRECT_APPLICATION_ID, DEBUG_APPLICATION_ID, PLAY_APPLICATION_ID)
             and root.tag == "manifest" and root.get("package") == application_id, "incorrect applicationId")
    app = root.find("application")
    required(app is not None, "missing application")

    def class_name(node, attribute="name"):
        name = node.get(ANDROID + attribute, "")
        # A relative name is only safe on the direct release, where the installed
        # ID really is the Java namespace. Play/debug must retain qualified JVM names.
        return JAVA_NAMESPACE + name if name.startswith(".") and application_id == JAVA_NAMESPACE else name

    def component(tag, name):
        matches = [node for node in app.findall(tag) if class_name(node) == name]
        required(len(matches) == 1, "missing or duplicate application component")
        return matches[0]

    required(class_name(app) == JAVA_NAMESPACE + ".LumenApp", "incorrect application class")
    required(app.get(ANDROID + "allowBackup") == "false", "application backup must remain disabled")
    for node in app:
        if node.tag in ("activity", "activity-alias", "service", "receiver", "provider"):
            required(class_name(node).startswith(JAVA_NAMESPACE + "."), "incorrect component class namespace")
    activity = JAVA_NAMESPACE + ".LumenActivity"
    component("activity", activity)
    alias = component("activity-alias", MAIN_ACTIVITY)
    required(class_name(alias, "targetActivity") == activity, "incorrect launcher alias target")
    component("service", SHARE_SERVICE)
    control = component("service", JAVA_NAMESPACE + ".control.ControlService")
    required(control.get(ANDROID + "permission") == "android.permission.BIND_ACCESSIBILITY_SERVICE"
             and control.get(ANDROID + "exported") == "false", "incorrect accessibility service binding")
    notifications = component("service", JAVA_NAMESPACE + ".LumenNotifications")
    required(notifications.get(ANDROID + "permission") == "android.permission.BIND_NOTIFICATION_LISTENER_SERVICE"
             and notifications.get(ANDROID + "exported") == "true", "incorrect notification listener binding")
    clip = component("provider", JAVA_NAMESPACE + ".ClipPictures")
    required(clip.get(ANDROID + "authorities") == application_id + ".clip"
             and clip.get(ANDROID + "exported") == "false"
             and clip.get(ANDROID + "grantUriPermissions") == "true", "incorrect clipboard provider identity")
    return app


def check_manifest(xml, code):
    root = ET.fromstring(xml)
    check_fixture_markers(ET.tostring(root, encoding="utf-8"))
    app = check_application_identity(root, PLAY_APPLICATION_ID)
    required(root.get(ANDROID + "versionCode") == str(code), "unexpected versionCode")
    uses = root.find("uses-sdk")
    required(uses is not None and int(uses.get(ANDROID + "targetSdkVersion", 0)) >= 36, "target SDK < 36")
    required(app.get(ANDROID + "debuggable", "false") == "false", "debuggable")
    permissions = {x.get(ANDROID + "name") for x in root if x.tag.startswith("uses-permission")}
    required(not DENIED.intersection(permissions), "unexpected distribution permissions")
    required({"android.permission.FOREGROUND_SERVICE_MEDIA_PROJECTION", "android.permission.RECORD_AUDIO"}
             <= permissions, "missing projection/playback capture permission")
    capture_services = [i for i in app.findall("service")
                        if i.get(ANDROID + "name") == SHARE_SERVICE]
    required(len(capture_services) == 1, "missing or duplicate screen-sharing service")
    kind = capture_services[0].get(ANDROID + "foregroundServiceType", "")
    # The merged XML spells out the type; bundletool can render its bit mask.
    required(kind == "mediaProjection" or bool(re.fullmatch(r"(?:32|0[xX]0*20)", kind)),
             "screen-sharing service must use mediaProjection only")
    for service in app.findall("service"):
        types = service.get(ANDROID + "foregroundServiceType", "")
        has_mic = "microphone" in types.split("|")
        if re.fullmatch(r"(?:[0-9]+|0[xX][0-9a-fA-F]+)", types):
            has_mic |= bool(int(types, 16 if types.startswith(("0x", "0X")) else 10) & 0x80)
        required(not has_mic, "unexpected microphone service type")
    receivers = [i.get(ANDROID + "name", "") for i in app.findall("receiver")]
    required(not any(i.endswith("Updates$Receiver") for i in receivers), "found sideload receiver")


def check_elf(abi, blob):
    required(len(blob) >= 64 and blob[:4] == b"\x7fELF" and blob[5] == 1, "invalid ELF")
    machine, = struct.unpack_from("<H", blob, 18)
    required(machine == ABI_MACHINE[abi], f"unexpected ELF architecture in {abi}")
    if abi == "armeabi-v7a":
        required(blob[4] == 1, "wrong ELF class")
        return
    required(blob[4] == 2, "wrong ELF class")
    phoff, = struct.unpack_from("<Q", blob, 32)
    entsize, count = struct.unpack_from("<HH", blob, 54)
    required(entsize >= 56 and phoff + entsize * count <= len(blob), "invalid ELF program headers")
    loads = 0
    for i in range(count):
        kind, _, offset, vaddr, _, _, _, alignment = struct.unpack_from("<IIQQQQQQ", blob, phoff + entsize * i)
        if kind == 1:
            loads += 1
            required(alignment >= 16384 and alignment & (alignment - 1) == 0
                     and (offset - vaddr) % 16384 == 0, f"{abi}: PT_LOAD does not support 16 KiB")
    required(loads > 0, "missing ELF load segments")


DEX_BLOCKLIST = (b"Landroid/content/pm/PackageInstaller;", b"Landroid/content/pm/PackageInstaller$Session;",
                 b"Ldev/lumen/screencast/Updates$Receiver;", b"PhoneDeskSync clipboard")


def check_dex(blob):
    required(blob.startswith(b"dex\n"), "invalid classes.dex")
    check_fixture_markers(blob)
    for marker in DEX_BLOCKLIST:
        required(marker not in blob, f"unexpected GitHub-only installer/overlay marker: {marker!r}")


def check_files(bundle):
    with zipfile.ZipFile(bundle) as z:
        names = z.namelist()
        required(len(names) == len(set(names)), "duplicate ZIP members")
        required("BundleConfig.pb" in names, "expected Android App Bundle")
        dex = [name for name in names if re.fullmatch(r"[^/]+/dex/classes(?:[2-9][0-9]*|1[0-9]+)?\.dex", name)]
        required("base/dex/classes.dex" in dex, "missing base dex")
        for name in dex:
            check_dex(z.read(name))
        for abi in ABI_MACHINE:
            required(f"base/lib/{abi}/liblumen.so" in names, f"missing {abi}")
        for name in names:
            # Module package descriptors, file names and public assets are checked
            # even if a fixture was accidentally packaged without a DEX entry.
            check_fixture_markers(name.encode("utf-8"))
            parts = name.split("/")
            required(not {"tone-fixture", "viewer-fixture"}.intersection(parts),
                     "private fixture source path in bundle")
            if name.endswith(".dex"):
                required(name in dex, "unexpected DEX member")
            required(parts[-1] not in FIXTURE_ASSET_NAMES and not name.lower().endswith((".apk", ".aab")),
                     "private fixture asset in bundle")
            if re.match(r"[^/]+/lib/[^/]+/[^/]+\.so$", name):
                abi = name.split("/")[2]
                required(abi in ABI_MACHINE, "unexpected packaged ABI")
                blob = z.read(name)
                check_elf(abi, blob)
                check_fixture_markers(blob)
            elif name not in dex and not name.endswith("/"):
                # Include raw resources, module manifests, asset packs and any
                # root files, not just ordinary base/assets. DEX was checked above.
                with z.open(name) as stream:
                    check_fixture_stream(stream)


def check_upgrade_code(code, previous):
    required(previous is not None and 0 <= previous < code <= 2_100_000_000,
             "expected code must exceed the highest confirmed previous distribution code")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("bundle", type=Path)
    parser.add_argument("--bundletool", type=Path, required=True)
    parser.add_argument("--version-code", type=int, required=True)
    parser.add_argument("--previous-code", type=int, help="highest prior versionCode across Play tracks AND GitHub (required for signed verification)")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--unsigned", action="store_true")
    mode.add_argument("--upload-sha256", help="registered upload cert fingerprint (NOT the app-signing cert)")
    args = parser.parse_args()
    if args.upload_sha256 is not None or args.previous_code is not None:
        check_upgrade_code(args.version_code, args.previous_code)
    tool = ["java", "-jar", str(args.bundletool)]
    bundle_arg = f"--bundle={args.bundle}"
    subprocess.run([*tool, "validate", bundle_arg], check=True, stdout=subprocess.DEVNULL)
    check_manifest(subprocess.check_output([*tool, "dump", "manifest", bundle_arg, "--module=base"]), args.version_code)
    config = json.loads(subprocess.check_output([*tool, "dump", "config", bundle_arg]))
    required(config.get("optimizations", {}).get("uncompressNativeLibraries", {}).get("alignment") ==
             "PAGE_ALIGNMENT_16K", "bundle not configured for 16 KiB page alignment")
    check_files(args.bundle)
    expected = "unsigned" if args.unsigned else args.upload_sha256.replace(":", "").lower()
    required(args.unsigned or re.fullmatch(r"[a-f0-9]{64}", expected), "invalid certificate digest")
    verifier = Path(__file__).with_name("VerifyJar.java")
    subprocess.run(["java", str(verifier), str(args.bundle), expected], check=True)
    with args.bundle.open("rb") as f:
        print("Verified", expected, "bundle SHA-256:", hashlib.file_digest(f, "sha256").hexdigest())


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, zipfile.BadZipFile, subprocess.CalledProcessError) as err:
        sys.exit(f"Bundle rejected: {err}")
