import unittest
from dataclasses import replace
from datetime import timedelta

from store_fixture import (
    DRAFT_ID, PUBLISHED_ID, MockFence, SimulationCaseHelpers, cert_approval,
    draft_approval, mutations,
)


def fail_transport(_):
    raise RuntimeError("synthetic-secret-do-not-log")


class StateMachineTests(SimulationCaseHelpers, unittest.TestCase):
    def test_draft_only_and_separate_certification(self):
        receipt = self.run_draft()
        self.assertEqual(mutations(self.transport), ["create", "update", "upload"])
        self.assertEqual(receipt.draft_id, DRAFT_ID)
        self.assertIn(receipt.fingerprint, self.fence.receipts)
        self.assertNotEqual(PUBLISHED_ID, receipt.draft_id)
        self.assertEqual(self.run_cert(receipt), "CommitStarted")
        self.assertEqual(mutations(self.transport), ["create", "update", "upload", "commit"])
        self.assertEqual([x for x in self.transport.calls if x[0] in ("update", "commit")],
                         [("update", DRAFT_ID), ("commit", DRAFT_ID)])

    def test_approval_wrong_expired_or_nonexclusive(self):
        for changes in ({"fingerprint": "0"*64}, {"expires_at": self.clock()}, {"exclusive_operation": False}):
            with self.subTest(changes=changes):
                self.approval = replace(draft_approval(self.plan, self.clock), **changes)
                self.assert_hold([])

    def test_tampered_approved_plan_held(self):
        self.plan = replace(self.plan, expected_metadata=b"{}")
        self.assert_hold([])

    def test_tampered_receipt_plan_held(self):
        receipt = self.run_draft()
        forged = replace(receipt, plan=replace(receipt.plan, request=replace(receipt.plan.request, notes="Changed")))
        self.assert_hold(["create", "update", "upload"], lambda: self.run_cert(forged))

    def test_warning_or_generated_drift_held(self):
        for change in (
            lambda d: d["statusDetails"].update(warnings=[{"code": "Unknown"}]),
            lambda d: d["applicationPackages"][1].update(capabilities=["Unverified"]),
            lambda d: d.update(friendlyName="Changed"),
            lambda d: d["applicationPackages"][1].update(id="1110003"),
        ):
            with self.subTest():
                self.setUp()
                self.transport.hooks["update"] = lambda t: change(t.draft)
                self.assert_hold(["create", "update"])

    def test_preflight_published_changed(self):
        self.transport.published["listings"]["en-US"]["baseListing"]["sortTitle"] = "Changed"
        self.assert_hold([])

    def test_pending_appears_before_create(self):
        def pending_on_anchor(t):
            if sum(op == "get_app" for op, _ in t.calls) >= 3:
                t.app["pendingApplicationSubmission"] = {"id": "999"}
        self.transport.hooks["get_app"] = pending_on_anchor
        self.assert_hold([])

    def test_published_changes_before_create(self):
        def changed_on_anchor(t):
            if sum(op == "get_submission" and ident == PUBLISHED_ID for op, ident in t.calls) >= 3:
                t.published["visibility"] = "Hidden"
        self.transport.hooks["get_published"] = changed_on_anchor
        self.assert_hold([])

    def test_consumed_draft_approval_never_replayed(self):
        self.fence.consume_draft(self.approval, self.plan)
        self.assert_hold([])

    def test_ambiguous_create_no_retry(self):
        self.transport.hooks["create"] = fail_transport
        self.assert_hold(["create"])
        self.assert_hold(["create"])

    def test_create_returned_old_id(self):
        self.transport.hooks["create"] = lambda t: t.draft.update(id=PUBLISHED_ID)
        self.assert_hold(["create"])

    def test_pending_identity_mismatch(self):
        self.transport.hooks["create"] = lambda t: t.app.update(pendingApplicationSubmission={"id": "999"})
        self.assert_hold(["create"])

    def test_create_clone_drift(self):
        changes = (
            lambda d: d["listings"]["en-US"]["baseListing"].update(sortTitle="Changed"),
            lambda d: d["listings"]["en-US"]["baseListing"]["images"][0].update(description="Changed"),
            lambda d: d["listings"]["pt-PT"]["baseListing"].update(releaseNotes="Changed"),
            lambda d: d["listings"]["en-US"]["baseListing"]["unmodeledExtension"].pop("precise"),
            lambda d: d["pricing"].update(priceId="Tier3"),
            lambda d: d.update(applicationCategory="UtilitiesAndTools"),
            lambda d: d.update(visibility="Hidden"),
            lambda d: d["allowTargetFutureDeviceFamilies"].update(Team=True),
            lambda d: d.update(allowMicrosoftDecideAppAvailabilityToFutureDeviceFamilies=True),
            lambda d: d.update(unknownTop="new"),
        )
        for change in changes:
            with self.subTest(change=change):
                self.setUp()
                self.transport.hooks["create"] = lambda t: change(t.draft)
                self.assert_hold(["create"])

    def test_clone_drift_before_put(self):
        self.transport.hooks["get_draft"] = lambda t: t.draft.update(notesForCertification="Concurrent change")
        self.assert_hold(["create"])

    def test_invalid_create_sas(self):
        self.transport.hooks["create"] = lambda t: t.draft.update(fileUploadUrl="https://example.invalid/")
        self.assert_hold(["create"])

    def test_update_failure_no_upload_or_retry(self):
        self.transport.hooks["update"] = fail_transport
        self.assert_hold(["create", "update"])
        self.assert_hold(["create", "update"])

    def test_update_metadata_drift(self):
        changes = (
            lambda d: d["listings"]["pt-PT"]["baseListing"].update(sortTitle="Changed"),
            lambda d: d.update(visibility="Hidden"),
            lambda d: d["pricing"].update(priceId="Tier3"),
            lambda d: d["allowTargetFutureDeviceFamilies"].update(Desktop=False),
            lambda d: d.update(applicationCategory="UtilitiesAndTools"),
            lambda d: d["applicationPackages"].append({"fileName":"Other.msix","fileStatus":"PendingDelete"}),
            lambda d: d["applicationPackages"][1].update(fileName="Other.msix"),
        )
        for change in changes:
            with self.subTest(change=change):
                self.setUp()
                self.transport.hooks["update"] = lambda t: change(t.draft)
                self.assert_hold(["create", "update"])

    def test_draft_changes_before_upload(self):
        def changed(t):
            if t.body is not None:
                t.draft["notesForCertification"] = "Concurrent update"
        self.transport.hooks["get_draft"] = changed
        self.assert_hold(["create", "update"])

    def test_receipt_registration_failure_never_commits(self):
        self.fence.register_receipt = lambda _: False
        self.assert_hold(["create", "update", "upload"])
        self.assertFalse(self.fence.receipts)

    def test_upload_mismatch(self):
        self.transport.hooks["read_upload"] = lambda t: setattr(t, "uploaded", b"wrong")
        self.assert_hold(["create", "update", "upload"])
        self.assertFalse(self.fence.receipts)

    def test_upload_failure_no_retry(self):
        self.transport.hooks["upload"] = fail_transport
        self.assert_hold(["create", "update", "upload"])
        self.assert_hold(["create", "update", "upload"])

    def test_post_upload_drift(self):
        self.transport.hooks["upload"] = lambda t: t.draft["listings"]["en-US"]["baseListing"].update(sortTitle="Changed")
        self.assert_hold(["create", "update", "upload"])
        self.assertFalse(self.fence.receipts)

    def test_expired_operation_between_stages(self):
        self.transport.hooks["create"] = lambda t: setattr(self.clock, "now", self.clock() + timedelta(minutes=11))
        self.assert_hold(["create"])

    def test_certification_approval_boundary(self):
        receipt = self.run_draft()
        for changes in ({"fingerprint": "0"*64}, {"publish_mode": "Immediate"}, {"exclusive_operation": False},
                        {"expires_at": self.clock()}):
            with self.subTest(changes=changes):
                bad = replace(cert_approval(receipt, self.clock), **changes)
                self.assert_hold(["create", "update", "upload"], lambda: self.run_cert(receipt, bad))

    def test_unregistered_receipt_rejected(self):
        receipt = self.run_draft()
        self.fence = MockFence()
        self.assert_hold(["create", "update", "upload"], lambda: self.run_cert(receipt))

    def test_expired_draft_receipt(self):
        receipt = self.run_draft()
        self.clock.now += timedelta(minutes=11)
        self.assert_hold(["create", "update", "upload"], lambda: self.run_cert(receipt))

    def test_draft_changed_before_certification(self):
        receipt = self.run_draft()
        self.transport.draft["pricing"]["priceId"] = "Tier5"
        self.assert_hold(["create", "update", "upload"], lambda: self.run_cert(receipt))

    def test_certification_upload_changed(self):
        receipt = self.run_draft()
        self.transport.uploaded = b"wrong"
        self.assert_hold(["create", "update", "upload"], lambda: self.run_cert(receipt))

    def test_ambiguous_commit_not_retried(self):
        receipt = self.run_draft()
        def unknown(t):
            t.status = "PendingCommit"
            fail_transport(t)
        self.transport.hooks["commit"] = unknown
        self.assert_hold(["create", "update", "upload", "commit"], lambda: self.run_cert(receipt))
        self.assert_hold(["create", "update", "upload", "commit"], lambda: self.run_cert(receipt))

    def test_ambiguous_commit_status_verified(self):
        receipt = self.run_draft()
        self.transport.hooks["commit"] = fail_transport
        self.assertEqual(self.run_cert(receipt), "CommitStarted")
        self.assertEqual(mutations(self.transport), ["create", "update", "upload", "commit"])

    def test_unknown_status_held(self):
        receipt = self.run_draft()
        self.transport.status = "not-a-status"
        self.assert_hold(["create", "update", "upload"], lambda: self.run_cert(receipt))


if __name__ == "__main__":
    unittest.main()
