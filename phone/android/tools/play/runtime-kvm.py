#!/usr/bin/env python3
"""Least-privilege KVM preflight on an ephemeral canonical GitHub-hosted Play job."""
import fcntl
import json
import os
import stat
import subprocess as sp
from pathlib import Path

DEVICE = Path("/dev/kvm")
KVM_RDEV = os.makedev(10, 232)  # Linux misc KVM device; never change an unrelated path.
KVM_GET_API_VERSION = 0xAE00
SCHEMA = "pds-runtime-kvm-v1"


class PreflightError(Exception):
    """Fixed safe reason code only."""


def require(ok, reason):
    if not ok:
        raise PreflightError(reason)


def validate_runner(env, uid, gid):
    require(env.get("GITHUB_ACTIONS") == "true" and env.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and env.get("RUNNER_OS") == "Linux" and env.get("GITHUB_REPOSITORY_ID") == "1491809710"
            and env.get("GITHUB_EVENT_NAME") == "workflow_dispatch" and env.get("GITHUB_REF") == "refs/heads/main"
            and uid > 0 and gid > 0, "wrong_runner")


def inspect_device(path=DEVICE):
    try:
        info = path.lstat()
    except FileNotFoundError:
        raise PreflightError("kvm_device_missing") from None
    except OSError:
        raise PreflightError("kvm_device_unavailable") from None
    require(stat.S_ISCHR(info.st_mode) and info.st_rdev == KVM_RDEV, "wrong_kvm_device")
    return info


def privileged(argv):
    # Fixed literal utilities operating on only the verified device. No shell, no world permissions,
    # no group membership changes, no persistent udev rules, no installation of KVM/kernel modules.
    try:
        result = sp.run(["/usr/bin/sudo", "-n", "--", *argv], stdin=sp.DEVNULL, stdout=sp.DEVNULL,
                        stderr=sp.DEVNULL, timeout=15, check=False, env={"PATH":"/usr/sbin:/usr/bin:/sbin:/bin", "LC_ALL":"C"})
    except (OSError, sp.TimeoutExpired):
        raise PreflightError("kvm_permissions_failed") from None
    require(result.returncode == 0, "kvm_permissions_failed")


def identity(info):
    return info.st_dev, info.st_ino, info.st_rdev


def prepare_device(uid, gid):
    original = inspect_device()
    changed = False
    if not os.access(DEVICE, os.R_OK | os.W_OK):
        # GitHub's documented setup grants access through udev. On this disposable hosted
        # VM, narrower owner-only permissions also work with the isolated worker's clear-groups.
        require(identity(inspect_device()) == identity(original), "kvm_device_changed")
        privileged(["/usr/bin/chown", "--no-dereference", f"{uid}:{gid}", str(DEVICE)])
        require(identity(inspect_device()) == identity(original), "kvm_device_changed")
        privileged(["/usr/bin/chmod", "0600", str(DEVICE)])
        changed = True
        now = inspect_device()
        require(identity(now) == identity(original) and (now.st_uid, now.st_gid) == (uid,gid)
                and stat.S_IMODE(now.st_mode) == 0o600, "kvm_permissions_failed")
    require(os.access(DEVICE, os.R_OK | os.W_OK), "kvm_permissions_failed")
    return original, changed


def probe_api(expected):
    try:
        fd = os.open(DEVICE, os.O_RDWR | os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK)
        try:
            info = os.fstat(fd)
            require(stat.S_ISCHR(info.st_mode) and identity(info) == identity(expected), "kvm_device_changed")
            version = fcntl.ioctl(fd, KVM_GET_API_VERSION, 0)
        finally:
            os.close(fd)
    except OSError:
        raise PreflightError("kvm_api_unavailable") from None
    require(version == 12, "kvm_api_unsupported")
    return version


def run(env):
    status = {"schema":SCHEMA, "status":"failed"}
    try:
        uid, gid = os.getuid(), os.getgid()
        validate_runner(env,uid,gid)
        device, changed = prepare_device(uid,gid)
        status["api_version"] = probe_api(device)
        status.update(status="ready", access="owner_only_repaired" if changed else "already_accessible")
    except PreflightError as err:
        status["reason_code"] = str(err)
    except (OSError, ValueError):
        status["reason_code"] = "preflight_failed"
    return status


def main():
    os.umask(0o077)
    # Never accept arbitrary output destinations from dispatch inputs.
    root = Path(os.environ["RUNNER_TEMP"]) / "pds-play-review"
    require(Path(os.environ["PDS_REVIEW"]) == root and root.is_dir() and not root.is_symlink()
            and (root / "public").is_dir() and not (root / "public").is_symlink(), "invalid_report_directory")
    output = root / "public" / "runtime-preflight.json"
    report = run(os.environ)
    fd = os.open(output, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd,"w",encoding="utf-8") as file:
        json.dump(report,file,indent=2);file.write("\n")
    print("KVM preflight: " + (report["access"] if report["status"] == "ready" else report["reason_code"]))
    return 0 if report["status"] == "ready" else 1


if __name__ == "__main__":
    try: raise SystemExit(main())
    except (PreflightError, OSError, KeyError): raise SystemExit(1) from None
