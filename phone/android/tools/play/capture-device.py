#!/usr/bin/env python3
"""One bounded, offline AOSP emulator capture of a previously verified unsigned Play bundle."""
import csv
import hashlib
import io
import importlib
import os
import re
import signal
import socket
import subprocess as sp
import time
import xml.etree.ElementTree as ET
from pathlib import Path
from PIL import Image, ImageStat

APP = "dev.lumen.screencast"
ANDROID = "{http://schemas.android.com/apk/res/android}"
WIDTH, HEIGHT = 1080, 1920
SIZE = (WIDTH, HEIGHT)
SERIAL = "emulator-5560"
BOOT_SECONDS = 300


class CaptureError(Exception):
    """Only fixed, non-sensitive failure descriptions may appear here."""


def need(condition, reason):
    if not condition:
        raise CaptureError(reason)


def clean_env():
    # Keep runner tokens, credentials and unrelated Android/ADB configuration out of child processes.
    allowed = ("PATH", "HOME", "JAVA_HOME", "TMPDIR", "LANG", "LC_ALL", "ANDROID_HOME", "ANDROID_SDK_ROOT")
    return {name: os.environ[name] for name in allowed if name in os.environ}


def run(args, reason, seconds=20, env=None, data=None):
    try:
        result = sp.run([str(x) for x in args], input=data, stdout=sp.PIPE, stderr=sp.PIPE,
                        timeout=seconds, env=clean_env() if env is None else env, check=False)
    except (OSError, sp.TimeoutExpired):
        raise CaptureError(reason) from None
    need(result.returncode == 0, reason)
    return result.stdout


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def tokens(text):
    return re.findall(r"[a-z0-9]+", text.lower())


class Evidence:
    """A tap is based on one current, unique, high-confidence OCR phrase, not guessed coordinates."""

    def __init__(self, tsv):
        self.lines = {}
        self.raw_lines = {}
        for row in csv.DictReader(io.StringIO(tsv), delimiter="\t"):
            words = tokens(row.get("text", ""))
            if not words:
                continue
            try:
                # The word box is one line; multi-word normalized tokens retain the same box.
                box = tuple(int(row[x]) for x in ("left", "top", "width", "height"))
                confidence = float(row["conf"])
            except (TypeError, ValueError, KeyError):
                continue
            key = tuple(row[x] for x in ("page_num", "block_num", "par_num", "line_num"))
            self.lines.setdefault(key, []).extend((w, box, confidence) for w in words)
            self.raw_lines.setdefault(key, []).append(row["text"])
        self.text = " ".join(w for line in self.lines.values() for w, _, _ in line)
        self.raw_text = "\n".join(" ".join(line) for line in self.raw_lines.values())

    def matches(self, phrase, area=(0, 0, WIDTH, HEIGHT)):
        want = tokens(phrase)
        found = []
        for line in self.lines.values():
            for i in range(len(line) - len(want) + 1):
                group = line[i:i + len(want)]
                if [w for w, _, _ in group] != want or min(x[2] for x in group) < 70:
                    continue
                left, top = min(x[1][0] for x in group), min(x[1][1] for x in group)
                right = max(x[1][0] + x[1][2] for x in group)
                bottom = max(x[1][1] + x[1][3] for x in group)
                if area[0] <= left < right <= area[2] and area[1] <= top < bottom <= area[3]:
                    found.append(((left + right) // 2, (top + bottom) // 2))
        return found

    def has(self, *phrases):
        return all(self.matches(phrase) for phrase in phrases)

    def tap_point(self, phrase, area):
        found = self.matches(phrase, area)
        need(len(found) == 1, "UI label missing or ambiguous")
        return found[0]


def check_image(raw):
    need(0 < len(raw) < 8 * 1024 * 1024, "capture size outside policy")
    with Image.open(io.BytesIO(raw)) as im:
        need(im.format == "PNG" and im.size == SIZE, "capture is not required portrait PNG")
        im.load()
        need("A" not in im.getbands() or im.getchannel("A").getextrema() == (255, 255),
             "capture is not opaque")
        rgb = im.convert("RGB")
        need(max(ImageStat.Stat(rgb).stddev) > 7, "capture appears blank")
        return rgb


def listing_safe(evidence):
    # Reject known off-scope content. This conservative heuristic is not a substitute for private visual review.
    text = evidence.text
    for phrase in ("remote link", "sign in", "pairing code", "pin code", "allow remote screen control",
                   "agree and open settings", "no thanks", "restricted settings"):
        need(" ".join(tokens(phrase)) not in text, "capture contains off-scope content")
    need(not re.search(r"\b(?:\d{1,3}\.){3}\d{1,3}\b|\b\d{6,}\b|\bhttps?\b", evidence.raw_text, re.I),
         "capture may expose an identifier or endpoint")


def package_revisions(sdk, api):
    packages = {"emulator": sdk / "emulator",
                "platform_tools": sdk / "platform-tools",
                "system_image": sdk / f"system-images/android-{api}/default/x86_64"}
    revisions = {}
    for name, directory in packages.items():
        properties = (directory / "source.properties").read_text(encoding="utf-8")
        revision = re.search(r"(?m)^Pkg\.Revision=([0-9]{1,4}(?:\.[0-9]{1,4}){0,3})\s*$", properties)
        need(revision is not None, "official SDK package revision unavailable")
        revisions[name] = revision.group(1)
    return revisions


class Guest:
    def __init__(self, root, sdk, api, audio=False):
        self.root, self.sdk, self.api = root, sdk, api
        self.audio = audio
        self.adb_bin = sdk / "platform-tools/adb"
        self.emulator_bin = sdk / "emulator/emulator"
        self.image = f"system-images;android-{api};default;x86_64"
        self.env = clean_env()
        if audio:
            # The hosted lab owns a private software null sink; never open a real mic or inherit arbitrary audio settings.
            pulse = os.environ.get("PULSE_SERVER", "")
            need(pulse.startswith("unix:/") and Path(pulse[5:]).is_socket(), "fixture null audio sink unavailable")
            self.env.update(PULSE_SERVER=pulse, PULSE_SINK="pds_fixture", QEMU_AUDIO_DRV="pa")
        self.process = None
        self.started_adb = False
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            self.port = sock.getsockname()[1]
        home, avd = root / "android-home", root / "avd"
        home.mkdir()
        avd.mkdir()
        # A host-prefixed tcp:127.0.0.1:<port> spec is treated as remote by adb start-server.
        # tcp:<port> starts the local loopback daemon; the emulator uses the same custom port.
        self.env.update(HOME=str(home), ANDROID_HOME=str(sdk), ANDROID_SDK_ROOT=str(sdk), ANDROID_USER_HOME=str(home),
                        ANDROID_EMULATOR_HOME=str(home), ANDROID_AVD_HOME=str(avd),
                        ANDROID_ADB_SERVER_PORT=str(self.port), ADB_SERVER_SOCKET=f"tcp:{self.port}",
                        ANDROID_SERIAL=SERIAL)

    def server(self, args, reason, seconds=15):
        return run([self.adb_bin, *args], reason, seconds, self.env)

    def adb(self, args, reason="guest command failed", seconds=15):
        return self.server(["-s", SERIAL, *args], reason, seconds)

    def shell(self, *args, seconds=15):
        return self.adb(["shell", *args], seconds=seconds).decode("utf-8", "replace").strip()

    def package_revisions(self):
        return package_revisions(self.sdk, self.api)

    def boot(self, progress=None, diagnostics=None):
        # Boot-only qualification may collect fixed stage labels and classify early emulator failures.
        # Existing capture/playback callers keep their original silence and behavior.
        mark = progress or (lambda _: None)
        mark("namespace-recheck")
        importlib.import_module("host-isolation").verify()
        mark("kvm-access")
        need(os.access("/dev/kvm", os.R_OK | os.W_OK), "KVM is unavailable; capture not attempted")
        mark("acceleration")
        run([self.emulator_bin, "-accel-check"], "emulator hardware acceleration unavailable", 15, self.env)
        mark("sdk-image")
        image_dir = self.sdk / f"system-images/android-{self.api}/default/x86_64"
        metadata = image_dir / "package.xml"
        need(metadata.is_file() and any(x.get("path") == self.image for x in ET.parse(metadata).getroot().iter()),
             "official AOSP default x86_64 image not installed")
        mark("avdmanager")
        avdm = self.sdk / "cmdline-tools/latest/bin/avdmanager"
        need(avdm.is_file(), "official avdmanager is unavailable")
        mark("avd-create")
        run([avdm, "create", "avd", "--name", "pds_capture", "--package", self.image, "--force"],
            "fresh AVD creation failed", 60, self.env, b"no\n")
        # No snapshots, no accounts/user data, no software fallback, no uncontrolled device connections.
        # Do not touch an emulator that another process might already own.
        mark("adb-ports")
        for port in (5560, 5561):
            with socket.socket() as check:
                try:
                    check.bind(("127.0.0.1", port))
                except OSError:
                    raise CaptureError("fixed emulator port is in use") from None
        mark("adb-server")
        self.server(["start-server"], "isolated ADB server failed")
        self.started_adb = True
        started = time.monotonic()
        mark("emulator-launch")
        self.process = sp.Popen([str(self.emulator_bin), "-avd", "pds_capture", "-port", "5560",
                                "-accel", "on", "-wipe-data", "-no-snapshot", "-no-window",
                                *([] if self.audio else ["-no-audio"]), "-no-boot-anim", "-gpu", "swiftshader_indirect", "-memory", "3072", "-cores", "2"],
                               stdout=sp.DEVNULL, stderr=sp.PIPE if diagnostics is not None else sp.DEVNULL,
                               env=self.env, start_new_session=True)
        if diagnostics is not None: self.boot_diagnostics = diagnostics(self.process.stderr)
        mark("boot-completion")
        while time.monotonic() - started < BOOT_SECONDS:
            need(self.process.poll() is None, "emulator exited before boot")
            try:
                elapsed = time.monotonic() - started
                if self.shell("getprop", "sys.boot_completed", seconds=max(1, min(5, BOOT_SECONDS - elapsed))) == "1":
                    break
            except CaptureError:
                pass
            time.sleep(max(0, min(2, BOOT_SECONDS - (time.monotonic() - started))))
        else:
            raise CaptureError("guest did not boot within five minutes")
        mark("guest-abi")
        need(self.shell("getprop", "ro.product.cpu.abi") == "x86_64", "unexpected guest ABI")
        mark("guest-api")
        need(self.shell("getprop", "ro.build.version.sdk") == str(self.api), "unexpected guest API")
        mark("guest-locale")
        locale = self.shell("getprop", "persist.sys.locale") or self.shell("getprop", "ro.product.locale")
        need(locale == "en-US", "unexpected guest locale")
        mark("airplane-mode")
        self.shell("cmd", "connectivity", "airplane-mode", "enable")
        mark("wifi-disable")
        self.shell("svc", "wifi", "disable")
        mark("data-disable")
        self.shell("svc", "data", "disable")
        mark("offline-verification")
        self.offline()
        mark("display-size")
        self.shell("wm", "size", f"{WIDTH}x{HEIGHT}")
        mark("display-density")
        self.shell("wm", "density", "320")
        mark("rotation-lock")
        self.shell("settings", "put", "system", "accelerometer_rotation", "0")
        mark("rotation-setting")
        self.shell("settings", "put", "system", "user_rotation", "0")
        mark("unlock")
        self.shell("input", "keyevent", "82")
        mark("guest-ready")
        return locale

    def offline(self):
        importlib.import_module("host-isolation").verify()
        need(self.shell("settings", "get", "global", "airplane_mode_on") == "1", "guest is not offline")
        for family in ("-4", "-6"):
            routes = self.shell("ip", family, "route", "show", "table", "all")
            need(not re.search(r"(?m)^default\b", routes), "guest retains an external route")

    def close(self):
        if self.process and self.process.poll() is None:
            try:
                self.adb(["emu", "kill"], "guest shutdown failed", 5)
            except CaptureError:
                pass
            try:
                self.process.wait(timeout=8)
            except sp.TimeoutExpired:
                os.killpg(self.process.pid, signal.SIGKILL)
                self.process.wait(timeout=5)
        if self.started_adb:
            try:
                self.server(["kill-server"], "isolated ADB shutdown failed", 5)
            except CaptureError:
                pass

    def foreground(self, package=APP):
        focus = self.shell("dumpsys", "window", "windows")
        current = [line for line in focus.splitlines() if "mCurrentFocus" in line]
        return any(re.search(rf"\b{re.escape(package)}/", line) for line in current)

    def frame(self):
        raw = self.adb(["exec-out", "screencap", "-p"], "screen capture failed")
        image = check_image(raw)
        tsv = run(["tesseract", "stdin", "stdout", "-l", "eng", "--psm", "11", "tsv"],
                  "OCR unavailable or timed out", 15, data=raw)
        return image, Evidence(tsv.decode("utf-8", "replace"))

    def app_frame(self, *anchors):
        need(self.foreground(), "expected app not in foreground")
        image, evidence = self.frame()
        need(evidence.has(*anchors), "expected page labels not recognized")
        return image, evidence

    def tap(self, evidence, phrase, area=(0, 100, WIDTH, 1800)):
        x, y = evidence.tap_point(phrase, area)
        self.shell("input", "tap", str(x), str(y))
        time.sleep(2)

    def back(self):
        self.shell("input", "keyevent", "4")
        time.sleep(2)
