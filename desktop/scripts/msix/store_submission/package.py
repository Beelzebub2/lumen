"""Pure in-memory package and SAS contract; no filesystem or network access."""

from __future__ import annotations

import hashlib
import io
import re
import stat
import zipfile
from dataclasses import dataclass, field
from datetime import date, datetime, timezone
from urllib.parse import parse_qsl, urlsplit
from xml.etree import ElementTree

from .json_contract import ContractError

# Single Put Blob is limited to 64 MiB with the older documented Store SAS
# version. Enforce the complete ZIP limit before creating a draft.
MAX_UPLOAD_ARCHIVE = 64 * 1024 * 1024
MAX_MSIX = MAX_UPLOAD_ARCHIVE
MAX_MANIFEST = 256 * 1024
IDENTITY_NS = "{http://schemas.microsoft.com/appx/manifest/foundation/windows10}"
_RESCAP_NS = "{http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities}"
_SHA = re.compile(r"[0-9a-f]{64}\Z")
_VERSION = re.compile(r"(?:0|[1-9][0-9]{0,4})(?:\.(?:0|[1-9][0-9]{0,4})){3}\Z")
_STORAGE_HOST = re.compile(r"[a-z0-9]{3,24}\.blob\.core\.windows\.net\Z")
_SAS_REQUIRED = frozenset({"sv", "sr", "sig", "se", "sp"})
_SAS_ALLOWED = _SAS_REQUIRED | {"st", "spr"}
_STORAGE_PATH = re.compile(r"/ingestion/[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}\Z")


def version_parts(value):
    if type(value) is not str or not _VERSION.fullmatch(value):
        raise ContractError("invalid package version")
    parts = tuple(map(int, value.split(".")))
    if any(v > 65535 for v in parts) or parts[3] != 0:
        raise ContractError("unsupported Store package version")
    return parts


@dataclass(frozen=True)
class Package:
    filename: str
    version: str
    name: str
    publisher: str
    sha256: str
    content: bytes = field(repr=False)


def verify_package(package: Package):
    version_parts(package.version)
    expected_name = f"PhoneDeskSync_{package.version}_x64.msix"
    if package.filename != expected_name or type(package.sha256) is not str or not _SHA.fullmatch(package.sha256):
        raise ContractError("invalid artifact identity or checksum")
    if type(package.content) is not bytes or not 0 < len(package.content) <= MAX_MSIX:
        raise ContractError("package size limit exceeded")
    if hashlib.sha256(package.content).hexdigest() != package.sha256:
        raise ContractError("package checksum mismatch")
    try:
        with zipfile.ZipFile(io.BytesIO(package.content)) as archive:
            members = archive.infolist()
            if len(members) > 10_000:
                raise ContractError("package member limit exceeded")
            seen = set()
            for item in members:
                name = item.filename
                if (item.orig_filename != name or not name or name.startswith("/") or "\\" in name or ":" in name or
                    "\x00" in name or any(part in ("", ".", "..") for part in name.rstrip("/").split("/")) or
                    name.rstrip("/").casefold() in seen or stat.S_IFMT(item.external_attr >> 16) not in (0, stat.S_IFREG, stat.S_IFDIR)):
                    raise ContractError("unsafe package member")
                seen.add(name.rstrip("/").casefold())
            manifest = archive.getinfo("AppxManifest.xml")
            if manifest.file_size > MAX_MANIFEST:
                raise ContractError("package manifest limit exceeded")
            with archive.open(manifest) as stream:
                raw = stream.read(MAX_MANIFEST + 1)
            if len(raw) > MAX_MANIFEST:
                raise ContractError("package manifest limit exceeded")
            text = raw.decode("utf-8", "strict")
    except ContractError:
        raise
    except (KeyError, UnicodeError, zipfile.BadZipFile, RuntimeError, OSError):
        raise ContractError("invalid package manifest") from None
    if "<!DOCTYPE" in text.upper() or "<!ENTITY" in text.upper():
        raise ContractError("unsafe package manifest")
    try:
        root = ElementTree.fromstring(text)
        identities = root.findall(IDENTITY_NS + "Identity")
    except ElementTree.ParseError:
        raise ContractError("invalid package manifest") from None
    if root.tag != IDENTITY_NS + "Package" or len(identities) != 1:
        raise ContractError("invalid package identity")
    expected = {"Name": package.name, "Publisher": package.publisher,
                "Version": package.version, "ProcessorArchitecture": "x64"}
    if not package.name or not package.publisher or any(
        identities[0].get(k) != v for k, v in expected.items()
    ):
        raise ContractError("package identity mismatch")

    return root


def authored_minima(item):
    """The two documented writable package compatibility fields, unmodified."""
    if (type(item.get("minimumDirectXVersion")) is not str
            or item["minimumDirectXVersion"] not in {"None", "DirectX93", "DirectX100"}
            or type(item.get("minimumSystemRam")) is not str
            or item["minimumSystemRam"] not in {"None", "Memory2GB"}):
        raise ContractError("unsupported package compatibility minima")
    return {key: item[key] for key in ("minimumDirectXVersion", "minimumSystemRam")}


def _single_manifest_child(root, parent_tag, child_tag, keys):
    parents = root.findall(IDENTITY_NS + parent_tag)
    if len(parents) != 1 or len(parents[0]) != 1 or parents[0][0].tag != child_tag:
        raise ContractError("unqualified package manifest compatibility shape")
    item = parents[0][0]
    if set(item.attrib) != keys or len(item):
        raise ContractError("unqualified package manifest compatibility attributes")
    return item.attrib


def manifest_generated_expectations(package: Package):
    """Narrow exact supported desktop manifest/API generated metadata contract.

    Microsoft's documented device-family response includes the minimum OS
    version. Do not equate bare family names or unknown capability aliases.
    """
    root = verify_package(package)
    resource = _single_manifest_child(root, "Resources", IDENTITY_NS + "Resource", {"Language"})
    dependency = _single_manifest_child(root, "Dependencies", IDENTITY_NS + "TargetDeviceFamily",
                                        {"Name", "MinVersion", "MaxVersionTested"})
    capability = _single_manifest_child(root, "Capabilities", _RESCAP_NS + "Capability", {"Name"})
    if (resource["Language"] != "en-US" or dependency["Name"] != "Windows.Desktop"
            or capability["Name"] != "runFullTrust" or version_parts(dependency["MinVersion"]) < (10, 0, 0, 0)
            or version_parts(dependency["MaxVersionTested"]) < version_parts(dependency["MinVersion"])):
        raise ContractError("unqualified desktop manifest compatibility declarations")
    applications = root.findall(IDENTITY_NS + "Applications")
    if (len(applications) != 1 or len(applications[0]) != 1
            or applications[0][0].tag != IDENTITY_NS + "Application"
            or applications[0][0].get("EntryPoint") != "Windows.FullTrustApplication"):
        raise ContractError("unqualified full-trust desktop application")
    return {"languages": [resource["Language"]], "capabilities": [capability["Name"]],
            "targetDeviceFamilies": [dependency["Name"] + " min version " + dependency["MinVersion"]]}


def upload_zip(package: Package) -> bytes:
    verify_package(package)
    output = io.BytesIO()
    # MSIX already uses compression. A fixed ZIP entry avoids extra files and
    # gives a deterministic archive hash for the operation receipt.
    with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_STORED) as archive:
        entry = zipfile.ZipInfo(package.filename, date_time=(1980, 1, 1, 0, 0, 0))
        entry.external_attr = 0o100600 << 16
        archive.writestr(entry, package.content)
    result = output.getvalue()
    if len(result) > MAX_UPLOAD_ARCHIVE:
        raise ContractError("upload archive exceeds qualified single-PUT limit")
    return result


def validate_sas(value: str, now: datetime):
    try:
        if type(value) is not str or any(c.isspace() or ord(c) < 32 or ord(c) == 127 for c in value):
            raise ContractError("invalid upload destination")
        parts = urlsplit(value)
        if (len(value) > 4096 or parts.scheme != "https" or not parts.hostname or
            not _STORAGE_HOST.fullmatch(parts.hostname) or parts.netloc != parts.hostname or
            parts.fragment or not _STORAGE_PATH.fullmatch(parts.path)):
            raise ContractError("unexpected upload destination")
        pairs = parse_qsl(parts.query, keep_blank_values=True, strict_parsing=True, max_num_fields=20, errors="strict")
        query = dict(pairs)
        if len(query) != len(pairs) or not _SAS_REQUIRED <= set(query) <= _SAS_ALLOWED:
            raise ContractError("invalid or unqualified upload authorization fields")
        if any(c.isspace() or ord(c) < 32 or ord(c) == 127 for v in query.values() for c in v):
            raise ContractError("invalid upload authorization")
        # rw is the required exact blob read/write scope. Microsoft's Store
        # submission example uses rwl; accept that documented legacy shape
        # without performing any list operation. Reject extra/repeated scopes.
        if (query["sr"] != "b" or not query["sig"] or query.get("spr", "https") != "https" or
            query["sp"] not in {"rw", "rwl"}):
            raise ContractError("unexpected upload authorization scope")
        if not re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", query["sv"]):
            raise ContractError("invalid upload authorization version")
        date.fromisoformat(query["sv"])
        expiry = datetime.fromisoformat(query["se"].replace("Z", "+00:00"))
        if expiry.tzinfo is None or now.tzinfo is None or expiry <= now.astimezone(timezone.utc):
            raise ContractError("upload authorization expired")
        if "st" in query:
            start = datetime.fromisoformat(query["st"].replace("Z", "+00:00"))
            if start.tzinfo is None or start > now or start >= expiry:
                raise ContractError("upload authorization not yet valid")
    except ContractError:
        raise
    except (TypeError, ValueError, AttributeError):
        raise ContractError("invalid upload authorization") from None
