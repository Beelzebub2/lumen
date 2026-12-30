"""Offline-testable Store publication sequence; no live transport or CLI entry point.

The supplied transport and one-use fence are abstract interfaces. Production
activation is intentionally absent. Exact IDs prevent cross-draft replacement;
the API has no documented CAS for same-draft writes, so exclusive operation
must be independently established before a future implementation is enabled.
"""

from __future__ import annotations

import hashlib
from dataclasses import dataclass, field
from datetime import datetime, timedelta, timezone
from typing import Protocol, Callable

from .contract import (
    Plan, Request, app_state, assert_clone, assert_plan_integrity, assert_result, create_plan,
    require, submission_id, validate_request,
)
from .json_contract import ContractError, digest, equal, parse
from .package import Package, upload_zip, validate_sas

LEASE = timedelta(minutes=15)
COMMIT_STATES = frozenset({
    "CommitStarted", "CommitFailed", "PreProcessing", "Certification",
    "CertificationFailed", "Release", "PublishFailed", "Published",
    "PendingPublication", "Publishing", "PreProcessingFailed", "ReleaseFailed", "Canceled",
})


class Transport(Protocol):
    """Mock-injected direct API surface. Deliberately no DELETE or ID discovery."""

    def get_application(self, app_id: str) -> bytes: ...
    def get_submission(self, app_id: str, submission_id: str) -> bytes: ...
    def create_submission(self, app_id: str) -> bytes: ...
    def update_submission(self, app_id: str, submission_id: str, body: bytes) -> bytes: ...
    def upload(self, sas: str, archive: bytes) -> None: ...
    def read_upload(self, sas: str, max_bytes: int) -> bytes: ...
    def get_status(self, app_id: str, submission_id: str) -> bytes: ...
    def commit_submission(self, app_id: str, submission_id: str) -> None: ...


class Fence(Protocol):
    """Atomic one-use claim; real operation storage must be durable/private.

    Live authorization and exclusive-writer guarantees are external to this interface.
    """

    def consume_draft(self, approval: Approval, plan: Plan) -> bool: ...
    def register_receipt(self, receipt: Receipt) -> bool: ...
    def consume_certification(self, approval: CertificationApproval, receipt: Receipt) -> bool: ...


@dataclass(frozen=True)
class Approval:
    fingerprint: str
    expires_at: datetime
    exclusive_operation: bool


@dataclass(frozen=True)
class Receipt:
    plan: Plan = field(repr=False)
    draft_id: str = field(repr=False)
    snapshot_sha256: str
    upload_sha256: str
    upload_size: int
    expires_at: datetime
    publish_mode: str
    fingerprint: str


@dataclass(frozen=True)
class CertificationApproval:
    fingerprint: str
    publish_mode: str
    expires_at: datetime
    exclusive_operation: bool


def _safe_call(operation, *args):
    try:
        return operation(*args)
    except Exception:
        # Never echo HTTP response bodies, SAS, token or account details.
        # Unknown write outcome is a hold, not an automatic retry.
        raise ContractError("transport operation failed or outcome is uncertain") from None


def _now(clock):
    now = clock()
    require(isinstance(now, datetime) and now.tzinfo is not None, "invalid operation clock")
    return now.astimezone(timezone.utc)


def _approval(approval, fingerprint, clock):
    now = _now(clock)
    require(approval.exclusive_operation is True and approval.fingerprint == fingerprint
            and isinstance(approval.expires_at, datetime) and approval.expires_at.tzinfo is not None
            and now < approval.expires_at <= now + LEASE, "exact unexpired exclusive approval required")
    return now


def prepare(transport: Transport, package: Package, request: Request):
    """Read-only plan; no draft mutation or approval inferred."""
    validate_request(request, package)
    app_raw = _safe_call(transport.get_application, request.app_id)
    published_id = app_state(parse(app_raw), request, package)
    published = _safe_call(transport.get_submission, request.app_id, published_id)
    return create_plan(app_raw, published, package, request)


def _anchor(transport, plan, draft_id):
    app = parse(_safe_call(transport.get_application, plan.request.app_id))
    app_state(app, plan.request, plan.package, draft_id, plan.published_id)
    published = parse(_safe_call(transport.get_submission, plan.request.app_id, plan.published_id))
    require(digest(published) == plan.baseline_sha256, "published snapshot changed")


def _exact_draft(transport, plan, draft_id, snapshot):
    _anchor(transport, plan, draft_id)
    raw = _safe_call(transport.get_submission, plan.request.app_id, draft_id)
    require(equal(parse(raw), snapshot), "draft changed between operations")
    return raw


def _verify_upload(transport, sas, size, checksum):
    content = _safe_call(transport.read_upload, sas, size)
    require(type(content) is bytes and len(content) == size
            and hashlib.sha256(content).hexdigest() == checksum, "upload readback mismatch")


def _receipt_hash(plan, draft_id, snapshot_hash, upload_hash, size, expiry, publish_mode):
    return digest({"plan": plan.plan_sha256, "draft": draft_id, "snapshot": snapshot_hash,
                   "upload": upload_hash, "size": str(size), "expires": expiry.isoformat(),
                   "publishMode": publish_mode})


def execute_draft(transport: Transport, fence: Fence, approved_plan: Plan, approval: Approval,
                  clock: Callable[[], datetime]):
    """Create/update/upload one new draft only. Never commit or delete anything."""
    _approval(approval, approved_plan.plan_sha256, clock)
    assert_plan_integrity(approved_plan)
    plan = prepare(transport, approved_plan.package, approved_plan.request)
    require(plan.plan_sha256 == approved_plan.plan_sha256 and plan.baseline == approved_plan.baseline
            and plan.expected_body == approved_plan.expected_body, "approved plan or published snapshot changed")
    archive = upload_zip(plan.package)
    archive_hash = hashlib.sha256(archive).hexdigest()
    _approval(approval, plan.plan_sha256, clock)
    _anchor(transport, plan, None)
    _approval(approval, plan.plan_sha256, clock)
    require(_safe_call(fence.consume_draft, approval, plan) is True, "draft operation already consumed")
    # Reads and a durable fence may block. Do not start a mutation under an
    # expired approval, even when the approval was valid before the call.
    _approval(approval, plan.plan_sha256, clock)
    created_raw = _safe_call(transport.create_submission, plan.request.app_id)
    draft_id = submission_id(parse(created_raw).get("id"))
    require(draft_id != plan.published_id, "create returned published submission identity")
    draft = assert_clone(plan, created_raw, draft_id)
    sas = draft["fileUploadUrl"]
    validate_sas(sas, _approval(approval, plan.plan_sha256, clock))
    _exact_draft(transport, plan, draft_id, draft)
    _approval(approval, plan.plan_sha256, clock)

    updated_raw = _safe_call(transport.update_submission, plan.request.app_id, draft_id, plan.expected_body)
    updated = assert_result(plan, updated_raw, draft_id)
    require(updated["fileUploadUrl"] == sas and updated["friendlyName"] == draft["friendlyName"],
            "draft upload destination or identity changed")
    _exact_draft(transport, plan, draft_id, updated)
    validate_sas(sas, _approval(approval, plan.plan_sha256, clock))
    _approval(approval, plan.plan_sha256, clock)
    _safe_call(transport.upload, sas, archive)
    validate_sas(sas, _approval(approval, plan.plan_sha256, clock))
    _verify_upload(transport, sas, len(archive), archive_hash)
    final_raw = _exact_draft(transport, plan, draft_id, updated)
    final = assert_result(plan, final_raw, draft_id)
    now = _approval(approval, plan.plan_sha256, clock)
    validate_sas(sas, now)
    expiry = min(approval.expires_at, now + LEASE)
    snapshot_hash = digest(final)
    publish_mode = final["targetPublishMode"]
    fingerprint = _receipt_hash(plan, draft_id, snapshot_hash, archive_hash, len(archive), expiry, publish_mode)
    validate_sas(sas, _approval(approval, plan.plan_sha256, clock))
    _approval(approval, plan.plan_sha256, clock)
    receipt = Receipt(plan, draft_id, snapshot_hash, archive_hash, len(archive), expiry, publish_mode, fingerprint)
    require(_safe_call(fence.register_receipt, receipt) is True, "draft receipt could not be registered")
    now = _approval(approval, plan.plan_sha256, clock)
    validate_sas(sas, now)
    require(now < expiry, "draft receipt expired during registration")
    return receipt


def _status(transport, plan, draft_id):
    result = parse(_safe_call(transport.get_status, plan.request.app_id, draft_id))
    status = result.get("status")
    require(type(status) is str, "unknown submission status")
    return status


def _certification_deadline(receipt, approval, clock):
    now = _approval(approval, receipt.fingerprint, clock)
    require(isinstance(receipt.expires_at, datetime) and receipt.expires_at.tzinfo is not None
            and now < receipt.expires_at, "draft receipt expired")
    return now


def certify(transport: Transport, fence: Fence, receipt: Receipt,
            approval: CertificationApproval, clock: Callable[[], datetime]):
    """Separate explicitly approved simulated certification boundary.

    No real transport is provided. A future implementation needs a private,
    authenticated receipt/fence and exclusive operation; this is not CAS.
    """
    _certification_deadline(receipt, approval, clock)
    plan = receipt.plan
    assert_plan_integrity(plan)
    require(approval.publish_mode == receipt.publish_mode, "publication mode was not approved")
    expected = _receipt_hash(plan, receipt.draft_id, receipt.snapshot_sha256, receipt.upload_sha256,
                             receipt.upload_size, receipt.expires_at, receipt.publish_mode)
    require(expected == receipt.fingerprint, "draft receipt fingerprint mismatch")
    _anchor(transport, plan, receipt.draft_id)
    raw = _safe_call(transport.get_submission, plan.request.app_id, receipt.draft_id)
    draft = assert_result(plan, raw, receipt.draft_id)
    require(digest(draft) == receipt.snapshot_sha256 and draft["targetPublishMode"] == receipt.publish_mode,
            "approved draft snapshot changed")
    sas = draft["fileUploadUrl"]
    validate_sas(sas, _certification_deadline(receipt, approval, clock))
    _certification_deadline(receipt, approval, clock)
    _verify_upload(transport, sas, receipt.upload_size, receipt.upload_sha256)
    _exact_draft(transport, plan, receipt.draft_id, draft)
    require(_status(transport, plan, receipt.draft_id) == "PendingCommit", "draft not ready for certification")
    _certification_deadline(receipt, approval, clock)
    require(_safe_call(fence.consume_certification, approval, receipt) is True, "unknown or consumed certification receipt")
    validate_sas(sas, _certification_deadline(receipt, approval, clock))
    _certification_deadline(receipt, approval, clock)
    try:
        transport.commit_submission(plan.request.app_id, receipt.draft_id)
    except Exception:
        # Ambiguous commit is never replayed. A verified status may establish
        # progress, otherwise the consumed operation is held for manual review.
        pass
    status = _status(transport, plan, receipt.draft_id)
    require(status in COMMIT_STATES, "certification outcome is uncertain; do not retry")
    return status
