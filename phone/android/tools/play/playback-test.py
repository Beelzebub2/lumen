#!/usr/bin/env python3
"""Bounded hosted playback qualification using the reviewed AAB; aggregate report only."""
import importlib
import json
import os
import re
import signal
import sys
import tempfile
from pathlib import Path
D = importlib.import_module("capture-device")
C = importlib.import_module("capture-android")
B = importlib.import_module("tone-fixture-builder")
E = importlib.import_module("playback-device")
I = importlib.import_module("host-isolation")
R = importlib.import_module("playback-report")
Guest, CaptureError, need = D.Guest, D.CaptureError, D.need
apis, one_api = E.apis, E.one_api

def ensure_image(sdk, api):
    image = sdk / f"system-images/android-{api}/default/x86_64"
    if (image / "package.xml").is_file(): return False
    need((sdk / "licenses/android-sdk-license").is_file(), "pre-existing Android SDK licence missing")
    manager = sdk / "cmdline-tools/latest/bin/sdkmanager"
    D.run([manager, "--install", f"system-images;android-{api};default;x86_64"], "fixture system image unavailable", 420, data=b"")
    need((image / "package.xml").is_file(), "fixture SDK image not installed")
    return True


def main():
    os.umask(0o077)
    chosen = apis(os.environ["PDS_PLAYBACK"])
    aab, tool = Path(os.environ["AAB"]), Path(os.environ["BUNDLETOOL"])
    root = Path(os.environ["RUNNER_TEMP"])
    out = Path(os.environ["PDS_PLAYBACK_REPORT"])
    review = Path(os.environ["PDS_REVIEW"])
    need(out == review / "public" / "playback-report.json" and not out.exists() and not out.is_symlink(), "invalid report destination")
    source = Path(__file__).parent.resolve()
    sdk = Path(os.environ.get("ANDROID_SDK_ROOT") or os.environ["ANDROID_HOME"])
    java = Path(os.environ["JAVA_HOME"])
    code = int(os.environ["VERSION_CODE"])
    expected = os.environ["REVIEWED_SHA"]
    actual = D.run(["git", "-C", source.parents[3], "rev-parse", "HEAD"], "reviewed checkout unavailable").decode().strip()
    need(expected == actual and re.fullmatch(r"[a-f0-9]{40}", expected), "wrong reviewed source")
    need(os.access("/dev/kvm", os.R_OK | os.W_OK), "hardware accelerated AOSP unavailable")
    summary = {"schema":"pds-playback-fixture-v2", "commit":expected, "bundle_sha256":D.digest(aab), "version_code":code,
               "results":[], "environment":"stock AOSP x86_64 local WebView companion; no Internet or real devices"}
    ok=True
    try:
        with tempfile.TemporaryDirectory(prefix="pds-playback-", dir=root) as directory:
            scratch = Path(directory)
            apk, version = C.build_apk(aab, tool, scratch, code)
            viewer = B.build(source/"viewer-fixture", sdk, java, scratch, "viewer.apk")
            tone = B.build(source/"tone-fixture", sdk, java, scratch, "tone.apk")
            summary.update(apk_sha256=D.digest(apk), viewer_fixture_sha256=D.digest(viewer), tone_fixture_sha256=D.digest(tone), version_name=version)
            for api in chosen:
                installed_image = ensure_image(sdk, api)
                revisions = D.package_revisions(sdk, api)
                with tempfile.TemporaryDirectory(prefix=f"api{api}-", dir=scratch) as guest_dir:
                    report = Path(guest_dir)/"api-report.json"
                    ran = I.execute("playback", ("--guest", guest_dir, sdk, api, apk, viewer, tone, code, version), seconds=780)
                    record = R.read_public_result(report, api, revisions, ran)
                    ok = record["status"] == "passed"
                summary["results"].append(record)
                if installed_image and len(chosen)>1:
                    # Only remove a package installed by this test in the disposable runner, not preinstalled capture images.
                    D.run([sdk/"cmdline-tools/latest/bin/sdkmanager", "--uninstall", f"system-images;android-{api};default;x86_64"],
                          "fixture image cleanup failed", 90, data=b"")
                # API35 is first. No additional runs after a failed fixture or permission gate.
                if not ok: break
    except (OSError, ValueError, KeyError) as _:
        ok=False; summary["error"]="setup-failed"
    except CaptureError as err:
        ok=False; summary["error"]=R.reason_code(err)
    finally:
        # Only the fixed-schema aggregate report persists. Scratch deletes all ephemeral APKs, keys and guest state.
        out.write_text(json.dumps(summary, indent=2)+"\n", encoding="utf-8")
    return 0 if ok and len(summary["results"]) == len(chosen) else 1


def guest_run(args):
    # Images and helper APKs were prepared outside; no download or Internet inside this worker.
    need(len(args) == 8, "invalid isolated guest inputs")
    directory, sdk, api, apk, viewer, tone, code, version = args
    root = Path(directory)
    api, code = int(api), int(code)
    need(api in (34,35,36), "invalid isolated guest API")
    record = {"api":api, "status":"failed"}
    guest = None
    try:
        I.verify()
        guest = Guest(root, Path(sdk), api, audio=True)
        record.update(one_api(guest, Path(apk), Path(viewer), Path(tone), code, version, record))
        I.verify()
        record["host_network"] = "fresh loopback-only namespace; privileges dropped"
    except CaptureError as err:
        record.update(status="failed", reason_code=R.reason_code(err))
    except (OSError, ValueError, KeyError):
        record.update(status="failed", reason_code="setup-failed")
    finally:
        if guest is not None: guest.close()
        (root/"api-report.json").write_text(json.dumps(record)+"\n", encoding="utf-8")
    return 0 if record["status"] == "passed" else 1


if __name__ == "__main__":
    def interrupted(*_): raise CaptureError("fixture interrupted")
    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGINT, interrupted)
    try: raise SystemExit(guest_run(sys.argv[2:]) if sys.argv[1:2] == ["--guest"] else main())
    except (CaptureError, OSError, ValueError, KeyError): raise SystemExit(1) from None
