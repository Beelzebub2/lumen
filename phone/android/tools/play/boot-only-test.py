#!/usr/bin/env python3
"""Deterministic boot stage/report tests. Never launch an emulator or access a real device."""
import errno
import importlib
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

D=importlib.import_module("capture-device")
I=importlib.import_module("host-isolation")
B=importlib.import_module("boot-evidence")
W=importlib.import_module("boot-only")
G=importlib.import_module("boot-diagnostics")

PASS={"api":35,"status":"passed","stage":"ready","locale":"en-US","host_network":"fresh loopback-only namespace; privileges dropped"}
FAIL={"api":35,"status":"failed","stage":"boot-completion","reason_code":"emulator_gpu_renderer_failed"}


def fake_guest():
    g=Mock();g.process=None;g.boot_diagnostics=None;g.port=12345
    return g


def advance(progress, stage):
    for value in B.STAGES[B.STAGES.index("namespace-recheck"):B.STAGES.index(stage)+1]: progress(value)


class BootOnly(unittest.TestCase):
    def test_guest_adb_socket_starts_local_daemon_on_shared_custom_port(self):
        with tempfile.TemporaryDirectory() as td, patch.object(D.socket,"socket") as sock, \
             patch.dict(os.environ,{"ADB_SERVER_SOCKET":"tcp:example.invalid:5037","ANDROID_ADB_SERVER_PORT":"5037"}):
            sock.return_value.__enter__.return_value.getsockname.return_value=("127.0.0.1",43127)
            guest=D.Guest(Path(td),Path("/sdk"),35)
            self.assertEqual(guest.env["ADB_SERVER_SOCKET"],"tcp:43127")
            self.assertEqual(guest.env["ANDROID_ADB_SERVER_PORT"],"43127")
            self.assertEqual(guest.env["ANDROID_SERIAL"],D.SERIAL)
            with patch.object(D,"run",return_value=b"") as run:
                guest.server(["start-server"],"isolated ADB server failed")
                run.assert_called_once_with([guest.adb_bin,"start-server"],"isolated ADB server failed",15,guest.env)

    def test_trace_rejects_skipped_reordered_or_unknown_stage(self):
        trace=W.Trace();trace.mark("guest-setup")
        for bad in ("guest-ready","namespace","unknown"):
            with self.assertRaises(D.CaptureError):trace.mark(bad)
        self.assertEqual(trace.stage,"guest-setup")

    def test_strict_report_schema_and_exit_status(self):
        self.assertEqual(B.sanitize(json.dumps(PASS),True),PASS)
        self.assertEqual(B.sanitize(json.dumps(FAIL),False),FAIL)
        for bad in (dict(PASS,api=34),dict(PASS,api=True),dict(PASS,pin="123456"),dict(PASS,locale="123456"),
                    dict(PASS,stage="guest-ready"),dict(PASS,host_network="other"),dict(FAIL,reason_code="123456"),
                    dict(FAIL,stage="avd-create"),dict(FAIL,reason_code="sdk-image-not-verified"),dict(FAIL,raw="private")):
            with self.assertRaises(D.CaptureError):B.sanitize(json.dumps(bad),bad["status"]=="passed")
        with self.assertRaises(D.CaptureError):B.sanitize(json.dumps(PASS),False)
        with self.assertRaises(D.CaptureError):B.sanitize(json.dumps(FAIL),True)
        with self.assertRaises(D.CaptureError):B.sanitize('{"api":35,"api":36,"status":"failed","stage":"boot-completion","reason_code":"boot-timeout"}',False)

    def test_bounded_file_no_symlink_fifo_or_unknown_payload(self):
        with tempfile.TemporaryDirectory() as td:
            path=Path(td)/"boot.json"
            self.assertEqual(B.read_result(path,False)["reason_code"],"guest-output-missing")
            for raw in (b'{', b'\xff', b'x'*4096,json.dumps(dict(PASS,pin="123456")).encode()):
                path.write_bytes(raw);result=B.read_result(path,True)
                self.assertEqual(result["reason_code"],"guest-output-invalid")
                self.assertNotIn("123456",json.dumps(result))
            path.unlink();(Path(td)/"actual").write_text(json.dumps(PASS));path.symlink_to(Path(td)/"actual")
            self.assertEqual(B.read_result(path,True)["reason_code"],"guest-output-invalid")
            path.unlink();os.mkfifo(path)
            self.assertEqual(B.read_result(path,False)["reason_code"],"guest-output-invalid")
            path.unlink();path.write_text(json.dumps(PASS))
            self.assertEqual(B.read_result(path,True),PASS)

    def test_boot_stages_error_mapping_never_raw_exception(self):
        for stage,message,code in (("acceleration","emulator hardware acceleration unavailable","acceleration-check-failed"),
                                  ("avd-create","fresh AVD creation failed","avd-create-failed"),
                                  ("boot-completion","guest did not boot within five minutes","boot-timeout"),
                                  ("offline-verification","guest retains an external route","guest-default-route-present"),
                                  ("namespace","guest retains Linux capabilities","namespace-failed"),
                                  ("guest-locale","synthetic secret 123456","stage-check-failed")):
            self.assertEqual(B.reason(stage,D.CaptureError(message)),code)
        self.assertEqual(B.reason("boot-completion",D.CaptureError("emulator exited before boot"),G.BootReason.GPU_RENDERER.value),G.BootReason.GPU_RENDERER.value)
        self.assertEqual(B.reason("avd-create",D.CaptureError("fresh AVD creation failed"),G.BootReason.GPU_RENDERER.value),"avd-create-failed")

    def test_worker_stops_at_pre_app_failure_and_closes(self):
        guest=fake_guest()
        def fail(progress, diagnostics):
            advance(progress,"avd-create")
            raise D.CaptureError("fresh AVD creation failed")
        guest.boot.side_effect=fail
        with patch.object(I,"verify"),patch.object(D,"Guest",return_value=guest),patch.object(W,"confirm_guest_closed"): result=W.worker(Path("/test"),Path("/sdk"))
        self.assertEqual(result,{"api":35,"status":"failed","stage":"avd-create","reason_code":"avd-create-failed"})
        guest.close.assert_called_once();guest.adb.assert_not_called();guest.shell.assert_not_called()

    def test_classifier_used_only_for_early_exit(self):
        guest=fake_guest();guest.boot_diagnostics=Mock();guest.boot_diagnostics.finish.return_value=G.BootReason.GPU_RENDERER
        def fail(progress,diagnostics):
            advance(progress,"boot-completion");raise D.CaptureError("emulator exited before boot")
        guest.boot.side_effect=fail
        with patch.object(I,"verify"),patch.object(D,"Guest",return_value=guest),patch.object(W,"confirm_guest_closed"): self.assertEqual(W.worker(Path("/test"),Path("/sdk")),FAIL)
        guest.boot_diagnostics.finish.assert_called_once()
        def unrelated(progress,diagnostics):
            advance(progress,"guest-ready");raise RuntimeError("synthetic secret 123456")
        guest.boot.side_effect=unrelated
        with patch.object(I,"verify"),patch.object(D,"Guest",return_value=guest),patch.object(W,"confirm_guest_closed"): result=W.worker(Path("/test"),Path("/sdk"))
        self.assertEqual(result["reason_code"],"tool-failed");self.assertNotIn("123456",json.dumps(result))

    def test_success_requires_final_namespace_and_exit_cleanup(self):
        guest=fake_guest()
        def success(progress, diagnostics): advance(progress,"guest-ready");return "en-US"
        guest.boot.side_effect=success
        with patch.object(I,"verify"),patch.object(D,"Guest",return_value=guest),patch.object(W,"confirm_guest_closed"): self.assertEqual(W.worker(Path("/test"),Path("/sdk")),PASS)
        with patch.object(I,"verify",side_effect=[None,D.CaptureError("guest namespace contains a non-loopback route")]),patch.object(D,"Guest",return_value=guest),patch.object(W,"confirm_guest_closed"):
            result=W.worker(Path("/test"),Path("/sdk"));self.assertEqual(result["stage"],"final-isolation");self.assertEqual(result["reason_code"],"namespace-failed")
        guest.close.side_effect=RuntimeError("cleanup failed private text")
        with patch.object(I,"verify"),patch.object(D,"Guest",return_value=guest),patch.object(W,"confirm_guest_closed"): result=W.worker(Path("/test"),Path("/sdk"))
        self.assertEqual(result["stage"],"cleanup");self.assertEqual(result["reason_code"],"cleanup-failed")

    def test_strict_boot_cleanup_verifies_adb_listener_gone(self):
        guest=fake_guest()
        with patch.object(W.socket,"socket") as sock,patch.object(W.time,"sleep"):
            conn=sock.return_value.__enter__.return_value
            conn.connect_ex.side_effect=[0,errno.ECONNREFUSED]
            W.confirm_guest_closed(guest)
            self.assertEqual(conn.connect_ex.call_count,2)
            conn.connect_ex.assert_called_with(("127.0.0.1",guest.port))
        with patch.object(W.socket,"socket") as sock,patch.object(W.time,"sleep"):
            sock.return_value.__enter__.return_value.connect_ex.return_value=0
            with self.assertRaisesRegex(D.CaptureError,"guest cleanup failed"): W.confirm_guest_closed(guest)
        guest.process=Mock();guest.process.poll.return_value=None
        with patch.object(W.socket,"socket") as sock:
            with self.assertRaises(D.CaptureError): W.confirm_guest_closed(guest)
            sock.assert_not_called()

    def test_actual_boot_callback_order_and_no_app_install(self):
        with tempfile.TemporaryDirectory() as td:
            sdk=Path(td);image=sdk/"system-images/android-35/default/x86_64";image.mkdir(parents=True)
            (image/"package.xml").write_text('<localPackage path="system-images;android-35;default;x86_64"/>')
            avdm=sdk/"cmdline-tools/latest/bin/avdmanager";avdm.parent.mkdir(parents=True);avdm.touch()
            guest=fake_guest();guest.sdk=sdk;guest.api=35;guest.image="system-images;android-35;default;x86_64";guest.audio=False
            guest.emulator_bin=sdk/"emulator/emulator";guest.env={};guest.shell.side_effect=lambda *a,**_: {
                ("getprop","sys.boot_completed"):"1",("getprop","ro.product.cpu.abi"):"x86_64",("getprop","ro.build.version.sdk"):"35",
                ("getprop","persist.sys.locale"):"en-US"}.get(a,"")
            proc=Mock();proc.poll.return_value=None;diagnostic=Mock();stages=[]
            with patch.object(I,"verify"),patch.object(D.os,"access",return_value=True),patch.object(D,"run"), \
                 patch.object(D.socket,"socket"),patch.object(D.sp,"Popen",return_value=proc) as popen:
                self.assertEqual(D.Guest.boot(guest,stages.append,diagnostic),"en-US")
                self.assertEqual(stages,list(B.STAGES[B.STAGES.index("namespace-recheck"):B.STAGES.index("guest-ready")+1]))
                self.assertEqual(popen.call_args.kwargs["stderr"],D.sp.PIPE);diagnostic.assert_called_once_with(proc.stderr)
                self.assertIn("-no-audio",popen.call_args.args[0]);guest.adb.assert_not_called()
                D.Guest.boot(guest);self.assertEqual(popen.call_args.kwargs["stderr"],D.sp.DEVNULL)

    def test_boot_namespace_forwarding_no_tokens_or_aab(self):
        argv=I.command("boot",("--guest","/test","/sdk"),"net:[1]",1001,1002,{"AAB":"private","GH_TOKEN":"secret","PULSE_SERVER":"other"})
        self.assertIn("--net",argv);self.assertIn("--guest",argv)
        self.assertNotIn("private"," ".join(argv));self.assertNotIn("secret"," ".join(argv));self.assertNotIn("PULSE_SERVER"," ".join(argv))


if __name__=="__main__":unittest.main()
