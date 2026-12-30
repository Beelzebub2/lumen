"""Offline operator intake contract. Real trust providers are deliberately absent."""

from dataclasses import dataclass, field
import re
from typing import Protocol

from .contract import Request, require, validate_request
from .json_contract import digest
from .package import Package, manifest_generated_expectations


@dataclass(frozen=True)
class BuildEvidence:
    repository_id: int
    workflow_path: str
    workflow_revision: str
    source_revision: str
    source_tree: str
    run_id: int
    artifact_id: int
    artifact_sha256: str
    package_name: str
    publisher: str
    version: str
    source_on_canonical_main: bool
    configured_store_identity: bool
    source_verified: bool
    build_verified: bool
    store_only: bool


@dataclass(frozen=True)
class OperatorProfile:
    """Out-of-band trusted policy, not derived from an artifact or input file."""
    operator_sid: str = field(repr=False)
    app_id: str
    build: BuildEvidence = field(repr=False)


class LocalAuthority(Protocol):
    """Future independently qualified native authority; synthetic in all tests."""
    def exclusive(self, profile: OperatorProfile): ...
    def operator_and_paths_verified(self, profile: OperatorProfile) -> bool: ...
    def verify_build(self, profile: OperatorProfile, package: Package) -> BuildEvidence: ...


def verify_intake(profile: OperatorProfile, request: Request, package: Package, authority: LocalAuthority):
    """Call only while the injected exclusive scope is held. No network factory."""
    require(type(profile) is OperatorProfile and type(profile.operator_sid) is str and re.fullmatch(r"S-1-[0-9]+(?:-[0-9]+)+", profile.operator_sid)
            and request.app_id == profile.app_id, "operator or application identity mismatch")
    require(authority.operator_and_paths_verified(profile) is True, "operator or private paths not qualified")
    validate_request(request, package)
    manifest_generated_expectations(package)
    expected = profile.build
    require(type(expected) is BuildEvidence and type(expected.repository_id) is int and expected.repository_id == 1491809710
            and expected.workflow_path == ".github/workflows/microsoft-store.yml"
            and all(type(value) is str and re.fullmatch(r"[0-9a-f]{40}", value)
                    for value in (expected.workflow_revision, expected.source_revision, expected.source_tree))
            and type(expected.run_id) is int and expected.run_id > 0
            and type(expected.artifact_id) is int and expected.artifact_id > 0
            and all(value is True for value in (expected.source_on_canonical_main, expected.configured_store_identity,
                                                 expected.source_verified, expected.build_verified, expected.store_only)),
            "trusted Store build provenance is incomplete")
    require(expected.source_revision == request.source_sha and expected.artifact_sha256 == package.sha256
            and expected.package_name == package.name and expected.publisher == package.publisher
            and expected.version == package.version and package.name != "Example.PhoneDeskSync"
            and package.publisher != "CN=00000000-0000-0000-0000-000000000000",
            "artifact does not match pinned Store build")
    observed = authority.verify_build(profile, package)
    require(type(observed) is BuildEvidence and type(observed.repository_id) is int
            and type(observed.run_id) is int and type(observed.artifact_id) is int and observed == expected
            and all(value is True for value in (observed.source_on_canonical_main, observed.configured_store_identity,
                                                 observed.source_verified, observed.build_verified, observed.store_only)),
            "independent build evidence does not match trusted policy")
    return digest({"app": profile.app_id, "operator": profile.operator_sid,
                   "repository": str(expected.repository_id), "workflow": expected.workflow_path,
                   "workflow_revision": expected.workflow_revision, "source": expected.source_revision,
                   "tree": expected.source_tree, "run": str(expected.run_id), "artifact": str(expected.artifact_id),
                   "sha256": expected.artifact_sha256, "store_only": True})
