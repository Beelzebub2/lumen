"""Private, durable, non-recycling operation/approval fence.

No data from a remote service is written here except sterile exact operation
IDs, hashes, version/mode and deadlines. No token, SAS, raw metadata, package
bytes or release-note text. Local caller authentication is a separate gate.
"""

from __future__ import annotations

import hashlib
import json
import re
from datetime import datetime, timedelta, timezone
from pathlib import Path

from .contract import Plan, assert_plan_integrity, require, submission_id
from .json_contract import ContractError, digest, parse
from .private_db import PrivateDb
from .package import MAX_UPLOAD_ARCHIVE, authored_minima, manifest_generated_expectations, version_parts
from .terminal_contract import TerminalEvidence, TerminalApproval
from .state_machine import Approval, CertificationApproval, Receipt, LEASE, _receipt_hash

_HASH = re.compile(r"[0-9a-f]{64}\Z")
_EPOCH = datetime(1970, 1, 1, tzinfo=timezone.utc)


def timestamp(value):
    require(isinstance(value, datetime) and value.tzinfo is not None, "invalid approval deadline")
    delta = value.astimezone(timezone.utc) - _EPOCH
    return (delta.days * 86400 + delta.seconds) * 1_000_000 + delta.microseconds


def hash_string(value):
    require(type(value) is str and _HASH.fullmatch(value), "invalid operation fingerprint")
    return value


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True)


def decode_binding(text):
    try:
        value = json.loads(text)
    except (TypeError, ValueError):
        raise ContractError("invalid private receipt binding") from None
    require(type(value) is dict, "invalid private receipt binding")
    return value


def plan_binding(plan: Plan):
    assert_plan_integrity(plan)
    binding = {
        "plan": hash_string(plan.plan_sha256), "app": plan.request.app_id,
        "published": submission_id(plan.published_id), "source": plan.request.source_sha,
        "artifact": hash_string(plan.package.sha256), "version": plan.package.version,
        "identity": digest({"name": plan.package.name, "publisher": plan.package.publisher}),
        "baseline": hash_string(plan.baseline_sha256), "locale": plan.request.locale,
        "notes_sha256": hashlib.sha256(plan.request.notes.encode("utf-8")).hexdigest(),
        "body": hashlib.sha256(plan.expected_body).hexdigest(),
        "metadata": hashlib.sha256(plan.expected_metadata).hexdigest(),
        "package_minima": digest(authored_minima(parse(plan.expected_body)["applicationPackages"][1])),
        "package_generated": digest(manifest_generated_expectations(plan.package)),
    }
    if plan.request.operator_context is not None:
        binding["operator_context"] = hash_string(plan.request.operator_context)
    return binding


def receipt_binding(receipt: Receipt):
    plan = plan_binding(receipt.plan)
    require(submission_id(receipt.draft_id) != plan["published"], "invalid draft identity")
    require(type(receipt.upload_size) is int and 0 < receipt.upload_size <= MAX_UPLOAD_ARCHIVE
            and receipt.publish_mode in {"Immediate", "Manual", "SpecificDate"}, "invalid draft receipt")
    expected = _receipt_hash(receipt.plan, receipt.draft_id, hash_string(receipt.snapshot_sha256),
                             hash_string(receipt.upload_sha256), receipt.upload_size,
                             receipt.expires_at, receipt.publish_mode)
    require(expected == hash_string(receipt.fingerprint), "draft receipt fingerprint mismatch")
    return {**plan, "draft": receipt.draft_id, "receipt": receipt.fingerprint,
            "snapshot": receipt.snapshot_sha256, "upload": receipt.upload_sha256,
            "upload_size": receipt.upload_size, "expires": timestamp(receipt.expires_at),
            "expires_iso": receipt.expires_at.isoformat(),
            "mode": receipt.publish_mode}


_RECEIPT_ONLY = frozenset({"draft", "receipt", "snapshot", "upload", "upload_size", "expires", "expires_iso", "mode"})
_PACKAGE_EVIDENCE = ("package_minima", "package_generated")


def _has_package_evidence(binding):
    return all(type(binding.get(key)) is str and _HASH.fullmatch(binding[key]) for key in _PACKAGE_EVIDENCE)


def _exact_draft_binding(record, draft_binding):
    """Both immutable compatibility digests and every authored plan field must match."""
    return (_has_package_evidence(record) and _has_package_evidence(draft_binding)
            and {key: value for key, value in record.items() if key not in _RECEIPT_ONLY} == draft_binding)


class DurableFence:
    """One designated persistent ledger serializes operations per product.

    Claims are intentionally never recycled automatically, including after a
    crash. A consumed but incomplete operation is a manual-reconciliation HOLD.
    """

    def __init__(self, directory: Path, *, initialize=False, migrate_v1=False, clock=lambda: datetime.now(timezone.utc)):
        self._db = PrivateDb(directory, initialize=initialize, migrate_v1=migrate_v1)
        self._clock = clock

    def _time(self):
        return timestamp(self._clock())

    def _approval_fields(self, approval, kind, expected, now):
        cls = Approval if kind == "draft" else CertificationApproval
        require(type(approval) is cls and approval.exclusive_operation is True
                and hash_string(approval.fingerprint) == expected, "exact exclusive approval required")
        expiry = timestamp(approval.expires_at)
        require(now < expiry <= now + int(LEASE.total_seconds()) * 1_000_000,
                "approval expired or exceeds operation lease")
        mode = None if kind == "draft" else approval.publish_mode
        return expiry, mode

    @staticmethod
    def _approval_row(db, kind, key):
        return db.execute("SELECT * FROM approvals WHERE kind=? AND fingerprint=?", (kind, key)).fetchone()

    @staticmethod
    def _product(db, app):
        return db.execute("SELECT * FROM products WHERE app_id=?", (app,)).fetchone()

    @staticmethod
    def _receipt_row(db, key):
        return db.execute("SELECT * FROM receipts WHERE fingerprint=?", (key,)).fetchone()

    @staticmethod
    def _insert_approval(db, kind, key, app, expiry, mode, binding):
        db.execute("INSERT INTO approvals(kind,fingerprint,app_id,expires,mode,binding) VALUES(?,?,?,?,?,?)",
                   (kind, key, app, expiry, mode, canonical(binding)))

    @staticmethod
    def _reconciliation(db, product):
        if product is None or product["phase"] != "certification_claimed":
            return None
        return db.execute("SELECT * FROM reconciliations WHERE plan_fingerprint=? AND receipt_fingerprint=? AND app_id=?",
                          (product["plan_fingerprint"], product["receipt_fingerprint"], product["app_id"])).fetchone()

    @classmethod
    def _original_draft_matches(cls, db, stored, record):
        draft = cls._approval_row(db, "draft", stored["plan_fingerprint"])
        return (draft is not None and draft["consumed"] == 1 and draft["app_id"] == stored["app_id"]
                and record.get("app") == stored["app_id"] and record.get("plan") == stored["plan_fingerprint"]
                and record.get("receipt") == stored["fingerprint"] and record.get("mode") == stored["mode"]
                and record.get("expires") == stored["expires"] and _exact_draft_binding(record, decode_binding(draft["binding"])))

    @classmethod
    def _qualified_reconciliation(cls, db, event):
        if event is None:
            return None
        prior = decode_binding(event["binding"])
        stored = cls._receipt_row(db, event["receipt_fingerprint"])
        cert = cls._approval_row(db, "certify", event["receipt_fingerprint"])
        if stored is None or cert is None or cert["consumed"] != 1 or cert["binding"] != stored["binding"]:
            return None
        original = decode_binding(stored["binding"])
        # Every historic fence, not just the final receipt, must carry the
        # exact package evidence. Never upgrade legacy rows by inference.
        if (not cls._original_draft_matches(db, stored, original) or not _has_package_evidence(prior)
                or set(prior) != set(TerminalEvidence.__dataclass_fields__)
                or any(original.get(k) != v for k, v in prior.items() if k != "baseline")
                or event["published_id"] != prior.get("draft") or event["baseline"] != prior.get("baseline")
                or event["version"] != prior.get("version") or event["app_id"] != prior.get("app")
                or event["plan_fingerprint"] != prior.get("plan") or event["receipt_fingerprint"] != prior.get("receipt")
                or cert["app_id"] != stored["app_id"] or cert["mode"] != stored["mode"]):
            return None
        return prior

    @classmethod
    def _can_claim(cls, db, binding):
        if not _has_package_evidence(binding):
            return False
        product = cls._product(db, binding["app"])
        if product is None:
            return True
        event = cls._reconciliation(db, product)
        prior = cls._qualified_reconciliation(db, event)
        return (prior is not None and binding["plan"] != product["plan_fingerprint"] and "operator_context" in binding
                and binding.get("package_minima") == prior["package_minima"]
                and binding["identity"] == prior.get("identity")
                and binding["published"] == event["published_id"] and binding["baseline"] == event["baseline"]
                and version_parts(binding["version"]) > version_parts(event["version"]))

    @classmethod
    def _terminal_record(cls, db, app, receipt):
        product = cls._product(db, app)
        stored = cls._receipt_row(db, receipt)
        approval = cls._approval_row(db, "certify", receipt)
        require(product is not None and product["phase"] == "certification_claimed"
                and product["receipt_fingerprint"] == receipt and stored is not None and approval is not None
                and stored["plan_fingerprint"] == product["plan_fingerprint"] and stored["app_id"] == app
                and approval["app_id"] == app and approval["consumed"] == 1
                and approval["mode"] == stored["mode"] and approval["binding"] == stored["binding"]
                and cls._reconciliation(db, product) is None,
                "exact consumed certification has not been established or is already reconciled")
        record = decode_binding(stored["binding"])
        require(cls._original_draft_matches(db, stored, record), "original consumed draft/receipt identity differs")
        hash_string(record.get("operator_context"))
        return record

    def reconciliation_candidate(self, app_id, receipt):
        """Sterile active held receipt, only after both approvals were consumed."""
        hash_string(receipt)
        with self._db.transaction() as db:
            return self._terminal_record(db, app_id, receipt)

    def record_reconciliation(self, evidence, reread, approval):
        """Append one terminal event. Trusted caller verifies fresh exact observations and decision."""
        require(type(evidence) is TerminalEvidence and type(reread) is TerminalEvidence and reread == evidence
                and type(approval) is TerminalApproval and approval.exclusive_operation is True
                and hash_string(approval.fingerprint) == evidence.fingerprint,
                "exact unchanged terminal evidence and approval required")
        decision = hash_string(approval.decision)
        expiry = timestamp(approval.expires_at)
        with self._db.transaction() as db:
            now = self._time()
            require(now < expiry <= now + int(LEASE.total_seconds()) * 1_000_000, "terminal approval expired")
            record = self._terminal_record(db, evidence.app, hash_string(evidence.receipt))
            require(all(record.get(k) == v for k, v in evidence.__dict__.items() if k != "baseline"),
                    "terminal proof differs from immutable receipt")
            hash_string(evidence.baseline)
            db.execute("INSERT INTO reconciliations VALUES(?,?,?,?,?,?,?,?,?,?)",
                       (evidence.plan, evidence.receipt, evidence.app, submission_id(evidence.draft), evidence.baseline,
                        evidence.version, canonical(evidence.__dict__), decision, expiry, now))
            return True

    def authorize_draft(self, plan: Plan, approval: Approval):
        """Trusted operator integration must authenticate this explicit approval."""
        binding = plan_binding(plan)
        key = binding["plan"]
        with self._db.transaction() as db:
            expiry, mode = self._approval_fields(approval, "draft", key, self._time())
            require(self._can_claim(db, binding), "product has an unresolved operation or changed terminal baseline")
            require(self._approval_row(db, "draft", key) is None, "approval already recorded; no replacement")
            self._insert_approval(db, "draft", key, binding["app"], expiry, mode, binding)

    def consume_draft(self, approval: Approval, plan: Plan | None = None):
        if type(plan) is not Plan:
            return False
        expected = plan_binding(plan)
        key = hash_string(approval.fingerprint)
        with self._db.transaction() as db:
            expiry, mode = self._approval_fields(approval, "draft", key, self._time())
            row = self._approval_row(db, "draft", key)
            if (row is None or row["consumed"] != 0 or row["expires"] != expiry or row["mode"] != mode):
                return False
            binding = decode_binding(row["binding"])
            if (binding != expected or binding.get("app") != row["app_id"] or binding.get("plan") != key
                    or not self._can_claim(db, binding)):
                return False
            product = self._product(db, row["app_id"])
            if product is None:
                db.execute("INSERT INTO products(app_id,plan_fingerprint,phase) VALUES(?,?,'draft_claimed')",
                           (row["app_id"], key))
            else:
                # Old approvals/receipts and the terminal event are immutable;
                # only the active product pointer moves, atomically with claim.
                db.execute("UPDATE products SET plan_fingerprint=?,phase='draft_claimed',receipt_fingerprint=NULL WHERE app_id=?",
                           (key, row["app_id"]))
            db.execute("UPDATE approvals SET consumed=1 WHERE kind='draft' AND fingerprint=?", (key,))
            return True

    def register_receipt(self, receipt: Receipt):
        binding = receipt_binding(receipt)
        with self._db.transaction() as db:
            product = self._product(db, binding["app"])
            approval = self._approval_row(db, "draft", binding["plan"])
            if (product is None or product["phase"] != "draft_claimed"
                    or product["plan_fingerprint"] != binding["plan"] or approval is None
                    or approval["consumed"] != 1 or approval["app_id"] != binding["app"]
                    or not self._time() < binding["expires"] <= approval["expires"]
                    or self._receipt_row(db, binding["receipt"]) is not None):
                return False
            stored_plan = decode_binding(approval["binding"])
            if not _exact_draft_binding(binding, stored_plan):
                return False
            db.execute("INSERT INTO receipts(fingerprint,app_id,plan_fingerprint,expires,mode,binding) VALUES(?,?,?,?,?,?)",
                       (binding["receipt"], binding["app"], binding["plan"], binding["expires"], binding["mode"],
                        canonical(binding)))
            db.execute("UPDATE products SET phase='draft_ready',receipt_fingerprint=? WHERE app_id=?",
                       (binding["receipt"], binding["app"]))
            return True

    def authorize_certification(self, receipt: Receipt, approval: CertificationApproval):
        """Separate trusted operator authorization of the exact registered receipt."""
        binding = receipt_binding(receipt)
        key = binding["receipt"]
        with self._db.transaction() as db:
            now = self._time()
            expiry, mode = self._approval_fields(approval, "certify", key, now)
            stored = self._receipt_row(db, key)
            product = self._product(db, binding["app"])
            require(stored is not None and stored["binding"] == canonical(binding)
                    and now < stored["expires"] and stored["mode"] == mode
                    and self._original_draft_matches(db, stored, binding)
                    and product is not None and product["phase"] == "draft_ready"
                    and product["receipt_fingerprint"] == key, "unregistered or held certification receipt")
            require(self._approval_row(db, "certify", key) is None, "approval already recorded; no replacement")
            self._insert_approval(db, "certify", key, binding["app"], expiry, mode, binding)

    def consume_certification(self, approval: CertificationApproval, receipt: Receipt | None = None):
        if type(receipt) is not Receipt:
            return False
        expected = receipt_binding(receipt)
        key = hash_string(approval.fingerprint)
        with self._db.transaction() as db:
            now = self._time()
            expiry, mode = self._approval_fields(approval, "certify", key, now)
            row = self._approval_row(db, "certify", key)
            stored = self._receipt_row(db, key)
            if (row is None or row["consumed"] != 0 or row["expires"] != expiry or row["mode"] != mode
                    or stored is None or row["app_id"] != stored["app_id"] or row["binding"] != stored["binding"]
                    or stored["binding"] != canonical(expected) or not self._original_draft_matches(db, stored, expected)
                    or now >= stored["expires"] or stored["mode"] != mode):
                return False
            product = self._product(db, row["app_id"])
            if (product is None or product["phase"] != "draft_ready"
                    or product["receipt_fingerprint"] != key or product["plan_fingerprint"] != expected["plan"]):
                return False
            db.execute("UPDATE approvals SET consumed=1 WHERE kind='certify' AND fingerprint=?", (key,))
            db.execute("UPDATE products SET phase='certification_claimed' WHERE app_id=?", (row["app_id"],))
            return True

    def operation_state(self, app_id):
        """Safe local status only; no approval/metadata content disclosed."""
        require(type(app_id) is str and re.fullmatch(r"[A-Z0-9]{12}", app_id), "invalid Store app identity")
        with self._db.transaction() as db:
            row = self._product(db, app_id)
            event = self._reconciliation(db, row)
            if event is not None:
                return "reconciled" if self._qualified_reconciliation(db, event) else "reconciliation_unqualified"
            return row["phase"] if row is not None else "idle"

    def read_receipt(self, fingerprint):
        """Sterile private receipt binding for separately verified rehydration."""
        key = hash_string(fingerprint)
        with self._db.transaction() as db:
            row = self._receipt_row(db, key)
            require(row is not None, "receipt unavailable")
            return decode_binding(row["binding"])
