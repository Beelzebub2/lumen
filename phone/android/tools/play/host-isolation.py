#!/usr/bin/env python3
"""Run reviewed emulator code as the runner inside an isolated, loopback-only Linux netns."""
import grp
import importlib
import json
import os
import re
import stat
import subprocess as sp
import sys
from pathlib import Path

D = importlib.import_module("capture-device")
CaptureError, need = D.CaptureError, D.need
# No checkout files, environment values or SDK commands are interpreted as root. The root-only
# operation creates a fresh network namespace, raises lo and drops privileges before exec.
BOOTSTRAP = '''set -eu
/usr/sbin/ip link set dev lo up
uid="$1"; gid="$2"; kvmgroup="$3"; shift 3
if [ -z "$kvmgroup" ]; then groupopt=--clear-groups; else groupopt="--groups=$kvmgroup"; fi
exec /usr/bin/setpriv --reuid "$uid" --regid "$gid" "$groupopt" --no-new-privs \\
    --bounding-set=-all --inh-caps=-all --ambient-caps=-all -- /usr/bin/env -i "$@"
'''
CAPTURE_ENV = ("AAB", "BUNDLETOOL", "VERSION_CODE", "PDS_CAPTURE_DIR", "AAB_SHA256",
               "REVIEWED_SHA", "PDS_CAPTURE_COMMIT", "PDS_CAPTURE_API")
EXTRA_ENV = {"capture": CAPTURE_ENV, "playback": ("PULSE_SERVER",), "boot": ()}
ENTRY = {"capture": "capture-android.py", "playback": "playback-test.py", "boot": "boot-only.py"}


def command(mode, args, parent, uid, gid, env, kvmgroup=None):
    need(mode in ENTRY and uid > 0 and gid > 0, "isolated guest must use an unprivileged runner")
    need(re.fullmatch(r"net:\[[0-9]+\]", parent), "runner network namespace unavailable")
    need(kvmgroup is None or (type(kvmgroup) is int and kvmgroup > 0 and kvmgroup != gid), "invalid KVM supplementary group")
    group = "" if kvmgroup is None else str(kvmgroup)
    forwarded = {name: env[name] for name in EXTRA_ENV[mode] if name in env}
    forwarded.update({name: env[name] for name in ("PATH", "HOME", "JAVA_HOME", "TMPDIR", "LANG", "LC_ALL",
                                                   "ANDROID_HOME", "ANDROID_SDK_ROOT") if name in env})
    forwarded.update(PYTHONDONTWRITEBYTECODE="1", PDS_NETNS_PARENT=parent,
                     PDS_NETNS_UID=str(uid), PDS_NETNS_GID=str(gid), PDS_NETNS_GROUP=group)
    return ["/usr/bin/sudo", "-n", "--", "/usr/bin/unshare", "--net", "--fork", "--kill-child=SIGTERM",
            "/bin/sh", "-c", BOOTSTRAP, "pds-netns", str(uid), str(gid), group,
            *(f"{name}={value}" for name, value in forwarded.items()), sys.executable,
            str(Path(__file__).with_name(ENTRY[mode]).resolve()), *map(str, args)]


def select_kvm_group(device, uid, gid, memberships, verified_kvm_gid=None):
    # Prefer no supplementary groups. Keep at most an already-held, non-root device group
    # if POSIX device mode bits require it. Never inherit docker, sudo or other runner groups.
    need(stat.S_ISCHR(device.st_mode) and uid > 0 and gid > 0, "KVM is not an allowed character device")
    if device.st_uid == uid:
        need((device.st_mode & 0o600) == 0o600, "KVM owner lacks read/write mode")
        return None
    if device.st_gid == gid:
        need((device.st_mode & 0o060) == 0o060, "KVM primary group lacks read/write mode")
        return None
    if (device.st_mode & 0o6) == 0o6:
        return None
    need(device.st_gid > 0 and device.st_gid == verified_kvm_gid and device.st_gid in memberships
         and (device.st_mode & 0o060) == 0o060,
         "no safe KVM supplementary group")
    return device.st_gid


def named_kvm_gid():
    try: return grp.getgrnam("kvm").gr_gid
    except KeyError: return None


def kvm_device():
    device = os.stat("/dev/kvm", follow_symlinks=False)
    need(os.access("/dev/kvm", os.R_OK | os.W_OK), "KVM read/write access unavailable")
    return device


def execute(mode, args=(), seconds=900):
    uid, gid = os.getuid(), os.getgid()
    group = select_kvm_group(kvm_device(), uid, gid, os.getgroups(), named_kvm_gid())
    argv = command(mode, args, os.readlink("/proc/self/ns/net"), uid, gid, os.environ, group)
    try:
        result = sp.run(argv, stdin=sp.DEVNULL, stdout=sp.DEVNULL, stderr=sp.DEVNULL,
                        timeout=seconds, env=D.clean_env(), close_fds=True, check=False)
    except (OSError, sp.TimeoutExpired):
        raise CaptureError("loopback-only guest namespace could not run") from None
    need(result.returncode in (0, 1), "isolated guest process failed")
    return result.returncode == 0


def verify_privileges(parent, current, uid, gid, status, kvmgroup=None):
    need(re.fullmatch(r"net:\[[0-9]+\]", parent or "") and re.fullmatch(r"net:\[[0-9]+\]", current or "")
         and parent != current, "guest is not in a separate network namespace")
    rows = dict(line.split(":", 1) for line in status.splitlines() if ":" in line)
    need(uid > 0 and gid > 0 and rows.get("Uid", "").split() == [str(uid)] * 4
         and rows.get("Gid", "").split() == [str(gid)] * 4, "guest runner identity not dropped")
    need(kvmgroup is None or (type(kvmgroup) is int and kvmgroup > 0 and kvmgroup != gid), "invalid KVM supplementary group")
    expected_groups = [] if kvmgroup is None else [str(kvmgroup)]
    need("Groups" in rows and rows["Groups"].split() == expected_groups, "guest retains unexpected supplementary groups")
    for key in ("CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"):
        need(re.fullmatch(r"0+", rows.get(key, "").strip()), "guest retains Linux capabilities")
    need(rows.get("NoNewPrivs", "").strip() == "1", "guest may reacquire privileges")


def verify_topology(links, addresses, routes4, routes6):
    # The fresh host namespace must contain no Ethernet, NAT, bridge, veth, tunnel or other device.
    need(isinstance(links, list) and len(links) == 1 and links[0].get("ifname") == "lo"
         and {"LOOPBACK", "UP"} <= set(links[0].get("flags", [])), "guest namespace is not loopback-only")
    need(isinstance(addresses, list) and len(addresses) == 1 and addresses[0].get("ifname") == "lo",
         "guest namespace has an unexpected address interface")
    allowed_addresses = {("inet", "127.0.0.1", 8), ("inet6", "::1", 128)}
    present = {(a.get("family"), a.get("local"), a.get("prefixlen")) for a in addresses[0]["addr_info"]}
    need(("inet", "127.0.0.1", 8) in present and present <= allowed_addresses,
         "guest namespace has a non-loopback or missing address")
    # Verify both families in *all* routing tables. Only the namespaced loopback kernel routes
    # are accepted; no default, connected foreign subnet, arbitrary next-hop or routing device.
    allowed_routes = ({"127.0.0.0/8", "127.0.0.0", "127.0.0.0/32", "127.0.0.1", "127.0.0.1/32", "127.255.255.255", "127.255.255.255/32"},
                      {"::1", "::1/128"})
    for routes, allowed in zip((routes4, routes6), allowed_routes):
        need(isinstance(routes, list), "guest namespace route evidence unavailable")
        for route in routes:
            need(route.get("dev") == "lo" and route.get("dst") in allowed
                 and route.get("type", "unicast") in {"local", "broadcast", "unicast"}
                 and not {"gateway", "via", "nexthops", "nhid", "encap", "multipath"} & route.keys(),
                 "guest namespace contains a non-loopback route")


def verify():
    try:
        uid, gid = int(os.environ["PDS_NETNS_UID"]), int(os.environ["PDS_NETNS_GID"])
        group_text = os.environ["PDS_NETNS_GROUP"]
        need(not group_text or re.fullmatch(r"[1-9][0-9]{0,9}", group_text), "invalid KVM supplementary group")
        group = int(group_text) if group_text else None
        verify_privileges(os.environ["PDS_NETNS_PARENT"], os.readlink("/proc/self/ns/net"), uid, gid,
                          Path("/proc/self/status").read_text(), group)
        need(select_kvm_group(kvm_device(), uid, gid, os.getgroups(), named_kvm_gid()) == group, "guest KVM groups not minimal or device changed")
        commands = (("link", "show"), ("addr", "show"), ("-4", "route", "show", "table", "all"),
                    ("-6", "route", "show", "table", "all"))
        verify_topology(*(json.loads(D.run(["/usr/sbin/ip", "-j", *args], "cannot inspect guest namespace"))
                          for args in commands))
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        raise CaptureError("loopback-only guest namespace evidence unavailable") from None


if __name__ == "__main__":
    try:
        need(sys.argv[1:] == ["capture"], "invalid guest namespace entry")
        raise SystemExit(0 if execute("capture", seconds=960) else 1)
    except (CaptureError, OSError, ValueError): raise SystemExit(1) from None
