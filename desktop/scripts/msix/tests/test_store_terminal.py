"""Synthetic exact terminal reconciliation and immutable history; no network."""

from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
from datetime import timedelta
from io import BytesIO
from pathlib import Path
import hashlib
import json
import sqlite3
import threading
import unittest
import zipfile

import test_store_operator as fixture
from store_fixture import APP_ID, DRAFT_ID, draft_approval, mutations
from store_submission.contract import create_plan
from store_submission.durable_fence import DurableFence
from store_submission.json_contract import ContractError, encode, parse
from store_submission.operator_session import Decision
from store_submission.operator_status import local_status
from store_submission.private_db import DB_NAME


class TerminalTests(unittest.TestCase):
    setUp = fixture.OperatorTests.setUp
    make_session = fixture.OperatorTests.make_session
    factory = fixture.OperatorTests.factory
    confirm = fixture.OperatorTests.confirm

    def terminal(self):
        receipt = self.session.draft(self.request, self.package)
        self.session.certification(self.request, self.package, receipt.fingerprint)
        service = self.exchange.service
        service.app["pendingApplicationSubmission"] = None
        service.app["lastPublishedApplicationSubmission"] = {"id": DRAFT_ID}
        published = parse(encode(service.draft))
        published["status"] = "Published"
        item = published["applicationPackages"][1]
        item.update(fileStatus="Uploaded", id="2220001", version=self.package.version, architecture="X64",
                    languages=["en-US"], capabilities=["runFullTrust"], targetDeviceFamilies=["Windows.Desktop min version 10.0.22621.0"])
        published["applicationPackages"] = [item]
        service.draft = published
        return receipt

    def new_plan(self, notes="Next synthetic notes.", version="1.17.2.0"):
        raw = BytesIO()
        with zipfile.ZipFile(BytesIO(self.package.content)) as source, zipfile.ZipFile(raw, "w") as target:
            for name in source.namelist():
                target.writestr(name, source.read(name).replace(self.package.version.encode(), version.encode()))
        content = raw.getvalue()
        package = replace(self.package, filename=f"PhoneDeskSync_{version}_x64.msix", version=version,
                          content=content, sha256=hashlib.sha256(content).hexdigest())
        request = replace(self.request, notes=notes, source_sha="d"*40, operator_context="e"*64)
        return create_plan(encode(self.exchange.service.app), encode(self.exchange.service.draft), package, request)

    def snapshots(self):
        with sqlite3.connect(Path(self.temp.name) / DB_NAME) as db:
            return {table: db.execute(f"SELECT * FROM {table} ORDER BY 1,2").fetchall()
                    for table in ("approvals", "receipts", "products", "reconciliations")}

    def reconcile(self, receipt):
        return self.session.reconcile_terminal(self.request, self.package, receipt.fingerprint)

    def test_exact_terminal_explicit_reconciliation_and_immutable_history(self):
        receipt = self.terminal()
        before = self.snapshots()
        plan = self.new_plan()
        with self.assertRaises(ContractError): self.fence.authorize_draft(plan, draft_approval(plan, self.clock))
        # Terminal proof is independent of the old certification deadline, not
        # an extension or reapproval of that consumed old receipt.
        self.clock.now += timedelta(hours=1)
        self.assertEqual(self.reconcile(receipt), "terminal-reconciled-new-exact-plan-required")
        after = self.snapshots()
        self.assertEqual(before["approvals"], after["approvals"])
        self.assertEqual(before["receipts"], after["receipts"])
        self.assertEqual(before["products"], after["products"])
        self.assertEqual(len(after["reconciliations"]), 1)
        self.assertEqual(local_status(self.fence, APP_ID), "terminal-reconciled-new-exact-plan-required")
        self.assertEqual(self.challenges[-1].upload, receipt.upload_sha256)
        self.assertEqual(mutations(self.exchange.service), ["create", "update", "upload", "commit"])
        with self.assertRaises(ContractError): self.reconcile(receipt)
        self.fence = DurableFence(Path(self.temp.name), clock=self.clock)
        approval = draft_approval(plan, self.clock)
        self.fence.authorize_draft(plan, approval)
        self.assertTrue(self.fence.consume_draft(approval, plan))
        final = self.snapshots()
        self.assertEqual(final["receipts"], before["receipts"])
        self.assertEqual(final["reconciliations"], after["reconciliations"])
        self.assertTrue(all(row in final["approvals"] for row in before["approvals"]))
        self.assertEqual(local_status(self.fence, APP_ID), "hold-unresolved-draft")
        self.assertFalse(self.fence.consume_draft(approval, plan))
        self.assertEqual(len(final["approvals"]), len(before["approvals"]) + 1)

    def test_wrong_terminal_identity_status_pending_and_version_hold(self):
        receipt = self.terminal()
        service = self.exchange.service
        original_app, original_published = encode(service.app), encode(service.draft)
        for field, value in (("id", "9OTHER000001"), ("pendingApplicationSubmission", {"id":"999999"}),
                             ("lastPublishedApplicationSubmission", {"id":"999999"})):
            service.app = parse(original_app)
            service.app[field] = value
            with self.assertRaises(ContractError): self.reconcile(receipt)
        service.app = parse(original_app)
        for field, value in (("id", "999999"), ("status", "PendingCommit"), ("visibility", "Private")):
            service.draft = parse(original_published)
            service.draft[field] = value
            with self.assertRaises(ContractError): self.reconcile(receipt)
        service.draft = parse(original_published)
        service.draft["applicationPackages"][0]["version"] = "1.17.9.0"
        with self.assertRaises(ContractError): self.reconcile(receipt)
        self.assertEqual(len(self.challenges), 2)
        self.assertEqual(self.snapshots()["reconciliations"], [])

    def test_changed_valid_authored_minima_never_reconcile_or_enable_next_claim(self):
        receipt = self.terminal()
        item = self.exchange.service.draft["applicationPackages"][0]
        item.update(minimumDirectXVersion="DirectX100", minimumSystemRam="Memory2GB")
        with self.assertRaises(ContractError): self.reconcile(receipt)
        next_plan = self.new_plan()
        with self.assertRaises(ContractError): self.fence.authorize_draft(next_plan, draft_approval(next_plan, self.clock))
        self.assertEqual(self.snapshots()["reconciliations"], [])
        self.assertEqual(local_status(self.fence, APP_ID), "hold-awaiting-terminal-reconciliation")

    def test_malformed_generated_arrays_never_reconcile(self):
        receipt = self.terminal()
        item = self.exchange.service.draft["applicationPackages"][0]
        for key, changed in (("languages", "en-US"), ("capabilities", {"runFullTrust":True}),
                             ("targetDeviceFamilies", {"Windows.Desktop":"10.0.22621.0"}),
                             ("languages", ["en-US", "en-US"]), ("capabilities", [None])):
            old = item[key]
            item[key] = changed
            with self.assertRaises(ContractError): self.reconcile(receipt)
            item[key] = old
        self.assertEqual(self.snapshots()["reconciliations"], [])
        self.assertEqual(len(self.challenges), 2)

    def test_well_shaped_wrong_desktop_generated_metadata_never_reconcile(self):
        receipt = self.terminal()
        item = self.exchange.service.draft["applicationPackages"][0]
        for key, changed in (("targetDeviceFamilies", ["Windows.Mobile min version 10.0.22621.0"]),
                             ("targetDeviceFamilies", ["Windows.Desktop min version 10.0.19041.0"]),
                             ("targetDeviceFamilies", ["Windows.Desktop"]), ("capabilities", ["internetClient"]),
                             ("capabilities", ["runFullTrust", "internetClient"]), ("languages", ["pt-PT"])):
            old = item[key]
            item[key] = changed
            with self.assertRaises(ContractError): self.reconcile(receipt)
            item[key] = old
        self.assertEqual(self.snapshots()["reconciliations"], [])
        self.assertEqual(len(self.challenges), 2)
        self.reconcile(receipt)  # Exact authored/manifest values are accepted.
        self.assertEqual(len(self.snapshots()["reconciliations"]), 1)

    def test_legacy_missing_package_evidence_holds_without_rewrite(self):
        receipt = self.terminal()
        # Disposable fixture only, emulate sterile bindings created by the
        # earlier prototype that did not have these package digests.
        with sqlite3.connect(Path(self.temp.name) / DB_NAME) as db:
            for table, key in (("approvals", receipt.plan.plan_sha256), ("approvals", receipt.fingerprint),
                               ("receipts", receipt.fingerprint)):
                value = json.loads(db.execute(f"SELECT binding FROM {table} WHERE fingerprint=?", (key,)).fetchone()[0])
                value.pop("package_minima"); value.pop("package_generated")
                db.execute(f"UPDATE {table} SET binding=? WHERE fingerprint=?",
                           (json.dumps(value, sort_keys=True, separators=(",", ":")), key))
        before = self.snapshots()
        calls = len(self.factories)
        with self.assertRaises(ContractError): self.reconcile(receipt)
        self.assertEqual(len(self.factories), calls)
        self.assertEqual(self.snapshots(), before)

    def test_mixed_legacy_consumed_draft_holds_terminal_and_next_claim(self):
        receipt = self.terminal()
        with sqlite3.connect(Path(self.temp.name) / DB_NAME) as db:
            row = db.execute("SELECT binding FROM approvals WHERE kind='draft' AND fingerprint=?", (receipt.plan.plan_sha256,)).fetchone()
            value = json.loads(row[0]); value.pop("package_minima"); value.pop("package_generated")
            db.execute("UPDATE approvals SET binding=? WHERE kind='draft' AND fingerprint=?",
                       (json.dumps(value, sort_keys=True, separators=(",", ":")), receipt.plan.plan_sha256))
        before = self.snapshots()
        factories = len(self.factories)
        with self.assertRaises(ContractError): self.reconcile(receipt)
        self.assertEqual(len(self.factories), factories)
        plan = self.new_plan()
        with self.assertRaises(ContractError): self.fence.authorize_draft(plan, draft_approval(plan, self.clock))
        self.assertEqual(self.snapshots(), before)

    def test_existing_terminal_event_with_partial_old_draft_never_claims(self):
        receipt = self.terminal()
        self.reconcile(receipt)
        with sqlite3.connect(Path(self.temp.name) / DB_NAME) as db:
            row = db.execute("SELECT binding FROM approvals WHERE kind='draft' AND fingerprint=?", (receipt.plan.plan_sha256,)).fetchone()
            value = json.loads(row[0]); value.pop("package_minima"); value.pop("package_generated")
            db.execute("UPDATE approvals SET binding=? WHERE kind='draft' AND fingerprint=?",
                       (json.dumps(value, sort_keys=True, separators=(",", ":")), receipt.plan.plan_sha256))
        before = self.snapshots()
        self.assertEqual(local_status(self.fence, APP_ID), "hold-unqualified-terminal-reconciliation")
        plan = self.new_plan()
        with self.assertRaises(ContractError): self.fence.authorize_draft(plan, draft_approval(plan, self.clock))
        self.assertEqual(self.snapshots(), before)

    def test_legacy_terminal_event_cannot_authorize_new_plan(self):
        receipt = self.terminal()
        self.reconcile(receipt)
        with sqlite3.connect(Path(self.temp.name) / DB_NAME) as db:
            row = db.execute("SELECT plan_fingerprint,binding FROM reconciliations").fetchone()
            value = json.loads(row[1]); value.pop("package_minima"); value.pop("package_generated")
            db.execute("UPDATE reconciliations SET binding=? WHERE plan_fingerprint=?",
                       (json.dumps(value, sort_keys=True, separators=(",", ":")), row[0]))
        before = self.snapshots()
        self.assertEqual(local_status(self.fence, APP_ID), "hold-unqualified-terminal-reconciliation")
        plan = self.new_plan()
        with self.assertRaises(ContractError): self.fence.authorize_draft(plan, draft_approval(plan, self.clock))
        self.assertEqual(self.snapshots(), before)

    def test_unconsumed_certification_or_wrong_provenance_no_factory(self):
        receipt = self.session.draft(self.request, self.package)
        with self.assertRaises(ContractError): self.reconcile(receipt)
        self.assertEqual(self.factories, [None])
        self.session.certification(self.request, self.package, receipt.fingerprint)
        changed = replace(self.profile, build=replace(self.profile.build, run_id=101))
        with self.assertRaises(ContractError):
            self.make_session(changed).reconcile_terminal(self.request, self.package, receipt.fingerprint)
        self.assertEqual(self.factories, [None, DRAFT_ID])

    def test_metadata_change_after_confirmation_holds(self):
        receipt = self.terminal()
        def change(c):
            self.exchange.service.draft["friendlyName"] = "Changed observation"
            return Decision(c.phase, c.challenge, True)
        self.response = change
        with self.assertRaises(ContractError): self.reconcile(receipt)
        self.assertEqual(self.snapshots()["reconciliations"], [])
        self.assertEqual(local_status(self.fence, APP_ID), "hold-awaiting-terminal-reconciliation")

    def test_terminal_approval_expiry_and_stale_challenge(self):
        receipt = self.terminal()
        cached = []
        def failed(c):
            cached.append(Decision(c.phase, c.challenge, True))
            self.authority.paths = False
            return cached[-1]
        self.response = failed
        with self.assertRaises(ContractError): self.reconcile(receipt)
        self.authority.paths = True
        self.response = lambda c: cached[0]
        with self.assertRaises(ContractError): self.reconcile(receipt)
        self.assertEqual(self.challenges[-1].fingerprint, self.challenges[-2].fingerprint)
        self.assertNotEqual(self.challenges[-1].challenge, self.challenges[-2].challenge)
        def expire(c):
            self.clock.now = c.deadline
            return Decision(c.phase, c.challenge, True)
        self.response = expire
        with self.assertRaises(ContractError): self.reconcile(receipt)
        self.assertEqual(self.snapshots()["reconciliations"], [])
        self.response = None
        self.reconcile(receipt)
        self.assertEqual(len(self.snapshots()["reconciliations"]), 1)

    def test_qualified_terminal_same_baseline_required_and_one_new_claim(self):
        receipt = self.terminal()
        self.reconcile(receipt)
        original_name = self.exchange.service.draft["friendlyName"]
        self.exchange.service.draft["friendlyName"] = "Changed exact baseline"
        plan = self.new_plan()
        with self.assertRaises(ContractError): self.fence.authorize_draft(plan, draft_approval(plan, self.clock))
        self.exchange.service.draft["friendlyName"] = original_name
        with self.assertRaises(ContractError): self.new_plan(version=self.package.version)
        plan = self.new_plan()
        approval = draft_approval(plan, self.clock)
        self.fence.authorize_draft(plan, approval)
        self.clock.now = approval.expires_at
        with self.assertRaises(ContractError): self.fence.consume_draft(approval, plan)
        self.assertEqual(local_status(self.fence, APP_ID), "terminal-reconciled-new-exact-plan-required")

    def test_two_concurrent_new_claims_only_one_and_no_ledger_reset(self):
        receipt = self.terminal()
        self.reconcile(receipt)
        plan_a, plan_b = self.new_plan("One"), self.new_plan("Two")
        approvals = [draft_approval(plan_a, self.clock), draft_approval(plan_b, self.clock)]
        for plan, approval in zip((plan_a, plan_b), approvals): self.fence.authorize_draft(plan, approval)
        barrier = threading.Barrier(2)
        def claim(pair):
            approval, plan = pair
            fence = DurableFence(Path(self.temp.name), clock=self.clock)
            barrier.wait(timeout=5)
            return fence.consume_draft(approval, plan)
        with ThreadPoolExecutor(max_workers=2) as pool:
            result = list(pool.map(claim, zip(approvals, (plan_a, plan_b))))
        self.assertEqual(sorted(result), [False, True])
        self.assertEqual(len(self.snapshots()["reconciliations"]), 1)
        self.assertEqual(len(self.snapshots()["receipts"]), 1)

    def test_v1_migration_explicit_and_preserves_every_old_row(self):
        self.terminal()
        before = self.snapshots()
        path = Path(self.temp.name) / DB_NAME
        # Disposable fixture only: simulate the exact previous v1 schema with
        # all prior rows present, not a production downgrade or restore.
        with sqlite3.connect(path) as db:
            db.execute("DROP TABLE reconciliations")
            db.execute("PRAGMA user_version=1")
        with self.assertRaises(ContractError): DurableFence(Path(self.temp.name), clock=self.clock)
        DurableFence(Path(self.temp.name), migrate_v1=True, clock=self.clock)
        self.assertEqual(self.snapshots(), before)
        with self.assertRaises(ContractError): DurableFence(Path(self.temp.name), migrate_v1=True, clock=self.clock)


if __name__ == "__main__":
    unittest.main()
