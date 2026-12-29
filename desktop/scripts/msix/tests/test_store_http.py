"""Synthetic restricted transport and exact state machine integration."""

import unittest
from dataclasses import replace
from datetime import timedelta
from urllib.parse import parse_qs
from unittest.mock import patch

from store_fixture import (
    APP_ID, DRAFT_ID, PUBLISHED_ID, NOW, SAS, MockClock, MockFence, MockTransport,
    cert_approval, draft_approval, fixture_package, fixture_request, mutations,
)
from store_submission.http_contract import (
    AUTH_HOST, STORE_HOST, BLOB_HOST, HttpResponse, HttpRequest, MAX_BLOB,
    headers_map, md5_header, validate_request,
)
from store_submission.http_transport import Token, StoreTransport, authenticate
from store_submission.json_contract import ContractError, Number, encode
from store_submission.state_machine import prepare, execute_draft, certify

FAKE_SAS = SAS.replace("syntheticblob.blob.core.windows.net", BLOB_HOST)
TENANT = "00000000-0000-0000-0000-000000000001"
CLIENT = "00000000-0000-0000-0000-000000000002"


def json_reply(raw, status=200):
    return HttpResponse(status, (("Content-Type", "application/json; charset=utf-8"),), raw)


class FakeExchange:
    """No actual HTTP. Translate exact request to the existing synthetic service."""
    def __init__(self):
        self.service = MockTransport()
        self.service.hooks["create"] = lambda t: t.draft.update(fileUploadUrl=FAKE_SAS)
        self.requests = []
        self.override = None

    def send(self, req):
        self.requests.append(req)
        if self.override is not None:
            result = self.override(req)
            if result is not None:
                return result
        if req.host == AUTH_HOST:
            return json_reply(encode({"access_token": "synthetic-token", "token_type": "Bearer", "expires_in": "3600"}))
        if req.host == BLOB_HOST:
            sas = "https://" + req.host + req.path
            if req.method == "PUT":
                self.service.upload(sas, req.body)
                return HttpResponse(201, (("Content-MD5", md5_header(req.body)),), b"")
            content = self.service.read_upload(sas, req.response_limit)
            return HttpResponse(200, (("Content-Length", str(len(content))),), content)
        assert req.host == STORE_HOST
        parts = req.path.split("/")
        assert parts[4] == APP_ID
        if len(parts) == 5:
            return json_reply(self.service.get_application(APP_ID))
        assert parts[5] == "submissions"
        if len(parts) == 6:
            return json_reply(self.service.create_submission(APP_ID), 201)
        sub = parts[6]
        if len(parts) == 7:
            if req.method == "GET":
                return json_reply(self.service.get_submission(APP_ID, sub))
            return json_reply(self.service.update_submission(APP_ID, sub, req.body))
        if parts[7] == "status":
            return json_reply(self.service.get_status(APP_ID, sub))
        assert parts[7] == "commit"
        self.service.commit_submission(APP_ID, sub)
        return json_reply(encode({"status": "CommitStarted"}))


class TransportTests(unittest.TestCase):
    def setUp(self):
        self.exchange = FakeExchange()
        self.clock = MockClock()
        self.token = Token("synthetic-token", NOW + timedelta(hours=1))
        self.transport = StoreTransport(self.exchange, APP_ID, self.token, self.clock)

    def test_auth_exact_resource_and_redaction(self):
        token = authenticate(self.exchange, TENANT, CLIENT, "synthetic-client-secret", self.clock)
        request = self.exchange.requests[0]
        self.assertEqual((request.host, request.method, request.path), (AUTH_HOST, "POST", f"/{TENANT}/oauth2/token"))
        form = parse_qs(request.body.decode())
        self.assertEqual(form["resource"], ["https://manage.devcenter.microsoft.com"])
        self.assertEqual(form["grant_type"], ["client_credentials"])
        self.assertNotIn("authorization", headers_map(request.headers))
        self.assertNotIn("synthetic-client-secret", repr(request))
        self.assertNotIn("synthetic-token", repr(token))
        self.assertEqual(token.expires_at, NOW + timedelta(hours=1))

    def test_auth_ignores_duplicate_unrelated_cookie_headers(self):
        raw = encode({"access_token":"synthetic-token","token_type":"Bearer","expires_in":"3600"})
        self.exchange.override = lambda _: HttpResponse(200, (("Content-Type","application/json"),
            ("Set-Cookie","one=synthetic"),("Set-Cookie","two=synthetic")), raw)
        self.assertEqual(authenticate(self.exchange, TENANT, CLIENT, "synthetic-client-secret", self.clock).value,
                         "synthetic-token")

    def test_auth_invalid_response_no_retry(self):
        for result in (json_reply(encode({"access_token":"synthetic-secret", "token_type":"Bearer", "expires_in":Number("7200")})),
                       HttpResponse(302, (("Location","https://example.invalid"),), b""),
                       HttpResponse(401, (), b"synthetic-token")):
            with self.subTest():
                self.exchange = FakeExchange()
                self.exchange.override = lambda _: result
                with self.assertRaises(ContractError) as raised:
                    authenticate(self.exchange, TENANT, CLIENT, "synthetic-client-secret", self.clock)
                self.assertEqual(len(self.exchange.requests), 1)
                self.assertNotIn("synthetic", str(raised.exception))

    def test_integrated_draft_and_separate_cert_transport(self):
        plan = prepare(self.transport, fixture_package(), fixture_request())
        fence = MockFence()
        receipt = execute_draft(self.transport, fence, plan, draft_approval(plan, self.clock), self.clock)
        self.assertEqual(mutations(self.exchange.service), ["create", "update", "upload"])
        with self.assertRaises(ContractError):
            self.transport.commit_submission(APP_ID, DRAFT_ID)
        cert_transport = StoreTransport(self.exchange, APP_ID, self.token, self.clock, certification_id=receipt.draft_id)
        self.assertEqual(certify(cert_transport, fence, receipt, cert_approval(receipt, self.clock), self.clock), "CommitStarted")
        self.assertEqual(mutations(self.exchange.service), ["create", "update", "upload", "commit"])
        for request in self.exchange.requests:
            headers = headers_map(request.headers)
            if request.host == STORE_HOST:
                self.assertEqual(headers["authorization"], "Bearer synthetic-token")
                self.assertTrue(request.path.startswith("/v1.0/my/applications/" + APP_ID))
            else:
                self.assertEqual(request.host, BLOB_HOST)
                self.assertNotIn("authorization", headers)
                self.assertNotIn("synthetic-secret", repr(request))
                if request.method == "PUT":
                    self.assertEqual(headers["if-none-match"], "*")
                    self.assertEqual(headers["x-ms-blob-type"], "BlockBlob")
                    self.assertEqual(headers["content-md5"], md5_header(request.body))
        self.assertEqual([x for x in self.exchange.service.calls if x[0] in ("update", "commit")],
                         [("update", DRAFT_ID), ("commit", DRAFT_ID)])

    def test_wrong_host_path_app_and_no_discovery(self):
        with self.assertRaises(ContractError):
            self.transport.get_application("9OTHER000001")
        with self.assertRaises(ContractError):
            self.transport.get_submission(APP_ID, "../123")
        with self.assertRaises(ContractError):
            self.transport.create_submission(APP_ID)
        with self.assertRaises(ContractError):
            self.transport.read_upload(FAKE_SAS, 1)
        self.assertFalse(self.exchange.requests)
        self.assertFalse(hasattr(self.transport, "delete_submission"))
        self.assertFalse(hasattr(self.transport, "list_submissions"))
        for host, method, path in (("example.invalid", "GET", "/"), (STORE_HOST, "DELETE", "/v1.0/my/applications/"+APP_ID),
                                   (STORE_HOST, "GET", "/v1.0/my/applications"),
                                   (BLOB_HOST, "GET", "/ingestion/wrong")):
            with self.subTest():
                req = HttpRequest(host, method, path, (("Accept-Encoding", "identity"),), b"", 8, 2)
                with self.assertRaises(ContractError):
                    validate_request(req, NOW)

    def test_submission_reads_require_exact_observed_scope(self):
        for selected in (PUBLISHED_ID, DRAFT_ID, "999999"):
            with self.assertRaises(ContractError):
                self.transport.get_submission(APP_ID, selected)
        self.assertFalse(self.exchange.requests)
        self.transport.get_application(APP_ID)
        self.transport.get_submission(APP_ID, PUBLISHED_ID)
        before = len(self.exchange.requests)
        for selected in (DRAFT_ID, "999999"):
            with self.assertRaises(ContractError):
                self.transport.get_submission(APP_ID, selected)
        with self.assertRaises(ContractError):
            self.transport.get_submission("9OTHER000001", PUBLISHED_ID)
        self.assertEqual(len(self.exchange.requests), before)
        self.transport.create_submission(APP_ID)
        self.transport.get_submission(APP_ID, DRAFT_ID)
        before = len(self.exchange.requests)
        with self.assertRaises(ContractError):
            self.transport.get_submission(APP_ID, "999999")
        self.assertEqual(len(self.exchange.requests), before)

    def test_submission_response_must_match_requested_id(self):
        self.transport.get_application(APP_ID)
        self.exchange.override = lambda _: json_reply(encode({"id":"999999"}))
        with self.assertRaises(ContractError):
            self.transport.get_submission(APP_ID, PUBLISHED_ID)
        self.exchange.override = None
        self.transport.create_submission(APP_ID)
        self.exchange.override = lambda _: json_reply(encode({"id":PUBLISHED_ID}))
        with self.assertRaises(ContractError):
            self.transport.get_submission(APP_ID, DRAFT_ID)

    def test_certification_requires_observed_matching_pending_before_any_draft_read(self):
        cert = StoreTransport(self.exchange, APP_ID, self.token, self.clock, certification_id=DRAFT_ID)
        for operation in (lambda: cert.get_submission(APP_ID, DRAFT_ID),
                          lambda: cert.get_submission(APP_ID, PUBLISHED_ID),
                          lambda: cert.get_status(APP_ID, DRAFT_ID)):
            with self.assertRaises(ContractError):
                operation()
        self.assertFalse(self.exchange.requests)
        with self.assertRaises(ContractError):
            cert.get_application(APP_ID)
        before = len(self.exchange.requests)
        with self.assertRaises(ContractError):
            cert.get_submission(APP_ID, DRAFT_ID)
        self.assertEqual(len(self.exchange.requests), before)
        self.transport.get_application(APP_ID)
        self.transport.create_submission(APP_ID)
        cert.get_application(APP_ID)
        cert.get_submission(APP_ID, PUBLISHED_ID)
        cert.get_submission(APP_ID, DRAFT_ID)
        cert.get_status(APP_ID, DRAFT_ID)
        before = len(self.exchange.requests)
        with self.assertRaises(ContractError):
            cert.get_submission(APP_ID, "999999")
        self.assertEqual(len(self.exchange.requests), before)
        self.exchange.override = lambda _: json_reply(encode({"id":PUBLISHED_ID, "status":"PendingCommit"}))
        with self.assertRaises(ContractError):
            cert.get_submission(APP_ID, DRAFT_ID)

    def test_failed_anchor_revokes_read_write_and_status_scope(self):
        self.transport.get_application(APP_ID)
        self.transport.create_submission(APP_ID)
        self.exchange.override = lambda _: json_reply(encode({"id":"9OTHER000001"}))
        with self.assertRaises(ContractError):
            self.transport.get_application(APP_ID)
        before = len(self.exchange.requests)
        for operation in (lambda: self.transport.get_submission(APP_ID, PUBLISHED_ID),
                          lambda: self.transport.get_submission(APP_ID, DRAFT_ID),
                          lambda: self.transport.update_submission(APP_ID, DRAFT_ID, b"{}"),
                          lambda: self.transport.get_status(APP_ID, DRAFT_ID),
                          lambda: self.transport.read_upload(FAKE_SAS, 1)):
            with self.assertRaises(ContractError):
                operation()
        self.assertEqual(len(self.exchange.requests), before)

    def test_create_conflict_or_redirect_not_retried(self):
        self.transport.get_application(APP_ID)
        self.exchange.override = lambda req: HttpResponse(409, (), b"synthetic-secret") if req.method == "POST" else None
        with self.assertRaises(ContractError) as raised:
            self.transport.create_submission(APP_ID)
        self.assertNotIn("synthetic-secret", str(raised.exception))
        with self.assertRaises(ContractError):
            self.transport.create_submission(APP_ID)
        self.assertEqual(sum(r.method == "POST" for r in self.exchange.requests), 1)

    def test_certification_transport_cannot_create_or_update(self):
        cert = StoreTransport(self.exchange, APP_ID, self.token, self.clock, certification_id=DRAFT_ID)
        with self.assertRaises(ContractError):
            cert.create_submission(APP_ID)
        with self.assertRaises(ContractError):
            cert.update_submission(APP_ID, DRAFT_ID, b"{}")
        with self.assertRaises(ContractError):
            cert.commit_submission(APP_ID, DRAFT_ID)
        self.assertFalse(self.exchange.requests)

    def test_unqualified_sas_host_held(self):
        self.exchange.service.hooks["create"] = lambda t: t.draft.update(fileUploadUrl=SAS)
        self.transport.get_application(APP_ID)
        with self.assertRaises(ContractError):
            self.transport.create_submission(APP_ID)
        with self.assertRaises(ContractError):
            self.transport.update_submission(APP_ID, DRAFT_ID, b"{}")
        self.assertEqual(mutations(self.exchange.service), ["create"])

    def test_blob_conditional_failure_no_replay(self):
        self.transport.get_application(APP_ID)
        self.transport.create_submission(APP_ID)
        plan = prepare(StoreTransport(FakeExchange(), APP_ID, self.token, self.clock), fixture_package(), fixture_request())
        self.transport.update_submission(APP_ID, DRAFT_ID, plan.expected_body)
        self.exchange.override = lambda req: HttpResponse(412, (), b"synthetic-secret") if req.host == BLOB_HOST else None
        with self.assertRaises(ContractError):
            self.transport.upload(FAKE_SAS, b"synthetic-zip")
        with self.assertRaises(ContractError):
            self.transport.upload(FAKE_SAS, b"synthetic-zip")
        self.assertEqual(sum(r.host == BLOB_HOST for r in self.exchange.requests), 1)

    def test_upload_archive_limit_before_create(self):
        plan = prepare(self.transport, fixture_package(), fixture_request())
        with patch("store_submission.package.MAX_UPLOAD_ARCHIVE", 1):
            with self.assertRaises(ContractError):
                execute_draft(self.transport, MockFence(), plan, draft_approval(plan, self.clock), self.clock)
        self.assertFalse(mutations(self.exchange.service))

    def test_blob_size_bound_and_wrong_id(self):
        self.transport.get_application(APP_ID)
        self.transport.create_submission(APP_ID)
        with self.assertRaises(ContractError):
            self.transport.update_submission(APP_ID, "999999", b"{}")
        with self.assertRaises(ContractError):
            self.transport.read_upload(FAKE_SAS, MAX_BLOB+1)
        self.assertEqual(mutations(self.exchange.service), ["create"])

    def test_token_expiry_and_response_bounds(self):
        self.clock.now += timedelta(hours=1)
        with self.assertRaises(ContractError):
            self.transport.get_application(APP_ID)
        self.assertFalse(self.exchange.requests)
        self.setUp()
        self.exchange.override = lambda req: HttpResponse(200, (("Content-Type","text/html"),), b"secret")
        with self.assertRaises(ContractError):
            self.transport.get_application(APP_ID)
        self.assertEqual(len(self.exchange.requests), 1)

    def test_upload_checksum_mismatch(self):
        plan = prepare(self.transport, fixture_package(), fixture_request())
        self.exchange.override = lambda r: HttpResponse(201, (("Content-MD5","wrong"),), b"") if r.host == BLOB_HOST and r.method == "PUT" else None
        with self.assertRaises(ContractError):
            execute_draft(self.transport, MockFence(), plan, draft_approval(plan, self.clock), self.clock)
        self.assertEqual(sum(r.host == BLOB_HOST and r.method == "PUT" for r in self.exchange.requests),1)
        self.assertFalse(any(r.host == BLOB_HOST and r.method == "GET" for r in self.exchange.requests))


if __name__ == "__main__":
    unittest.main()
