"""Offline-only direct API contract. Never projects submission JSON through a typed DTO."""

from __future__ import annotations

import copy
import re
from dataclasses import dataclass, field
from decimal import Decimal, InvalidOperation
from datetime import datetime

from .json_contract import ContractError, Number, digest, encode, equal, parse
from .package import Package, authored_minima, verify_package, version_parts

# Microsoft Update an app submission request-body fields. Unknown top-level
# response fields are held rather than guessed writable or silently discarded.
WRITABLE = frozenset({
    "applicationCategory", "pricing", "visibility", "targetPublishMode",
    "targetPublishDate", "listings", "hardwarePreferences", "automaticBackupEnabled",
    "canInstallOnRemovableMedia", "isGameDvrEnabled", "gamingOptions",
    "hasExternalInAppProducts", "meetAccessibilityGuidelines", "notesForCertification",
    "applicationPackages", "packageDeliveryOptions", "enterpriseLicensing",
    "allowMicrosoftDecideAppAvailabilityToFutureDeviceFamilies",
    "allowTargetFutureDeviceFamilies", "trailers",
})
GENERATED = frozenset({"id", "status", "statusDetails", "fileUploadUrl", "friendlyName"})
PACKAGE_REQUEST = frozenset({"fileName", "fileStatus", "minimumDirectXVersion", "minimumSystemRam"})
PACKAGE_GENERATED = frozenset({"id", "version", "architecture", "languages", "capabilities", "targetDeviceFamilies"})
FAMILIES = frozenset({"Desktop", "Mobile", "Holographic", "Xbox", "Team"})
BOOL_FIELDS = frozenset({
    "automaticBackupEnabled", "canInstallOnRemovableMedia", "isGameDvrEnabled",
    "hasExternalInAppProducts", "meetAccessibilityGuidelines",
    "allowMicrosoftDecideAppAvailabilityToFutureDeviceFamilies",
})
# Narrow documented categories suitable for this app. An unexpected category
# is not auto-accepted or rewritten; expand only after reviewing the actual API.
CATEGORIES = frozenset({
    "Productivity", "UtilitiesAndTools", "UtilitiesAndTools_BackupAndManage",
    "UtilitiesAndTools_FileManager", "Business", "Business_RemoteDesktop",
    "Business_Collaboration", "DeveloperTools", "DeveloperTools_Networking",
    "DeveloperTools_Utilities", "Social",
})
_STORE_ID = re.compile(r"[A-Z0-9]{12}\Z")
_SUBMISSION_ID = re.compile(r"[1-9][0-9]{0,29}\Z")
_SHA = re.compile(r"[0-9a-f]{40}\Z")
_PRICE = re.compile(r"(?:Free|NotAvailable|Tier[1-9][0-9]*)\Z")
_LOCALE = re.compile(r"[A-Za-z]{2,3}(?:-[A-Za-z0-9]{2,8}){1,3}\Z")


def require(ok, message):
    if not ok:
        raise ContractError(message)


def object_value(value):
    require(type(value) is dict, "expected metadata object")
    return value


def allowed(value, choices):
    return type(value) is str and value in choices


def nonempty(value):
    return type(value) is str and bool(value.strip())


def submission_id(value):
    require(type(value) is str and _SUBMISSION_ID.fullmatch(value), "invalid submission identity")
    return value


@dataclass(frozen=True)
class Request:
    app_id: str
    locale: str
    notes: str = field(repr=False)
    source_sha: str
    replace_single_package: bool
    exclusive_operation: bool
    operator_context: str | None = field(default=None, repr=False)


@dataclass(frozen=True)
class Plan:
    request: Request
    package: Package
    published_id: str
    baseline: bytes = field(repr=False)
    baseline_sha256: str
    expected_metadata: bytes = field(repr=False)
    expected_body: bytes = field(repr=False)
    plan_sha256: str


def validate_request(request: Request, package: Package):
    require(type(request.app_id) is str and _STORE_ID.fullmatch(request.app_id), "invalid Store product identity")
    require(type(request.source_sha) is str and _SHA.fullmatch(request.source_sha), "invalid source revision")
    require(request.operator_context is None or (type(request.operator_context) is str
            and re.fullmatch(r"[0-9a-f]{64}", request.operator_context)), "invalid operator binding")
    require(request.replace_single_package is True and request.exclusive_operation is True,
            "explicit package replacement and exclusive operation required")
    require(type(request.locale) is str and _LOCALE.fullmatch(request.locale), "invalid listing locale")
    try:
        notes_ok = nonempty(request.notes) and len(request.notes.encode("utf-16-le")) // 2 <= 1500
    except UnicodeError:
        notes_ok = False
    require(notes_ok, "invalid release notes")
    verify_package(package)


def app_state(app, request: Request, package: Package, pending_id=None, published_id=None):
    require(app.get("id") == request.app_id and app.get("packageIdentityName") == package.name
            and app.get("publisherName") == package.publisher, "Store application identity mismatch")
    require("pendingApplicationSubmission" in app, "ambiguous pending submission state")
    pending = app["pendingApplicationSubmission"]
    if pending_id is None:
        require(pending is None, "existing pending submission; no changes made")
    else:
        require(type(pending) is dict and pending.get("id") == pending_id, "pending submission identity changed")
    published = object_value(app.get("lastPublishedApplicationSubmission"))
    actual_id = submission_id(published.get("id"))
    require(published_id is None or actual_id == published_id, "published submission identity changed")
    require(pending_id is None or actual_id != pending_id, "pending and published identity overlap")
    return actual_id


def validate_shape(submission, expected_id, status):
    require(set(submission) == WRITABLE | GENERATED, "unknown or incomplete submission schema")
    require(submission_id(submission["id"]) == expected_id and submission["status"] == status,
            "unexpected submission identity or status")
    details = object_value(submission["statusDetails"])
    require(details.get("errors") == [], "submission status contains errors or is ambiguous")
    require(type(details.get("warnings")) is list and type(details.get("certificationReports")) is list,
            "incomplete submission status details")
    if status == "PendingCommit":
        require(details["warnings"] == [] and details["certificationReports"] == [],
                "new draft has warnings or unexpected certification history")
    for key in BOOL_FIELDS:
        require(type(submission[key]) is bool, "missing or invalid availability setting")
    require(allowed(submission["applicationCategory"], CATEGORIES), "unsupported application category")
    require(allowed(submission["visibility"], {"Public", "Private", "Hidden"}), "unsupported visibility")
    require(allowed(submission["targetPublishMode"], {"Immediate", "Manual", "SpecificDate"}), "unsupported publication mode")
    require(nonempty(submission["targetPublishDate"]), "missing publication date")
    try:
        require(datetime.fromisoformat(submission["targetPublishDate"].replace("Z", "+00:00")).tzinfo is not None,
                "invalid publication date")
    except (ValueError, TypeError):
        raise ContractError("invalid publication date") from None
    require(type(submission["hardwarePreferences"]) is list and type(submission["gamingOptions"]) is list,
            "incomplete declaration metadata")
    require(type(submission["notesForCertification"]) is str and nonempty(submission["enterpriseLicensing"]),
            "incomplete certification or licensing metadata")
    require(type(submission["trailers"]) is list and not submission["trailers"],
            "trailer-bearing submissions require separate qualification")
    validate_pricing(submission["pricing"])
    families = object_value(submission["allowTargetFutureDeviceFamilies"])
    require(FAMILIES <= set(families) and all(type(v) is bool for v in families.values()),
            "incomplete future device family settings")
    validate_delivery(submission["packageDeliveryOptions"])


def validate_pricing(value):
    pricing = object_value(value)
    require({"trialPeriod", "marketSpecificPricings", "sales", "priceId", "isAdvancedPricingModel"} <= set(pricing),
            "incomplete pricing metadata")
    require(type(pricing["priceId"]) is str and _PRICE.fullmatch(pricing["priceId"]), "unsupported base pricing")
    markets = object_value(pricing["marketSpecificPricings"])
    require(all(type(v) is str and _PRICE.fullmatch(v) for v in markets.values()), "unsupported market pricing")
    require(nonempty(pricing["trialPeriod"]) and pricing["sales"] == []
            and type(pricing["isAdvancedPricingModel"]) is bool, "incomplete pricing metadata")


def validate_delivery(value):
    delivery = object_value(value)
    rollout = object_value(delivery.get("packageRollout"))
    percent = rollout.get("packageRolloutPercentage")
    try:
        zero = type(percent) is Number and Decimal(percent.token) == 0
    except InvalidOperation:
        zero = False
    require(rollout.get("isPackageRollout") is False and rollout.get("packageRolloutStatus") == "PackageRolloutNotStarted"
            and rollout.get("fallbackSubmissionId") == "0" and zero,
            "active or unsupported package rollout")
    require(type(delivery.get("isMandatoryUpdate")) is bool and nonempty(delivery.get("mandatoryUpdateEffectiveDate")),
            "incomplete package delivery settings")


def _validate_assets(value):
    if type(value) is dict:
        if "fileStatus" in value:
            require(value["fileStatus"] == "Uploaded", "listing contains unsettled asset")
        for item in value.values():
            _validate_assets(item)
    elif type(value) is list:
        for item in value:
            _validate_assets(item)


def listing_key(submission, locale):
    listings = object_value(submission["listings"])
    keys = [k for k in listings if k.casefold() == locale.casefold()]
    require(len(keys) == 1, "requested listing locale absent")
    for value in listings.values():
        base = object_value(object_value(value).get("baseListing"))
        require(nonempty(base.get("title")) and type(base.get("description")) is str
                and type(base.get("releaseNotes")) is str and type(base.get("images")) is list,
                "incomplete listing metadata")
    _validate_assets(listings)
    return keys[0]


def old_package(submission, package: Package):
    packages = submission["applicationPackages"]
    require(type(packages) is list and len(packages) == 1, "package variants require separate qualification")
    old = object_value(packages[0])
    require(set(old) == PACKAGE_REQUEST | PACKAGE_GENERATED and old["fileStatus"] == "Uploaded"
            and type(old["architecture"]) is str and old["architecture"].casefold() == "x64", "unknown or incompatible existing package")
    require(nonempty(old["fileName"]) and old["fileName"].lower().endswith(".msix")
            and old["fileName"] != package.filename and "/" not in old["fileName"]
            and "\\" not in old["fileName"] and nonempty(old["minimumDirectXVersion"])
            and nonempty(old["minimumSystemRam"]), "unsupported existing package identity")
    authored_minima(old)
    submission_id(old["id"])
    require(version_parts(old["version"]) < version_parts(package.version), "non-increasing package version")
    return old


def writable(submission):
    return {k: copy.deepcopy(submission[k]) for k in WRITABLE}


def metadata(submission):
    return {k: copy.deepcopy(submission[k]) for k in WRITABLE if k != "applicationPackages"}


def create_plan(app_raw: bytes, published_raw: bytes, package: Package, request: Request):
    validate_request(request, package)
    published_id = app_state(parse(app_raw), request, package)
    published = parse(published_raw)
    validate_shape(published, published_id, "Published")
    locale = listing_key(published, request.locale)
    old = old_package(published, package)
    expected = writable(published)
    expected["listings"][locale]["baseListing"]["releaseNotes"] = request.notes
    # Only the four documented writable fields are submitted for the explicitly
    # replaced old package. All generated old package fields remain in baseline.
    previous = {k: copy.deepcopy(old[k]) for k in PACKAGE_REQUEST}
    previous["fileStatus"] = "PendingDelete"
    new = {"fileName": package.filename, "fileStatus": "PendingUpload",
           "minimumDirectXVersion": old["minimumDirectXVersion"], "minimumSystemRam": old["minimumSystemRam"]}
    expected["applicationPackages"] = [previous, new]
    expected_metadata = metadata(expected)
    # Documented read-only and ignored fields only; compare them in readback.
    expected["pricing"].pop("isAdvancedPricingModel")
    expected["packageDeliveryOptions"]["packageRollout"].pop("packageRolloutStatus")
    expected["packageDeliveryOptions"]["packageRollout"].pop("fallbackSubmissionId")
    baseline_hash = digest(published)
    body = encode(expected)
    fingerprint_input = {"application": request.app_id, "published": published_id,
                         "source": request.source_sha, "artifact": package.sha256,
                         "baseline": baseline_hash, "intended": expected}
    if request.operator_context is not None:
        fingerprint_input["operatorContext"] = request.operator_context
    fingerprint = digest(fingerprint_input)
    return Plan(request, package, published_id, encode(published), baseline_hash,
                encode(expected_metadata), body, fingerprint)


def assert_plan_integrity(plan: Plan):
    # Reconstruct the approved plan from its immutable baseline and request.
    # This prevents a caller changing a Plan field while retaining a valid
    # registered receipt fingerprint. The live app state is checked separately.
    app = {"id": plan.request.app_id, "packageIdentityName": plan.package.name,
           "publisherName": plan.package.publisher, "pendingApplicationSubmission": None,
           "lastPublishedApplicationSubmission": {"id": plan.published_id}}
    rebuilt = create_plan(encode(app), plan.baseline, plan.package, plan.request)
    require(rebuilt == plan, "approved plan binding mismatch")

def assert_clone(plan: Plan, raw: bytes, draft_id: str):
    draft = parse(raw)
    validate_shape(draft, draft_id, "PendingCommit")
    require(equal(writable(draft), writable(parse(plan.baseline))), "new draft metadata differs from approved published snapshot")
    return draft


def assert_result(plan: Plan, raw: bytes, draft_id: str):
    result = parse(raw)
    validate_shape(result, draft_id, "PendingCommit")
    require(equal(metadata(result), parse(plan.expected_metadata)), "updated submission metadata drifted")
    packages = result["applicationPackages"]
    require(type(packages) is list and len(packages) == 2, "unexpected draft package set")
    old = copy.deepcopy(old_package(parse(plan.baseline), plan.package))
    old["fileStatus"] = "PendingDelete"
    expected_new = parse(plan.expected_body)["applicationPackages"][1]
    require(equal(object_value(packages[0]), old), "unexpected replaced package metadata")
    new = object_value(packages[1])
    require(PACKAGE_REQUEST <= set(new) <= PACKAGE_REQUEST | PACKAGE_GENERATED, "unknown new package metadata")
    require(equal({k: new[k] for k in PACKAGE_REQUEST}, expected_new), "unexpected new package metadata")
    require(new.get("version") in (None, plan.package.version) and new.get("architecture") in (None, "x64", "X64"),
            "new package identity mismatch")
    if new.get("id") is not None:
        require(submission_id(new["id"]) != old["id"], "new package identity overlaps old package")
    # Before ingestion, unexpected service-generated capability/target/language
    # claims are not qualified against this package. Hold rather than assume.
    require(all(new.get(k) in (None, []) for k in ("languages", "capabilities", "targetDeviceFamilies")),
            "unqualified new package metadata")
    return result
