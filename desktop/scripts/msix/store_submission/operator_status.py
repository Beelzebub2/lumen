"""Read-only reconciliation evidence. Never releases or resets a durable claim."""

from .contract import require
from .json_contract import ContractError
from .terminal_contract import terminal_evidence


def local_status(fence, app_id):
    """No Store access, private receipt data, or mutation."""
    state = fence.operation_state(app_id)
    return {"idle": "idle", "draft_claimed": "hold-unresolved-draft",
            "draft_ready": "hold-awaiting-exact-certification",
            "certification_claimed": "hold-awaiting-terminal-reconciliation",
            "reconciliation_unqualified": "hold-unqualified-terminal-reconciliation",
            "reconciled": "terminal-reconciled-new-exact-plan-required"}.get(state, "hold-unknown-state")


def observe_published(fence, app_id, receipt_fingerprint, app_raw, published_raw):
    """Pure evidence evaluator; no operator approval or durable state change."""
    try:
        require(fence.operation_state(app_id) == "certification_claimed", "not awaiting terminal evidence")
        record = fence.read_receipt(receipt_fingerprint)
        require(record["app"] == app_id and record["receipt"] == receipt_fingerprint,
                "wrong receipt identity")
        terminal_evidence(record, app_raw, published_raw)
    except (ContractError, KeyError, TypeError, ValueError, AttributeError):
        return "hold-terminal-evidence-unqualified"
    return "hold-exact-published-metadata-observed"
