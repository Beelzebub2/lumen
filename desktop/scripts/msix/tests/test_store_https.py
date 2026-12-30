"""Fake connection tests: no socket or real HTTPS connection is constructed."""

import ssl
import unittest
from dataclasses import replace

from store_fixture import APP_ID, NOW
from store_submission.http_contract import HttpRequest, STORE_HOST
from store_submission.https_exchange import HttpsExchange
from store_submission.json_contract import ContractError


class FakeSocket:
    def __init__(self):
        self.timeouts = []

    def settimeout(self, value):
        self.timeouts.append(value)


class FakeResponse:
    def __init__(self, body=b"{}", headers=None, status=200):
        self.status = status
        self.body = body
        self.headers = headers if headers is not None else [("Content-Length", str(len(body)))]
        self.read_calls = 0

    def getheaders(self):
        return self.headers

    def read(self, size):
        self.read_calls += 1
        data = self.body[:size]
        self.body = self.body[size:]
        return data


class FakeConnection:
    def __init__(self, response):
        self.sock = FakeSocket()
        self.response = response
        self.request_args = []
        self.closed = False
        self.hook = None

    def set_debuglevel(self, value):
        assert value == 0

    def connect(self):
        pass

    def request(self, *args, **kwargs):
        self.request_args.append((args, kwargs))
        if self.hook:
            self.hook()

    def getresponse(self):
        return self.response

    def close(self):
        self.closed = True


class HttpsExchangeTests(unittest.TestCase):
    def setUp(self):
        self.time = 0.0
        self.response = FakeResponse()
        self.connection = FakeConnection(self.response)
        self.factory_calls = []
        def factory(host, **kwargs):
            self.factory_calls.append((host, kwargs))
            return self.connection
        self.exchange = HttpsExchange(factory, monotonic=lambda: self.time, clock=lambda: NOW)
        self.spec = HttpRequest(STORE_HOST, "GET", "/v1.0/my/applications/"+APP_ID,
                                (("Accept-Encoding","identity"),("Authorization","Bearer synthetic-token")),
                                b"", 8, 2)

    def test_exact_verified_tls_connection(self):
        result = self.exchange.send(self.spec)
        self.assertEqual(result.status, 200)
        self.assertEqual(result.body, b"{}")
        self.assertEqual(len(self.factory_calls), 1)
        host, kwargs = self.factory_calls[0]
        self.assertEqual(host, STORE_HOST)
        self.assertEqual(kwargs["port"], 443)
        self.assertTrue(kwargs["context"].check_hostname)
        self.assertEqual(kwargs["context"].verify_mode, ssl.CERT_REQUIRED)
        self.assertGreaterEqual(kwargs["context"].minimum_version, ssl.TLSVersion.TLSv1_2)
        self.assertEqual(len(self.connection.request_args), 1)
        self.assertFalse(self.connection.request_args[0][1]["encode_chunked"])
        self.assertTrue(self.connection.closed)

    def test_no_redirect_follow(self):
        self.response.status = 302
        self.response.headers.append(("Location", "https://example.invalid"))
        self.assertEqual(self.exchange.send(self.spec).status, 302)
        self.assertEqual(len(self.factory_calls), 1)
        self.assertEqual(len(self.connection.request_args), 1)

    def test_invalid_route_before_connection(self):
        for changes in ({"host":"example.invalid"}, {"method":"DELETE"}, {"path":"/v1.0/my/applications"}):
            with self.subTest(changes=changes), self.assertRaises(ContractError):
                self.exchange.send(replace(self.spec, **changes))
        self.assertFalse(self.factory_calls)

    def test_deadline_after_blocking_request(self):
        self.connection.hook = lambda: setattr(self, "time", 2.0)
        with self.assertRaises(ContractError):
            self.exchange.send(self.spec)
        self.assertEqual(len(self.connection.request_args), 1)
        self.assertTrue(self.connection.closed)

    def test_connection_error_redacted_and_no_retry(self):
        def fail():
            raise OSError("synthetic-secret")
        self.connection.hook = fail
        with self.assertRaises(ContractError) as raised:
            self.exchange.send(self.spec)
        self.assertNotIn("synthetic-secret", str(raised.exception))
        self.assertEqual(len(self.connection.request_args), 1)
        self.assertTrue(self.connection.closed)

    def test_response_bound_and_header_failures(self):
        cases = [
            (b"{}", [("Content-Length","9")]),
            (b"123456789", []),
            (b"{}", [("Content-Length","3")]),
            (b"{}", [("Content-Length","2"),("content-length","2")]),
            (b"{}", [("Content-Encoding","gzip")]),
            (b"{}", [("Content-Length","2"),("Transfer-Encoding","chunked")]),
        ]
        for body, headers in cases:
            with self.subTest(headers=headers):
                self.setUp()
                self.connection.response = FakeResponse(body, headers)
                with self.assertRaises(ContractError):
                    self.exchange.send(self.spec)
                self.assertEqual(len(self.factory_calls),1)
                self.assertTrue(self.connection.closed)


if __name__ == "__main__":
    unittest.main()
