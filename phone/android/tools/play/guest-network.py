#!/usr/bin/env python3
"""Fail-closed pre-install network teardown for a disposable, isolated AOSP emulator."""
import importlib
import ipaddress
import re
import time

D = importlib.import_module("capture-device")
I = importlib.import_module("host-isolation")
need, CaptureError = D.need, D.CaptureError
DEFAULTS = {"default", "0.0.0.0/0", "::/0"}
# These kernel route types reject/drop rather than forward packets; never promote an
# unknown, throw, multipath, linkdown or other forwarding default to a safe route.
DISCARD = {"unreachable", "prohibit", "blackhole"}
ROUTE_TYPES = DISCARD | {"unicast", "local", "broadcast", "multicast", "throw", "nat", "anycast", "xresolve"}
ETH, OTHER = "ethernet", "other"


def default_interfaces(routes):
    """Return only fixed classes, never retain or export a route/interface/address."""
    need(type(routes) is str and len(routes) <= 65536, "guest route evidence invalid")
    result = set()
    default_record = False
    previous_route = False
    for line in routes.splitlines():
        fields = line.split()
        if not fields:
            continue
        if fields[0] == "nexthop":
            need(previous_route and fields.count("dev") == 1 and fields.index("dev") + 1 < len(fields)
                 and re.fullmatch(r"[A-Za-z0-9_.-]{1,15}", fields[fields.index("dev") + 1]),
                 "guest route evidence invalid")
            if default_record:
                result.add(OTHER)
            continue
        previous_route = True
        default_record = fields[0] in DEFAULTS or len(fields) > 1 and fields[1] in DEFAULTS
        if not default_record:
            # Never mistake a successful command carrying an error/help/malformed line for no routes.
            destination = fields[1] if fields[0] in ROUTE_TYPES and len(fields) > 1 else fields[0]
            try:
                network = ipaddress.ip_network(destination, strict=False)
                if network.prefixlen == 0:
                    result.add(OTHER)  # Noncanonical /0 is never a clean snapshot or eth0-only evidence.
                    default_record = True
            except ValueError:
                raise CaptureError("guest route evidence invalid") from None
            continue
        if fields[0] in DISCARD:
            default_record = False
            previous_route = False
            continue
        ethernet = (fields[0] in DEFAULTS or fields[0] == "unicast") and fields.count("dev") == 1
        ethernet = ethernet and fields.index("dev") + 1 < len(fields) and fields[fields.index("dev") + 1] == "eth0"
        ethernet = ethernet and not {"nexthop", "nhid", "encap", "multipath"}.intersection(fields)
        result.add(ETH if ethernet else OTHER)
    return result


def observe(guest):
    I.verify()
    need(guest.shell("settings", "get", "global", "airplane_mode_on", seconds=5) == "1", "guest is not offline")
    # Inspect both address families and every routing table before classifying a route.
    observations = [guest.shell("ip", family, "route", "show", "table", "all", seconds=5) for family in ("-4", "-6")]
    return set().union(*(default_interfaces(routes) for routes in observations))


def require_offline(guest):
    need(not observe(guest), "guest retains an external route")


def settle(guest):
    """Bound asynchronous radio teardown; require two consecutive clean snapshots."""
    previous_clean = False
    for attempt in range(6):
        routes = observe(guest)
        if not routes and previous_clean:
            return routes
        previous_clean = not routes
        if attempt != 5:
            time.sleep(1)
    need(routes, "guest offline state did not settle")
    return routes


def wait_uid(guest, uid, failure):
    # adbd briefly disconnects while restarting; do not suppress a failed privilege gate.
    for _ in range(10):
        try:
            if guest.shell("id", "-u", seconds=3) == uid:
                return
        except CaptureError:
            pass
        time.sleep(0.5)
    raise CaptureError(failure)


def normal_shell(guest):
    need(guest.shell("id", "-u", seconds=5) == "2000", "guest shell is not unprivileged")


def disable_ethernet(guest):
    # AOSP Tradefed uses `ifconfig eth0 down` for Ethernet OFF on userdebug test devices.
    # Only the reviewed emulator, inside our independent loopback-only host netns, is eligible.
    I.verify()
    need(guest.api in (34, 35, 36) and guest.image == f"system-images;android-{guest.api};default;x86_64"
         and guest.process is not None and guest.process.poll() is None
         and guest.shell("getprop", "ro.boot.qemu", seconds=5) == "1"
         and guest.shell("getprop", "ro.build.type", seconds=5) == "userdebug"
         and guest.shell("getprop", "ro.debuggable", seconds=5) == "1", "guest Ethernet setup needs stock userdebug AOSP")
    normal_shell(guest)
    routes = observe(guest)
    if not routes:
        return  # Do not request guest root if radio teardown has already completed.
    need(routes == {ETH}, "guest default route interface unsupported")
    try:
        guest.adb(["root"], "guest Ethernet root unavailable", 12)
        wait_uid(guest, "0", "guest Ethernet root unavailable")
        I.verify()
        try:
            guest.shell("ifconfig", "eth0", "down", seconds=5)
        except CaptureError:
            raise CaptureError("guest Ethernet disable failed") from None
    finally:
        # Attempt unroot even when root/ifconfig times out or fails. Any failed cleanup
        # aborts boot; the caller destroys the guest before any app installation.
        try:
            guest.adb(["unroot"], "guest Ethernet unroot failed", 12)
        finally:
            wait_uid(guest, "2000", "guest Ethernet unroot failed")


def prepare_offline(guest):
    routes = settle(guest)
    if routes:
        need(routes == {ETH}, "guest default route interface unsupported")
        disable_ethernet(guest)
        need(not settle(guest), "guest retains an external route")
    normal_shell(guest)
    require_offline(guest)
