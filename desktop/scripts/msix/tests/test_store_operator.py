"""Synthetic operator authority and Store exchange; no real providers."""

from contextlib import contextmanager
from dataclasses import replace
from datetime import timedelta
from io import BytesIO
from pathlib import Path
import hashlib
import tempfile
import unittest
import zipfile

from store_fixture import APP_ID, DRAFT_ID, MockClock, fixture_package, fixture_request, mutations
from test_store_http import FakeExchange
from store_submission.durable_fence import DurableFence
from store_submission.http_transport import Token, StoreTransport
from store_submission.json_contract import ContractError, encode, parse
from store_submission.operator_plan import BuildEvidence, OperatorProfile
from store_submission.operator_session import Decision, OperatorSession
from store_submission.operator_status import local_status, observe_published


class FakeAuthority:
    def __init__(self):
        self.lock = True
        self.paths = True
        self.inside = False
        self.observed = None

    @contextmanager
    def exclusive(self, profile):
        assert not self.inside
        self.inside = self.lock
        try:
            yield self.lock
        finally:
            self.inside = False

    def operator_and_paths_verified(self, profile):
        assert self.inside
        return self.paths

    def verify_build(self, profile, package):
        assert self.inside
        return self.observed if self.observed is not None else profile.build


class OperatorTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.clock = MockClock()
        self.fence = DurableFence(Path(self.temp.name), initialize=True, clock=self.clock)
        self.exchange = FakeExchange()
        self.authority = FakeAuthority()
        self.request = fixture_request()
        # Distinct synthetic configured identity (not the workflow placeholder).
        package = fixture_package()
        content = BytesIO()
        with zipfile.ZipFile(BytesIO(package.content)) as source, zipfile.ZipFile(content, "w") as target:
            for name in source.namelist():
                target.writestr(name, source.read(name).replace(b"Example.PhoneDeskSync", b"Synthetic.PhoneDeskSync"))
        raw = content.getvalue()
        self.package = replace(package, name="Synthetic.PhoneDeskSync", content=raw, sha256=hashlib.sha256(raw).hexdigest())
        self.exchange.service.app["packageIdentityName"] = self.package.name
        build = BuildEvidence(1491809710, ".github/workflows/microsoft-store.yml", "b"*40,
                              self.request.source_sha, "c"*40, 100, 200, self.package.sha256,
                              self.package.name, self.package.publisher, self.package.version,
                              True, True, True, True, True)
        self.profile = OperatorProfile("S-1-5-21-1234", APP_ID, build)
        self.factories = []
        self.challenges = []
        self.response = None
        self.session = self.make_session()

    def make_session(self, profile=None):
        return OperatorSession(profile or self.profile, self.authority, self.fence, self.factory,
                               self.confirm, self.clock)

    def factory(self, profile, draft):
        assert self.authority.inside
        self.factories.append(draft)
        return StoreTransport(self.exchange, APP_ID, Token("synthetic-token", self.clock.now + timedelta(hours=1)),
                              self.clock, certification_id=draft)

    def confirm(self, challenge):
        assert self.authority.inside
        self.challenges.append(challenge)
        if self.response:
            return self.response(challenge)
        return Decision(challenge.phase, challenge.challenge, True)

    def test_exact_draft_separate_cert_and_reopen(self):
        receipt = self.session.draft(self.request, self.package)
        self.assertEqual(self.factories, [None])
        self.assertEqual(mutations(self.exchange.service), ["create", "update", "upload"])
        self.assertEqual(local_status(self.fence, APP_ID), "hold-awaiting-exact-certification")
        self.fence = DurableFence(Path(self.temp.name), clock=self.clock)
        self.session = self.make_session()
        self.assertEqual(self.session.certification(self.request, self.package, receipt.fingerprint), "CommitStarted")
        self.assertEqual(self.factories, [None, DRAFT_ID])
        self.assertEqual([x.phase for x in self.challenges], ["draft", "certification"])
        self.assertNotEqual(self.challenges[0].challenge, self.challenges[1].challenge)
        self.assertEqual(self.challenges[1].mode, "Manual")
        self.assertEqual(mutations(self.exchange.service), ["create", "update", "upload", "commit"])
        with self.assertRaises(ContractError):
            self.session.certification(self.request, self.package, receipt.fingerprint)
        with self.assertRaises(ContractError):
            self.session.draft(self.request, self.package)
        self.assertEqual(self.factories, [None, DRAFT_ID])

    def test_bad_evidence_does_not_open_transport(self):
        changes = {"repository_id": 1, "workflow_path": "other.yml", "workflow_revision": "d"*40,
                   "source_revision": "d"*40, "source_tree": "d"*40, "run_id": 101,
                   "artifact_id": 201, "artifact_sha256": "0"*64, "package_name": "Wrong",
                   "publisher": "CN=wrong", "version": "0.0.0.0", "source_on_canonical_main": False,
                   "configured_store_identity": False, "source_verified": False, "build_verified": False,
                   "store_only": False}
        for field, value in changes.items():
            with self.subTest(field=field):
                self.authority.observed = replace(self.profile.build, **{field:value})
                with self.assertRaises(ContractError):
                    self.session.draft(self.request, self.package)
        self.assertFalse(self.factories)
        self.assertFalse(self.exchange.requests)

    def test_unqualified_manifest_holds_before_transport_even_with_matching_hash(self):
        content = BytesIO()
        with zipfile.ZipFile(BytesIO(self.package.content)) as source, zipfile.ZipFile(content, "w") as target:
            for name in source.namelist():
                target.writestr(name, source.read(name).replace(b"Windows.Desktop", b"Windows.Mobile"))
        raw = content.getvalue()
        package = replace(self.package, content=raw, sha256=hashlib.sha256(raw).hexdigest())
        profile = replace(self.profile, build=replace(self.profile.build, artifact_sha256=package.sha256))
        with self.assertRaises(ContractError): self.make_session(profile).draft(self.request, package)
        self.assertFalse(self.factories)

    def test_wrong_local_gate_and_profile(self):
        self.authority.lock = False
        with self.assertRaises(ContractError): self.session.draft(self.request, self.package)
        self.authority.lock = True
        self.authority.paths = False
        with self.assertRaises(ContractError): self.session.draft(self.request, self.package)
        self.authority.paths = True
        with self.assertRaises(ContractError): self.make_session(replace(self.profile, app_id="9OTHER000001")).draft(self.request, self.package)
        with self.assertRaises(ContractError): self.session.draft(self.request, replace(self.package, content=b"changed"))
        self.assertFalse(self.factories)

    def test_denial_wrong_phase_and_expiry_do_not_create(self):
        for answer in (lambda c: Decision(c.phase,c.challenge,False),
                       lambda c: Decision("certification",c.challenge,True),
                       lambda c: Decision(c.phase,"wrong",True), lambda _: True):
            self.response = answer
            with self.assertRaises(ContractError): self.session.draft(self.request, self.package)
        def expired(c):
            self.clock.now = c.deadline
            return Decision(c.phase,c.challenge,True)
        self.response = expired
        with self.assertRaises(ContractError): self.session.draft(self.request, self.package)
        self.assertFalse(mutations(self.exchange.service))
        self.assertEqual(local_status(self.fence, APP_ID), "idle")

    def test_cached_draft_decision_rejected_after_failed_post_confirmation_gate(self):
        cached = []
        def first(challenge):
            cached.append(Decision(challenge.phase, challenge.challenge, True))
            self.authority.paths = False
            return cached[-1]
        self.response = first
        with self.assertRaises(ContractError): self.session.draft(self.request, self.package)
        self.authority.paths = True
        self.response = lambda _: cached[0]
        with self.assertRaises(ContractError): self.session.draft(self.request, self.package)
        self.assertEqual(self.challenges[0].fingerprint, self.challenges[1].fingerprint)
        self.assertEqual(self.challenges[0].deadline, self.challenges[1].deadline)
        self.assertNotEqual(self.challenges[0].challenge, self.challenges[1].challenge)
        self.assertFalse(mutations(self.exchange.service))
        self.assertEqual(local_status(self.fence, APP_ID), "idle")
        # A newly displayed and approved attempt can continue; no prior
        # challenge or durable approval was accepted or reused.
        self.response = None
        self.session.draft(self.request, self.package)
        self.assertEqual(len({c.challenge for c in self.challenges}), 3)

    def test_cached_certification_decision_rejected_after_failed_post_confirmation_gate(self):
        receipt = self.session.draft(self.request, self.package)
        cached = []
        def first(challenge):
            cached.append(Decision(challenge.phase, challenge.challenge, True))
            self.authority.paths = False
            return cached[-1]
        self.response = first
        with self.assertRaises(ContractError):
            self.session.certification(self.request, self.package, receipt.fingerprint)
        self.authority.paths = True
        self.response = lambda _: cached[0]
        with self.assertRaises(ContractError):
            self.session.certification(self.request, self.package, receipt.fingerprint)
        self.assertEqual(self.challenges[1].fingerprint, self.challenges[2].fingerprint)
        self.assertEqual(self.challenges[1].deadline, self.challenges[2].deadline)
        self.assertNotEqual(self.challenges[1].challenge, self.challenges[2].challenge)
        self.assertEqual(mutations(self.exchange.service), ["create", "update", "upload"])
        self.assertEqual(local_status(self.fence, APP_ID), "hold-awaiting-exact-certification")
        self.response = None
        self.session.certification(self.request, self.package, receipt.fingerprint)
        self.assertEqual(len({c.challenge for c in self.challenges}), 4)
        self.assertEqual(mutations(self.exchange.service), ["create", "update", "upload", "commit"])

    def test_expired_or_changed_receipt_stops_before_transport(self):
        receipt = self.session.draft(self.request, self.package)
        with self.assertRaises(ContractError):
            self.session.certification(replace(self.request, notes="Different notes"), self.package, receipt.fingerprint)
        with self.assertRaises(ContractError):
            self.session.certification(self.request, self.package, "0"*64)
        self.clock.now = receipt.expires_at
        with self.assertRaises(ContractError):
            self.session.certification(self.request, self.package, receipt.fingerprint)
        self.assertEqual(self.factories, [None])
        self.assertEqual(local_status(self.fence, APP_ID), "hold-awaiting-exact-certification")
        self.assertEqual(mutations(self.exchange.service), ["create", "update", "upload"])

    def test_exact_operator_and_provenance_bound_across_phases(self):
        receipt = self.session.draft(self.request, self.package)
        changed_build = replace(self.profile.build, run_id=101)
        for profile in (replace(self.profile, build=changed_build),
                        replace(self.profile, operator_sid="S-1-5-21-5678")):
            with self.assertRaises(ContractError):
                self.make_session(profile).certification(self.request, self.package, receipt.fingerprint)
        self.assertEqual(self.factories, [None])
        record = self.fence.read_receipt(receipt.fingerprint)
        self.assertEqual(len(record["operator_context"]), 64)
        self.assertNotIn(self.profile.operator_sid, str(record))
        self.assertEqual(mutations(self.exchange.service), ["create", "update", "upload"])

    def test_changed_draft_pending_or_blob_prevents_cert_decision(self):
        receipt = self.session.draft(self.request, self.package)
        original = self.exchange.service.app["pendingApplicationSubmission"]
        self.exchange.service.app["pendingApplicationSubmission"] = {"id":"999999"}
        with self.assertRaises(ContractError): self.session.certification(self.request, self.package, receipt.fingerprint)
        self.exchange.service.app["pendingApplicationSubmission"] = original
        self.exchange.service.draft["visibility"] = "Private"
        with self.assertRaises(ContractError): self.session.certification(self.request, self.package, receipt.fingerprint)
        self.exchange.service.draft["visibility"] = "Public"
        self.exchange.service.uploaded = b"wrong"
        with self.assertRaises(ContractError): self.session.certification(self.request, self.package, receipt.fingerprint)
        self.assertEqual(len(self.challenges), 1)
        self.assertEqual(mutations(self.exchange.service), ["create", "update", "upload"])

    def test_certification_requires_new_decision(self):
        receipt = self.session.draft(self.request, self.package)
        first = self.challenges[0]
        self.response = lambda _: Decision(first.phase, first.challenge, True)
        with self.assertRaises(ContractError): self.session.certification(self.request, self.package, receipt.fingerprint)
        self.assertEqual(mutations(self.exchange.service), ["create", "update", "upload"])
        self.assertEqual(local_status(self.fence, APP_ID), "hold-awaiting-exact-certification")

    def test_terminal_observation_never_releases_fence(self):
        receipt = self.session.draft(self.request, self.package)
        self.session.certification(self.request, self.package, receipt.fingerprint)
        app = {**self.exchange.service.app, "pendingApplicationSubmission": None,
               "lastPublishedApplicationSubmission": {"id": DRAFT_ID}}
        published = parse(encode(self.exchange.service.draft))
        published["status"] = "Published"
        item = published["applicationPackages"][1]
        item.update(fileStatus="Uploaded", id="2220001", version=self.package.version, architecture="X64",
                    languages=["en-US"], capabilities=["runFullTrust"], targetDeviceFamilies=["Windows.Desktop min version 10.0.22621.0"])
        published["applicationPackages"] = [item]
        self.assertEqual(observe_published(self.fence, APP_ID, receipt.fingerprint, encode(app), encode(published)),
                         "hold-exact-published-metadata-observed")
        published["visibility"] = "Private"
        self.assertEqual(observe_published(self.fence, APP_ID, receipt.fingerprint, encode(app), encode(published)),
                         "hold-terminal-evidence-unqualified")
        self.assertEqual(local_status(self.fence, APP_ID), "hold-awaiting-terminal-reconciliation")
        with self.assertRaises(ContractError): self.session.draft(self.request, self.package)


if __name__ == "__main__":
    unittest.main()
