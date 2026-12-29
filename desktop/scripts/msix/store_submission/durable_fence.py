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
from .json_contract import ContractError, digest
from .private_db import PrivateDb
from .package import MAX_UPLOAD_ARCHIVE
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
    return {
        "plan": hash_string(plan.plan_sha256), "app": plan.request.app_id,
        "published": submission_id(plan.published_id), "source": plan.request.source_sha,
        "artifact": hash_string(plan.package.sha256), "version": plan.package.version,
        "identity": digest({"name": plan.package.name, "publisher": plan.package.publisher}),
        "baseline": hash_string(plan.baseline_sha256), "locale": plan.request.locale,
        "notes_sha256": hashlib.sha256(plan.request.notes.encode("utf-8")).hexdigest(),
        "body": hashlib.sha256(plan.expected_body).hexdigest(),
        "metadata": hashlib.sha256(plan.expected_metadata).hexdigest(),
    }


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


class DurableFence:
    """One designated persistent ledger serializes operations per product.

    Claims are intentionally never recycled automatically, including after a
    crash. A consumed but incomplete operation is a manual-reconciliation HOLD.
    """

    def __init__(self, directory: Path, *, initialize=False, clock=lambda: datetime.now(timezone.utc)):
        self._db = PrivateDb(directory, initialize=initialize)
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

    def authorize_draft(self, plan: Plan, approval: Approval):
        """Trusted operator integration must authenticate this explicit approval."""
        binding = plan_binding(plan)
        key = binding["plan"]
        with self._db.transaction() as db:
            expiry, mode = self._approval_fields(approval, "draft", key, self._time())
            require(self._product(db, binding["app"]) is None, "product has an unresolved operation")
            require(self._approval_row(db, "draft", key) is None, "approval already recorded; no replacement")
            self._insert_approval(db, "draft", key, binding["app"], expiry, mode, binding)

    def consume_draft(self, approval: Approval):
        key = hash_string(approval.fingerprint)
        with self._db.transaction() as db:
            expiry, mode = self._approval_fields(approval, "draft", key, self._time())
            row = self._approval_row(db, "draft", key)
            if (row is None or row["consumed"] != 0 or row["expires"] != expiry or row["mode"] != mode
                    or self._product(db, row["app_id"]) is not None):
                return False
            db.execute("INSERT INTO products(app_id,plan_fingerprint,phase) VALUES(?,?,'draft_claimed')",
                       (row["app_id"], key))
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
            if any(binding.get(k) != v for k, v in stored_plan.items()):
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
                    and product is not None and product["phase"] == "draft_ready"
                    and product["receipt_fingerprint"] == key, "unregistered or held certification receipt")
            require(self._approval_row(db, "certify", key) is None, "approval already recorded; no replacement")
            self._insert_approval(db, "certify", key, binding["app"], expiry, mode, binding)

    def consume_certification(self, approval: CertificationApproval):
        key = hash_string(approval.fingerprint)
        with self._db.transaction() as db:
            now = self._time()
            expiry, mode = self._approval_fields(approval, "certify", key, now)
            row = self._approval_row(db, "certify", key)
            stored = self._receipt_row(db, key)
            if (row is None or row["consumed"] != 0 or row["expires"] != expiry or row["mode"] != mode
                    or stored is None or row["app_id"] != stored["app_id"] or row["binding"] != stored["binding"]
                    or now >= stored["expires"] or stored["mode"] != mode):
                return False
            product = self._product(db, row["app_id"])
            if (product is None or product["phase"] != "draft_ready"
                    or product["receipt_fingerprint"] != key):
                return False
            db.execute("UPDATE approvals SET consumed=1 WHERE kind='certify' AND fingerprint=?", (key,))
            db.execute("UPDATE products SET phase='certification_claimed' WHERE app_id=?", (row["app_id"],))
            return True

    def operation_state(self, app_id):
        """Safe local status only; no approval/metadata content disclosed."""
        require(type(app_id) is str and re.fullmatch(r"[A-Z0-9]{12}", app_id), "invalid Store app identity")
        with self._db.transaction() as db:
            row = self._product(db, app_id)
            return row["phase"] if row is not None else "idle"

    def read_receipt(self, fingerprint):
        """Sterile private receipt binding for separately verified rehydration."""
        key = hash_string(fingerprint)
        with self._db.transaction() as db:
            row = self._receipt_row(db, key)
            require(row is not None, "receipt unavailable")
            return decode_binding(row["binding"])
