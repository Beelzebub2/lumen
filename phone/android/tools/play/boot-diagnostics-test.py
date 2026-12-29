#!/usr/bin/env python3
"""Synthetic classifier tests; no emulator or host device access."""
import importlib
import io
import threading
import time
import unittest
from contextlib import redirect_stdout, redirect_stderr

D = importlib.import_module("boot-diagnostics")
R = D.BootReason


class Chunks:
    """Very small nonaligned reads; mimics pipe fragmentation."""
    def __init__(self, data, size=7):
        self.source = io.BytesIO(data)
        self.size = size
        self.count = 0

    def read(self, size):
        self.count += 1
        return self.source.read(min(size, self.size))


class Diagnostics(unittest.TestCase):
    def test_exact_fatal_patterns(self):
        cases = {
            b"ERROR | Invalid GPU mode: arbitrary-private-value": R.GPU_RENDERER,
            b"PANIC: GPU emulation mode swiftshader_indirect is unsupported": R.GPU_RENDERER,
            b"ERROR | Failed to initialize KVM: Permission denied": R.KVM_INIT,
            b"Could not access KVM kernel module: Permission denied": R.KVM_INIT,
            b"qt: error while loading shared libraries: libX11.so: cannot open shared object file: No such file or directory": R.MISSING_LIBRARY,
            b"ERROR | No space left on device": R.DISK_SPACE,
            b"PANIC: Broken AVD system path. Check your ANDROID_SDK_ROOT value": R.SDK_ABI,
            b"PANIC: Missing emulator engine program for x86_64 CPU": R.SDK_ABI,
            b"ERROR | Could not bind host port: Address already in use": R.PORT_BIND,
            b"ERROR | Unable to open control console on port 5554": R.PORT_BIND,
        }
        for line, expected in cases.items():
            with self.subTest(expected=expected):
                self.assertEqual(D.start(Chunks(line)).finish(), expected)

    def test_warning_deprecation_and_unknown_do_not_become_fatal(self):
        cases = [b"WARNING | Invalid GPU mode: legacy deprecated", b"WARN: failed to initialize KVM",
                 b"INFO | Could not access KVM kernel module, attempting setup", b"WARNING | Could not open libX11.so",
                 b"WARNING | No space left on device", b"WARNING: gpu emulation mode is unsupported",
                 b"Deprecated renderer status: Invalid GPU mode", b"qemu-system-x86_64: warning: Failed to initialize KVM",
                 b"[2026-01-01] WARNING | Invalid GPU mode", b"ERROR | unrelated failure private text"]
        for line in cases:
            with self.subTest(line=line):
                self.assertIsNone(D.start(io.BytesIO(line)).finish())

    def test_reads_all_chunks_keeps_first_match_and_never_prints_payload(self):
        secret = b"PRIVATE-SYNTHETIC-SECRET-DO-NOT-OUTPUT"
        stream = Chunks(secret + b"\rWARNING | failed to initialize KVM\r\nERROR | No space left on device\n"
                        + secret + b"\nERROR | Invalid GPU mode\n" + b"x" * (D.MAX_LINE * 5), size=31)
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            result = D.start(stream).finish()
        self.assertEqual(result, R.DISK_SPACE)
        self.assertEqual(stream.source.tell(), len(stream.source.getvalue()))
        self.assertEqual(out.getvalue() + err.getvalue(), "")
        self.assertNotIn(secret.decode(), result.value)

    def test_overlong_line_discarded_next_line_detected(self):
        stream = io.BytesIO(b"WARNING | " + b"x" * (D.MAX_LINE * 3) + b"ERROR | Invalid GPU mode\n"
                            b"ERROR | No space left on device\n")
        self.assertEqual(D.start(stream).finish(), R.DISK_SPACE)

    def test_finish_is_bounded_even_if_pipe_never_eofs(self):
        release = threading.Event()
        class BlockingPipe:
            def read(self, _):
                release.wait(5)
                return b""
        reader = D.start(BlockingPipe())
        try:
            before = time.monotonic()
            self.assertIsNone(reader.finish())
            self.assertLess(time.monotonic() - before, D.JOIN_SECONDS + 1)
        finally:
            release.set()
            reader.finish()

    def test_reader_failure_and_empty_are_unknown_to_caller(self):
        class BrokenPipe:
            def read(self, _):
                raise OSError("private exception text")
        self.assertIsNone(D.start(BrokenPipe()).finish())
        self.assertIsNone(D.start(io.BytesIO()).finish())
        self.assertEqual(R.UNKNOWN.value, "emulator_exit_unknown")


if __name__ == "__main__":
    unittest.main()
