import unittest
from dataclasses import replace
from hashlib import sha256
from io import BytesIO
from zipfile import ZipFile

from store_fixture import NOW, SAS, MockTransport, fixture_package, fixture_request
from store_submission.json_contract import ContractError, Number, encode, equal, parse
from store_submission.package import upload_zip, validate_sas, verify_package
from store_submission.state_machine import prepare


class JsonContractTests(unittest.TestCase):
    def test_lossless_tree(self):
        raw = b'{"b":[null,[],{},true],"a":9007199254740993123456789.012300,"z":-0.00e+3}'
        parsed = parse(raw)
        self.assertEqual(parsed["a"], Number("9007199254740993123456789.012300"))
        self.assertEqual(parsed["z"], Number("-0.00e+3"))
        self.assertTrue(equal(parsed, parse(encode(parsed))))
        self.assertFalse(equal(parsed, parse(raw.replace(b"012300", b"0123"))))
        self.assertFalse(equal(parse(b'{"x":null}'), parse(b'{}')))
        self.assertFalse(equal(parse(b'{"x":[1,2]}'), parse(b'{"x":[2,1]}')))

    def test_duplicate_keys(self):
        for raw in (b'{"x":1,"x":2}', b'{"x":{"A":1,"a":2}}', b'{"x":1,"\\u0078":2}'):
            with self.subTest(raw=raw), self.assertRaises(ContractError):
                parse(raw)

    def test_invalid_or_bounded_json(self):
        for raw in (b'\xef\xbb\xbf{}', b'{"x":"\xff"}', b'[]', b'{"x":NaN}',
                    b'{"x":"\\uD800"}', b'{"x":' + b'['*66 + b'0' + b']'*66 + b'}',
                    b' ' * (4*1024*1024+1)):
            with self.subTest(length=len(raw)), self.assertRaises(ContractError):
                parse(raw)

    def test_no_float_projection(self):
        with self.assertRaises(ContractError):
            encode({"x": 0.1})


class PlannerTests(unittest.TestCase):
    def setUp(self):
        self.transport = MockTransport()
        self.package = fixture_package()
        self.request = fixture_request()

    def plan(self):
        return prepare(self.transport, self.package, self.request)

    def test_preserves_complete_raw_metadata(self):
        plan = self.plan()
        payload = parse(plan.expected_body)
        expected = parse(encode(self.transport.published))
        orig = expected["listings"]
        current = payload["listings"]
        self.assertEqual(current["en-US"]["baseListing"]["releaseNotes"], self.request.notes)
        current["en-US"]["baseListing"]["releaseNotes"] = orig["en-US"]["baseListing"]["releaseNotes"]
        self.assertTrue(equal(current, orig))
        self.assertEqual(current["en-US"]["baseListing"]["sortTitle"], "Synthetic Sort")
        self.assertEqual(current["en-US"]["baseListing"]["images"][0]["description"], "Original image caption")
        self.assertEqual(current["en-US"]["baseListing"]["unmodeledExtension"]["precise"],
                         Number("9007199254740993123456789.012300"))
        price = expected["pricing"].copy()
        price.pop("isAdvancedPricingModel")
        self.assertTrue(equal(payload["pricing"], price))
        self.assertEqual(payload["applicationPackages"], [
            {"fileName": "Old.msix", "fileStatus": "PendingDelete", "minimumDirectXVersion": "None", "minimumSystemRam": "None"},
            {"fileName": self.package.filename, "fileStatus": "PendingUpload", "minimumDirectXVersion": "None", "minimumSystemRam": "None"},
        ])
        self.assertNotIn("fileUploadUrl", payload)
        self.assertEqual(len(plan.plan_sha256), 64)

    def test_unknown_top_level_and_missing_critical_fields(self):
        for field in ("unknownTop", "applicationCategory", "pricing", "allowTargetFutureDeviceFamilies",
                      "visibility", "targetPublishMode", "packageDeliveryOptions", "listings"):
            with self.subTest(field=field):
                self.transport = MockTransport()
                if field == "unknownTop":
                    self.transport.published[field] = None
                else:
                    self.transport.published.pop(field)
                with self.assertRaises(ContractError):
                    self.plan()

    def test_invalid_critical_fields(self):
        for field, value in (("applicationCategory", "NotSet"), ("applicationCategory", []),
                             ("visibility", "NotSet"), ("targetPublishMode", "Unsupported"),
                             ("allowMicrosoftDecideAppAvailabilityToFutureDeviceFamilies", None)):
            with self.subTest(field=field, value=value):
                self.transport = MockTransport()
                self.transport.published[field] = value
                with self.assertRaises(ContractError):
                    self.plan()

    def test_missing_family_and_invalid_pricing(self):
        self.transport.published["allowTargetFutureDeviceFamilies"].pop("Team")
        with self.assertRaises(ContractError):
            self.plan()
        for price in ("Base", "", None):
            with self.subTest(price=price):
                self.transport = MockTransport()
                self.transport.published["pricing"]["priceId"] = price
                with self.assertRaises(ContractError):
                    self.plan()

    def test_pending_explicit_and_ambiguous(self):
        self.transport.app["pendingApplicationSubmission"] = {"id": "123"}
        with self.assertRaises(ContractError):
            self.plan()
        self.transport.app.pop("pendingApplicationSubmission")
        with self.assertRaises(ContractError):
            self.plan()

    def test_app_identity_mismatch(self):
        self.transport.app["publisherName"] = "CN=Other"
        with self.assertRaises(ContractError):
            self.plan()

    def test_locale_and_asset(self):
        self.request = replace(self.request, locale="de-DE")
        with self.assertRaises(ContractError):
            self.plan()
        self.request = fixture_request()
        self.transport.published["listings"]["en-US"]["baseListing"]["images"][0]["fileStatus"] = "PendingUpload"
        with self.assertRaises(ContractError):
            self.plan()

    def test_package_variants_or_downgrade(self):
        old = self.transport.published["applicationPackages"][0]
        self.transport.published["applicationPackages"].append(old.copy())
        with self.assertRaises(ContractError):
            self.plan()
        self.transport.published["applicationPackages"].pop()
        old["version"] = self.package.version
        with self.assertRaises(ContractError):
            self.plan()

    def test_confirmation_and_source(self):
        for changes in ({"replace_single_package": False}, {"exclusive_operation": False}, {"source_sha": "main"}):
            with self.subTest(changes=changes):
                self.request = replace(fixture_request(), **changes)
                with self.assertRaises(ContractError):
                    self.plan()


class PackageTests(unittest.TestCase):
    def test_verified_single_archive(self):
        package = fixture_package()
        archive = upload_zip(package)
        self.assertEqual(archive, upload_zip(package))
        with ZipFile(BytesIO(archive)) as bundle:
            self.assertEqual(bundle.namelist(), [package.filename])
            self.assertEqual(bundle.read(package.filename), package.content)

    def test_bad_digest_and_identity(self):
        package = fixture_package()
        for changes in ({"sha256": "0"*64}, {"publisher": "CN=Wrong"}, {"filename": "../wrong.msix"}):
            with self.subTest(changes=changes), self.assertRaises(ContractError):
                verify_package(replace(package, **changes))

    def test_unsafe_zip_member(self):
        package = fixture_package()
        out = BytesIO()
        with ZipFile(out, "w") as archive:
            archive.writestr("../bad", b"synthetic")
        content = out.getvalue()
        with self.assertRaises(ContractError):
            verify_package(replace(package, content=content, sha256=sha256(content).hexdigest()))

    def test_sas_validation(self):
        validate_sas(SAS, NOW)
        # Microsoft's official Store example uses sp=rwl and no spr/st.
        validate_sas(SAS.replace("sp=rw", "sp=rwl").replace("&spr=https", "").replace("2024-11-04", "2014-02-14"), NOW)
        validate_sas(SAS + "&st=2030-01-01T11%3A59%3A00Z", NOW)
        for bad in (SAS.replace("https://", "http://"), SAS.replace("syntheticblob.blob.core.windows.net", "example.invalid"),
                    SAS.replace("/ingestion/", "/wrong/"), SAS.replace("&sp=rw", "&sp=w"),
                    SAS+"&sp=rw", " "+SAS, SAS.replace("2030-01-01T13", "2030-01-01T11"),
                    SAS.replace("sp=rw", "sp=rwd"), SAS.replace("sp=rw", "sp=rwdelete"),
                    SAS.replace("sp=rw", "sp=rww"), SAS.replace("sp=rw", "sp=rwlw"),
                    SAS.replace("sp=rw", "sp=wr"), SAS+"&unknown=1", SAS+"&si=policy", SAS+"&SIG=extra",
                    SAS+"&st=2030-01-01T12%3A01%3A00Z", SAS+"&st=not-a-date",
                    SAS.replace("2024-11-04", "not-a-version")):
            with self.subTest(), self.assertRaises(ContractError) as raised:
                validate_sas(bad, NOW)
            self.assertNotIn("synthetic-secret", str(raised.exception))


if __name__ == "__main__":
    unittest.main()
