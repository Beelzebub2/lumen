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
