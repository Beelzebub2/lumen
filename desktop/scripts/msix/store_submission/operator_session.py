"""Synthetic-only operator orchestration; no executable, real authority or network factory."""

from dataclasses import dataclass, field, replace
from datetime import datetime
import secrets
from typing import Callable

from .contract import require
from .json_contract import digest, parse
from .operator_plan import verify_intake
from .operator_rehydrate import precheck_receipt, rehydrate
from .operator_reconcile import reconcile
from .state_machine import Approval, CertificationApproval, LEASE, _now, prepare, execute_draft, certify


@dataclass(frozen=True)
class Challenge:
    phase: str
    app_id: str
    source: str
    artifact: str
    version: str
    locale: str
    fingerprint: str
    mode: str
    deadline: datetime
    challenge: str
    draft_id: str | None = field(default=None, repr=False)
    notes: str = field(default="", repr=False)


@dataclass(frozen=True)
class Decision:
    phase: str
    challenge: str
    confirmed: bool


class OperatorSession:
    """Only a trusted injected authority may implement lock, verification and confirmation.

    This is transport-agnostic source, not a way to acquire credentials or make
    live requests. No default providers or unattended approval mode exist.
    """
    def __init__(self, profile, authority, fence, transport_factory: Callable,
                 confirm: Callable[[Challenge], Decision], clock):
        self.profile, self.authority, self.fence = profile, authority, fence
        self.factory, self.confirm, self.clock = transport_factory, confirm, clock

    def _approve(self, phase, plan, identity, deadline, receipt=None):
        now = _now(self.clock)
        require(now < deadline <= now + LEASE, "operator challenge expired")
        fingerprint = receipt.fingerprint if receipt else plan.plan_sha256
        mode = receipt.publish_mode if receipt else parse(plan.expected_metadata)["targetPublishMode"]
        # Each displayed challenge is one fresh attempt, even if a previous
        # confirmation failed before the durable fence and every input/time is
        # unchanged. The nonce never alters the durable plan or receipt.
        key = digest({"phase": phase, "fingerprint": fingerprint, "authority": identity,
                      "expires": deadline.isoformat(), "mode": mode, "nonce": secrets.token_hex(32)})
        challenge = Challenge(phase, plan.request.app_id, plan.request.source_sha, plan.package.sha256,
                              plan.package.version, plan.request.locale, fingerprint, mode, deadline,
                              key, receipt.draft_id if receipt else None, plan.request.notes)
        result = self.confirm(challenge)
        require(type(result) is Decision and result.phase == phase and result.challenge == key
                and result.confirmed is True and _now(self.clock) < deadline,
                "explicit exact operator challenge not approved")
        require(self.authority.operator_and_paths_verified(self.profile) is True,
                "operator or private paths changed before approval")
        require(_now(self.clock) < deadline, "operator challenge expired")
        return deadline, mode

    def draft(self, request, package):
        with self.authority.exclusive(self.profile) as locked:
            require(locked is True, "exclusive local operator lock unavailable")
            identity = verify_intake(self.profile, request, package, self.authority)
            require(request.operator_context in (None, identity), "input operator context mismatch")
            request = replace(request, operator_context=identity)
            require(self.fence.operation_state(request.app_id) in ("idle", "reconciled"),
                    "unresolved product operation; no new draft")
            transport = self.factory(self.profile, None)
            plan = prepare(transport, package, request)
            deadline, _ = self._approve("draft", plan, identity, _now(self.clock) + LEASE)
            approval = Approval(plan.plan_sha256, deadline, True)
            self.fence.authorize_draft(plan, approval)
            return execute_draft(transport, self.fence, plan, approval, self.clock)

    def certification(self, request, package, receipt_fingerprint):
        with self.authority.exclusive(self.profile) as locked:
            require(locked is True, "exclusive local operator lock unavailable")
            identity = verify_intake(self.profile, request, package, self.authority)
            require(request.operator_context in (None, identity), "input operator context mismatch")
            request = replace(request, operator_context=identity)
            binding, expiry = precheck_receipt(self.fence, receipt_fingerprint, package, request, self.clock)
            transport = self.factory(self.profile, binding["draft"])
            receipt = rehydrate(transport, self.fence, receipt_fingerprint, package, request, self.clock)
            deadline, mode = self._approve("certification", receipt.plan, identity,
                                           min(expiry, _now(self.clock) + LEASE), receipt)
            approval = CertificationApproval(receipt.fingerprint, mode, deadline, True)
            self.fence.authorize_certification(receipt, approval)
            return certify(transport, self.fence, receipt, approval, self.clock)

    def reconcile_terminal(self, request, package, receipt_fingerprint):
        """Separate explicit terminal observation approval; never writes to Store."""
        with self.authority.exclusive(self.profile) as locked:
            require(locked is True, "exclusive local operator lock unavailable")
            identity = verify_intake(self.profile, request, package, self.authority)
            require(request.operator_context in (None, identity), "input operator context mismatch")
            return reconcile(self, request, package, receipt_fingerprint, identity, Decision)
