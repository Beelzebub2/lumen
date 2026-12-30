"""Synthetic owner-private temporary SQLite state; no production files."""

import os
import json
import sqlite3
import tempfile
import threading
import unittest
from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
from datetime import timedelta, timezone
from pathlib import Path
from unittest.mock import patch

from store_fixture import (
    APP_ID, DRAFT_ID, MockClock, MockFence, MockTransport, cert_approval, draft_approval, fixture_package,
    fixture_request, mutations,
)
from store_submission.durable_fence import DurableFence
from store_submission.json_contract import ContractError
from store_submission.private_db import DB_NAME, PrivateDb, private_directory
from store_submission.state_machine import certify, execute_draft, prepare


@unittest.skipUnless(os.name == "posix", "POSIX private directory qualification only")
class DurableFenceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.directory = Path(self.temp.name)
        os.chmod(self.directory, 0o700)
        self.clock = MockClock()
        self.transport = MockTransport()
        self.plan = prepare(self.transport, fixture_package(), fixture_request())
        self.approval = draft_approval(self.plan, self.clock)
        self.fence = DurableFence(self.directory, initialize=True, clock=self.clock)

    def test_exact_authorization_and_reopen(self):
        self.assertFalse(self.fence.consume_draft(self.approval, self.plan))
        self.fence.authorize_draft(self.plan, self.approval)
        wrong = replace(self.approval, expires_at=self.approval.expires_at + timedelta(minutes=1))
        self.assertFalse(self.fence.consume_draft(wrong, self.plan))
        self.assertEqual(self.fence.operation_state(APP_ID), "idle")
        other = DurableFence(self.directory, clock=self.clock)
        self.assertTrue(other.consume_draft(self.approval, self.plan))
        self.assertEqual(other.operation_state(APP_ID), "draft_claimed")
        self.assertFalse(self.fence.consume_draft(self.approval, self.plan))
        self.assertEqual(self.fence.operation_state(APP_ID), "draft_claimed")
        with self.assertRaises(ContractError):
            self.fence.authorize_draft(self.plan, self.approval)

    def test_abort_or_expiry_does_not_recycle_claim(self):
        self.fence.authorize_draft(self.plan, self.approval)
        self.assertTrue(self.fence.consume_draft(self.approval, self.plan))
        self.clock.now += timedelta(hours=1)
        reopened = DurableFence(self.directory, clock=self.clock)
        self.assertEqual(reopened.operation_state(APP_ID), "draft_claimed")
        new_plan = prepare(self.transport, fixture_package(), replace(fixture_request(), notes="Different synthetic notes"))
        with self.assertRaises(ContractError):
            reopened.authorize_draft(new_plan, draft_approval(new_plan, self.clock))
        self.assertEqual(reopened.operation_state(APP_ID), "draft_claimed")

    def _alter_package_evidence(self, table, fingerprint, missing):
        # Disposable fixture only, simulate bindings from the previous
        # prototype or partially inconsistent historical rows.
        with sqlite3.connect(self.directory / DB_NAME) as db:
            record = json.loads(db.execute(f"SELECT binding FROM {table} WHERE fingerprint=?", (fingerprint,)).fetchone()[0])
            for key in ("package_minima", "package_generated"):
                if missing:
                    record.pop(key)
                else:
                    record[key] = "0" * 64
            db.execute(f"UPDATE {table} SET binding=? WHERE fingerprint=?",
                       (json.dumps(record, sort_keys=True, separators=(",", ":")), fingerprint))

    def _history(self):
        with sqlite3.connect(self.directory / DB_NAME) as db:
            return tuple(db.execute(f"SELECT * FROM {table} ORDER BY 1,2").fetchall()
                         for table in ("approvals", "receipts", "products", "reconciliations"))

    def test_execute_draft_rejects_missing_or_mismatched_legacy_approval_before_create(self):
        for missing in (True, False):
            with self.subTest(missing=missing):
                self.setUp()
                self.fence.authorize_draft(self.plan, self.approval)
                self._alter_package_evidence("approvals", self.plan.plan_sha256, missing)
                before = self._history()
                with self.assertRaises(ContractError):
                    execute_draft(self.transport, self.fence, self.plan, self.approval, self.clock)
                self.assertFalse(mutations(self.transport))
                self.assertEqual(self.fence.operation_state(APP_ID), "idle")
                self.assertEqual(before, self._history())

    def test_register_receipt_rejects_partial_original_draft_binding(self):
        self.fence.authorize_draft(self.plan, self.approval)
        self.assertTrue(self.fence.consume_draft(self.approval, self.plan))
        # Real synthetic receipt but legacy stored draft proof is incomplete.
        receipt = execute_draft(self.transport, MockFence(), self.plan, self.approval, self.clock)
        self._alter_package_evidence("approvals", self.plan.plan_sha256, True)
        before = self._history()
        self.assertFalse(self.fence.register_receipt(receipt))
        self.assertEqual(before, self._history())
        self.assertEqual(self.fence.operation_state(APP_ID), "draft_claimed")

    def test_certify_rejects_missing_or_mismatched_receipt_and_mixed_draft_before_commit(self):
        for mode in ("missing", "mismatch", "mixed"):
            with self.subTest(mode=mode):
                self.setUp()
                self.fence.authorize_draft(self.plan, self.approval)
                receipt = execute_draft(self.transport, self.fence, self.plan, self.approval, self.clock)
                approval = cert_approval(receipt, self.clock)
                self.fence.authorize_certification(receipt, approval)
                if mode == "mixed":
                    self._alter_package_evidence("approvals", self.plan.plan_sha256, True)
                else:
                    self._alter_package_evidence("approvals", receipt.fingerprint, mode == "missing")
                    self._alter_package_evidence("receipts", receipt.fingerprint, mode == "missing")
                before = self._history()
                with self.assertRaises(ContractError):
                    certify(self.transport, self.fence, receipt, approval, self.clock)
                self.assertEqual(mutations(self.transport), ["create", "update", "upload"])
                self.assertEqual(self.fence.operation_state(APP_ID), "draft_ready")
                self.assertEqual(before, self._history())

    def test_expired_unconsumed_approval(self):
        self.fence.authorize_draft(self.plan, self.approval)
        self.clock.now = self.approval.expires_at
        with self.assertRaises(ContractError):
            self.fence.consume_draft(self.approval, self.plan)
        self.assertEqual(self.fence.operation_state(APP_ID), "idle")

    def test_atomic_two_local_claims(self):
        second_plan = prepare(self.transport, fixture_package(), replace(fixture_request(), notes="Different synthetic notes"))
        second = draft_approval(second_plan, self.clock)
        self.fence.authorize_draft(self.plan, self.approval)
        self.fence.authorize_draft(second_plan, second)
        barrier = threading.Barrier(2)
        def take(approval, plan):
            another = DurableFence(self.directory, clock=self.clock)
            barrier.wait(timeout=5)
            return another.consume_draft(approval, plan)
        with ThreadPoolExecutor(max_workers=2) as pool:
            one = pool.submit(take, self.approval, self.plan)
            two = pool.submit(take, second, second_plan)
            self.assertEqual(sorted([one.result(timeout=10), two.result(timeout=10)]), [False, True])
        self.assertEqual(self.fence.operation_state(APP_ID), "draft_claimed")

    def test_integrated_receipt_and_private_reopen(self):
        self.fence.authorize_draft(self.plan, self.approval)
        receipt = execute_draft(self.transport, self.fence, self.plan, self.approval, self.clock)
        self.assertEqual(mutations(self.transport), ["create","update","upload"])
        self.assertEqual(self.fence.operation_state(APP_ID), "draft_ready")
        other = DurableFence(self.directory, clock=self.clock)
        record = other.read_receipt(receipt.fingerprint)
        self.assertEqual(record["draft"], DRAFT_ID)
        self.assertEqual(record["receipt"], receipt.fingerprint)
        self.assertEqual(record["artifact"], self.plan.package.sha256)
        self.assertNotIn("fileUploadUrl", record)
        self.assertNotIn("notes", record)
        approval = cert_approval(receipt, self.clock)
        # A registered receipt is not a certification approval.
        self.assertFalse(other.consume_certification(approval, receipt))
        other.authorize_certification(receipt, approval)
        wrong = replace(approval, expires_at=approval.expires_at + timedelta(minutes=1))
        self.assertFalse(other.consume_certification(wrong, receipt))
        with self.assertRaises(ContractError):
            other.authorize_certification(receipt, approval)
        self.assertEqual(certify(self.transport, other, receipt, approval, self.clock), "CommitStarted")
        self.assertEqual(mutations(self.transport), ["create","update","upload","commit"])
        self.assertEqual(self.fence.operation_state(APP_ID), "certification_claimed")
        self.assertFalse(self.fence.consume_certification(approval, receipt))
        data = (self.directory / DB_NAME).read_bytes()
        for value in (b"synthetic-secret", b"Original description", b"Synthetic release notes.",
                      b"fileUploadUrl", b"CN=Example", b"synthetic-not-an-executable"):
            self.assertNotIn(value, data)
        self.assertEqual((self.directory / DB_NAME).stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.directory.stat().st_mode & 0o777, 0o700)

    def test_receipt_requires_consumed_exact_plan(self):
        other_temp = tempfile.TemporaryDirectory()
        self.addCleanup(other_temp.cleanup)
        other = DurableFence(Path(other_temp.name), initialize=True, clock=self.clock)
        self.fence.authorize_draft(self.plan, self.approval)
        receipt = execute_draft(self.transport, self.fence, self.plan, self.approval, self.clock)
        self.assertFalse(other.register_receipt(receipt))
        with self.assertRaises(ContractError):
            self.fence.authorize_certification(replace(receipt, draft_id="999"), cert_approval(receipt, self.clock))
        self.assertEqual(mutations(self.transport), ["create","update","upload"])

    def test_receipt_rehydration_expiry_spelling_preserved(self):
        non_utc = timezone(timedelta(hours=1))
        approval = replace(self.approval, expires_at=self.approval.expires_at.astimezone(non_utc))
        self.fence.authorize_draft(self.plan, approval)
        receipt = execute_draft(self.transport, self.fence, self.plan, approval, self.clock)
        binding = self.fence.read_receipt(receipt.fingerprint)
        self.assertEqual(binding["expires_iso"], receipt.expires_at.isoformat())
        self.assertEqual(binding["locale"], self.plan.request.locale)
        self.assertNotIn(self.plan.request.notes, str(binding))

    def test_expired_receipt_not_reauthorized(self):
        self.fence.authorize_draft(self.plan, self.approval)
        receipt = execute_draft(self.transport, self.fence, self.plan, self.approval, self.clock)
        self.clock.now = receipt.expires_at
        with self.assertRaises(ContractError):
            self.fence.authorize_certification(receipt, cert_approval(receipt, self.clock))
        self.assertEqual(self.fence.operation_state(APP_ID), "draft_ready")


@unittest.skipUnless(os.name == "posix", "POSIX private directory qualification only")
class PrivateDbTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def test_public_directory_and_symlink_refused(self):
        public = self.root / "public"
        public.mkdir(mode=0o755)
        with self.assertRaises(ContractError):
            PrivateDb(public)
        link = self.root / "link"
        link.symlink_to(public, target_is_directory=True)
        with self.assertRaises(ContractError):
            PrivateDb(link)

    def test_untrusted_ancestor_refused(self):
        parent = self.root / "world"
        parent.mkdir(mode=0o777)
        parent.chmod(0o777)
        child = parent / "private"
        child.mkdir(mode=0o700)
        with self.assertRaises(ContractError):
            PrivateDb(child)

    def test_windows_acl_not_inferred(self):
        with patch("store_submission.private_db.os.name", "nt"):
            with self.assertRaises(ContractError):
                private_directory(self.root)

    def test_database_symlink_hardlink_and_mode(self):
        outside = self.root / "outside"
        outside.write_bytes(b"synthetic")
        outside.chmod(0o600)
        target = self.root / DB_NAME
        target.symlink_to(outside)
        with self.assertRaises(ContractError):
            PrivateDb(self.root)
        target.unlink()
        os.link(outside, target)
        with self.assertRaises(ContractError):
            PrivateDb(self.root)
        target.unlink()
        target.write_bytes(b"")
        target.chmod(0o644)
        with self.assertRaises(ContractError):
            PrivateDb(self.root)

    def test_database_path_replacement_refused(self):
        db = PrivateDb(self.root, initialize=True)
        path = self.root / DB_NAME
        path.rename(self.root / "preserved.sqlite3")
        path.write_bytes(b"")
        path.chmod(0o600)
        with self.assertRaises(ContractError):
            with db.transaction():
                pass

    def test_resume_never_creates_or_overwrites_missing_or_empty_ledger(self):
        target = self.root / DB_NAME
        with self.assertRaises(ContractError):
            PrivateDb(self.root)
        self.assertFalse(target.exists())
        PrivateDb(self.root, initialize=True)
        with self.assertRaises(ContractError):
            PrivateDb(self.root, initialize=True)
        # Simulate loss: the resume path must fail, not create a fresh ledger.
        target.unlink()
        with self.assertRaises(ContractError):
            PrivateDb(self.root)
        self.assertFalse(target.exists())
        target.write_bytes(b"")
        target.chmod(0o600)
        with self.assertRaises(ContractError):
            PrivateDb(self.root)
        self.assertEqual(target.stat().st_size, 0)

    def test_unexpected_schema_held(self):
        path = self.root / DB_NAME
        with sqlite3.connect(path) as db:
            db.execute("CREATE TABLE unrelated(secret TEXT)")
        path.chmod(0o600)
        with self.assertRaises(ContractError):
            PrivateDb(self.root)

    def test_modified_known_schema_held(self):
        PrivateDb(self.root, initialize=True)
        with sqlite3.connect(self.root / DB_NAME) as db:
            db.execute("ALTER TABLE approvals ADD COLUMN unexpected TEXT")
        with self.assertRaises(ContractError):
            PrivateDb(self.root)


if __name__ == "__main__":
    unittest.main()
