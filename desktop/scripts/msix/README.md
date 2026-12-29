# Microsoft Store Packaging

`build-store-msix.ps1` builds an unsigned Microsoft Store-ready `.msix` from the release Windows binary. The **Microsoft Store Package** GitHub Actions workflow builds the package; it does not upload, create a draft, modify Store metadata, or request certification.

## Configuration and validation

Pull requests that change the workflow or packaging inputs build the GitHub merge revision with placeholder identity, run the offline release-notes self-test, and validate packaging. They do not read Store configuration, use Store credentials, save caches, or upload artifacts.

For manual runs, optionally configure all three repository **Actions variables** together:

- `MSSTORE_PACKAGE_NAME` — `Identity/Name` in the Partner Center **Product Identity** page.
- `MSSTORE_PUBLISHER` — `Identity/Publisher` (`CN=...`).
- `MSSTORE_PUBLISHER_DISPLAY_NAME` — `Properties/PublisherDisplayName`.

If these variables are unset, the manual build uses placeholder identity for build qualification only. The artifact name distinguishes `placeholder` from `configured` identity. Do not upload a placeholder package to Partner Center. No Store API credentials are required, enrolled or used by this workflow.

## Manual packaging and Store review

1. Run **Actions → Microsoft Store Package → Run workflow** on the desired revision. Optionally provide a tag or commit in `ref`. Check the package version and successful validation.
2. Download the manual workflow artifact containing only the MSIX and its SHA-256 checksum. Verify the checksum and package identity against Partner Center.
3. Review any existing submission, packages, listing, price, locale and availability in Partner Center before manually uploading and submitting the package. Do not replace an existing draft or package variants inadvertently.

Automatic Store publication is intentionally deferred. Microsoft Store Developer CLI v0.4.5 recreates pending submissions and can replace a full submission using a typed model that does not retain every field in the published API schema. For example, the API documents listing sort titles and image descriptions not represented by that CLI model. Comparing its projected JSON cannot prove that the original Store metadata will survive. The API documents obsolete privacy-policy, support-contact, website and sales fields as ignored; omitting those fields alone is not evidence of a change to those settings. A separate verified, lossless API design is required before automating this operation. An existing `MSSTORE_AUTO_SUBMIT` setting has no effect; ordinary releases created by the GitHub workflow token also do not trigger another release workflow.

## Offline release-notes preview

The existing script name is retained for compatibility with the local self-test, but it does not access the Store. It only previews changelog text or runs synthetic tests.

```powershell
powershell -NoProfile -File desktop/scripts/msix/publish-store-msix.ps1 -SelfTest
powershell -NoProfile -File desktop/scripts/msix/publish-store-msix.ps1 -ChangelogPath CHANGELOG.md -Version 1.17.0
```

The preview removes simple Markdown formatting and limits notes to 1,500 characters. Review the intended language and content before manually adding notes in Partner Center.

## Offline direct API publisher contract (not activated)

The `store_submission/` Python package is an offline, dependency-free planner
and state machine for the future Microsoft Store submission API integration.
It does not contain a real HTTP transport, credential handling, CLI entry
point, or production workflow. The existing packaging workflow is unchanged.

Run the synthetic tests from this directory:

```sh
python -m unittest discover -s tests -p 'test_store_*.py' -v
```

The planner reads bounded raw JSON without converting numbers to floating-point
values, rejects ambiguous keys, keeps nested unknown metadata, and holds unknown
or incomplete top-level submission schemas. It changes only one explicitly
approved published x64 MSIX and the exact existing listing locale's release
notes. It refuses pending drafts, variants, downgrades, incomplete pricing,
category or device-family settings, unsettled assets, active rollout and
unqualified trailer-bearing submissions. Unknown categories and unsupported
package schema are held, not defaulted.

The simulated state machine uses the exact ID returned by create, verifies that
the newly created draft matches the approved published snapshot, updates that
ID once, uploads one verified package ZIP, and compares exact response and
readback metadata. It has no delete operation or fallback to an unrelated
pending/published ID. Certification is a separate explicit approval against a
registered, expiring draft receipt and the unchanged metadata/ZIP, and an
ambiguous commit is never replayed.

The [Microsoft submission API](https://learn.microsoft.com/en-us/windows/uwp/monetize/manage-app-submissions)
does not document a conditional update token for same-draft writes. Exact-ID
checks prevent cross-draft replacement, not races with independent writers.
A production implementation still needs reviewed restricted HTTP transport,
authenticated private approvals and a durable atomic one-use receipt fence,
exclusive publisher access with no concurrent Partner Center/API editing,
verified build provenance, and controlled real service qualification. The tests
use only synthetic metadata, a fake transport and an in-memory fence. Approval
and receipt deadlines are rechecked after potentially blocking reads and fence
claims and immediately before each subsequent operation; they cannot cancel an
API call already initiated while valid. The upload URL accepts only blob scope,
read/write permissions (or the documented Store sample's read/write/list form),
and the required SAS fields plus documented optional start time and HTTPS
protocol. Unknown fields or extra/repeated permissions are held. Passing the
tests does not authorize or certify real Store publication.
