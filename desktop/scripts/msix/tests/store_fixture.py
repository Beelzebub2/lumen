"""Synthetic Store responses and an in-memory-only injected transport."""

from copy import deepcopy
from datetime import datetime, timedelta, timezone
from hashlib import sha256
from io import BytesIO
from zipfile import ZipFile

from store_submission.contract import Request
from store_submission.json_contract import ContractError, Number, encode, parse
from store_submission.package import Package
from store_submission.state_machine import Approval, CertificationApproval, certify, execute_draft, prepare

NOW = datetime(2030, 1, 1, 12, 0, tzinfo=timezone.utc)
APP_ID = "9SYNTHETIC01"
PUBLISHED_ID = "1110001"
DRAFT_ID = "1110002"
SAS = ("https://syntheticblob.blob.core.windows.net/ingestion/"
       "12345678-1234-1234-1234-123456789abc?sv=2024-11-04&sr=b&sig=synthetic-secret"
       "&se=2030-01-01T13%3A00%3A00Z&sp=rw&spr=https")


def fixture_package():
    out = BytesIO()
    with ZipFile(out, "w") as archive:
        archive.writestr("AppxManifest.xml", """
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
         xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities">
  <Identity Name="Example.PhoneDeskSync" Publisher="CN=Example" Version="1.17.1.0" ProcessorArchitecture="x64"/>
  <Resources><Resource Language="en-US" /></Resources>
  <Dependencies><TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.22621.0" MaxVersionTested="10.0.26100.0" /></Dependencies>
  <Capabilities><rescap:Capability Name="runFullTrust" /></Capabilities>
  <Applications><Application Id="PhoneDeskSync" EntryPoint="Windows.FullTrustApplication" /></Applications>
</Package>""")
        archive.writestr("PhoneDeskSync.exe", b"synthetic-not-an-executable")
    raw = out.getvalue()
    return Package("PhoneDeskSync_1.17.1.0_x64.msix", "1.17.1.0", "Example.PhoneDeskSync",
                   "CN=Example", sha256(raw).hexdigest(), raw)


def fixture_request():
    return Request(APP_ID, "en-us", "Synthetic release notes.", "a" * 40, True, True)


def fixture_app():
    return {"id": APP_ID, "packageIdentityName": "Example.PhoneDeskSync", "publisherName": "CN=Example",
            "pendingApplicationSubmission": None, "lastPublishedApplicationSubmission": {"id": PUBLISHED_ID}}


def fixture_published():
    base = {"title": "Synthetic app", "description": "Original description", "sortTitle": "Synthetic Sort",
            "releaseNotes": "Prior release notes", "privacyPolicy": "", "supportContact": "", "websiteUrl": "",
            "images": [{"fileName": "example.png", "fileStatus": "Uploaded", "id": "1110010",
                        "imageType": "Screenshot", "description": "Original image caption"}],
            "unmodeledExtension": {"precise": Number("9007199254740993123456789.012300"),
                                   "maybe": None, "empty": [], "unicode": "Olá"}}
    return {
        "id": PUBLISHED_ID, "status": "Published",
        "statusDetails": {"errors": [], "warnings": [], "certificationReports": []},
        "fileUploadUrl": None, "friendlyName": "Published fixture",
        "applicationCategory": "Productivity", "visibility": "Public",
        "targetPublishMode": "Manual", "targetPublishDate": "1601-01-01T00:00:00Z",
        "pricing": {"trialPeriod": "NoFreeTrial", "marketSpecificPricings": {"PT": "Tier2"},
                    "sales": [], "priceId": "Free", "isAdvancedPricingModel": True,
                    "unmodeledPrice": {"precision": Number("123456789012345678901.123"), "nullable": None}},
        "listings": {"en-US": {"baseListing": base, "platformOverrides": {"Windows81": {"description": "Legacy"}}},
                     "pt-PT": {"baseListing": {**deepcopy(base), "releaseNotes": "Notas"}, "platformOverrides": {}}},
        "hardwarePreferences": ["Touch"], "automaticBackupEnabled": False,
        "canInstallOnRemovableMedia": True, "isGameDvrEnabled": False, "gamingOptions": [],
        "hasExternalInAppProducts": False, "meetAccessibilityGuidelines": True, "notesForCertification": "Keep this",
        "applicationPackages": [{"fileName": "Old.msix", "fileStatus": "Uploaded", "id": "1110003",
                                 "version": "1.17.0.0", "architecture": "X64", "languages": ["en-US"],
                                 "capabilities": ["runFullTrust"], "minimumDirectXVersion": "None",
                                 "minimumSystemRam": "None", "targetDeviceFamilies": ["Windows.Desktop min version 10.0.22621.0"]}],
        "packageDeliveryOptions": {"packageRollout": {"isPackageRollout": False,
            "packageRolloutPercentage": Number("0.0"), "packageRolloutStatus": "PackageRolloutNotStarted",
            "fallbackSubmissionId": "0"}, "isMandatoryUpdate": False, "mandatoryUpdateEffectiveDate": "1601-01-01T00:00:00Z"},
        "enterpriseLicensing": "Online", "allowMicrosoftDecideAppAvailabilityToFutureDeviceFamilies": False,
        "allowTargetFutureDeviceFamilies": {"Desktop": True, "Mobile": False, "Holographic": False,
                                            "Xbox": False, "Team": False}, "trailers": [],
    }


class MockClock:
    def __init__(self):
        self.now = NOW

    def __call__(self):
        return self.now


class MockFence:
    def __init__(self):
        self.drafts = set()
        self.receipts = set()
        self.certifications = set()

    def consume_draft(self, approval, plan):
        key = approval.fingerprint
        if key in self.drafts:
            return False
        self.drafts.add(key)
        return True

    def register_receipt(self, receipt):
        key = receipt.fingerprint
        if key in self.receipts:
            return False
        self.receipts.add(key)
        return True

    def consume_certification(self, approval, receipt):
        key = approval.fingerprint
        if key not in self.receipts or key in self.certifications:
            return False
        self.certifications.add(key)
        return True


class MockTransport:
    def __init__(self):
        self.app = fixture_app()
        self.published = fixture_published()
        self.draft = None
        self.uploaded = None
        self.status = "PendingCommit"
        self.calls = []
        self.hooks = {}
        self.body = None

    def hook(self, name):
        action = self.hooks.get(name)
        if action:
            action(self)

    def get_application(self, app_id):
        assert app_id == APP_ID
        self.calls.append(("get_app", app_id))
        self.hook("get_app")
        return encode(self.app)

    def get_submission(self, app_id, sub_id):
        assert app_id == APP_ID
        self.calls.append(("get_submission", sub_id))
        if sub_id == PUBLISHED_ID:
            self.hook("get_published")
            return encode(self.published)
        assert sub_id == DRAFT_ID
        self.hook("get_draft")
        return encode(self.draft)

    def create_submission(self, app_id):
        assert app_id == APP_ID and self.draft is None
        self.calls.append(("create", app_id))
        self.draft = deepcopy(self.published)
        self.draft.update(id=DRAFT_ID, status="PendingCommit", fileUploadUrl=SAS, friendlyName="New fixture")
        self.app["pendingApplicationSubmission"] = {"id": DRAFT_ID}
        self.hook("create")
        return encode(self.draft)

    def update_submission(self, app_id, sub_id, body):
        assert app_id == APP_ID and sub_id == DRAFT_ID
        self.calls.append(("update", sub_id))
        self.body = parse(body)
        for key, value in self.body.items():
            if key != "applicationPackages":
                self.draft[key] = deepcopy(value)
        self.draft["pricing"]["isAdvancedPricingModel"] = self.published["pricing"]["isAdvancedPricingModel"]
        self.draft["packageDeliveryOptions"]["packageRollout"].update(
            packageRolloutStatus="PackageRolloutNotStarted", fallbackSubmissionId="0")
        old = deepcopy(self.published["applicationPackages"][0])
        old["fileStatus"] = "PendingDelete"
        new = deepcopy(self.body["applicationPackages"][1])
        new.update(version=None, architecture=None)
        self.draft["applicationPackages"] = [old, new]
        self.hook("update")
        return encode(self.draft)

    def upload(self, sas, data):
        assert sas == self.draft["fileUploadUrl"]
        self.calls.append(("upload", "synthetic"))
        self.uploaded = data
        self.hook("upload")

    def read_upload(self, sas, max_bytes):
        assert sas == self.draft["fileUploadUrl"]
        self.calls.append(("read_upload", "synthetic"))
        self.hook("read_upload")
        assert len(self.uploaded) <= max_bytes
        return self.uploaded

    def get_status(self, app_id, sub_id):
        assert app_id == APP_ID and sub_id == DRAFT_ID
        self.calls.append(("status", sub_id))
        self.hook("status")
        return encode({"status": self.status})

    def commit_submission(self, app_id, sub_id):
        assert app_id == APP_ID and sub_id == DRAFT_ID
        self.calls.append(("commit", sub_id))
        self.status = "CommitStarted"
        self.hook("commit")


def draft_approval(plan, clock):
    return Approval(plan.plan_sha256, clock() + timedelta(minutes=10), True)


def cert_approval(receipt, clock):
    return CertificationApproval(receipt.fingerprint, receipt.publish_mode, clock() + timedelta(minutes=5), True)


def mutations(transport):
    return [op for op, _ in transport.calls if op in {"create", "update", "upload", "commit"}]


class SimulationCaseHelpers:
    def setUp(self):
        self.transport = MockTransport()
        self.fence = MockFence()
        self.clock = MockClock()
        self.plan = prepare(self.transport, fixture_package(), fixture_request())
        self.approval = draft_approval(self.plan, self.clock)

    def run_draft(self):
        return execute_draft(self.transport, self.fence, self.plan, self.approval, self.clock)

    def run_cert(self, receipt, approval=None):
        return certify(self.transport, self.fence, receipt, approval or cert_approval(receipt, self.clock), self.clock)

    def assert_hold(self, expected_mutations, operation=None):
        with self.assertRaises(ContractError) as raised:
            (operation or self.run_draft)()
        self.assertNotIn("synthetic-secret", str(raised.exception))
        self.assertEqual(mutations(self.transport), expected_mutations)
