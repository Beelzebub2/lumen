param(
    [Parameter(Mandatory = $true)]
    [string]$PackageDir,
    [string]$PackageName = "RRMTools.LumenDev"
)

$ErrorActionPreference = "Stop"
$PackageDir = (Resolve-Path $PackageDir).Path
$MsixPath = Join-Path $PackageDir "LumenDev.msix"
$CerPath = Join-Path $PackageDir "LumenDev.cer"
if (-not (Test-Path $MsixPath)) { throw "Missing $MsixPath. Run build-dev-msix.ps1 first." }
if (-not (Test-Path $CerPath)) { throw "Missing $CerPath. Run build-dev-msix.ps1 first." }

$Cert = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2($CerPath)
$AlreadyTrusted = Get-ChildItem Cert:\LocalMachine\TrustedPeople -ErrorAction SilentlyContinue |
    Where-Object { $_.Thumbprint -eq $Cert.Thumbprint }

if (-not $AlreadyTrusted) {
    $IsAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    if (-not $IsAdmin) {
        throw "Trusting LumenDev.cer in Cert:\LocalMachine\TrustedPeople requires an elevated PowerShell (Run as Administrator)."
    }
    Import-Certificate -FilePath $CerPath -CertStoreLocation "Cert:\LocalMachine\TrustedPeople" | Out-Null
    Write-Host "Trusted certificate $($Cert.Thumbprint) in LocalMachine\TrustedPeople."
}

$Existing = Get-AppxPackage -Name $PackageName -ErrorAction SilentlyContinue
if ($Existing) {
    Remove-AppxPackage -Package $Existing.PackageFullName
}

Add-AppxPackage -Path $MsixPath -ExternalLocation $PackageDir -ForceApplicationShutdown
$Installed = Get-AppxPackage -Name $PackageName
Write-Host "Installed $($Installed.PackageFullName) -> $PackageDir"
