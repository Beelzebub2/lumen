#!/usr/bin/env python3
"""Opt-in test of actual Play APK, user-approved local viewer, and third-app synthetic captured tone.
No production app analysis switches, no real device/data, no private artifacts, no network/relay.
"""
import importlib
import re
import time

D = importlib.import_module("capture-device")
APP, Guest, CaptureError, need = D.APP, D.Guest, D.CaptureError, D.need
VIEWER, TONE = "dev.phonedesksync.playfixture.viewer", "dev.phonedesksync.playfixture.tone"
FIXTURE_IP, FIXTURE_IF = "192.168.233.1", "pdsfixture"
NAV = (0, 1550, D.WIDTH, 1880)
WHOLE = ("Share entire screen", "Share your entire screen", "Entire screen", "Whole screen")
SINGLE = ("Share a single app", "A single app", "Single app")
CAPTURE_BUTTONS = ("Start now", "Share screen", "Start recording", "Start sharing")


M = importlib.import_module("playback-metrics")
apis, parse_pin, parse_result, passed_tone = M.apis, M.parse_pin, M.parse_result, M.passed_tone

def private_interface(guest):
    # The disposable AOSP guest is offline per the screenshot harness before setup. Add only a
    # private self-local dummy interface; no route to host/internet, no changes to user hardware.
    guest.offline()
    guest.adb(["root"], "fixture adbd root unavailable", 12)
    end = time.monotonic() + 30
    while time.monotonic() < end:
        try:
            if guest.shell("id", "-u") == "0": break
        except CaptureError: pass
        time.sleep(1)
    else: raise CaptureError("fixture network setup needs stock userdebug AOSP")
    guest.shell("ip", "link", "add", "name", FIXTURE_IF, "type", "dummy")
    guest.shell("ip", "addr", "add", FIXTURE_IP + "/32", "dev", FIXTURE_IF)
    guest.shell("ip", "link", "set", FIXTURE_IF, "up")
    verify_interface(guest)
    guest.adb(["unroot"], "fixture adbd unroot failed", 12)
    end = time.monotonic() + 30
    while time.monotonic() < end:
        try:
            if guest.shell("id", "-u") == "2000": break
        except CaptureError: pass
        time.sleep(1)
    else: raise CaptureError("fixture remained rooted; no app install permitted")
    verify_interface(guest)


def verify_interface(guest):
    guest.offline()
    text = guest.shell("ip", "-4", "addr", "show", "dev", FIXTURE_IF)
    need(re.search(r"\binet 192\.168\.233\.1/32\b", text), "fixture private interface unavailable")
    route = guest.shell("ip", "-4", "route", "get", FIXTURE_IP)
    need(route.startswith("local "+FIXTURE_IP), "fixture route is not self-local")


def await_frame(guest, package, labels, timeout=30):
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        if guest.foreground(package):
            _, evidence = guest.frame()
            if evidence.has(*labels): return evidence
        time.sleep(2)
    raise CaptureError("expected fixture screen unavailable")


def tap_one(guest, evidence, candidates, area=(0, 0, D.WIDTH, D.HEIGHT)):
    # Alternatives may overlap ("Entire screen" and "Share entire screen"). Use longest exact
    # visible label; never guess coordinates when no unique evidence exists.
    for label in sorted(candidates, key=len, reverse=True):
        if len(evidence.matches(label, area)) == 1:
            guest.tap(evidence, label, area)
            return True
    return False


def launch(guest, package, activity, args=()):
    guest.shell("am", "start", "-W", "-n", f"{package}/{activity}", *args, seconds=25)
    time.sleep(2)


def launch_phone(guest):
    launch(guest, APP, D.MAIN_ACTIVITY)
    for _ in range(3):
        if not guest.foreground("com.android.permissioncontroller"): break
        _, ev = guest.frame()
        need(ev.has("PhoneDeskSync", "notifications", "Don't allow"), "unexpected app launch permission")
        tap_exact_line(guest, ev, "Allow")
    return await_frame(guest, APP, ("PhoneDeskSync", "Home", "PCs", "Settings"))


def read_coordinates(guest, home):
    guest.tap(home, "PCs", NAV)
    until = time.monotonic() + 15
    while time.monotonic() < until:
        if guest.foreground(APP):
            image, ev = guest.frame()
            if ev.has("New PIN"):
                try: pin = parse_pin(ev.raw_text)
                except CaptureError:
                    # Digits are drawn individually in six tiles directly below the PIN header.
                    _, y = ev.tap_point("New PIN", (0,0,D.WIDTH,D.HEIGHT))
                    import io
                    buf = io.BytesIO()
                    image.crop((0, max(0,y+22), D.WIDTH, min(D.HEIGHT,y+210))).save(buf, format="PNG")
                    raw = D.run(["tesseract", "stdin", "stdout", "-l", "eng", "--psm", "7", "-c", "tessedit_char_whitelist=0123456789"],
                                "fixture PIN OCR failed", 15, data=buf.getvalue()).decode("utf-8", "replace")
                    pin = parse_pin(raw)
                # The app chooses an available port in 8080..8090; use only the fixture address.
                match = re.search(r"192\.168\.233\.1\s*:\s*(808[0-9]|8090)\b", ev.raw_text)
                port = int(match.group(1)) if match else 8080
                guest.tap(ev, "Home", NAV)
                return (pin, port)
        time.sleep(1)
    raise CaptureError("fixture pairing page unavailable")


def tap_exact_line(guest, evidence, label):
    wanted = D.tokens(label)
    matches = []
    for line in evidence.lines.values():
        if [word for word, _, _ in line] != wanted or min(conf for _, _, conf in line) < 70: continue
        left=min(box[0] for _,box,_ in line); right=max(box[0]+box[2] for _,box,_ in line)
        top=min(box[1] for _,box,_ in line); bottom=max(box[1]+box[3] for _,box,_ in line)
        matches.append(((left+right)//2,(top+bottom)//2))
    need(len(matches)==1, "permission button not uniquely recognized")
    guest.shell("input","tap", str(matches[0][0]), str(matches[0][1])); time.sleep(2)


def permission_answer(guest, ev, grant):
    need(ev.has("PhoneDeskSync"), "unexpected Android permission owner")
    if ev.has("notifications"):
        tap_exact_line(guest, ev, "Allow")
        return False
    if ev.has("audio") or ev.has("microphone"):
        choice = ("While using the app", "While using this app", "Only this time") if grant else ("Don't allow",)
        need(tap_one(guest, ev, choice), "audio permission button not recognized")
        return True
    raise CaptureError("unexpected permission prompt")


def capture_consented(guest, grant):
    home = await_frame(guest, APP, ("PhoneDeskSync", "Home", "Go live"))
    guest.tap(home, "Go live")
    audio_answered = False
    requested_scope = False
    capture_answered = False
    until = time.monotonic() + 70
    while time.monotonic() < until:
        if guest.foreground("com.android.permissioncontroller") or guest.foreground("com.android.systemui"):
            _, ev = guest.frame()
            if guest.foreground("com.android.permissioncontroller") and (ev.has("notifications") or ev.has("record audio") or ev.has("microphone")):
                audio_answered |= permission_answer(guest, ev, grant)
                continue
            need(ev.has("PhoneDeskSync") and (ev.has("screen") or ev.has("recording") or ev.has("casting")), "unexpected projection prompt")
            if not requested_scope:
                if any(ev.has(x) for x in WHOLE):
                    # Visible menu selection or the already-selected whole-screen dropdown.
                    if any(ev.has(x) for x in SINGLE) or not any(ev.has(x) for x in CAPTURE_BUTTONS):
                        need(tap_one(guest, ev, WHOLE), "whole display choice unavailable")
                        requested_scope = True; continue
                    requested_scope = True
                elif tap_one(guest, ev, SINGLE):
                    continue
                else:
                    # Early AOSP projection prompts offer only full-display capture.
                    need(not ev.has("Select an app") and not any(ev.has(x) for x in SINGLE), "whole display not selected")
                    requested_scope = True
            if tap_one(guest, ev, CAPTURE_BUTTONS): capture_answered = True
            else: raise CaptureError("projection confirmation unavailable")
        elif guest.foreground(APP):
            _, ev = guest.frame()
            if ev.has("Stop sharing") or (ev.has("Home", "PhoneDeskSync") and ev.has("Stop")):
                need(audio_answered and capture_answered and requested_scope, "actual capture/audio consent not observed")
                package = guest.shell("dumpsys", "package", APP)
                granted = bool(re.search(r"android\.permission\.RECORD_AUDIO:\s*granted=true\b", package))
                need(granted == grant, "installed audio permission state differs from user choice")
                verify_projection(guest)
                return
        time.sleep(2)
    raise CaptureError("user-consented capture did not start")


def foreground_type(guest):
    service = guest.shell("dumpsys", "activity", "services", APP + "/" + D.SHARE_SERVICE)
    # No raw service dump emitted. The AOSP format emits the actual foreground type bit mask.
    if not re.search(r"\bisForeground=true\b", service): return None
    masks = re.findall(r"\bforegroundServiceType=(0[xX][0-9a-fA-F]+|[0-9]+)\b", service)
    need(len(set(masks)) == 1, "foreground service type not uniquely available")
    return int(masks[0], 16 if masks[0].lower().startswith("0x") else 10)


def verify_projection(guest):
    need(foreground_type(guest) == 0x20, "installed service is not projection-only")
    verify_interface(guest)


def open_viewer(guest, pin, port, audio):
    launch(guest, VIEWER, ".ViewerActivity", ("--ei", "port", str(port)))
    ev = await_frame(guest, VIEWER, ("Enter the PIN", "Fixture PIN", "Pair viewer"), 40)
    guest.tap(ev, "Fixture PIN", (0,0,D.WIDTH,D.HEIGHT))
    guest.shell("input", "text", pin)  # synthetic one-shot; command output and OCR never retained
    guest.back()
    ev = await_frame(guest, VIEWER, ("Pair viewer",))
    guest.tap(ev, "Pair viewer", (0,0,D.WIDTH,D.HEIGHT))
    viewer_ready(guest, audio)


def viewer_ready(guest, audio=True):
    return await_frame(guest, VIEWER, ("Audio stream ready" if audio else "Video only stream ready",), 60)


def measurement(guest):
    verify_projection(guest)
    ev = await_frame(guest, VIEWER, ("Measure audio",), 20)
    guest.tap(ev, "Measure audio", (0,0,D.WIDTH,D.HEIGHT))
    await_frame(guest, VIEWER, ("Measurement saved",), 15)
    value = guest.shell("run-as", VIEWER, "cat", "files/measurement.json")
    need(len(value) < 1024, "measurement report too large")
    verify_projection(guest)
    return parse_result(value)


def stop_from_phone(guest):
    launch(guest, APP, D.MAIN_ACTIVITY)
    until = time.monotonic() + 20
    while time.monotonic() < until:
        if guest.foreground(APP):
            _, ev = guest.frame()
            if ev.has("Stop sharing") or (ev.has("PhoneDeskSync", "Home") and ev.has("Stop")):
                need(tap_one(guest, ev, ("Stop sharing", "Stop")), "app stop control unavailable")
                break
        time.sleep(1)
    else: raise CaptureError("app stop control missing")
    until = time.monotonic() + 20
    while time.monotonic() < until:
        if foreground_type(guest) is None: return
        time.sleep(2)
    raise CaptureError("screen sharing still in foreground after stop")


def reset_lab_apps(guest):
    # This is a wiped synthetic emulator, not a physical user phone. Clear only test apps so
    # the second run again shows the unmodified Android runtime permission prompts. Never pm grant.
    for package in (APP, VIEWER):
        need(guest.shell("pm", "clear", package) == "Success", "fixture app reset failed")
    verify_interface(guest)


def one_api(guest, apk, viewer, tone, code, version, record):
    locale = guest.boot()
    record.update(locale=locale, sdk_revisions=guest.package_revisions())
    private_interface(guest)
    for artifact in (apk, viewer, tone):
        verify_interface(guest)
        importlib.import_module("guest-network").normal_shell(guest)
        guest.adb(["install", str(artifact)], "fixture APK installation failed", 60)
    installed = guest.shell("dumpsys", "package", APP)
    need(re.search(rf"\bversionCode={code}(?:\s|$)", installed) and re.search(rf"\bversionName={re.escape(version)}(?:\s|$)", installed), "Play install does not match bundle")
    # Denied permission: real user-visible refusal and actual decoded video with no audio track.
    pin, port = read_coordinates(guest, launch_phone(guest))
    capture_consented(guest, False)
    open_viewer(guest, pin, port, False)
    del pin
    stop_from_phone(guest)
    launch(guest, VIEWER, ".ViewerActivity", ("--ei", "port", str(port)))
    await_frame(guest, VIEWER, ("No stream",), 30)
    record["audio_denial"]="actual video-only stream; stopped"
    reset_lab_apps(guest)
    # Granted permission: fresh UI, same exact APK and genuine WebRTC stream, measured off/on/off.
    pin, port = read_coordinates(guest, launch_phone(guest))
    capture_consented(guest, True)
    open_viewer(guest, pin, port, True)
    del pin
    record["fgs_type"] = 32
    baseline = measurement(guest); record["baseline"] = baseline
    launch(guest, TONE, ".ToneActivity")
    ev = await_frame(guest, TONE, ("Tone stopped", "Start 997 Hz tone"))
    guest.tap(ev, "Start 997 Hz tone", (0,0,D.WIDTH,D.HEIGHT))
    await_frame(guest, TONE, ("Tone playing",))
    launch(guest, VIEWER, ".ViewerActivity", ("--ei", "port", str(port)))
    viewer_ready(guest)
    verify_projection(guest)
    during = measurement(guest); record["tone"] = during
    launch(guest, TONE, ".ToneActivity")
    ev = await_frame(guest, TONE, ("Tone playing", "Stop tone"))
    guest.tap(ev, "Stop tone", (0,0,D.WIDTH,D.HEIGHT))
    await_frame(guest, TONE, ("Tone stopped",))
    launch(guest, VIEWER, ".ViewerActivity", ("--ei", "port", str(port)))
    viewer_ready(guest)
    after = measurement(guest); record["after"] = after
    need(passed_tone(baseline, during, after), "decoded tone/silence discrimination failed")
    stop_from_phone(guest)
    launch(guest, VIEWER, ".ViewerActivity", ("--ei", "port", str(port)))
    await_frame(guest, VIEWER, ("No stream",), 30)
    verify_interface(guest)
    return {"status":"passed", "locale":locale, "fgs_type":32, "capture_scope":"whole display requested in system UI",
            "audio_denial":"actual video-only stream; stopped", "audio_grant":"actual third-app decoded tone; stopped",
            "baseline":baseline, "tone":during, "after":after, "sdk_revisions":guest.package_revisions(),
            "not_tested":["physical OEM microphone", "one-app projection", "system-level revoke", "desktop hardware/network", "Google signing"]}
