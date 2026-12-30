"""One-request HTTPS exchange; no retries, redirects, proxy or credential setup.

There is deliberately no command-line entrypoint. Tests inject fake connection
objects; a future approved integration must supply the live connection factory
and a process deadline supervisor. DNS resolution can outlast socket timeouts.
"""

from __future__ import annotations

import ssl
import time
from datetime import datetime, timezone

from .contract import require
from .http_contract import HttpRequest, HttpResponse, response_headers, validate_request
from .json_contract import ContractError

MAX_HEADER_BYTES = 64 * 1024
CHUNK = 64 * 1024


class HttpsExchange:
    """Bounded TLS adapter with an explicit caller-supplied connection factory.

    For future approved use the factory is http.client.HTTPSConnection. Nothing
    in this module creates a live factory, loads credentials, or invokes it.
    """

    def __init__(self, connection_factory, *, monotonic=time.monotonic,
                 clock=lambda: datetime.now(timezone.utc)):
        require(callable(connection_factory), "HTTPS connection factory is required")
        self._factory = connection_factory
        self._monotonic = monotonic
        self._clock = clock

    def _remaining(self, deadline):
        remaining = deadline - self._monotonic()
        require(remaining > 0, "HTTP operation timed out; outcome may be uncertain")
        return remaining

    def _set_timeout(self, connection, deadline):
        remaining = min(20.0, self._remaining(deadline))
        require(connection.sock is not None, "HTTPS connection unavailable")
        connection.sock.settimeout(remaining)

    def send(self, request: HttpRequest) -> HttpResponse:
        validate_request(request, self._clock())
        deadline = self._monotonic() + request.timeout
        context = ssl.create_default_context()
        context.minimum_version = ssl.TLSVersion.TLSv1_2
        require(context.check_hostname and context.verify_mode == ssl.CERT_REQUIRED, "HTTPS verification unavailable")
        connection = None
        try:
            # One exact host, port 443, no tunneling or proxy configuration.
            connection = self._factory(request.host, port=443,
                                       timeout=min(20.0, self._remaining(deadline)), context=context)
            connection.set_debuglevel(0)
            connection.connect()
            self._set_timeout(connection, deadline)
            connection.request(request.method, request.path, body=request.body or None,
                               headers=dict(request.headers), encode_chunked=False)
            self._set_timeout(connection, deadline)
            response = connection.getresponse()
            self._remaining(deadline)
            headers = tuple(response.getheaders())
            require(len(headers) <= 100 and sum(len(k) + len(v) for k, v in headers) <= MAX_HEADER_BYTES,
                    "HTTP response headers exceeded limit")
            parsed = response_headers(headers)
            require(parsed.get("content-encoding", "identity") == "identity", "unexpected HTTP response encoding")
            declared = parsed.get("content-length")
            if declared is not None:
                require(declared.isdecimal() and len(declared) <= 12
                        and int(declared) <= request.response_limit, "HTTP response exceeded limit")
            data = self._read(connection, response, request.response_limit, deadline)
            if declared is not None:
                require(len(data) == int(declared), "HTTP response length mismatch")
            # A redirect is returned unchanged and rejected by the adapter;
            # there is no code to follow Location or issue a second request.
            return HttpResponse(response.status, headers, data)
        except ContractError:
            raise
        except Exception:
            raise ContractError("HTTPS exchange failed or outcome is uncertain") from None
        finally:
            if connection is not None:
                try:
                    connection.close()
                except Exception:
                    pass

    def _read(self, connection, response, limit, deadline):
        data = bytearray()
        while True:
            # The response may close the socket at EOF; read just one bounded
            # chunk and check the monotonic deadline between all reads.
            self._remaining(deadline)
            if connection.sock is not None:
                self._set_timeout(connection, deadline)
            chunk = response.read(min(CHUNK, limit - len(data) + 1))
            self._remaining(deadline)
            require(type(chunk) is bytes and len(chunk) <= limit - len(data), "HTTP response exceeded limit")
            if not chunk:
                return bytes(data)
            data.extend(chunk)
