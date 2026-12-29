param(
    [string]$PackageName = "RRMTools.PhoneDeskSyncDev",
    [string]$Publisher = "CN=RRMTools Dev"
)

$ErrorActionPreference = "Stop"
$Existing = Get-AppxPackage -Name $PackageName -ErrorAction SilentlyContinue
if ($Existing) {
    Remove-AppxPackage -Package $Existing.PackageFullName
    Write-Host "Removed $($Existing.PackageFullName)"
} else {
    Write-Host "Package $PackageName is not installed."
}

Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert -ErrorAction SilentlyContinue |
    Where-Object { $_.Subject -eq $Publisher } |
    Remove-Item -Force -ErrorAction SilentlyContinue

$IsAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if ($IsAdmin) {
    Get-ChildItem Cert:\LocalMachine\TrustedPeople -ErrorAction SilentlyContinue |
        Where-Object { $_.Subject -eq $Publisher } |
        Remove-Item -Force -ErrorAction SilentlyContinue
    Write-Host "Removed matching certificates from LocalMachine\TrustedPeople."
} else {
    Write-Host "Note: run as Administrator to also remove $Publisher from LocalMachine\TrustedPeople."
}
