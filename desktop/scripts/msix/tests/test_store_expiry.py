"""Regression tests for approval/SAS expiry at individual operation boundaries."""

import unittest
from dataclasses import replace
from datetime import timedelta

from store_fixture import PUBLISHED_ID, SimulationCaseHelpers, cert_approval


class ExpiryTests(SimulationCaseHelpers, unittest.TestCase):
    def test_draft_approval_expires_during_final_anchor(self):
        def expire(t):
            if sum(op == "get_submission" and ident == PUBLISHED_ID for op, ident in t.calls) >= 3:
                self.clock.now = self.approval.expires_at
        self.transport.hooks["get_published"] = expire
        self.assert_hold([])
        self.assertFalse(self.fence.drafts)

    def test_draft_approval_expires_during_fence_consumption(self):
        consume = self.fence.consume_draft
        def delayed(key, plan):
            result = consume(key, plan)
            self.clock.now = self.approval.expires_at
            return result
        self.fence.consume_draft = delayed
        self.assert_hold([])
        self.assertIn(self.plan.plan_sha256, self.fence.drafts)

    def test_draft_approval_expires_before_put_or_upload(self):
        for after_update, expected in ((False, ["create"]), (True, ["create", "update"])):
            with self.subTest(after_update=after_update):
                self.setUp()
                def expire(t):
                    if (t.body is not None) == after_update:
                        self.clock.now = self.approval.expires_at
                self.transport.hooks["get_draft"] = expire
                self.assert_hold(expected)

    def test_draft_approval_or_sas_expires_during_upload(self):
        for kind in ("approval", "sas"):
            with self.subTest(kind=kind):
                self.setUp()
                if kind == "sas":
                    self.transport.hooks["create"] = lambda t: t.draft.update(
                        fileUploadUrl=t.draft["fileUploadUrl"].replace("2030-01-01T13%3A00", "2030-01-01T12%3A01"))
                    expiry = self.clock() + timedelta(minutes=2)
                else:
                    expiry = self.approval.expires_at
                self.transport.hooks["upload"] = lambda _: setattr(self.clock, "now", expiry)
                # The upload was initiated while valid; do not claim we can
                # revoke an in-flight call. No readback/receipt/commit follows.
                self.assert_hold(["create", "update", "upload"])
                self.assertNotIn("read_upload", [op for op, _ in self.transport.calls])
                self.assertFalse(self.fence.receipts)

    def test_draft_approval_expires_during_receipt_registration(self):
        register = self.fence.register_receipt
        def delayed(key):
            result = register(key)
            self.clock.now = self.approval.expires_at
            return result
        self.fence.register_receipt = delayed
        self.assert_hold(["create", "update", "upload"])
        self.assertEqual(len(self.fence.receipts), 1)

    def test_certification_approval_expires_during_status_read(self):
        receipt = self.run_draft()
        approval = cert_approval(receipt, self.clock)
        self.transport.hooks["status"] = lambda _: setattr(self.clock, "now", approval.expires_at)
        self.assert_hold(["create", "update", "upload"], lambda: self.run_cert(receipt, approval))
        self.assertFalse(self.fence.certifications)

    def test_certification_approval_or_receipt_expiry_during_fence(self):
        for expiry_kind in ("approval", "receipt"):
            with self.subTest(expiry_kind=expiry_kind):
                self.setUp()
                receipt = self.run_draft()
                approval = cert_approval(receipt, self.clock)
                if expiry_kind == "receipt":
                    approval = replace(approval, expires_at=self.clock() + timedelta(minutes=14))
                expiry = approval.expires_at if expiry_kind == "approval" else receipt.expires_at
                consume = self.fence.consume_certification
                def delayed(key, receipt):
                    result = consume(key, receipt)
                    self.clock.now = expiry
                    return result
                self.fence.consume_certification = delayed
                self.assert_hold(["create", "update", "upload"], lambda: self.run_cert(receipt, approval))
                self.assertIn(receipt.fingerprint, self.fence.certifications)

    def test_certification_sas_expiry_after_draft_read(self):
        self.transport.hooks["create"] = lambda t: t.draft.update(
            fileUploadUrl=t.draft["fileUploadUrl"].replace("2030-01-01T13%3A00", "2030-01-01T12%3A01"))
        receipt = self.run_draft()
        previous_readbacks = sum(op == "read_upload" for op, _ in self.transport.calls)
        self.transport.hooks["get_draft"] = lambda _: setattr(self.clock, "now", self.clock() + timedelta(minutes=2))
        self.assert_hold(["create", "update", "upload"], lambda: self.run_cert(receipt))
        self.assertEqual(sum(op == "read_upload" for op, _ in self.transport.calls), previous_readbacks)


if __name__ == "__main__":
    unittest.main()
