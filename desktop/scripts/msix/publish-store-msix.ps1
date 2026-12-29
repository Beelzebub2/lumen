# Offline release-notes preview only. Store upload and submission automation
# are intentionally disabled pending a lossless Partner Center metadata path.
[CmdletBinding()]
param(
    [string]$ChangelogPath = "",
    [string]$Version = "",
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
        throw "Requested listing locale is absent; no other locale will be changed."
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
    return ($submission | ConvertTo-Json -Depth 100 -Compress -WarningAction Stop)
}

function Assert-Throws([scriptblock]$Action, [string]$ExpectedMessage) {
    $caught = $false
    try { & $Action | Out-Null }
    catch {
        if ($_.Exception.Message -notlike "*$ExpectedMessage*") { throw }
        $caught = $true
    }
    if (-not $caught) { throw "Expected rejection: $ExpectedMessage" }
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
        Assert-Throws { Update-SubmissionReleaseNotes $mockMissing "en-us" "Added notes" } "locale is absent"
        $added = Update-SubmissionReleaseNotes $mockMissing "fr-fr" "Added notes" | ConvertFrom-Json
        if ($added.listings.'fr-FR'.baseListing.releaseNotes -ne "Added notes") { throw "Missing property patch failed" }
        $localized = Update-SubmissionReleaseNotes '{"listings":{"en-us":{"baseListing":{"releaseNotes":"Old"}},"fr-fr":{"baseListing":{"releaseNotes":"Francais"}}}}' "en-us" "New" | ConvertFrom-Json
        if ($localized.listings.'fr-fr'.baseListing.releaseNotes -cne "Francais") { throw "Unrelated locale changed" }
        # This command is a local release-notes preview only. A missing locale
        # must fail closed even in offline JSON tests; no Store API is used.
        Write-Host "Release-notes preview self-test passed."
    } finally {
        Remove-Item -LiteralPath $temp -Force -ErrorAction SilentlyContinue
    }
}

if ($SelfTest) {
    Invoke-SelfTest
    exit 0
}

if ([string]::IsNullOrWhiteSpace($ChangelogPath) -or $Version -notmatch '^\d+\.\d+\.\d+$') {
    throw "Automated Store publication is disabled. Pass -ChangelogPath and a three-part -Version for an offline release-notes preview, or -SelfTest."
}
Get-ChangelogNotes $ChangelogPath $Version
