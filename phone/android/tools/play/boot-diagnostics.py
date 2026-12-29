#!/usr/bin/env python3
"""Bounded, redacted emulator stderr classifier. Never writes or returns stderr.

Use the returned reader only when the emulator exits unexpectedly during boot.
`finish()` returns a fixed reason code or None; map None to UNKNOWN for early exit.
"""
from enum import Enum
import re
import threading


class BootReason(str, Enum):
    GPU_RENDERER = "emulator_gpu_renderer_failed"
    KVM_INIT = "emulator_kvm_initialization_failed"
    MISSING_LIBRARY = "emulator_missing_library"
    DISK_SPACE = "emulator_disk_space_failed"
    SDK_ABI = "emulator_sdk_abi_incompatible"
    PORT_BIND = "emulator_port_bind_failed"
    UNKNOWN = "emulator_exit_unknown"


READ_SIZE = 4096
MAX_LINE = 4096
JOIN_SECONDS = 0.5

# A warning/deprecation is not evidence that the emulator exited for that reason.
NON_FATAL = re.compile(rb"^\s*(?:[\w./-]+:\s*|\[[^]\r\n]{1,60}\]\s*)?(?:warning|warn|info|debug|verbose|notice|user_info|deprecated|deprecation)\s*(?:[|:]|\b)", re.I)
FATAL = re.compile(rb"(?:^|\b)(?:error|fatal|panic)\s*[:|]", re.I)


def rx(pattern):
    return re.compile(pattern, re.I)


# Explicit failures (including known loader/engine diagnostics without a log level).
EXPLICIT = (
    (BootReason.GPU_RENDERER, rx(rb"\b(?:invalid|unknown|unsupported) (?:gpu (?:emulation )?mode|gpu renderer|gpu backend|graphics backend)\b")),
    (BootReason.GPU_RENDERER, rx(rb"\bgpu emulation mode\b.{0,160}\b(?:is not supported|is unsupported|not recognized)\b")),
    (BootReason.KVM_INIT, rx(rb"\b(?:failed|unable) to (?:initialize|initialise|open|access) kvm\b|\bcould not access kvm kernel module\b")),
    (BootReason.KVM_INIT, rx(rb"\bx86(?:_64)? emulation currently requires hardware acceleration\b|\bkvm acceleration (?:is )?(?:not available|not supported)\b")),
    (BootReason.MISSING_LIBRARY, rx(rb"\berror while loading shared libraries:\s*\S+.*\bcannot open shared object file\b")),
    (BootReason.DISK_SPACE, rx(rb"\b(?:not enough|insufficient) (?:disk )?space to (?:run|create|start)\b.{0,120}\b(?:avd|userdata|partition)\b")),
    (BootReason.SDK_ABI, rx(rb"\b(?:broken|missing|invalid) avd system path\b|\bmissing emulator engine program for\b|\bunsupported guest cpu architecture\b")),
    (BootReason.PORT_BIND, rx(rb"\b(?:failed|unable) to bind\b.{0,240}\baddress already in use\b|\bcould not bind\b.{0,240}\baddress already in use\b")),
)
# More generic errors are only usable when emitted with an error/fatal/panic tag.
TAGGED = (
    (BootReason.GPU_RENDERER, rx(rb"\b(?:failed|unable|could not) to (?:initialize|initialise|start|create)\b.{0,100}\b(?:gpu renderer|graphics renderer|emulated framebuffer|egl context|graphics backend|swiftshader|lavapipe|angle)\b")),
    (BootReason.KVM_INIT, rx(rb"\bkvm\b.{0,180}\b(?:permission denied|not available|unavailable|not found|failed|not supported|initiali[sz]ation)\b|\b(?:permission denied|failed to open)\b.{0,80}/dev/kvm\b")),
    (BootReason.MISSING_LIBRARY, rx(rb"\b(?:cannot|could not|failed to) (?:load|open)\b.{0,120}\b(?:shared library|shared object|lib[\w.+-]+\.so(?:\.\d+)*)\b")),
    (BootReason.DISK_SPACE, rx(rb"\bno space left on device\b|\b(?:not enough|insufficient) (?:free )?disk space\b")),
    (BootReason.SDK_ABI, rx(rb"\b(?:unsupported|incompatible|unknown) (?:system image|guest abi|guest architecture|cpu architecture|abi)\b|\b(?:system image|guest abi|guest architecture)\b.{0,120}\b(?:incompatible|unsupported|not found|missing)\b")),
    (BootReason.PORT_BIND, rx(rb"\b(?:failed|unable|could not) to (?:bind|listen on|open)\b.{0,160}\b(?:port|socket|control console)\b|\baddress already in use\b")),
)


def classify_line(line):
    """Return only a fixed enum, never source text. Input is a bounded byte line."""
    line = bytes(line[:MAX_LINE]).strip()
    if NON_FATAL.search(line):
        return None
    for reason, pattern in EXPLICIT:
        if pattern.search(line):
            return reason
    if FATAL.search(line):
        for reason, pattern in TAGGED:
            if pattern.search(line):
                return reason
    return None


class StderrDiagnostic:
    def __init__(self, pipe):
        self._pipe = pipe
        self._reason = None
        self._lock = threading.Lock()
        self._thread = threading.Thread(target=self._drain, daemon=True, name="pds-boot-diagnostic")
        self._thread.start()

    def _record(self, line):
        reason = classify_line(line)
        if reason is not None:
            with self._lock:
                if self._reason is None:
                    self._reason = reason

    def _drain(self):
        # Per-line prefix only. If a line is overlong discard its tail until a newline;
        # do not accidentally interpret a raw payload fragment as the next message.
        line = bytearray()
        overlong = False
        try:
            read = getattr(self._pipe, "read1", self._pipe.read)
            while chunk := read(READ_SIZE):
                # CR-delimited diagnostic lines are common in terminal progress output.
                for part in re.split(rb"([\r\n])", chunk):
                    if part in (b"\r", b"\n"):
                        if not overlong:
                            self._record(line)
                        line.clear(); overlong = False
                    elif not overlong:
                        if len(line) + len(part) > MAX_LINE:
                            line.clear(); overlong = True
                        else:
                            line.extend(part)
            if line and not overlong:
                self._record(line)
        except Exception:
            # Reader failure is ordinary missing evidence. Never expose exception text.
            pass
        finally:
            line.clear()

    def finish(self):
        """Bounded wait; may return None if no known fatal message was observed.

        Caller owns pipe/process lifecycle; do not close a PIPE from another thread
        while a blocking read may hold its internal lock. The daemon drains until EOF.
        """
        self._thread.join(JOIN_SECONDS)
        with self._lock:
            return self._reason


def start(pipe):
    """Begin draining a binary process stderr PIPE immediately."""
    return StderrDiagnostic(pipe)
