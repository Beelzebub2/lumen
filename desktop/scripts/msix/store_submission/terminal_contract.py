"""Pure exact terminal metadata observation; not distributed binary identity."""

from dataclasses import dataclass
from datetime import datetime
import hashlib

from .contract import (PACKAGE_GENERATED, PACKAGE_REQUEST, metadata, require, submission_id,
                       validate_shape, version_parts)
from .json_contract import digest, encode, parse
from .package import authored_minima


@dataclass(frozen=True)
class TerminalEvidence:
    app: str
    plan: str
    receipt: str
    draft: str
    identity: str
    version: str
    artifact: str
    upload: str
    operator_context: str
    metadata: str
    package_minima: str
    package_generated: str
    baseline: str

    @property
    def fingerprint(self):
        return digest(self.__dict__)


@dataclass(frozen=True)
class TerminalApproval:
    fingerprint: str
    decision: str
    expires_at: datetime
    exclusive_operation: bool


def terminal_anchor(record, app_raw):
    app = parse(app_raw)
    require(app.get("id") == record["app"] and "pendingApplicationSubmission" in app
            and app["pendingApplicationSubmission"] is None
            and digest({"name": app.get("packageIdentityName"), "publisher": app.get("publisherName")}) == record["identity"]
            and type(app.get("lastPublishedApplicationSubmission")) is dict
            and submission_id(app["lastPublishedApplicationSubmission"].get("id")) == record["draft"],
            "terminal publication identity or pending state differs")


def terminal_evidence(record, app_raw, published_raw):
    terminal_anchor(record, app_raw)
    published = parse(published_raw)
    validate_shape(published, record["draft"], "Published")
    require(hashlib.sha256(encode(metadata(published))).hexdigest() == record["metadata"],
            "published metadata differs from approved metadata")
    packages = published["applicationPackages"]
    require(type(packages) is list and len(packages) == 1 and type(packages[0]) is dict,
            "unexpected published package set")
    item = packages[0]
    version_parts(record["version"])
    require(set(item) == PACKAGE_GENERATED | PACKAGE_REQUEST and item["fileStatus"] == "Uploaded"
            and item["version"] == record["version"] and type(item["architecture"]) is str
            and item["architecture"].casefold() == "x64"
            and item["fileName"] == f'PhoneDeskSync_{record["version"]}_x64.msix',
            "published package identity differs")
    submission_id(item["id"])
    require(digest(authored_minima(item)) == record.get("package_minima"),
            "published package compatibility minima changed")
    # API documents these as arrays of strings. The exact previously verified
    # manifest expectation (including Desktop minimum OS) is binding; no
    # unknown shape, aliases or newly generated capability may be inherited.
    generated = {key: item[key] for key in ("languages", "capabilities", "targetDeviceFamilies")}
    require(all(type(values) is list and values and all(type(value) is str and value for value in values)
                and len(set(values)) == len(values) for values in generated.values()),
            "unqualified generated package metadata shape")
    require(digest(generated) == record.get("package_generated"), "published package manifest metadata changed")
    return TerminalEvidence(*(record[key] for key in ("app", "plan", "receipt", "draft", "identity", "version",
                            "artifact", "upload", "operator_context", "metadata", "package_minima", "package_generated")), digest(published))
