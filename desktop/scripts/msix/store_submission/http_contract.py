"""Strict request/response contract for the limited Store HTTPS exchange."""

from __future__ import annotations

import base64
import hashlib
import re
from dataclasses import dataclass, field
from datetime import datetime, timezone
from typing import Protocol
from urllib.parse import parse_qsl

from .contract import require
from .json_contract import ContractError, MAX_JSON_BYTES, parse
from .package import MAX_UPLOAD_ARCHIVE, validate_sas

AUTH_HOST = "login.microsoftonline.com"
STORE_HOST = "manage.devcenter.microsoft.com"
# Official Store upload example. Hold any new provider host until reviewed.
BLOB_HOST = "productingestionbin1.blob.core.windows.net"
RESOURCE = "https://" + STORE_HOST
MAX_BLOB = MAX_UPLOAD_ARCHIVE
MAX_AUTH = 64 * 1024
_GUID = re.compile(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\Z", re.I)
_APP = re.compile(r"[A-Z0-9]{12}\Z")
_BEARER = re.compile(r"[A-Za-z0-9._~+/-]+=*\Z")
_STORE_ROUTE = re.compile(r"/v1\.0/my/applications/[A-Z0-9]{12}(?:/submissions(?:/[1-9][0-9]{0,29}(?:/status|/commit)?)?)?\Z")
_AUTH_ROUTE = re.compile(r"/[0-9a-fA-F-]{36}/oauth2/token\Z")


@dataclass(frozen=True)
class HttpRequest:
    host: str
    method: str
    path: str = field(repr=False)
    headers: tuple[tuple[str, str], ...] = field(repr=False)
    body: bytes = field(repr=False)
    response_limit: int
    timeout: int


@dataclass(frozen=True)
class HttpResponse:
    status: int
    headers: tuple[tuple[str, str], ...] = field(repr=False)
    body: bytes = field(repr=False)


class Exchange(Protocol):
    def send(self, request: HttpRequest) -> HttpResponse: ...


def utc_now(clock):
    now = clock()
    require(isinstance(now, datetime) and now.tzinfo is not None, "invalid transport clock")
    return now.astimezone(timezone.utc)


def headers_map(headers):
    result = {}
    for key, value in headers:
        require(type(key) is str and re.fullmatch(r"[A-Za-z0-9-]+", key) and type(value) is str
                and all(32 <= ord(c) <= 126 for c in value),
                "invalid HTTP header")
        lower = key.lower()
        require(lower not in result, "duplicate HTTP header")
        result[lower] = value
    return result


def response_headers(headers):
    # Ignore unrelated cookies/diagnostics; no cookie jar or response header
    # forwarding. Relevant framing/integrity fields must be unique.
    relevant = {"content-length", "content-type", "content-encoding", "content-md5", "transfer-encoding"}
    selected = headers_map(tuple((key, value) for key, value in headers
                                 if type(key) is str and key.lower() in relevant))
    if "transfer-encoding" in selected:
        require(selected["transfer-encoding"].lower() == "chunked" and "content-length" not in selected,
                "ambiguous HTTP response framing")
    return selected


def _store_method(path):
    if path.endswith("/commit"):
        return {"POST"}
    if path.endswith("/status"):
        return {"GET"}
    if path.endswith("/submissions"):
        return {"POST"}
    if "/submissions/" in path:
        return {"GET", "PUT"}
    return {"GET"}


def validate_request(spec: HttpRequest, now: datetime):
    require(type(spec.path) is str and type(spec.host) is str and type(spec.method) is str, "invalid HTTP route")
    require(type(spec.body) is bytes and type(spec.timeout) is int and 0 < spec.timeout <= 120,
            "invalid HTTP bounds")
    require(type(spec.response_limit) is int and 0 <= spec.response_limit <= MAX_BLOB,
            "invalid HTTP response bound")
    require(type(spec.headers) is tuple and len(spec.headers) <= 16 and
            all(type(pair) is tuple and len(pair) == 2 and all(type(v) is str for v in pair) for pair in spec.headers)
            and sum(len(k) + len(v) for k, v in spec.headers) <= 32_768, "invalid HTTP header bound")
    headers = headers_map(spec.headers)
    common = {"accept-encoding", "accept", "content-type", "content-length"}
    require(headers.get("accept-encoding") == "identity", "unexpected HTTP encoding")
    if spec.host == AUTH_HOST:
        require(spec.method == "POST" and _AUTH_ROUTE.fullmatch(spec.path)
                and _GUID.fullmatch(spec.path.split("/")[1]), "unexpected authentication route")
        require(set(headers) <= common and 0 < len(spec.body) <= 16_384 and spec.response_limit <= MAX_AUTH,
                "unexpected authentication request")
        require(headers.get("content-type") == "application/x-www-form-urlencoded", "unexpected authentication format")
        try:
            pairs = parse_qsl(spec.body.decode("ascii"), strict_parsing=True, errors="strict", max_num_fields=4)
            form = dict(pairs)
        except (UnicodeError, ValueError):
            raise ContractError("invalid authentication form") from None
        require(len(pairs) == len(form) == 4 and set(form) == {"grant_type","client_id","client_secret","resource"}
                and form["grant_type"] == "client_credentials" and form["resource"] == RESOURCE
                and _GUID.fullmatch(form["client_id"]) and bool(form["client_secret"]),
                "unexpected authentication form")
    elif spec.host == STORE_HOST:
        require(_STORE_ROUTE.fullmatch(spec.path) and spec.method in _store_method(spec.path),
                "unexpected Store API route")
        auth = headers.get("authorization", "")
        require(set(headers) <= common | {"authorization"} and auth.startswith("Bearer ")
                and _BEARER.fullmatch(auth[7:]) and len(auth) <= 16_384, "unexpected Store authorization")
        require((spec.method == "PUT" and 0 < len(spec.body) <= MAX_JSON_BYTES) or
                (spec.method != "PUT" and not spec.body), "unexpected Store request body")
        require(spec.response_limit <= MAX_JSON_BYTES and
                (headers.get("content-type") == "application/json" if spec.method == "PUT" else "content-type" not in headers),
                "invalid Store request format")
    elif spec.host == BLOB_HOST:
        validate_sas("https://" + spec.host + spec.path, now)
        require(spec.method in {"GET", "PUT"} and "authorization" not in headers,
                "unexpected blob request")
        if spec.method == "PUT":
            require(set(headers) <= common | {"x-ms-blob-type", "content-md5", "if-none-match"}
                    and headers.get("x-ms-blob-type") == "BlockBlob"
                    and headers.get("if-none-match") == "*"
                    and 0 < len(spec.body) <= MAX_BLOB and headers.get("content-md5") == md5_header(spec.body)
                    and headers.get("content-type") == "application/zip" and spec.response_limit <= MAX_AUTH,
                    "unexpected blob upload")
        else:
            require(set(headers) <= {"accept-encoding","accept"} and not spec.body and spec.response_limit > 0, "unexpected blob read")
    else:
        raise ContractError("unexpected HTTP destination")
    require(headers.get("content-length") == str(len(spec.body)) if spec.body else
            headers.get("content-length") in (None, "0"), "unexpected HTTP content length")


def md5_header(body):
    # Azure's documented transport integrity header; SHA-256 independently
    # verifies the complete package/ZIP and readback in the state machine.
    return base64.b64encode(hashlib.md5(body, usedforsecurity=False).digest()).decode("ascii")


def _header_pairs(body=b"", **values):
    headers = {"Accept-Encoding": "identity", **values}
    if body:
        headers["Content-Length"] = str(len(body))
    return tuple(headers.items())


def send(exchange: Exchange, spec: HttpRequest, clock):
    validate_request(spec, utc_now(clock))
    try:
        answer = exchange.send(spec)
    except Exception:
        raise ContractError("restricted HTTP exchange failed or outcome is uncertain") from None
    require(type(answer) is HttpResponse and type(answer.status) is int and type(answer.body) is bytes
            and len(answer.body) <= spec.response_limit, "invalid HTTP response")
    require(type(answer.headers) is tuple and len(answer.headers) <= 100 and
            all(type(pair) is tuple and len(pair) == 2 and all(type(v) is str for v in pair) for pair in answer.headers)
            and sum(len(k) + len(v) for k, v in answer.headers) <= 65_536, "invalid HTTP response headers")
    return answer


def _json_response(answer, allowed):
    require(answer.status in allowed, "unexpected Store HTTP status")
    headers = response_headers(answer.headers)
    content_type = headers.get("content-type", "").lower().replace(" ", "")
    require(content_type in {"application/json", "application/json;charset=utf-8"}
            and headers.get("content-encoding", "identity") == "identity", "unexpected JSON response format")
    parse(answer.body)
    return answer.body
