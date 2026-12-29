#!/usr/bin/env python3
"""Deterministic fail-closed namespace tests. No real network/privilege changes."""
import importlib
import json
import stat
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

I = importlib.import_module("host-isolation")
D = importlib.import_module("capture-device")
LINKS = [{"ifname":"lo", "flags":["LOOPBACK", "UP", "LOWER_UP"]}]
ADDR = [{"ifname":"lo", "addr_info":[{"family":"inet", "local":"127.0.0.1", "prefixlen":8},
                                      {"family":"inet6", "local":"::1", "prefixlen":128}]}]
V4 = [{"dev":"lo", "dst":"127.0.0.0/8", "type":"local", "table":"local"},
      {"dev":"lo", "dst":"127.0.0.1", "type":"local"},
      {"dev":"lo", "dst":"127.255.255.255", "type":"broadcast"}]
V6 = [{"dev":"lo", "dst":"::1", "type":"local", "table":"local"}]
STATUS = "Uid:\t1001 1001 1001 1001\nGid:\t1002 1002 1002 1002\nNoNewPrivs:\t1\nGroups:\t\n" + "".join(
        f"Cap{x}:\t0000000000000000\n" for x in ("Inh", "Prm", "Eff", "Bnd", "Amb"))


class Isolation(unittest.TestCase):
    def test_exact_fresh_loopback_topology_with_or_without_ipv6(self):
        I.verify_topology(LINKS, ADDR, V4, V6)
        I.verify_topology(LINKS, [{"ifname":"lo", "addr_info":ADDR[0]["addr_info"][:1]}], V4, [])

    def test_no_extra_interface_even_if_down(self):
        for name in ("eth0", "wlan0", "tun0", "veth0"):
            with self.assertRaises(D.CaptureError):
                I.verify_topology(LINKS+[{"ifname":name, "flags":[]}], ADDR, V4, V6)

    def test_nonloopback_addresses_and_missing_ipv4_rejected(self):
        for family, address, prefix in (("inet", "10.0.2.15", 24), ("inet6", "fd00::1", 64), ("inet6", "fe80::a", 64)):
            other = [{"ifname":"lo", "addr_info":ADDR[0]["addr_info"]+[{"family":family,"local":address,"prefixlen":prefix}]}]
            with self.assertRaises(D.CaptureError): I.verify_topology(LINKS, other, V4, V6)
        with self.assertRaises(D.CaptureError): I.verify_topology(LINKS, [{"ifname":"lo","addr_info":[]}], V4, V6)

    def test_all_tables_foreign_connected_nexthop_and_default_rejected(self):
        for bad in ({"dev":"lo","dst":"10.0.2.0/24","table":100}, {"dev":"eth0","dst":"127.0.0.1"},
                    {"dev":"lo","dst":"default"}, {"dev":"lo","dst":"127.0.0.1","gateway":"10.0.2.2"},
                    {"dev":"lo","dst":"127.0.0.1","nexthops":[{"dev":"eth0"}]},
                    {"dev":"lo","dst":"127.0.0.1","nhid":10}):
            with self.assertRaises(D.CaptureError): I.verify_topology(LINKS, ADDR, V4+[bad], V6)
        for bad in ({"dev":"lo","dst":"fd00::/64"}, {"dev":"lo","dst":"default"}, {"dev":"lo","dst":"fe80::/64"}):
            with self.assertRaises(D.CaptureError): I.verify_topology(LINKS, ADDR, V4, V6+[bad])

    def test_distinct_namespace_exact_unprivileged_ids_and_zero_caps(self):
        I.verify_privileges("net:[1]", "net:[2]", 1001, 1002, STATUS)
        for status in (STATUS.replace("1001 1001 1001 1001", "1001 0 0 1001"), STATUS.replace("NoNewPrivs:\t1", "NoNewPrivs:\t0"),
                       STATUS.replace("CapBnd:\t0000000000000000", "CapBnd:\t0000000000001000"), STATUS.replace("CapAmb:", "Missing:")):
            with self.assertRaises(D.CaptureError): I.verify_privileges("net:[1]", "net:[2]", 1001, 1002, status)
        with self.assertRaises(D.CaptureError): I.verify_privileges("net:[1]", "net:[1]", 1001, 1002, STATUS)
        with self.assertRaises(D.CaptureError): I.verify_privileges("net:[1]", "net:[2]", 0, 1002, STATUS)

    def test_fixed_root_bootstrap_data_only_after_privilege_drop(self):
        env = {"PULSE_SERVER":"unix:/safe path/$(touch no)", "GITHUB_TOKEN":"do-not-forward", "PATH":"/usr/bin"}
        argv = I.command("playback", ("--guest","/test path; false"), "net:[1]", 1001, 1002, env)
        self.assertIn("--net", argv)
        self.assertIn("--kill-child=SIGTERM", argv)
        self.assertIn("/usr/bin/setpriv", I.BOOTSTRAP)
        self.assertIn("--no-new-privs", I.BOOTSTRAP)
        self.assertIn("--bounding-set=-all", I.BOOTSTRAP)
        self.assertIn("--clear-groups", I.BOOTSTRAP)
        self.assertNotIn("--init-groups", I.BOOTSTRAP)
        limited = I.command("playback", (), "net:[1]", 1001, 1002, {}, 108)
        self.assertIn("PDS_NETNS_GROUP=108", limited)
        for bad in (0,-1,1002,"108;whoami"):
            with self.assertRaises(D.CaptureError): I.command("playback", (), "net:[1]", 1001, 1002, {}, bad)
        self.assertIn("/usr/bin/env -i \"$@\"", I.BOOTSTRAP)
        self.assertNotIn("do-not-forward", " ".join(argv))
        self.assertIn("PULSE_SERVER=unix:/safe path/$(touch no)", argv)
        self.assertNotIn("touch no", I.BOOTSTRAP)
        self.assertIn("/test path; false", argv)
        self.assertNotIn("/test path; false", I.BOOTSTRAP)
        with self.assertRaises(D.CaptureError): I.command("other", (), "net:[1]", 1001, 1002, {})

    def test_clear_groups_when_owner_primary_or_world_permissions_suffice(self):
        def device(mode, owner=0, group=108): return SimpleNamespace(st_mode=stat.S_IFCHR | mode, st_uid=owner, st_gid=group)
        for dev in (device(0o666), device(0o600, owner=1001), device(0o660, group=1002)):
            self.assertIsNone(I.select_kvm_group(dev,1001,1002,[27,998,108],108))
        self.assertEqual(I.select_kvm_group(device(0o660),1001,1002,[27,998,108],108),108)
        for dev, memberships, verified in ((device(0o660,group=998),[998,108],108),
              (device(0o660),[998],108),(device(0o660,group=0),[0],0),(device(0o640),[108],108),
              (device(0o660),[108],None),(SimpleNamespace(st_mode=stat.S_IFREG|0o666,st_uid=0,st_gid=108),[108],108)):
            with self.assertRaises(D.CaptureError): I.select_kvm_group(dev,1001,1002,memberships,verified)

    def test_only_exact_kvm_group_no_docker_or_root_groups(self):
        I.verify_privileges("net:[1]","net:[2]",1001,1002,STATUS.replace("Groups:\t\n","Groups:\t108\n"),108)
        for extra in ("108 998", "108 0", "998", "", "108 108"):
            with self.assertRaises(D.CaptureError):
                I.verify_privileges("net:[1]","net:[2]",1001,1002,STATUS.replace("Groups:\t\n",f"Groups:\t{extra}\n"),108)
        with self.assertRaises(D.CaptureError): I.verify_privileges("net:[1]","net:[2]",1001,1002,STATUS.replace("Groups:\t\n","Groups:\t998\n"))
        with self.assertRaises(D.CaptureError): I.verify_privileges("net:[1]","net:[2]",1001,1002,STATUS.replace("Groups:\t\n",""))

    def test_runner_isolation_unavailable_no_fallback(self):
        with patch.object(I.os, "readlink", return_value="net:[42]"), patch.object(I, "select_kvm_group", return_value=None), \
             patch.object(I, "kvm_device"), patch.object(I.sp, "run", side_effect=OSError) as child:
            with self.assertRaises(D.CaptureError): I.execute("capture")
            self.assertEqual(child.call_count, 1)
            self.assertTrue(child.call_args.kwargs["close_fds"])
            self.assertNotIn("GITHUB_TOKEN", child.call_args.kwargs["env"])

    def test_guest_boot_and_offline_checks_reject_before_guest_commands(self):
        guest=Mock()
        with patch.object(I, "verify", side_effect=D.CaptureError("namespace missing")) as verify:
            with self.assertRaises(D.CaptureError): D.Guest.boot(guest)
            with self.assertRaises(D.CaptureError): D.Guest.offline(guest)
        self.assertEqual(verify.call_count, 2)
        guest.shell.assert_not_called()
        guest.adb.assert_not_called()

    def test_malformed_namespace_evidence_fails_closed(self):
        with patch.dict(I.os.environ, {"PDS_NETNS_PARENT":"net:[1]","PDS_NETNS_UID":"1001","PDS_NETNS_GID":"1002","PDS_NETNS_GROUP":""}, clear=True), \
             patch.object(I.os, "readlink", return_value="net:[2]"), patch.object(I, "verify_privileges"), \
             patch.object(I, "select_kvm_group", return_value=None), patch.object(I, "kvm_device"), \
             patch.object(D, "run", side_effect=[json.dumps(LINKS).encode(), b"{" ]):
            with self.assertRaises(D.CaptureError): I.verify()


if __name__ == "__main__": unittest.main()
