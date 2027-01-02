param(
    [Parameter(Mandatory = $true)]
    [string]$OutDir,
    [string]$PackageName = "RRMTools.PhoneDeskSyncDev",
    [string]$Publisher = "CN=RRMTools Dev",
    [string]$Version = "1.18.0.0",
    [string]$ExeName = "PhoneDeskSync.exe",
    [string]$DataDir = ""
)

$ErrorActionPreference = "Stop"
$RepoRoot = Resolve-Path (Join-Path $PSScriptRoot "..\..\..")
$SrcIcon = Join-Path $RepoRoot "desktop\kit\assets\128x128.png"
if (-not (Test-Path $SrcIcon)) { throw "Source icon not found: $SrcIcon" }

$SdkBin = Get-ChildItem "C:\Program Files (x86)\Windows Kits\10\bin\10.0.*\x64\makeappx.exe" -ErrorAction SilentlyContinue |
    Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty DirectoryName
if (-not $SdkBin) { throw "Windows SDK makeappx.exe not found." }
$MakeAppx = Join-Path $SdkBin "makeappx.exe"
$SignTool = Join-Path $SdkBin "signtool.exe"

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
$Stage = Join-Path $OutDir "_msix-stage"
if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
$StageAssets = Join-Path $Stage "Assets"
$OutAssets = Join-Path $OutDir "Assets"
New-Item -ItemType Directory -Force -Path $StageAssets, $OutAssets | Out-Null

# Resize PNG logos from PhoneDeskSync's 128x128 icon.
Add-Type -AssemblyName System.Drawing
function Save-ResizedPng([string]$Src, [string]$Dst, [int]$Size) {
    $img = [System.Drawing.Image]::FromFile($Src)
    try {
        $bmp = New-Object System.Drawing.Bitmap $Size, $Size
        try {
            $g = [System.Drawing.Graphics]::FromImage($bmp)
            try {
                $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
                $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
                $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
                $g.Clear([System.Drawing.Color]::Transparent)
                $g.DrawImage($img, 0, 0, $Size, $Size)
            } finally { $g.Dispose() }
            $bmp.Save($Dst, [System.Drawing.Imaging.ImageFormat]::Png)
        } finally { $bmp.Dispose() }
    } finally { $img.Dispose() }
}

Save-ResizedPng $SrcIcon (Join-Path $StageAssets "StoreLogo.png") 50
Save-ResizedPng $SrcIcon (Join-Path $StageAssets "Square44x44Logo.png") 44
Save-ResizedPng $SrcIcon (Join-Path $StageAssets "Square150x150Logo.png") 150

# Crisp monochrome/accent SVGs for File Explorer status bar + flyout.
$Svgs = @{
    "status-linked.svg" = @'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <circle cx="8" cy="8" r="7" fill="#16A34A"/>
  <path d="M4.8 8.2L7 10.4L11.4 5.8" stroke="#FFFFFF" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>
</svg>
'@
    "status-warning.svg" = @'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <circle cx="8" cy="8" r="7" fill="#D97706"/>
  <path d="M8 4.4V8.6" stroke="#FFFFFF" stroke-width="1.8" stroke-linecap="round"/>
  <circle cx="8" cy="11.4" r="1" fill="#FFFFFF"/>
</svg>
'@
    "status-offline.svg" = @'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <circle cx="8" cy="8" r="7" fill="#DC2626"/>
  <path d="M5.5 5.5L10.5 10.5M10.5 5.5L5.5 10.5" stroke="#FFFFFF" stroke-width="1.8" stroke-linecap="round"/>
</svg>
'@
    "icon-open.svg" = @'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <rect x="4" y="1.5" width="8" height="13" rx="1.8" stroke="#F59E0B" stroke-width="1.5"/>
  <circle cx="8" cy="12" r="0.8" fill="#F59E0B"/>
</svg>
'@
    "icon-photos-dark.svg" = @'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <rect x="2" y="2.5" width="12" height="11" rx="1.8" stroke="#F3F4F6" stroke-width="1.3"/>
  <circle cx="5.5" cy="6" r="1.2" fill="#F3F4F6"/>
  <path d="M2.5 11.5L6.2 8.2L9.1 10.7L11.1 9L13.5 11.5" stroke="#F3F4F6" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>
</svg>
'@
    "icon-photos-light.svg" = @'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <rect x="2" y="2.5" width="12" height="11" rx="1.8" stroke="#1F2937" stroke-width="1.3"/>
  <circle cx="5.5" cy="6" r="1.2" fill="#1F2937"/>
  <path d="M2.5 11.5L6.2 8.2L9.1 10.7L11.1 9L13.5 11.5" stroke="#1F2937" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/>
</svg>
'@
    "icon-ring-dark.svg" = @'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M8 2C5.8 2 4.2 3.7 4.2 5.9V8.8L2.8 10.8H13.2L11.8 8.8V5.9C11.8 3.7 10.2 2 8 2Z" stroke="#F3F4F6" stroke-width="1.3" stroke-linejoin="round"/>
  <path d="M6.5 12.2C6.8 13.1 7.3 13.6 8 13.6C8.7 13.6 9.2 13.1 9.5 12.2" stroke="#F3F4F6" stroke-width="1.3" stroke-linecap="round"/>
</svg>
'@
    "icon-ring-light.svg" = @'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <path d="M8 2C5.8 2 4.2 3.7 4.2 5.9V8.8L2.8 10.8H13.2L11.8 8.8V5.9C11.8 3.7 10.2 2 8 2Z" stroke="#1F2937" stroke-width="1.3" stroke-linejoin="round"/>
  <path d="M6.5 12.2C6.8 13.1 7.3 13.6 8 13.6C8.7 13.6 9.2 13.1 9.5 12.2" stroke="#1F2937" stroke-width="1.3" stroke-linecap="round"/>
</svg>
'@
    "icon-settings-dark.svg" = @'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <circle cx="8" cy="8" r="2.2" stroke="#F3F4F6" stroke-width="1.3"/>
  <path d="M8 2.2V3.6M8 12.4V13.8M2.2 8H3.6M12.4 8H13.8M3.9 3.9L4.9 4.9M11.1 11.1L12.1 12.1M12.1 3.9L11.1 4.9M4.9 11.1L3.9 12.1" stroke="#F3F4F6" stroke-width="1.3" stroke-linecap="round"/>
  <circle cx="8" cy="8" r="4.6" stroke="#F3F4F6" stroke-width="1.1"/>
</svg>
'@
    "icon-settings-light.svg" = @'
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <circle cx="8" cy="8" r="2.2" stroke="#1F2937" stroke-width="1.3"/>
  <path d="M8 2.2V3.6M8 12.4V13.8M2.2 8H3.6M12.4 8H13.8M3.9 3.9L4.9 4.9M11.1 11.1L12.1 12.1M12.1 3.9L11.1 4.9M4.9 11.1L3.9 12.1" stroke="#1F2937" stroke-width="1.3" stroke-linecap="round"/>
  <circle cx="8" cy="8" r="4.6" stroke="#1F2937" stroke-width="1.1"/>
</svg>
'@
}
foreach ($kv in $Svgs.GetEnumerator()) {
    [IO.File]::WriteAllText((Join-Path $StageAssets $kv.Key), $kv.Value, (New-Object Text.UTF8Encoding $false))
}

# Mirror Assets into OutDir so ms-appx:/// resolves against ExternalLocation too.
Copy-Item "$StageAssets\*" $OutAssets -Force

$AppParamsAttr = ""
$ServerArgs = "--background"
if (-not [string]::IsNullOrWhiteSpace($DataDir)) {
    $EscDataDir = [System.Security.SecurityElement]::Escape($DataDir)
    $AppParamsAttr = " uap10:Parameters=`"--data-dir &quot;$EscDataDir&quot;`""
    $ServerArgs = "--background --data-dir &quot;$EscDataDir&quot;"
}

$Manifest = @"
<?xml version="1.0" encoding="utf-8"?>
<Package
  xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
  xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
  xmlns:uap10="http://schemas.microsoft.com/appx/manifest/uap/windows10/10"
  xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities"
  xmlns:desktop3="http://schemas.microsoft.com/appx/manifest/desktop/windows10/3"
  xmlns:desktop6="http://schemas.microsoft.com/appx/manifest/desktop/windows10/6"
  xmlns:cloudfiles2="http://schemas.microsoft.com/appx/manifest/cloudfiles/windows10/2"
  xmlns:com="http://schemas.microsoft.com/appx/manifest/com/windows10"
  IgnorableNamespaces="uap uap10 rescap desktop6 cloudfiles2 com">
  <Identity Name="$PackageName" Publisher="$Publisher" Version="$Version" ProcessorArchitecture="x64" />
  <Properties>
    <DisplayName>PhoneDeskSync (Dev)</DisplayName>
    <PublisherDisplayName>RRMTools Dev</PublisherDisplayName>
    <Logo>Assets\StoreLogo.png</Logo>
    <uap10:AllowExternalContent>true</uap10:AllowExternalContent>
    <desktop6:RegistryWriteVirtualization>disabled</desktop6:RegistryWriteVirtualization>
    <desktop6:FileSystemWriteVirtualization>disabled</desktop6:FileSystemWriteVirtualization>
  </Properties>
  <Resources>
    <Resource Language="en-US" />
  </Resources>
  <Dependencies>
    <TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.22621.0" MaxVersionTested="10.0.26100.0" />
  </Dependencies>
  <Capabilities>
    <rescap:Capability Name="runFullTrust" />
    <rescap:Capability Name="unvirtualizedResources" />
  </Capabilities>
  <Applications>
    <Application Id="PhoneDeskSync" Executable="$ExeName" uap10:TrustLevel="mediumIL" uap10:RuntimeBehavior="win32App"$AppParamsAttr>
      <uap:VisualElements
        AppListEntry="none"
        DisplayName="PhoneDeskSync (Dev)"
        Description="PhoneDeskSync local File Explorer status UI dev package"
        BackgroundColor="transparent"
        Square150x150Logo="Assets\Square150x150Logo.png"
        Square44x44Logo="Assets\Square44x44Logo.png" />
      <Extensions>
        <desktop3:Extension Category="windows.cloudFiles">
          <desktop3:CloudFiles>
            <desktop3:CustomStateHandler Clsid="20000000-0000-0000-0000-000000000001" />
            <desktop3:ThumbnailProviderHandler Clsid="7C9E4A21-8B3F-4D56-9E12-6A8F3C2D1E46" />
            <desktop3:ExtendedPropertyHandler Clsid="20000000-0000-0000-0000-000000000001" />
            <desktop3:BannersHandler Clsid="20000000-0000-0000-0000-000000000001" />
            <cloudfiles2:StorageProviderStatusUISourceFactory Clsid="7C9E4A21-8B3F-4D56-9E12-6A8F3C2D1E45" />
            <desktop3:CloudFilesContextMenus />
          </desktop3:CloudFiles>
        </desktop3:Extension>
        <com:Extension Category="windows.comServer">
          <com:ComServer>
            <com:ExeServer Executable="$ExeName" Arguments="$ServerArgs" DisplayName="PhoneDeskSync Explorer Status UI">
              <com:Class Id="7C9E4A21-8B3F-4D56-9E12-6A8F3C2D1E45" />
              <com:Class Id="7C9E4A21-8B3F-4D56-9E12-6A8F3C2D1E46" />
            </com:ExeServer>
          </com:ComServer>
        </com:Extension>
      </Extensions>
    </Application>
  </Applications>
</Package>
"@
[IO.File]::WriteAllText((Join-Path $Stage "AppxManifest.xml"), $Manifest, (New-Object Text.UTF8Encoding $false))

$MsixPath = Join-Path $OutDir "PhoneDeskSyncDev.msix"
& $MakeAppx pack /d $Stage /p $MsixPath /o /nv
if ($LASTEXITCODE -ne 0) { throw "makeappx failed with exit code $LASTEXITCODE" }

# Create or reuse self-signed CodeSigning cert for CN=RRMTools Dev.
$Cert = Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert |
    Where-Object { $_.Subject -eq $Publisher -and $_.NotAfter -gt (Get-Date).AddDays(7) } |
    Sort-Object NotAfter -Descending | Select-Object -First 1
if (-not $Cert) {
    $Cert = New-SelfSignedCertificate -Type Custom -Subject $Publisher `
        -KeyUsage DigitalSignature -FriendlyName "RRMTools PhoneDeskSync Dev Sparse MSIX" `
        -CertStoreLocation "Cert:\CurrentUser\My" `
        -TextExtension @("2.5.29.37={text}1.3.6.1.5.5.7.3.3", "2.5.29.19={text}") `
        -NotAfter (Get-Date).AddYears(2)
}

& $SignTool sign /fd SHA256 /sha1 $Cert.Thumbprint $MsixPath
if ($LASTEXITCODE -ne 0) { throw "signtool failed with exit code $LASTEXITCODE" }

$CerPath = Join-Path $OutDir "PhoneDeskSyncDev.cer"
Export-Certificate -Cert $Cert -FilePath $CerPath -Force | Out-Null
Remove-Item -Recurse -Force $Stage

Write-Host "MSIX: $MsixPath"
Write-Host "CERT: $CerPath ($($Cert.Thumbprint))"
