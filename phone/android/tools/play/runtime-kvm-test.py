#!/usr/bin/env python3
"""Read-only mocked KVM preflight regression tests; never touch a host device."""
import importlib
import stat
import unittest
from types import SimpleNamespace
from unittest.mock import patch

K = importlib.import_module("runtime-kvm")
ENV = {"GITHUB_ACTIONS":"true", "RUNNER_ENVIRONMENT":"github-hosted", "RUNNER_OS":"Linux",
       "GITHUB_REPOSITORY_ID":"1491809710", "GITHUB_EVENT_NAME":"workflow_dispatch", "GITHUB_REF":"refs/heads/main"}


def dev(mode=0o660,uid=0,gid=108,inode=5,rdev=K.KVM_RDEV):
    return SimpleNamespace(st_mode=stat.S_IFCHR|mode,st_uid=uid,st_gid=gid,st_dev=1,st_ino=inode,st_rdev=rdev)


class RuntimeKvm(unittest.TestCase):
    def test_only_canonical_ephemeral_manual_runner(self):
        K.validate_runner(ENV,1001,1001)
        for k,v in (("RUNNER_ENVIRONMENT","self-hosted"),("GITHUB_REPOSITORY_ID","1"),("GITHUB_REF","refs/pull/12/merge"),
                    ("GITHUB_EVENT_NAME","pull_request"),("RUNNER_OS","Windows"),("GITHUB_ACTIONS","false")):
            with self.assertRaises(K.PreflightError): K.validate_runner({**ENV,k:v},1001,1001)
        with self.assertRaises(K.PreflightError): K.validate_runner(ENV,0,1001)

    def test_already_accessible_no_privileged_changes(self):
        with patch.object(K,"inspect_device",return_value=dev()),patch.object(K.os,"access",return_value=True),patch.object(K,"privileged") as root:
            self.assertFalse(K.prepare_device(1001,1001)[1]);root.assert_not_called()

    def test_permission_repair_only_exact_owner_and_mode(self):
        original=dev();fixed=dev(0o600,1001,1001)
        with patch.object(K,"inspect_device",side_effect=[original,original,original,fixed]), \
             patch.object(K.os,"access",side_effect=[False,True]),patch.object(K,"privileged") as root:
            self.assertTrue(K.prepare_device(1001,1001)[1]);self.assertEqual(root.call_count,2)
            self.assertEqual(root.call_args_list[0].args[0],["/usr/bin/chown","--no-dereference","1001:1001","/dev/kvm"])
            self.assertEqual(root.call_args_list[1].args[0],["/usr/bin/chmod","0600","/dev/kvm"])

    def test_wrong_missing_or_symlink_device_never_modified(self):
        for bad in (SimpleNamespace(st_mode=stat.S_IFLNK|0o777,st_rdev=K.KVM_RDEV),dev(rdev=123),
                    SimpleNamespace(st_mode=stat.S_IFREG|0o666,st_rdev=K.KVM_RDEV)):
            with patch.object(K.Path,"lstat",return_value=bad),patch.object(K,"privileged") as root:
                with self.assertRaises(K.PreflightError): K.prepare_device(1001,1001)
                root.assert_not_called()
        with patch.object(K.Path,"lstat",side_effect=FileNotFoundError),patch.object(K,"privileged") as root:
            with self.assertRaisesRegex(K.PreflightError,"kvm_device_missing"): K.prepare_device(1001,1001)
            root.assert_not_called()

    def test_device_race_or_unconfirmed_mode_fail(self):
        original=dev()
        with patch.object(K,"inspect_device",side_effect=[original,dev(inode=9)]),patch.object(K.os,"access",return_value=False),patch.object(K,"privileged") as root:
            with self.assertRaisesRegex(K.PreflightError,"kvm_device_changed"): K.prepare_device(1001,1001)
            root.assert_not_called()
        with patch.object(K,"inspect_device",side_effect=[original,original,original,dev(0o666,1001,1001)]), \
             patch.object(K.os,"access",return_value=False),patch.object(K,"privileged"):
            with self.assertRaisesRegex(K.PreflightError,"kvm_permissions_failed"): K.prepare_device(1001,1001)

    def test_real_kvm_api_version_required_and_fd_closed(self):
        with patch.object(K.os,"open",return_value=12),patch.object(K.os,"fstat",return_value=dev()), \
             patch.object(K.os,"close") as close,patch.object(K.fcntl,"ioctl",return_value=12):
            self.assertEqual(K.probe_api(dev()),12);close.assert_called_once_with(12)
        with patch.object(K.os,"open",return_value=12),patch.object(K.os,"fstat",return_value=dev()), \
             patch.object(K.os,"close") as close,patch.object(K.fcntl,"ioctl",return_value=11):
            with self.assertRaisesRegex(K.PreflightError,"kvm_api_unsupported"): K.probe_api(dev())
            close.assert_called_once_with(12)

    def test_fixed_report_no_host_paths_or_user_ids(self):
        with patch.object(K.os,"getuid",return_value=1001),patch.object(K.os,"getgid",return_value=1001), \
             patch.object(K,"prepare_device",return_value=(dev(),True)),patch.object(K,"probe_api",return_value=12):
            self.assertEqual(K.run(ENV),{"schema":K.SCHEMA,"status":"ready","api_version":12,"access":"owner_only_repaired"})
        with patch.object(K.os,"getuid",return_value=1001),patch.object(K.os,"getgid",return_value=1001), \
             patch.object(K,"prepare_device",side_effect=K.PreflightError("kvm_device_missing")):
            self.assertEqual(K.run(ENV),{"schema":K.SCHEMA,"status":"failed","reason_code":"kvm_device_missing"})


if __name__ == "__main__": unittest.main()
