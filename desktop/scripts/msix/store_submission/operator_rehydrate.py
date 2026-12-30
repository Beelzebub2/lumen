"""Rebuild an exact unexpired receipt from sterile private ledger and anchored reads."""

from datetime import datetime
import hashlib

from .contract import app_state, assert_result, create_plan, require, submission_id
from .durable_fence import plan_binding, receipt_binding, timestamp, hash_string
from .json_contract import digest, encode, parse, ContractError
from .package import upload_zip, validate_sas
from .state_machine import Receipt, _now, _safe_call, _verify_upload


def precheck_receipt(fence, fingerprint, package, request, clock):
    require(fence.operation_state(request.app_id) == "draft_ready", "product is not ready for certification")
    binding = fence.read_receipt(hash_string(fingerprint))
    try:
        expiry = datetime.fromisoformat(binding["expires_iso"])
        require(binding["receipt"] == fingerprint and binding["app"] == request.app_id
                and request.operator_context is not None and binding["operator_context"] == request.operator_context
                and binding["source"] == request.source_sha and binding["artifact"] == package.sha256
                and binding["identity"] == digest({"name": package.name, "publisher": package.publisher})
                and binding["version"] == package.version and binding["locale"] == request.locale
                and binding["notes_sha256"] == hashlib.sha256(request.notes.encode("utf-8")).hexdigest()
                and timestamp(expiry) == binding["expires"] and _now(clock) < expiry,
                "receipt binding changed or expired; manual reconciliation required")
        require(submission_id(binding["draft"]) != submission_id(binding["published"]), "receipt identity overlap")
    except (KeyError, ValueError, TypeError, UnicodeError):
        raise ContractError("invalid sterile receipt binding") from None
    return binding, expiry


def rehydrate(transport, fence, fingerprint, package, request, clock):
    """Read exact observed app/published/draft/blob only; no approval or mutation."""
    binding, expiry = precheck_receipt(fence, fingerprint, package, request, clock)
    app = parse(_safe_call(transport.get_application, request.app_id))
    app_state(app, request, package, binding["draft"], binding["published"])
    published = _safe_call(transport.get_submission, request.app_id, binding["published"])
    # The real pending ID was proven above. A local projection is used only to
    # reconstruct the same deterministic plan, never to authorize draft creation.
    projection = {**app, "pendingApplicationSubmission": None}
    plan = create_plan(encode(projection), published, package, request)
    require(all(binding.get(key) == value for key, value in plan_binding(plan).items()),
            "reconstructed plan differs from approved plan")
    raw = _safe_call(transport.get_submission, request.app_id, binding["draft"])
    draft = assert_result(plan, raw, binding["draft"])
    archive = upload_zip(package)
    receipt = Receipt(plan, binding["draft"], digest(draft), hashlib.sha256(archive).hexdigest(),
                      len(archive), expiry, draft["targetPublishMode"], fingerprint)
    require(receipt_binding(receipt) == binding and _now(clock) < expiry,
            "reconstructed receipt differs from registered receipt")
    sas = draft["fileUploadUrl"]
    validate_sas(sas, _now(clock))
    _verify_upload(transport, sas, receipt.upload_size, receipt.upload_sha256)
    require(_now(clock) < expiry and fence.operation_state(request.app_id) == "draft_ready",
            "receipt expired or operation changed during readback")
    return receipt
