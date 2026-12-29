"""Bounded, lossless JSON tree for the offline Store submission planner."""

from __future__ import annotations

import hashlib
import json
import re
from dataclasses import dataclass

MAX_JSON_BYTES = 4 * 1024 * 1024
MAX_DEPTH = 64
MAX_NODES = 100_000
_NUMBER = re.compile(r"-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?\Z")


class ContractError(ValueError):
    """Fixed diagnostic only; never includes account data or a SAS URL."""


@dataclass(frozen=True)
class Number:
    """JSON number token, retained verbatim without float conversion."""

    token: str

    def __post_init__(self):
        if len(self.token) > 256 or not _NUMBER.fullmatch(self.token):
            raise ContractError("invalid or oversized number")


def _pairs(items):
    result = {}
    seen = set()
    for key, value in items:
        folded = key.casefold()
        if folded in seen:
            raise ContractError("duplicate or ambiguous JSON key")
        seen.add(folded)
        result[key] = value
    return result


def _constant(_):
    raise ContractError("invalid JSON number")


def _check(node, depth, count):
    count[0] += 1
    if depth > MAX_DEPTH or count[0] > MAX_NODES:
        raise ContractError("JSON structural limit exceeded")
    if type(node) is dict:
        seen = set()
        for key, value in node.items():
            if type(key) is not str or key.casefold() in seen:
                raise ContractError("duplicate or ambiguous JSON key")
            seen.add(key.casefold())
            _check(key, depth + 1, count)
            _check(value, depth + 1, count)
    elif type(node) is list:
        for value in node:
            _check(value, depth + 1, count)
    elif type(node) is str:
        # json.loads accepts escaped unpaired UTF-16 surrogates; reject them.
        try:
            node.encode("utf-8", "strict")
        except UnicodeError:
            raise ContractError("invalid JSON string encoding") from None
    elif node is not None and type(node) not in (bool, Number):
        raise ContractError("unexpected lossless JSON node type")


def parse(raw: bytes) -> dict:
    if type(raw) is not bytes or not 0 < len(raw) <= MAX_JSON_BYTES:
        raise ContractError("JSON byte limit exceeded")
    if raw.startswith(b"\xef\xbb\xbf"):
        raise ContractError("unexpected JSON BOM")
    try:
        tree = json.loads(raw.decode("utf-8", "strict"), object_pairs_hook=_pairs,
                          parse_int=Number, parse_float=Number, parse_constant=_constant)
    except ContractError:
        raise
    except (UnicodeError, ValueError, RecursionError):
        raise ContractError("invalid JSON document") from None
    if type(tree) is not dict:
        raise ContractError("expected JSON object")
    _check(tree, 0, [0])
    return tree


def _emit(node):
    if type(node) is dict:
        return "{" + ",".join(_emit(k) + ":" + _emit(node[k]) for k in sorted(node)) + "}"
    if type(node) is list:
        return "[" + ",".join(_emit(v) for v in node) + "]"
    if type(node) is Number:
        return node.token
    return json.dumps(node, ensure_ascii=False, separators=(",", ":"), allow_nan=False)


def encode(tree: dict) -> bytes:
    if type(tree) is not dict:
        raise ContractError("expected JSON object")
    _check(tree, 0, [0])
    raw = _emit(tree).encode("utf-8")
    if len(raw) > MAX_JSON_BYTES:
        raise ContractError("JSON byte limit exceeded")
    return raw


def equal(left: dict, right: dict) -> bool:
    # Ignore object property order only. Missing/null, array order, precision and
    # number spelling remain distinct. This deliberately fails closed on drift.
    return encode(left) == encode(right)


def digest(tree: dict) -> str:
    return hashlib.sha256(encode(tree)).hexdigest()
