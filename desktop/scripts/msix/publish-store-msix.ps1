param(
    [string]$MsixPath = "",
    [string]$AppId = "",
    [string]$ChangelogPath = "",
    [string]$Version = "",
    [string]$ReleaseNotes = "",
    [string]$ListingLocale = "en-us",
    [switch]$Commit,
    [switch]$SelfTest
)

$ErrorActionPreference = "Stop"

function Get-ChangelogNotes([string]$Path, [string]$Ver) {
    if (-not (Test-Path -LiteralPath $Path)) {
        throw "Changelog not found: $Path"
    }
    $lines = Get-Content -LiteralPath $Path -Encoding UTF8
    $header = "## [$Ver]"
    $collecting = $false
    $raw = New-Object System.Collections.Generic.List[string]
    foreach ($line in $lines) {
        if (-not $collecting) {
            if ($line.StartsWith($header)) { $collecting = $true }
            continue
        }
        if ($line -match '^## \[' -or $line -match '^\[[^\]]+\]:\s') { break }
        $raw.Add($line)
    }
    if ($raw.Count -eq 0) {
        throw "No section found for version $Ver in $Path"
    }
    $cleaned = New-Object System.Collections.Generic.List[string]
    foreach ($line in $raw) {
        $t = $line
        $t = [regex]::Replace($t, '^#{1,6}\s+(.+?)\s*$', '$1:')
        $t = [regex]::Replace($t, '\[([^\]]+)\]\([^)]+\)', '$1')
        $t = $t -replace '\*\*(.+?)\*\*', '$1'
        $t = $t -replace '`([^`]+)`', '$1'
        $cleaned.Add($t.TrimEnd())
    }
    $text = ($cleaned -join "`n").Trim()
    $text = [regex]::Replace($text, "\n{3,}", "`n`n")
    if ($text.Length -gt 1500) {
        $text = $text.Substring(0, 1497).TrimEnd() + "..."
    }
    return $text
}

function Update-SubmissionReleaseNotes([string]$SubmissionJson, [string]$Locale, [string]$Notes) {
    $submission = $SubmissionJson | ConvertFrom-Json
    if ($null -eq $submission.listings) {
        throw "Submission JSON does not contain listings."
    }
    $props = @($submission.listings.PSObject.Properties)
    if ($props.Count -eq 0) {
        throw "Submission JSON contains no listing entries."
    }
    $target = $props | Where-Object { $_.Name -ieq $Locale } | Select-Object -First 1
    if ($null -eq $target) {
        $target = $props[0]
    }
    if ($null -eq $target.Value.baseListing) {
        throw "Listing '$($target.Name)' does not contain baseListing."
    }
    $base = $target.Value.baseListing
    if ($base.PSObject.Properties.Name -contains "releaseNotes") {
        $base.releaseNotes = $Notes
    } else {
        $base | Add-Member -MemberType NoteProperty -Name "releaseNotes" -Value $Notes
    }
    return ($submission | ConvertTo-Json -Depth 32 -Compress)
}

function Invoke-SelfTest {
    $temp = Join-Path ([System.IO.Path]::GetTempPath()) ("pds-msstore-selftest-" + [Guid]::NewGuid().ToString("N") + ".md")
    try {
        $sample = @"
# Changelog

## [Unreleased]

## [2.0.0] - 2026-12-29

Intro with **bold** text, ``inline code``, and a [link](https://example.com/release).

### Added

- Feature one.


- Feature two.

## [1.9.0] - 2026-12-01

- Older entry.

[2.0.0]: https://example.com/tag/v2.0.0
"@
        [System.IO.File]::WriteAllText($temp, $sample, (New-Object System.Text.UTF8Encoding $false))
        $notes = Get-ChangelogNotes $temp "2.0.0"
        if ($notes -notlike "*Intro with bold text, inline code, and a link.*") { throw "Markdown cleanup failed: $notes" }
        if ($notes -notlike "*Added:*") { throw "Heading cleanup failed: $notes" }
        if ($notes -like "*Older entry*") { throw "Section boundary failed: $notes" }
        if ($notes -match "\n{3,}") { throw "Blank-line collapse failed" }

        $longLines = @("## [3.0.0] - 2026-12-30", ("A" * 2000), "## [2.0.0] - 2026-12-29")
        [System.IO.File]::WriteAllText($temp, ($longLines -join "`n"), (New-Object System.Text.UTF8Encoding $false))
        $truncated = Get-ChangelogNotes $temp "3.0.0"
        if ($truncated.Length -ne 1500 -or -not $truncated.EndsWith("...")) {
            throw "Truncation failed: len=$($truncated.Length)"
        }

        $mockJson = '{"id":"1","listings":{"EN-US":{"baseListing":{"description":"App","releaseNotes":"Old"}}}}'
        $patched = Update-SubmissionReleaseNotes $mockJson "en-us" "New notes"
        $parsed = $patched | ConvertFrom-Json
        if ($parsed.listings.'EN-US'.baseListing.releaseNotes -ne "New notes") {
            throw "Release notes patch failed (existing property)"
        }

        $mockMissing = '{"id":"2","listings":{"fr-FR":{"baseListing":{"description":"App"}}}}'
        $patchedFallback = Update-SubmissionReleaseNotes $mockMissing "en-us" "Added notes"
        $parsedFallback = $patchedFallback | ConvertFrom-Json
        if ($parsedFallback.listings.'fr-FR'.baseListing.releaseNotes -ne "Added notes") {
            throw "Release notes patch failed (fallback + missing property)"
        }

        Write-Host "publish-store-msix.ps1 self-test passed."
    } finally {
        Remove-Item -LiteralPath $temp -Force -ErrorAction SilentlyContinue
    }
}

if ($SelfTest) {
    Invoke-SelfTest
    exit 0
}

if ([string]::IsNullOrWhiteSpace($MsixPath)) { throw "-MsixPath is required." }
if (-not (Test-Path -LiteralPath $MsixPath)) { throw "MSIX file not found: $MsixPath" }
$MsixPath = (Resolve-Path -LiteralPath $MsixPath).Path
if ([System.IO.Path]::GetExtension($MsixPath) -ine ".msix") {
    throw "Expected an .msix package path: $MsixPath"
}
if ([string]::IsNullOrWhiteSpace($AppId)) { throw "-AppId is required." }

foreach ($name in @("MSSTORE_TENANT_ID", "MSSTORE_SELLER_ID", "MSSTORE_CLIENT_ID", "MSSTORE_CLIENT_SECRET")) {
    $value = [Environment]::GetEnvironmentVariable($name)
    if ([string]::IsNullOrWhiteSpace($value)) {
        throw "Missing required environment variable: $name"
    }
}

& msstore reconfigure `
    --tenantId $env:MSSTORE_TENANT_ID `
    --sellerId $env:MSSTORE_SELLER_ID `
    --clientId $env:MSSTORE_CLIENT_ID `
    --clientSecret $env:MSSTORE_CLIENT_SECRET
if ($LASTEXITCODE -ne 0) { throw "msstore reconfigure failed with exit code $LASTEXITCODE" }

$notes = $ReleaseNotes
if ([string]::IsNullOrWhiteSpace($notes) -and -not [string]::IsNullOrWhiteSpace($ChangelogPath) -and -not [string]::IsNullOrWhiteSpace($Version)) {
    $notes = Get-ChangelogNotes $ChangelogPath $Version
}

if (-not [string]::IsNullOrWhiteSpace($notes) -or -not $Commit) {
    & msstore publish $MsixPath --appId $AppId --replacePackages --noCommit
    if ($LASTEXITCODE -ne 0) { throw "msstore publish --noCommit failed with exit code $LASTEXITCODE" }

    if (-not [string]::IsNullOrWhiteSpace($notes)) {
        $submissionJson = (& msstore submission get $AppId) -join "`n"
        if ($LASTEXITCODE -ne 0) { throw "msstore submission get failed with exit code $LASTEXITCODE" }
        $updatedJson = Update-SubmissionReleaseNotes $submissionJson $ListingLocale $notes
        $tempJson = Join-Path ([System.IO.Path]::GetTempPath()) ("msstore-submission-" + [Guid]::NewGuid().ToString("N") + ".json")
        try {
            [System.IO.File]::WriteAllText($tempJson, $updatedJson, (New-Object System.Text.UTF8Encoding $false))
            & msstore submission update $AppId $tempJson
            if ($LASTEXITCODE -ne 0) { throw "msstore submission update failed with exit code $LASTEXITCODE" }
        } finally {
            Remove-Item -LiteralPath $tempJson -Force -ErrorAction SilentlyContinue
        }
    }

    if ($Commit) {
        & msstore submission publish $AppId
        if ($LASTEXITCODE -ne 0) { throw "msstore submission publish failed with exit code $LASTEXITCODE" }
    }
} else {
    & msstore publish $MsixPath --appId $AppId --replacePackages
    if ($LASTEXITCODE -ne 0) { throw "msstore publish failed with exit code $LASTEXITCODE" }
}
