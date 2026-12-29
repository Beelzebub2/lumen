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

ABI_MACHINE = {"arm64-v8a": 183, "armeabi-v7a": 40, "x86_64": 62}
DENIED = {"android.permission.REQUEST_INSTALL_PACKAGES", "android.permission.WRITE_SECURE_SETTINGS",
          "android.permission.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS"}
ANDROID = "{http://schemas.android.com/apk/res/android}"


def required(ok, reason):
    if not ok:
        raise ValueError(reason)


def check_manifest(xml, code):
    root = ET.fromstring(xml)
    required(root.get("package") == "dev.lumen.screencast", "incorrect applicationId")
    required(root.get(ANDROID + "versionCode") == str(code), "unexpected versionCode")
    uses = root.find("uses-sdk")
    required(uses is not None and int(uses.get(ANDROID + "targetSdkVersion", 0)) >= 36, "target SDK < 36")
    app = root.find("application")
    required(app is not None and app.get(ANDROID + "debuggable", "false") == "false", "debuggable")
    permissions = {x.get(ANDROID + "name") for x in root if x.tag.startswith("uses-permission")}
    required(not DENIED.intersection(permissions), "unexpected distribution permissions")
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
            if re.match(r"[^/]+/lib/[^/]+/[^/]+\.so$", name):
                abi = name.split("/")[2]
                required(abi in ABI_MACHINE, "unexpected packaged ABI")
                check_elf(abi, z.read(name))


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
