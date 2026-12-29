#!/usr/bin/env python3
"""Clean Android boot in the reviewed local-only hosted namespace. Never install any application."""
import errno
import importlib
import json
import os
import re
import signal
import socket
import sys
import tempfile
import time
from pathlib import Path

D=importlib.import_module("capture-device")
I=importlib.import_module("host-isolation")
B=importlib.import_module("boot-evidence")
G=importlib.import_module("boot-diagnostics")
N=importlib.import_module("guest-network")
CaptureError, need = D.CaptureError, D.need


class Trace:
    def __init__(self): self.stage="namespace"

    def mark(self, stage):
        need(stage in B.STAGES and B.STAGES.index(stage) == B.STAGES.index(self.stage) + 1, "invalid boot stage transition")
        self.stage=stage


def confirm_guest_closed(guest):
    need(guest.process is None or guest.process.poll() is not None, "guest cleanup failed")
    # Guest.close() best-effort stops ADB for existing capture/playback callers. A successful
    # boot-only certificate must independently verify the namespace-local listener is gone.
    # No external address is ever contacted. Allow a short bounded shutdown grace period.
    for _ in range(5):
        with socket.socket(socket.AF_INET,socket.SOCK_STREAM) as sock:
            sock.settimeout(1)
            result=sock.connect_ex(("127.0.0.1",guest.port))
        if result == errno.ECONNREFUSED: return
        if result != 0: break
        time.sleep(0.2)
    raise CaptureError("guest cleanup failed")


def worker(root, sdk):
    trace=Trace(); guest=None; failure=None; stage=None
    diagnostic=None
    try:
        I.verify()
        trace.mark("guest-setup")
        guest=D.Guest(root,sdk,35)
        locale=guest.boot(progress=trace.mark, diagnostics=G.start)
        need(locale=="en-US" and trace.stage=="guest-ready", "unexpected guest locale")
        trace.mark("final-isolation")
        guest.offline(); N.normal_shell(guest); I.verify()
    except Exception as err:
        failure,stage=err,trace.stage
    finally:
        try:
            if guest is not None:
                guest.close()
                confirm_guest_closed(guest)
        except Exception:
            failure,stage=CaptureError("guest cleanup failed"),"cleanup"
        reader=getattr(guest,"boot_diagnostics",None) if guest is not None else None
        if reader is not None:
            try: diagnostic=(reader.finish() or G.BootReason.UNKNOWN).value
            except Exception: diagnostic=None
    if failure is not None:
        return {"api":35,"status":"failed","stage":stage,"reason_code":B.reason(stage,failure,diagnostic)}
    trace.mark("cleanup"); trace.mark("ready")
    return {"api":35,"status":"passed","stage":trace.stage,"locale":"en-US",
            "host_network":"fresh loopback-only namespace; privileges dropped"}


def isolated(args):
    os.umask(0o077)
    need(len(args)==2,"invalid boot-only worker arguments")
    root,sdk=map(Path,args)
    result=worker(root,sdk)
    fd=os.open(root/"boot-result.json",os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600)
    with os.fdopen(fd,"w",encoding="utf-8") as file: json.dump(result,file);file.write("\n")
    return 0 if result["status"]=="passed" else 1


def main():
    os.umask(0o077)
    review=Path(os.environ["RUNNER_TEMP"])/"pds-play-review"
    need(Path(os.environ["PDS_REVIEW"])==review and review.is_dir() and not review.is_symlink()
         and (review/"public").is_dir() and not (review/"public").is_symlink()
         and (review/"private").is_dir() and not (review/"private").is_symlink(), "invalid boot report destination")
    expected=os.environ["REVIEWED_SHA"]
    repository=Path(__file__).resolve().parents[4]
    actual=D.run(["git","-C",repository,"rev-parse","HEAD"],"reviewed checkout unavailable").decode().strip()
    need(re.fullmatch(r"[a-f0-9]{40}",expected) and expected==actual,"wrong reviewed source")
    report={"schema":"pds-boot-only-v1","source":expected,"api":35,"app_installation":"not attempted"}
    sdk=Path(os.environ.get("ANDROID_SDK_ROOT") or os.environ["ANDROID_HOME"])
    result={"api":35,"status":"failed","stage":"sdk-revisions","reason_code":"sdk-revisions-unavailable"}
    try:
        report["sdk_revisions"]=D.package_revisions(sdk,35)
        result={"api":35,"status":"failed","stage":"namespace-launch","reason_code":"namespace-launch-failed"}
        with tempfile.TemporaryDirectory(prefix="pds-boot-only-",dir=review/"private") as directory:
            ran=I.execute("boot",("--guest",directory,sdk),seconds=570)
            result=B.read_result(Path(directory)/"boot-result.json",ran)
    except (CaptureError,OSError,ValueError,KeyError):
        pass  # The public failure is fixed by the last parent-side stage; no exception text.
    finally:
        report["result"]=result
        path=review/"public"/"boot-report.json"
        fd=os.open(path,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_NOFOLLOW,0o600)
        with os.fdopen(fd,"w",encoding="utf-8") as file: json.dump(report,file,indent=2);file.write("\n")
    # The result has already been independently reconstructed from allowlisted fields.
    print("Boot-only qualification: " + result["status"] + " at " + result["stage"] + (" / "+result["reason_code"] if "reason_code" in result else ""))
    return 0 if result["status"]=="passed" else 1


if __name__=="__main__":
    def interrupted(*_): raise CaptureError("boot-only fixture interrupted")
    signal.signal(signal.SIGTERM,interrupted);signal.signal(signal.SIGINT,interrupted)
    try: raise SystemExit(isolated(sys.argv[2:]) if sys.argv[1:2]==["--guest"] else main())
    except (CaptureError,OSError,ValueError,KeyError): raise SystemExit(1) from None
