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

The `store_submission/` Python package contains the dependency-free planner,
state machine, restricted REST adapter and private SQLite fence prototype for
a future Microsoft Store submission API integration. No live connection
factory, credential lookup, operator CLI, or production workflow is wired.
The existing packaging workflow is unchanged.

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
The prototype includes restricted request construction and a durable local
one-use fence, but production still requires separately authenticated private
approvals, exclusive publisher access with no concurrent Partner Center/API
editing, verified build provenance, a qualified live transport and controlled
real service qualification. Tests use synthetic metadata, fake HTTP and TLS
connections, an in-memory fence and temporary owner-private SQLite state. Approval
and receipt deadlines are rechecked after potentially blocking reads and fence
claims and immediately before each subsequent operation; they cannot cancel an
API call already initiated while valid. The upload URL accepts only blob scope,
read/write permissions (or the documented Store sample's read/write/list form),
and the required SAS fields plus documented optional start time and HTTPS
protocol. Unknown fields or extra/repeated permissions are held. Passing the
tests does not authorize or certify real Store publication.


### Transport and durable operation gate (unactivated)

The adapter follows the [Store client-credentials authentication contract](https://learn.microsoft.com/en-us/windows/uwp/monetize/create-and-manage-submissions-using-windows-store-services)
and only constructs HTTPS requests for the fixed Microsoft token and Store
hosts, one configured application and exact submission IDs. Draft and
certification transports have separate modes. No DELETE, listing/discovery,
redirect, proxy, cookie forwarding or automatic retry is implemented. The
caller-supplied credential is used only for the token exchange; the bearer is
sent only to the Store host. Secrets and raw HTTP data are excluded from
diagnostic representations and errors. The TLS adapter uses certificate and
hostname verification and bounded I/O, but a future approved caller must use a
trusted HTTPS connection factory and enforce a process deadline (DNS and an
already initiated call can outlast a socket timeout).

Azure upload is pinned to the documented Store ingestion blob host
(`productingestionbin1.blob.core.windows.net`); a different service host needs
review. It sends no Store bearer to the blob. The complete ZIP is limited to
64 MiB **before draft creation**, compatible with the documented older
[Put Blob](https://learn.microsoft.com/rest/api/storageservices/put-blob) limit.
A single create-only conditional PUT with Content-MD5 is followed by exact
[Get Blob](https://learn.microsoft.com/rest/api/storageservices/get-blob)
length and SHA-256 readback. A pre-existing blob, unsupported service response,
or ambiguous outcome is held rather than overwritten or retried.

The SQLite fence records only sterile operation IDs, hashes, the publication
mode, locale and deadline, never Store metadata, release-note text, package
bytes, token, secret or SAS. The approved plan and certification receipt are
separately preauthorized and atomically consumed. A crash or uncertain write
leaves the product blocked; no automatic reconciliation or lease recycling is
performed. Reopening requires the existing qualified database; explicit
first initialization cannot overwrite it. Do not initialize a new ledger or
restore a stale backup after an uncertain operation. The prototype verifies
owner-private POSIX paths and permissions only. Windows ACL and local-volume
qualification are intentionally held, and the ledger is not tamper-proof
against another process with the same owner's privileges.

A future first operational path should use one designated private persistent
operator workspace, an independently verified configured MSIX and canonical
source revision, and separately authenticated exact approval. Public workflow
artifacts are not a private receipt store. Do not run an arbitrary build ref
inside a credential-bearing publisher. Windows storage ACL, operator identity,
single-writer access, real API response/schema and SAS behavior, and reviewed
manual reconciliation of held/terminal submissions must all be qualified before
enabling production. No live Store transport is invoked by this repository's
workflow or tests.
