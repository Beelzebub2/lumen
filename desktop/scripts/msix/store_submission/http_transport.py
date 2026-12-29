"""Restricted Store/Azure REST adapter. No executable or credential discovery.

All network behavior is supplied by an Exchange. Tests use synthetic exchanges.
"""

from __future__ import annotations

import re
from dataclasses import dataclass, field
from datetime import datetime, timedelta
from typing import Callable
from urllib.parse import urlencode, urlsplit

from .contract import require, submission_id
from .json_contract import ContractError, MAX_JSON_BYTES, Number, parse
from .package import validate_sas
from .http_contract import (
    AUTH_HOST, STORE_HOST, BLOB_HOST, RESOURCE, MAX_BLOB, MAX_AUTH,
    _GUID, _APP, _BEARER, HttpRequest, Exchange, utc_now, response_headers,
    md5_header, _header_pairs, send, _json_response,
)

@dataclass(frozen=True)
class Token:
    value: str = field(repr=False)
    expires_at: datetime


def authenticate(exchange: Exchange, tenant: str, client: str, secret: str, clock: Callable[[], datetime]):
    """One explicitly supplied credential exchange; no environment or refresh."""
    require(type(tenant) is str and _GUID.fullmatch(tenant) and type(client) is str and _GUID.fullmatch(client),
            "invalid authentication identity")
    require(type(secret) is str and 0 < len(secret) <= 4096, "invalid authentication secret")
    try:
        body = urlencode({"grant_type": "client_credentials", "client_id": client,
                          "client_secret": secret, "resource": RESOURCE}).encode("ascii")
    except (UnicodeError, ValueError):
        raise ContractError("invalid authentication input") from None
    spec = HttpRequest(AUTH_HOST, "POST", f"/{tenant}/oauth2/token",
                       _header_pairs(body, **{"Content-Type": "application/x-www-form-urlencoded",
                                              "Accept": "application/json"}), body, MAX_AUTH, 20)
    # Count token lifetime from before the request, not after a slow response.
    started = utc_now(clock)
    tree = parse(_json_response(send(exchange, spec, clock), {200}))
    value, expires = tree.get("access_token"), tree.get("expires_in")
    if type(expires) is Number:
        expires = expires.token
    require(type(value) is str and len(value) <= 16_000 and _BEARER.fullmatch(value)
            and tree.get("token_type") in ("Bearer", "bearer") and type(expires) is str
            and re.fullmatch(r"[1-9][0-9]{0,3}", expires) and int(expires) <= 3600,
            "invalid authentication response")
    expiry = started + timedelta(seconds=int(expires))
    require(utc_now(clock) < expiry, "authentication token expired")
    return Token(value, expiry)


class StoreTransport:
    """One app, one newly created draft OR one exact certification draft.

    The caller must enforce the independently approved state machine and fence.
    This adapter has no live credential binding or public invocation.
    """

    def __init__(self, exchange: Exchange, app_id: str, token: Token, clock, *, certification_id=None):
        require(type(app_id) is str and _APP.fullmatch(app_id), "invalid Store app identity")
        now = utc_now(clock)
        require(type(token) is Token and type(token.value) is str and len(token.value) <= 16_000
                and _BEARER.fullmatch(token.value) and isinstance(token.expires_at, datetime)
                and token.expires_at.tzinfo is not None and now < token.expires_at <= now + timedelta(hours=1),
                "invalid or expired Store token")
        self._exchange, self._app_id, self._token, self._clock = exchange, app_id, token, clock
        self._certification_id = submission_id(certification_id) if certification_id is not None else None
        self._draft_id = self._certification_id
        self._sas = None
        self._attempts = set()
        self._published_id = None
        self._application_anchored = False
        self._last_pending = None
        self._update_confirmed = False
        self._upload_confirmed = False
        self._read_confirmed = False
        self._status_ready = False

    def _app(self, app_id):
        require(app_id == self._app_id, "Store application does not match configured identity")
        return "/v1.0/my/applications/" + self._app_id

    def _store(self, method, path, body=b"", allowed=frozenset({200})):
        require(isinstance(self._token, Token) and utc_now(self._clock) < self._token.expires_at,
                "Store token unavailable or expired")
        fields = {"Accept": "application/json", "Authorization": "Bearer " + self._token.value}
        if body:
            fields["Content-Type"] = "application/json"
        spec = HttpRequest(STORE_HOST, method, path, _header_pairs(body, **fields), body, MAX_JSON_BYTES, 30)
        return _json_response(send(self._exchange, spec, self._clock), allowed)

    def _once(self, operation):
        require(operation not in self._attempts, "operation already attempted; no retry")
        self._attempts.add(operation)

    def _draft_path(self, app_id, draft_id):
        require(self._application_anchored and draft_id == self._draft_id, "submission is not the anchored draft")
        return self._app(app_id) + "/submissions/" + submission_id(draft_id)

    def get_application(self, app_id):
        self._application_anchored = False
        raw = self._store("GET", self._app(app_id))
        data = parse(raw)
        require(data.get("id") == self._app_id and "pendingApplicationSubmission" in data,
                "unexpected application response")
        published = data.get("lastPublishedApplicationSubmission")
        require(type(published) is dict, "missing published submission")
        actual_id = submission_id(published.get("id"))
        require(self._published_id in (None, actual_id), "published submission identity changed")
        pending = data["pendingApplicationSubmission"]
        if pending is not None:
            require(type(pending) is dict and submission_id(pending.get("id")) != actual_id,
                    "unexpected pending submission")
        if self._certification_id is not None:
            require(type(pending) is dict and pending.get("id") == self._certification_id,
                    "certification draft is not the pending submission")
        elif self._draft_id is not None:
            require(type(pending) is dict and pending.get("id") == self._draft_id,
                    "bound draft is not the pending submission")
        self._published_id = actual_id
        self._last_pending = pending
        self._application_anchored = True
        return raw

    def get_submission(self, app_id, draft_id):
        selected = submission_id(draft_id)
        require(self._application_anchored and selected in (self._published_id, self._draft_id),
                "submission is outside the anchored read scope")
        raw = self._store("GET", self._app(app_id) + "/submissions/" + selected)
        data = parse(raw)
        require(data.get("id") == selected, "unexpected submission response identity")
        if selected == self._certification_id:
            require(data.get("status") == "PendingCommit", "unexpected certification draft")
            self._pin_sas(data.get("fileUploadUrl"))
        return raw

    def _pin_sas(self, sas):
        validate_sas(sas, utc_now(self._clock))
        require(urlsplit(sas).hostname == BLOB_HOST and self._sas in (None, sas), "unexpected Store upload destination")
        self._sas = sas

    def create_submission(self, app_id):
        path = self._app(app_id) + "/submissions"
        require(self._application_anchored and self._certification_id is None
                and self._published_id is not None and self._last_pending is None,
                "draft creation requires observed application with no pending submission")
        self._once("create")
        raw = self._store("POST", path, allowed={200, 201})
        data = parse(raw)
        new_id = submission_id(data.get("id"))
        require(new_id != self._published_id and data.get("status") == "PendingCommit", "unexpected created draft")
        self._pin_sas(data.get("fileUploadUrl"))
        self._draft_id = new_id
        return raw

    def update_submission(self, app_id, draft_id, body):
        path = self._draft_path(app_id, draft_id)
        require(self._certification_id is None, "certification transport cannot update drafts")
        parse(body)
        self._once("update")
        raw = self._store("PUT", path, body)
        data = parse(raw)
        require(data.get("id") == draft_id and data.get("status") == "PendingCommit",
                "unexpected updated submission")
        self._pin_sas(data.get("fileUploadUrl"))
        self._update_confirmed = True
        return raw

    def _blob_path(self, sas):
        require(self._application_anchored and sas == self._sas and type(sas) is str,
                "upload URL is not the anchored draft destination")
        validate_sas(sas, utc_now(self._clock))
        url = urlsplit(sas)
        require(url.hostname == BLOB_HOST, "unqualified Store storage host")
        return url.path + "?" + url.query

    def upload(self, sas, archive):
        path = self._blob_path(sas)
        require(self._certification_id is None and self._update_confirmed
                and type(archive) is bytes and 0 < len(archive) <= MAX_BLOB, "unqualified blob upload")
        self._once("upload")
        checksum = md5_header(archive)
        fields = {"Content-Type": "application/zip", "x-ms-blob-type": "BlockBlob",
                  "Content-MD5": checksum, "If-None-Match": "*"}
        spec = HttpRequest(BLOB_HOST, "PUT", path, _header_pairs(archive, **fields), archive, MAX_AUTH, 120)
        result = send(self._exchange, spec, self._clock)
        require(result.status == 201 and not result.body
                and response_headers(result.headers).get("content-md5") == checksum, "blob upload unverified")
        self._upload_confirmed = True

    def read_upload(self, sas, max_bytes):
        path = self._blob_path(sas)
        require((self._certification_id is not None or self._upload_confirmed)
                and type(max_bytes) is int and 0 < max_bytes <= MAX_BLOB, "invalid blob read bound")
        spec = HttpRequest(BLOB_HOST, "GET", path, _header_pairs(), b"", max_bytes, 120)
        result = send(self._exchange, spec, self._clock)
        headers = response_headers(result.headers)
        require(result.status == 200 and headers.get("content-encoding", "identity") == "identity"
                and headers.get("content-length") == str(max_bytes) and len(result.body) == max_bytes,
                "blob readback unverified")
        self._read_confirmed = True
        return result.body

    def get_status(self, app_id, draft_id):
        raw = self._store("GET", self._draft_path(app_id, draft_id) + "/status")
        self._status_ready = parse(raw).get("status") == "PendingCommit"
        return raw

    def commit_submission(self, app_id, draft_id):
        path = self._draft_path(app_id, draft_id) + "/commit"
        require(draft_id == self._certification_id and self._read_confirmed and self._status_ready,
                "certification transport is not ready")
        self._once("commit")
        self._store("POST", path, allowed={200, 202})
