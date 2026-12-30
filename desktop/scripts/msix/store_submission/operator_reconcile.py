"""Synthetic-only explicit terminal reconciliation, no Store writes."""

from dataclasses import dataclass, field
from datetime import datetime
import hashlib
import secrets

from .contract import require
from .json_contract import digest
from .package import manifest_generated_expectations, upload_zip
from .state_machine import LEASE, _now, _safe_call
from .terminal_contract import TerminalApproval, terminal_anchor, terminal_evidence


@dataclass(frozen=True)
class TerminalChallenge:
    phase: str
    app_id: str
    draft_id: str
    version: str
    source: str
    artifact: str
    upload: str
    metadata: str
    package_minima: str
    package_generated: str
    published_baseline: str
    receipt: str
    fingerprint: str
    deadline: datetime
    challenge: str
    limitation: str = field(default="Published metadata observed; not distributed binary identity.")


def verify_prior_artifact(record, identity, request, package):
    archive = upload_zip(package)
    require(record["operator_context"] == identity and record["app"] == request.app_id
            and record["source"] == request.source_sha and record["artifact"] == package.sha256
            and record["identity"] == digest({"name": package.name, "publisher": package.publisher})
            and record["version"] == package.version and record["locale"] == request.locale
            and record["notes_sha256"] == hashlib.sha256(request.notes.encode("utf-8")).hexdigest()
            and record["upload"] == hashlib.sha256(archive).hexdigest() and record["upload_size"] == len(archive)
            and record.get("package_generated") == digest(manifest_generated_expectations(package)),
            "prior approved artifact, operator or uploaded archive binding differs")


def read_terminal(transport, record):
    app = _safe_call(transport.get_application, record["app"])
    # Never ask for arbitrary history, pending draft or an unobserved ID.
    terminal_anchor(record, app)
    published = _safe_call(transport.get_submission, record["app"], record["draft"])
    evidence = terminal_evidence(record, app, published)
    terminal_anchor(record, _safe_call(transport.get_application, record["app"]))
    return evidence


def reconcile(session, request, package, receipt_fingerprint, identity, decision_type):
    record = session.fence.reconciliation_candidate(request.app_id, receipt_fingerprint)
    verify_prior_artifact(record, identity, request, package)
    # Normal transport only permits the observed published ID. This function
    # calls reads only; it has no mutation or discovery path.
    transport = session.factory(session.profile, None)
    evidence = read_terminal(transport, record)
    deadline = _now(session.clock) + LEASE
    fingerprint = evidence.fingerprint
    key = digest({"phase": "terminal-reconciliation", "fingerprint": fingerprint, "authority": identity,
                  "expires": deadline.isoformat(), "nonce": secrets.token_hex(32)})
    challenge = TerminalChallenge("terminal-reconciliation", evidence.app, evidence.draft, evidence.version,
                                  record["source"], evidence.artifact, evidence.upload, evidence.metadata,
                                  evidence.package_minima, evidence.package_generated, evidence.baseline, evidence.receipt, fingerprint, deadline, key)
    result = session.confirm(challenge)
    require(type(result) is decision_type and result.phase == challenge.phase and result.challenge == key
            and result.confirmed is True and _now(session.clock) < deadline,
            "explicit exact terminal challenge not approved")
    require(session.authority.operator_and_paths_verified(session.profile) is True,
            "operator or private paths changed before reconciliation")
    require(_now(session.clock) < deadline, "terminal approval expired")
    reread = read_terminal(transport, record)
    require(reread == evidence and _now(session.clock) < deadline,
            "terminal evidence changed or approval expired")
    # A slow final authority check must not allow expired approval into SQLite.
    require(session.authority.operator_and_paths_verified(session.profile) is True
            and _now(session.clock) < deadline, "terminal authority or deadline changed")
    approval = TerminalApproval(fingerprint, key, deadline, True)
    require(session.fence.record_reconciliation(evidence, reread, approval) is True,
            "terminal reconciliation not recorded")
    return "terminal-reconciled-new-exact-plan-required"
