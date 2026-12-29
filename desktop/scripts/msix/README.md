# Microsoft Store Packaging and Submission

`build-store-msix.ps1` builds a Microsoft Store-ready `.msix` from the release Windows binary, and `publish-store-msix.ps1` uploads it to Partner Center using the [Microsoft Store Developer CLI (`msstore`)](https://github.com/microsoft/msstore-cli).

The GitHub Actions workflow in `.github/workflows/microsoft-store.yml` automates both steps on published releases (opt-in) and via manual `workflow_dispatch` runs.

## One-time Partner Center and Entra ID setup

The initial Store app reservation and first manual submission must already exist in Partner Center. The Store Submission API requires a Microsoft Entra ID (Azure AD) application linked to Partner Center:

1. In Partner Center, open **Account settings → Tenants**.
   - Individual developer accounts can choose **Create Microsoft Entra ID** to provision a free directory, or associate an existing tenant.
2. In the Microsoft Entra admin center, create an **App registration** and generate a **Client secret**. Record the **Tenant ID**, **Application (client) ID**, and **Client secret**.
3. Back in Partner Center under **Account settings → User management → Microsoft Entra applications**, add that app registration and grant it a role permitted to submit apps (for example, **Manager (Windows)**).
4. Copy the **Seller ID** from **Account settings → Legal info** and the product's **Store ID**, **Package/Identity/Name**, **Package/Identity/Publisher**, and **Package/Properties/PublisherDisplayName** from the app's **Product Identity** page.

## GitHub Actions configuration

Add these under **Repository Settings → Secrets and variables → Actions**:

**Secrets**
- `MSSTORE_TENANT_ID` — Microsoft Entra tenant (directory) ID
- `MSSTORE_SELLER_ID` — Partner Center seller ID
- `MSSTORE_CLIENT_ID` — Entra app registration client ID
- `MSSTORE_CLIENT_SECRET` — Entra app registration client secret

**Variables**
- `MSSTORE_APP_ID` — Store product ID
- `MSSTORE_PACKAGE_NAME` — `Identity/Name` from Partner Center
- `MSSTORE_PUBLISHER` — `Identity/Publisher` (`CN=...`) from Partner Center
- `MSSTORE_PUBLISHER_DISPLAY_NAME` — `Properties/PublisherDisplayName` from Partner Center
- `MSSTORE_AUTO_SUBMIT` — set to `true` to submit automatically when a non-prerelease GitHub release is published (remains manual-only while unset or `false`)

## Rollout order

Run **Actions → Microsoft Store → Run workflow** in this order before enabling `MSSTORE_AUTO_SUBMIT=true`:

1. `mode: build-only` — confirms the release build and `.msix` artifact succeed (uses placeholder identity metadata).
2. `mode: draft` — uploads the `.msix`, replaces prior packages, updates release notes from `CHANGELOG.md`, and leaves the submission in Partner Center as a draft for review.
3. `mode: submit` — runs the same flow and commits the submission for certification.

## Local self-test

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File desktop/scripts/msix/publish-store-msix.ps1 -SelfTest
```
